//! The check pass: finds the errors of a script before it runs, and makes the `Program`.
//!
//! The pass gives each variable a slot and each expression a type. A user function has no fixed
//! types, so the pass compiles it again for each list of argument types.
//!
//! An expression with an error has the type `Error`, and no other rule reports it again.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use study_core::{BarSeries, Diagnostic, DiagnosticCode, LineIndex, Span, TimeFrame};

use crate::ast::*;
use crate::builtins::array::ElemType;
use crate::builtins::input::{InputFn, InputInfo, Setting, declaration};
use crate::builtins::plot::OutputFn;
use crate::builtins::vars::{self, Env, Market};
use crate::builtins::{self, Action, Args, Builtin, Cx, Kind, Run, State, unsupported_feature};
use crate::objects::Limits;
use crate::output::{Header, OutputInfo};
use crate::parser::OBJECT_FIELD;
use crate::program::*;
use crate::security::{ContextArg, NOT_CONSTANT, RequestSite, parse_timeframe};
use crate::value::{
    Const, MAX_TEXT, Ty, Value, arithmetic, compare, const_int_division, text_limit,
};

/// The limit for the stack that the pass uses, in bytes. The smallest stack that a host has is
/// 512 KB, for a worker thread of macOS.
pub(crate) const MAX_STACK: usize = 256 * 1024;

/// The limit for the compiled functions. A function with many parameters can have a very large
/// count of type lists.
const MAX_FUNCTIONS: usize = 10_000;

/// The limit for the text of all constant strings together, in bytes. A short expression such as
/// `s + "1"` can make a long constant.
const MAX_CONST_TEXT: usize = 16 * 1024 * 1024;

/// The current stack address, for a comparison with `MAX_STACK`.
pub(crate) fn stack_address() -> usize {
    let marker = 0u8;
    std::ptr::from_ref(&marker) as usize
}

/// Checks a script. `name` is the name of the study if the script gives none.
pub(crate) fn check(script: &Script, source: &str, name: &str) -> Result<Program, Vec<Diagnostic>> {
    let series = BarSeries {
        symbol: String::new(),
        timeframe: TimeFrame::Day,
        bars: Vec::new(),
    };
    let mut reassigned = HashSet::new();
    find_reassigned(&script.stmts, &mut reassigned);
    let mut checker = Checker {
        version: script.version,
        source,
        lines: LineIndex::new(source),
        errors: Vec::new(),
        warnings: Vec::new(),
        market: Market::new(&series, 0.01, script.version),
        reassigned,
        names: HashMap::new(),
        functions: HashMap::new(),
        order: 0,
        globals: Vec::new(),
        consts: Vec::new(),
        texts: HashMap::new(),
        text_size: 0,
        compiled: Vec::new(),
        inputs: Vec::new(),
        input_names: Names::default(),
        input_sites: HashMap::new(),
        input_name: None,
        requests: Vec::new(),
        request_sites: HashMap::new(),
        request_calls: 0,
        histories: 0,
        outputs: Vec::new(),
        output_names: Names::default(),
        header: None,
        fallback_name: name,
        stack_base: stack_address(),
    };
    let mut ctx = Ctx::default();
    let (body, _) = checker.stmts(&mut ctx, &script.stmts);
    // The run never comes to a function that no statement calls, so its requests need no bars.
    let used = checker.requests.len();
    checker.unused_functions();
    checker.requests.truncate(used);
    if checker.header.is_none() && checker.errors.is_empty() {
        checker.semantic("a script must have a call of indicator()", Span::new(0, 0));
    }
    if !checker.errors.is_empty() {
        checker.errors.sort_by_key(|error| error.span.start);
        return Err(checker.errors);
    }
    checker.warnings.sort_by_key(|w| w.span.start);
    checker.warnings.dedup_by_key(|w| w.span);
    Ok(Program {
        warnings: checker.warnings,
        version: script.version,
        header: checker.header.unwrap_or_default(),
        consts: checker.consts,
        body,
        functions: checker.compiled,
        globals: checker.globals,
        sites: script.sites,
        inputs: checker.inputs,
        outputs: checker.outputs,
        requests: checker.requests,
    })
}

/// Finds the names that some `:=` changes. A block is only in a statement or on the right side of
/// an assignment, so it is not necessary to read the other expressions.
fn find_reassigned<'a>(stmts: &'a [Stmt], names: &mut HashSet<&'a str>) {
    for stmt in stmts {
        let value = match stmt {
            Stmt::Reassign { name, value, .. } => {
                names.insert(&name.name);
                value
            }
            Stmt::VarDecl { value, .. } | Stmt::TupleDecl { value, .. } | Stmt::Expr(value) => {
                value
            }
            Stmt::FuncDef { body, .. } => {
                find_reassigned(&body.stmts, names);
                continue;
            }
            Stmt::Break(_) | Stmt::Continue(_) | Stmt::Unsupported { .. } => continue,
        };
        let blocks: Vec<&Block> = match value {
            Expr::If {
                branches, other, ..
            } => branches
                .iter()
                .map(|(_, block)| block)
                .chain(other)
                .collect(),
            Expr::For { body, .. } | Expr::ForIn { body, .. } | Expr::While { body, .. } => {
                vec![body]
            }
            Expr::Switch { arms, .. } => arms.iter().map(|arm| &arm.body).collect(),
            _ => continue,
        };
        for block in blocks {
            find_reassigned(&block.stmts, names);
        }
    }
}

/// An expression after the check.
struct Typed {
    expr: CExpr,
    ty: Ty,
    /// The value, if it is the same on each bar and does not depend on an input.
    constant: Option<Const>,
    origin: Option<Origin>,
}

/// Where a value comes from that is the same on each bar, but is not known before the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The symbol of the chart.
    Symbol,
    /// The time frame of the chart.
    Timeframe,
    /// An index in `Program::inputs`.
    Input(u32),
}

impl Typed {
    fn new(kind: CKind, span: Span, ty: Ty) -> Self {
        let origin = match &kind {
            CKind::Input(index) => Some(Origin::Input(*index)),
            CKind::Var(var) => match var.name {
                "syminfo.ticker" | "syminfo.tickerid" => Some(Origin::Symbol),
                "timeframe.period" => Some(Origin::Timeframe),
                _ => None,
            },
            _ => None,
        };
        Self {
            expr: CExpr {
                kind,
                span,
                has_request: false,
                has_history: false,
            },
            ty,
            constant: None,
            origin,
        }
    }
}

#[derive(Clone)]
enum Binding {
    Var {
        slot: SlotRef,
        ty: Ty,
        constant: Option<Const>,
        origin: Option<Origin>,
        is_param: bool,
    },
    /// The name belongs to a statement that this crate cannot run.
    Error,
}

/// A global name. A function sees only the names that are before it.
struct Global {
    binding: Binding,
    order: usize,
}

struct Function<'a> {
    params: &'a [Param],
    body: &'a Block,
    sites: std::ops::Range<CallSiteId>,
    order: usize,
    /// The types of the parameters, the index in `Program::functions`, and the type of the result.
    versions: Vec<(Vec<Ty>, u32, Ty)>,
}

/// The function that the pass compiles now. The default is the global scope.
#[derive(Default)]
struct Ctx {
    /// The order of the function, or `None` in the global scope.
    function: Option<usize>,
    /// The local scopes, the innermost last.
    scopes: Vec<HashMap<String, Binding>>,
    /// The slots of the function.
    slots: Vec<SlotInfo>,
    first_site: CallSiteId,
    loops: usize,
    /// The count of `?:` branches around the expression.
    branches: usize,
    /// True if the function has a request.
    has_request: bool,
}

impl Ctx {
    fn is_global(&self) -> bool {
        self.function.is_none() && self.scopes.is_empty() && self.branches == 0
    }
}

/// An argument of a call after the check.
struct CArg<'a> {
    name: Option<&'a Ident>,
    value: Typed,
}

/// The signature of a call, and the arguments in the order of its parameters.
type Selected = (&'static Builtin, Vec<Option<Typed>>);

struct Checker<'a> {
    version: u32,
    source: &'a str,
    lines: LineIndex,
    errors: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,
    /// A market with no bars, for functions that depend only on their arguments.
    market: Market<'a>,
    reassigned: HashSet<&'a str>,
    names: HashMap<&'a str, Global>,
    functions: HashMap<&'a str, Function<'a>>,
    /// The count of the global declarations up to now.
    order: usize,
    globals: Vec<SlotInfo>,
    consts: Vec<Const>,
    /// The index in `consts` of each string, so that each text is there only one time.
    texts: HashMap<Arc<str>, u32>,
    /// The bytes of all `texts`.
    text_size: usize,
    compiled: Vec<CFunction>,
    inputs: Vec<InputInfo>,
    input_names: Names,
    /// The input of each call site, because a function can compile more than one time.
    input_sites: HashMap<CallSiteId, u32>,
    /// The variable that gets the value of the next input call.
    input_name: Option<&'a str>,
    requests: Vec<RequestSite>,
    /// The request of each call site.
    request_sites: HashMap<CallSiteId, u32>,
    /// The count of the calls up to now that can run a request.
    request_calls: usize,
    /// The count of the expressions with a history up to now.
    histories: usize,
    outputs: Vec<OutputInfo>,
    output_names: Names,
    header: Option<Header>,
    fallback_name: &'a str,
    stack_base: usize,
}

/// Errors and small helpers.
impl<'a> Checker<'a> {
    fn error(&mut self, code: DiagnosticCode, message: impl Into<String>, span: Span) {
        let error = Diagnostic::error(code, message, span, self.source, &self.lines);
        // A function that compiles again reports the same errors again.
        if !self.errors.contains(&error) {
            self.errors.push(error);
        }
    }

    fn semantic(&mut self, message: impl Into<String>, span: Span) {
        self.error(DiagnosticCode::Semantic, message, span);
    }

    fn unsupported(&mut self, feature: &str, span: Span) {
        let message = format!("{feature} is not supported");
        self.error(DiagnosticCode::Unsupported, message, span);
    }

    fn constant(&mut self, value: Const, ty: Ty, span: Span) -> Typed {
        let value = match value {
            // For example, `true ? 1 : 2.5` selects an integer, but its type is float. A division
            // in version 5 must not see an integer then.
            Const::Int(value) if ty == Ty::Float => Const::Float(value as f64),
            value => value,
        };
        let known = match &value {
            Const::Str(text) => {
                if text.len() > MAX_TEXT {
                    self.semantic(text_limit(), span);
                    return self.failed(span);
                }
                self.texts.get(text).copied()
            }
            _ => None,
        };
        let index = known.unwrap_or(self.consts.len() as u32);
        if known.is_none() {
            if let Const::Str(text) = &value {
                if self.text_size + text.len() > MAX_CONST_TEXT {
                    let message = "the constant strings of this script use too much memory";
                    self.semantic(message, span);
                    return self.failed(span);
                }
                self.text_size += text.len();
                self.texts.insert(Arc::clone(text), index);
            }
            self.consts.push(value.clone());
        }
        Typed {
            constant: Some(value),
            ..Typed::new(CKind::Const(index), span, ty)
        }
    }

    /// The result of an expression with an error.
    fn failed(&mut self, span: Span) -> Typed {
        let typed = self.constant(Const::Na, Ty::Error, span);
        Typed {
            constant: None,
            ..typed
        }
    }

    fn is_too_deep(&self) -> bool {
        self.stack_base.abs_diff(stack_address()) > MAX_STACK
    }

    fn new_slot(&mut self, ctx: &mut Ctx) -> SlotRef {
        let (slots, place): (_, fn(u32) -> SlotRef) = match ctx.function {
            None => (&mut self.globals, SlotRef::Global),
            Some(_) => (&mut ctx.slots, SlotRef::Local),
        };
        slots.push(SlotInfo::default());
        place(slots.len() as u32 - 1)
    }

    /// Marks a variable whose old values are necessary.
    fn keep_history(&mut self, ctx: &mut Ctx, slot: SlotRef) {
        match slot {
            SlotRef::Global(index) => self.globals[index as usize].has_history = true,
            SlotRef::Local(index) => ctx.slots[index as usize].has_history = true,
        }
    }

    /// True for a value that version 6 never lets be `na`.
    fn is_strict_bool(&self, ty: &Ty) -> bool {
        self.version >= 6 && *ty == Ty::Bool
    }

    /// Tells if values of the two types can be in the same variable.
    fn agrees(&self, a: &Ty, b: &Ty) -> bool {
        a.is_open()
            || b.is_open()
            || a == b
            || (a.is_num() && b.is_num())
            || (self.version < 6
                && ((*a == Ty::Bool && b.is_num()) || (a.is_num() && *b == Ty::Bool)))
            || matches!((a, b), (Ty::Tuple(a), Ty::Tuple(b)) if a.len() == b.len())
    }

    /// Checks that an expression can be a condition.
    fn cond(&mut self, value: Typed) -> CExpr {
        let is_number = value.ty.is_num();
        if is_number && self.version >= 6 {
            let message = format!(
                "a condition must be a bool in version 6, but it is {}",
                value.ty.with_article()
            );
            self.semantic(message, value.expr.span);
        } else if !(is_number || value.ty.is_open() || value.ty == Ty::Bool) {
            let message = format!(
                "a condition must be a bool, but it is {}",
                value.ty.with_article()
            );
            self.semantic(message, value.expr.span);
        }
        value.expr
    }
}

/// Names.
impl<'a> Checker<'a> {
    fn lookup(&self, ctx: &Ctx, name: &str) -> Option<Binding> {
        let mut scopes = ctx.scopes.iter().rev();
        if let Some(binding) = scopes.find_map(|scope| scope.get(name)) {
            return Some(binding.clone());
        }
        let global = self.names.get(name)?;
        let is_visible = ctx.function.is_none_or(|order| global.order < order);
        is_visible.then(|| global.binding.clone())
    }

    fn declare(&mut self, ctx: &mut Ctx, name: &'a Ident, binding: Binding) {
        let is_new = match ctx.scopes.last_mut() {
            Some(scope) => scope.insert(name.name.clone(), binding).is_none(),
            None => {
                self.order += 1;
                let order = self.order;
                self.names
                    .insert(&name.name, Global { binding, order })
                    .is_none()
            }
        };
        if !is_new {
            let message = format!("the name '{}' already has a declaration", name.name);
            self.semantic(message, name.span);
        }
    }

    /// Makes a variable in the current scope.
    fn new_var(
        &mut self,
        ctx: &mut Ctx,
        name: &'a Ident,
        ty: Ty,
        constant: Option<Const>,
        origin: Option<Origin>,
    ) -> SlotRef {
        let slot = self.new_slot(ctx);
        let is_fixed = !self.reassigned.contains(name.name.as_str());
        let binding = Binding::Var {
            slot,
            ty,
            constant: constant.filter(|_| is_fixed),
            origin: origin.filter(|_| is_fixed),
            is_param: false,
        };
        self.declare(ctx, name, binding);
        slot
    }

    /// Finds the type for a type name in the source. `None` means that an error is in the list.
    fn type_of(&mut self, ctx: &Ctx, ty: &TypeRef) -> Option<Ty> {
        let name = joined(&ty.path);
        if ty.is_collection {
            // `float[]` is the older form of `array<float>`.
            return match (name.as_str(), ty.args.as_slice()) {
                (_, []) => self.elem_of(ctx, ty, &name).map(Ty::Array),
                ("array", [arg]) => {
                    let elem = self.type_of(ctx, arg)?;
                    self.elem(&elem, arg.span).map(Ty::Array)
                }
                ("array", _) => {
                    self.semantic("an array has only one type", ty.span);
                    None
                }
                _ => {
                    self.unknown_type(ctx, ty, &name);
                    None
                }
            };
        }
        let known = named_type(&name);
        if known.is_none() {
            self.unknown_type(ctx, ty, &name);
        }
        known
    }

    /// The type of the items for `float[]`. The brackets are not in `name`.
    fn elem_of(&mut self, ctx: &Ctx, ty: &TypeRef, name: &str) -> Option<ElemType> {
        let Some(elem) = named_type(name) else {
            self.unknown_type(ctx, ty, name);
            return None;
        };
        self.elem(&elem, ty.span)
    }

    fn elem(&mut self, ty: &Ty, span: Span) -> Option<ElemType> {
        if *ty == Ty::Table {
            self.unsupported("array of tables", span);
            return None;
        }
        let elem = ElemType::of(ty);
        if elem.is_none() {
            let message = format!("an item of an array cannot be {}", ty.with_article());
            self.semantic(message, span);
        }
        elem
    }

    fn unknown_type(&mut self, ctx: &Ctx, ty: &TypeRef, name: &str) {
        if let Some(feature) = unsupported_feature(name) {
            self.unsupported(&feature, ty.span);
        } else if !matches!(self.lookup(ctx, &ty.path[0].name), Some(Binding::Error)) {
            self.semantic(format!("unknown type '{name}'"), ty.span);
        }
    }

    /// Reports a name that this crate does not know.
    fn unknown(&mut self, what: &str, name: &str, span: Span) -> Typed {
        match unsupported_feature(name) {
            Some(feature) => self.unsupported(&feature, span),
            None => self.semantic(format!("unknown {what} '{name}'"), span),
        }
        self.failed(span)
    }
}

/// Statements.
impl<'a> Checker<'a> {
    /// Checks the statements of one scope. The type is that of the last statement.
    fn stmts(&mut self, ctx: &mut Ctx, stmts: &'a [Stmt]) -> (CBlock, Ty) {
        let mut block = Vec::new();
        let mut ty = Ty::Void;
        for stmt in stmts {
            if let Some((stmt, stmt_ty)) = self.stmt(ctx, stmt) {
                block.push(stmt);
                ty = stmt_ty;
            }
        }
        (block, ty)
    }

    /// Checks a block with its own scope.
    fn block(&mut self, ctx: &mut Ctx, block: &'a Block) -> (CBlock, Ty) {
        ctx.scopes.push(HashMap::new());
        let result = self.stmts(ctx, &block.stmts);
        ctx.scopes.pop();
        result
    }

    fn stmt(&mut self, ctx: &mut Ctx, stmt: &'a Stmt) -> Option<(CStmt, Ty)> {
        match stmt {
            Stmt::VarDecl {
                mode,
                ty,
                name,
                value,
                ..
            } => Some(self.var_decl(ctx, *mode, ty.as_ref(), name, value)),
            Stmt::TupleDecl { names, value, .. } => Some(self.tuple_decl(ctx, names, value)),
            Stmt::Reassign {
                name,
                op,
                value,
                span,
            } => self.reassign(ctx, name, *op, value, *span),
            Stmt::FuncDef {
                name,
                params,
                body,
                sites,
                ..
            } => {
                let function = Function {
                    params,
                    body,
                    sites: sites.clone(),
                    order: 0,
                    versions: Vec::new(),
                };
                self.function(ctx, name, function);
                None
            }
            Stmt::Expr(expr) => {
                let value = self.expr(ctx, expr);
                Some((CStmt::Expr(value.expr), value.ty))
            }
            Stmt::Break(span) | Stmt::Continue(span) => {
                let is_break = matches!(stmt, Stmt::Break(_));
                if ctx.loops == 0 {
                    let word = if is_break { "break" } else { "continue" };
                    self.semantic(format!("'{word}' must be in a loop"), *span);
                }
                let stmt = if is_break {
                    CStmt::Break
                } else {
                    CStmt::Continue
                };
                Some((stmt, Ty::Na))
            }
            Stmt::Unsupported {
                feature,
                name,
                span,
            } => {
                self.unsupported(feature, *span);
                if let Some(name) = name
                    && self.lookup(ctx, &name.name).is_none()
                {
                    self.declare(ctx, name, Binding::Error);
                }
                None
            }
        }
    }

    fn var_decl(
        &mut self,
        ctx: &mut Ctx,
        mode: DeclMode,
        ty: Option<&'a TypeRef>,
        name: &'a Ident,
        value: &'a Expr,
    ) -> (CStmt, Ty) {
        let declared = ty.map(|ty| self.type_of(ctx, ty).unwrap_or(Ty::Error));
        if matches!(value, Expr::Call { callee, .. } if callee[0].name == "input") {
            self.input_name = Some(&name.name);
        }
        let mut value = self.expr(ctx, value);
        self.input_name = None;
        let span = value.expr.span;
        if value.ty == Ty::Void {
            self.semantic(format!("the variable '{}' gets no value", name.name), span);
            value.ty = Ty::Error;
        }
        if let Some(declared) = declared {
            if !self.agrees(&declared, &value.ty) {
                let message = format!(
                    "the {} variable '{}' cannot get {}",
                    declared.name(),
                    name.name,
                    value.ty.with_article()
                );
                self.semantic(message, span);
            } else if value.ty == Ty::Na && self.is_strict_bool(&declared) {
                self.semantic("a bool cannot be na in version 6", span);
            }
            // `float x = 5` is not an integer in a division of version 5.
            if let (Ty::Float, Some(Const::Int(number))) = (&declared, &value.constant) {
                value = self.constant(Const::Float(*number as f64), Ty::Float, span);
            }
            value.ty = declared;
        }
        // Only a variable that starts again on each bar has the value of its declaration.
        let is_plain = mode == DeclMode::Plain;
        let constant = value.constant.filter(|_| is_plain);
        let origin = value.origin.filter(|_| is_plain);
        let slot = self.new_var(ctx, name, value.ty.clone(), constant, origin);
        if mode == DeclMode::Varip {
            if matches!(
                value.ty,
                Ty::Line
                    | Ty::Label
                    | Ty::Box
                    | Ty::Table
                    | Ty::Array(ElemType::Line | ElemType::Label | ElemType::Box)
            ) {
                self.unsupported("drawing handles in varip", name.span);
            }
            match slot {
                SlotRef::Global(i) => self.globals[i as usize].intrabar = true,
                SlotRef::Local(i) => ctx.slots[i as usize].intrabar = true,
            }
        }
        let once = mode != DeclMode::Plain;
        let stmt = CStmt::Set {
            slot,
            value: value.expr,
            once,
            is_declaration: true,
        };
        (stmt, value.ty)
    }

    fn tuple_decl(&mut self, ctx: &mut Ctx, names: &'a [Ident], value: &'a Expr) -> (CStmt, Ty) {
        let value = self.expr(ctx, value);
        let types = match &value.ty {
            Ty::Tuple(types) if types.len() == names.len() => types.clone(),
            Ty::Error | Ty::Unknown => vec![value.ty.clone(); names.len()],
            other => {
                let count = names.len();
                let found = match other {
                    Ty::Tuple(types) => format!("a tuple of {}", types.len()),
                    other => other.with_article(),
                };
                let message = format!("{count} names need a tuple of {count}, but this is {found}");
                self.semantic(message, value.expr.span);
                vec![Ty::Error; count]
            }
        };
        let mut slots = Vec::new();
        for (name, ty) in names.iter().zip(types) {
            // A script can use the name `_` more than one time for values that it does not need.
            let is_used = name.name != "_";
            slots.push(is_used.then(|| self.new_var(ctx, name, ty, None, None)));
        }
        let stmt = CStmt::SetTuple {
            slots,
            value: value.expr,
        };
        (stmt, value.ty)
    }

    fn reassign(
        &mut self,
        ctx: &mut Ctx,
        name: &'a Ident,
        op: Option<BinOp>,
        value: &'a Expr,
        span: Span,
    ) -> Option<(CStmt, Ty)> {
        let binding = self.lookup(ctx, &name.name);
        let mut value = self.expr(ctx, value);
        let Some(binding) = binding else {
            let message = if vars::find(&name.name).is_some() {
                format!("the built-in variable '{}' cannot change", name.name)
            } else {
                format!("the variable '{}' has no declaration", name.name)
            };
            self.semantic(message, name.span);
            return None;
        };
        let Binding::Var {
            slot, ty, is_param, ..
        } = binding
        else {
            return None;
        };
        if is_param {
            let message = format!("the parameter '{}' cannot change", name.name);
            self.semantic(message, name.span);
        } else if ctx.function.is_some() && matches!(slot, SlotRef::Global(_)) {
            let message = format!(
                "a function cannot change the global variable '{}'",
                name.name
            );
            self.semantic(message, name.span);
        }
        if let Some(op) = op {
            let left = Typed::new(CKind::Slot(slot), name.span, ty.clone());
            let (has_request, has_history) = (value.expr.has_request, value.expr.has_history);
            value = self.binary(op, left, value, span);
            value.expr.has_request = has_request;
            value.expr.has_history = has_history;
        }
        if value.ty == Ty::Void || !self.agrees(&ty, &value.ty) {
            let message = format!(
                "the {} variable '{}' cannot get {}",
                ty.name(),
                name.name,
                value.ty.with_article()
            );
            self.semantic(message, value.expr.span);
        } else if value.ty == Ty::Na && self.is_strict_bool(&ty) {
            self.semantic("a bool cannot be na in version 6", value.expr.span);
        }
        // `x = na` gets its type from the first value that is not `na`.
        if ty == Ty::Na || (ty == Ty::Int && value.ty == Ty::Float) {
            self.widen(ctx, &name.name, &value.ty);
        }
        let stmt = CStmt::Set {
            slot,
            value: value.expr,
            once: false,
            is_declaration: false,
        };
        Some((stmt, value.ty))
    }

    fn widen(&mut self, ctx: &mut Ctx, name: &str, new: &Ty) {
        let mut scopes = ctx.scopes.iter_mut().rev();
        let local = scopes.find_map(|scope| scope.get_mut(name));
        let binding = match local {
            Some(binding) => Some(binding),
            None => self.names.get_mut(name).map(|global| &mut global.binding),
        };
        if let Some(Binding::Var { ty, .. }) = binding {
            ty.clone_from(new);
        }
    }

    fn function(&mut self, ctx: &Ctx, name: &'a Ident, mut function: Function<'a>) {
        if !ctx.is_global() {
            let message = "a function definition must be in the global scope";
            self.semantic(message, name.span);
            return;
        }
        if self.functions.contains_key(name.name.as_str()) {
            self.unsupported("function overloading", name.span);
            return;
        }
        self.order += 1;
        function.order = self.order;
        self.functions.insert(&name.name, function);
    }

    /// Finds the errors in functions that no statement calls.
    fn unused_functions(&mut self) {
        let unused = self.functions.iter();
        let unused = unused.filter(|(_, function)| function.versions.is_empty());
        let unused: Vec<&'a str> = unused.map(|(name, _)| *name).collect();
        for name in unused {
            let params = self.functions[name].params;
            let types = vec![Ty::Unknown; params.len()];
            self.version_of(name, &types);
        }
    }

    /// Compiles a function for these argument types, if this is necessary. Gives the index of the
    /// compiled function and the type of its result.
    fn version_of(&mut self, name: &'a str, args: &[Ty]) -> (u32, Ty) {
        let function = &self.functions[name];
        let (params, body, order) = (function.params, function.body, function.order);
        let sites = function.sites.clone();
        let mut ctx = Ctx {
            function: Some(order),
            first_site: sites.start,
            ..Ctx::default()
        };
        let mut types = Vec::new();
        for (param, arg) in params.iter().zip(args) {
            let declared = param.ty.as_ref().map(|ty| self.type_of(&ctx, ty));
            types.push(match declared {
                Some(declared) => declared.unwrap_or(Ty::Error),
                // An error of the caller is not an error of the function.
                None if *arg == Ty::Error => Ty::Unknown,
                None => arg.clone(),
            });
        }
        let mut versions = self.functions[name].versions.iter();
        if let Some((_, index, ty)) = versions.find(|(other, ..)| *other == types) {
            return (*index, ty.clone());
        }
        if self.compiled.len() >= MAX_FUNCTIONS {
            let message = "the functions of this script have too many forms";
            self.semantic(message, body.span);
            return (0, Ty::Error);
        }
        ctx.scopes.push(HashMap::new());
        for (param, ty) in params.iter().zip(&types) {
            let slot = self.new_slot(&mut ctx);
            let binding = Binding::Var {
                slot,
                ty: ty.clone(),
                constant: None,
                origin: None,
                is_param: true,
            };
            self.declare(&mut ctx, &param.name, binding);
        }
        // The parameters and the body are in one scope.
        let (body, ty) = self.stmts(&mut ctx, &body.stmts);
        self.compiled.push(CFunction {
            slots: ctx.slots,
            body,
            sites: sites.end - sites.start,
            has_request: ctx.has_request,
        });
        let index = self.compiled.len() as u32 - 1;
        if let Some(function) = self.functions.get_mut(name) {
            function.versions.push((types, index, ty.clone()));
        }
        (index, ty)
    }
}

/// Expressions.
impl<'a> Checker<'a> {
    fn expr(&mut self, ctx: &mut Ctx, expr: &'a Expr) -> Typed {
        let before = (self.request_calls, self.histories);
        let mut value = self.any_expr(ctx, expr);
        value.expr.has_request = self.request_calls > before.0;
        value.expr.has_history = self.histories > before.1;
        value
    }

    fn any_expr(&mut self, ctx: &mut Ctx, expr: &'a Expr) -> Typed {
        let span = expr.span();
        if self.is_too_deep() {
            self.semantic("the script has too many levels of nesting", span);
            return self.failed(span);
        }
        match expr {
            Expr::Literal(literal, _) => self.literal(literal, span),
            Expr::Name(name) => self.name(ctx, name),
            Expr::Path(path, _) => self.path(ctx, path, span),
            Expr::Unary { op, rhs, .. } => {
                let value = self.expr(ctx, rhs);
                self.unary(*op, value, span)
            }
            Expr::Binary { .. } => self.binary_chain(ctx, expr),
            Expr::Ternary { .. } => self.ternary_chain(ctx, expr),
            Expr::History { base, offset, .. } => self.history(ctx, base, offset, span),
            Expr::Call {
                callee,
                type_args,
                args,
                site,
                ..
            } => self.call(ctx, callee, type_args, args, *site, span),
            Expr::MethodCall {
                recv,
                name,
                args,
                site,
                ..
            } => {
                let recv = self.expr(ctx, recv);
                self.method_call(ctx, recv, name, args, *site, span)
            }
            Expr::Tuple(items, _) => {
                let mut types = Vec::new();
                let mut exprs = Vec::new();
                for item in items {
                    let item = self.expr(ctx, item);
                    if matches!(item.ty, Ty::Void | Ty::Tuple(_)) {
                        let found = item.ty.with_article();
                        let message = format!("an item of a tuple cannot be {found}");
                        self.semantic(message, item.expr.span);
                        return self.failed(span);
                    }
                    types.push(item.ty);
                    exprs.push(item.expr);
                }
                Typed::new(CKind::Tuple(exprs), span, Ty::Tuple(types))
            }
            Expr::If {
                branches, other, ..
            } => self.if_expr(ctx, branches, other.as_ref(), span),
            Expr::For {
                var,
                from,
                to,
                by,
                body,
                ..
            } => self.for_expr(ctx, var, [Some(from), Some(to), by.as_deref()], body, span),
            Expr::ForIn {
                index,
                item,
                iter,
                body,
                ..
            } => self.for_in(ctx, index.as_ref(), item, iter, body, span),
            Expr::While { cond, body, .. } => {
                // The condition is a part of the loop, because it runs again for each iteration.
                ctx.loops += 1;
                let cond = self.expr(ctx, cond);
                let cond = Box::new(self.cond(cond));
                let (body, ty) = self.block(ctx, body);
                ctx.loops -= 1;
                let is_bool = self.is_strict_bool(&ty);
                let kind = CKind::While {
                    cond,
                    body,
                    is_bool,
                };
                Typed::new(kind, span, ty)
            }
            Expr::Switch { subject, arms, .. } => self.switch(ctx, subject.as_deref(), arms, span),
            Expr::Unsupported { feature, base, .. } => {
                let base = self.expr(ctx, base);
                if base.ty != Ty::Error {
                    self.unsupported(feature, span);
                }
                self.failed(span)
            }
        }
    }

    fn literal(&mut self, literal: &Lit, span: Span) -> Typed {
        let (value, ty) = match literal {
            Lit::Int(value) => (Const::Int(*value), Ty::Int),
            Lit::Float(value) => (Const::Float(*value), Ty::Float),
            Lit::Str(text) => (Const::Str(text.as_str().into()), Ty::Str),
            Lit::Color(color) => (Const::Color(*color), Ty::Color),
            Lit::Bool(value) => (Const::Bool(*value), Ty::Bool),
            Lit::Na => (Const::Na, Ty::Na),
        };
        self.constant(value, ty, span)
    }

    fn name(&mut self, ctx: &Ctx, name: &'a Ident) -> Typed {
        match self.lookup(ctx, &name.name) {
            Some(Binding::Error) => self.failed(name.span),
            Some(Binding::Var {
                constant: Some(value),
                ty,
                ..
            }) => self.constant(value, ty, name.span),
            Some(Binding::Var {
                slot, ty, origin, ..
            }) => Typed {
                origin,
                ..Typed::new(CKind::Slot(slot), name.span, ty)
            },
            None => self.builtin_name(&name.name, name.span),
        }
    }

    /// Reads a name with dots. A built-in name wins over a variable that has the name of its
    /// namespace, so a script can have a variable `label` and also use `label.style_none`.
    fn path(&mut self, ctx: &Ctx, path: &'a [Ident], span: Span) -> Typed {
        let name = joined(path);
        if is_builtin_value(&name, self.version) {
            return self.builtin_name(&name, span);
        }
        match self.lookup(ctx, &path[0].name) {
            Some(Binding::Error) => self.failed(span),
            Some(Binding::Var { ty, .. }) => {
                if ty != Ty::Error {
                    self.unsupported(OBJECT_FIELD, span);
                }
                self.failed(span)
            }
            None => self.builtin_name(&name, span),
        }
    }

    fn builtin_name(&mut self, name: &str, span: Span) -> Typed {
        if let Some(var) = vars::find(name) {
            return Typed::new(CKind::Var(var), span, var.ty.clone());
        }
        if let Some((value, ty)) = builtins::constant(name, self.version) {
            return self.constant(value, ty, span);
        }
        if let Some(elem) = all_objects(name) {
            return Typed::new(CKind::AllObjects(elem), span, Ty::Array(elem));
        }
        if builtins::functions(name).is_some() || self.functions.contains_key(name) {
            let message = format!("the function '{name}' needs an argument list");
            self.semantic(message, span);
            return self.failed(span);
        }
        self.unknown("name", name, span)
    }

    fn unary(&mut self, op: UnOp, value: Typed, span: Span) -> Typed {
        if op == UnOp::Not {
            let constant = value.constant.clone();
            let operand = self.cond(value);
            let constant = constant.and_then(|value| value.value().as_condition());
            if let Some(constant) = constant {
                return self.constant(Const::Bool(!constant), Ty::Bool, span);
            }
            return Typed::new(CKind::Unary(op, Box::new(operand)), span, Ty::Bool);
        }
        if !(value.ty.is_num() || value.ty.is_open()) {
            let sign = if op == UnOp::Neg { "-" } else { "+" };
            let message = format!(
                "the operator '{sign}' does not accept {}",
                value.ty.with_article()
            );
            self.semantic(message, span);
            return self.failed(span);
        }
        if let Some(constant) = &value.constant {
            let constant = match (op, constant) {
                (UnOp::Neg, Const::Int(number)) => Const::Int(number.wrapping_neg()),
                (UnOp::Neg, Const::Float(number)) => Const::Float(-number),
                (_, other) => other.clone(),
            };
            return self.constant(constant, value.ty, span);
        }
        let ty = value.ty.clone();
        Typed::new(CKind::Unary(op, Box::new(value.expr)), span, ty)
    }

    /// Checks `a + b + c`. The left side of such a chain is deep, so this is a loop.
    fn binary_chain(&mut self, ctx: &mut Ctx, expr: &'a Expr) -> Typed {
        let mut rights = Vec::new();
        let mut first = expr;
        while let Expr::Binary { op, lhs, rhs, span } = first {
            rights.push((*op, rhs, *span));
            first = lhs;
        }
        let before = (self.request_calls, self.histories);
        let mut left = self.expr(ctx, first);
        while let Some((op, right, span)) = rights.pop() {
            let right = self.expr(ctx, right);
            left = self.binary(op, left, right, span);
            left.expr.has_request = self.request_calls > before.0;
            left.expr.has_history = self.histories > before.1;
        }
        left
    }

    fn binary(&mut self, op: BinOp, left: Typed, right: Typed, span: Span) -> Typed {
        let constants = left.constant.clone().zip(right.constant.clone());
        if matches!(op, BinOp::And | BinOp::Or) {
            // Version 6 stops at the first operand that decides (migration guide to version 6,
            // section "Lazy evaluation of conditions").
            let is_lazy = self.version >= 6;
            let operands = Box::new([self.cond(left), self.cond(right)]);
            let conditions =
                constants.and_then(|(a, b)| a.value().as_condition().zip(b.value().as_condition()));
            if let Some((a, b)) = conditions {
                let value = if op == BinOp::And { a && b } else { a || b };
                return self.constant(Const::Bool(value), Ty::Bool, span);
            }
            let kind = CKind::Logic {
                op,
                is_lazy,
                operands,
            };
            return Typed::new(kind, span, Ty::Bool);
        }
        let ty = match self.binary_type(op, &left.ty, &right.ty) {
            Some(ty) => ty,
            None => {
                let message = format!(
                    "the operator '{}' does not accept {} and {}",
                    symbol(op),
                    left.ty.with_article(),
                    right.ty.with_article()
                );
                self.semantic(message, span);
                Ty::Error
            }
        };
        if ty == Ty::Error {
            return self.failed(span);
        }
        let is_comparison = is_comparison(op);
        if let Some((a, b)) = constants {
            let value = match (&a, &b) {
                // Only this division has no fraction, and only in version 5 (migration guide to
                // version 6, section "Fractional division of const values").
                (Const::Int(a), Const::Int(b)) if op == BinOp::Div && self.version < 6 => {
                    Some(const_int_division(*a, *b))
                }
                _ if is_comparison => compare(op, &a.value(), &b.value()).map(Value::Bool),
                _ => arithmetic(op, &a.value(), &b.value()),
            };
            if let Some(value) = value.as_ref().and_then(Const::from_value) {
                let ty = match value {
                    Const::Int(_) if op == BinOp::Div => Ty::Int,
                    _ => ty,
                };
                return self.constant(value, ty, span);
            }
        }
        let (left, right) = (Box::new(left.expr), Box::new(right.expr));
        let kind = if is_comparison {
            CKind::Compare(op, left, right)
        } else {
            CKind::Arithmetic(op, left, right)
        };
        Typed::new(kind, span, ty)
    }

    /// The type of the result, or `None` if the operator does not accept the types.
    fn binary_type(&self, op: BinOp, a: &Ty, b: &Ty) -> Option<Ty> {
        if *a == Ty::Error || *b == Ty::Error {
            return Some(Ty::Error);
        }
        let has_value = |ty: &Ty| !matches!(ty, Ty::Void | Ty::Tuple(_) | Ty::Plot | Ty::Hline);
        if !(has_value(a) && has_value(b)) {
            return None;
        }
        if is_comparison(op) {
            let is_equality = matches!(op, BinOp::Eq | BinOp::Ne);
            let is_num = |ty: &Ty| ty.is_num() || ty.is_open();
            let is_correct = if is_equality {
                self.agrees(a, b)
            } else {
                is_num(a) && is_num(b)
            };
            return is_correct.then_some(Ty::Bool);
        }
        Some(match (a, b) {
            (Ty::Int, Ty::Int) if op != BinOp::Div => Ty::Int,
            (a, b) if a.is_num() && b.is_num() => Ty::Float,
            (Ty::Str, Ty::Str) if op == BinOp::Add => Ty::Str,
            // `display.all - display.status_line`
            (Ty::Member("display"), Ty::Member("display"))
                if matches!(op, BinOp::Add | BinOp::Sub) =>
            {
                a.clone()
            }
            (Ty::Str, other) | (other, Ty::Str) if op == BinOp::Add && other.is_open() => Ty::Str,
            (a, other) | (other, a) if a.is_num() && other.is_open() => Ty::Float,
            (a, b) if a.is_open() && b.is_open() => Ty::Unknown,
            _ => return None,
        })
    }

    /// Checks `a ? b : c ? d : e`. The last part of such a chain is deep, so this is a loop.
    fn ternary_chain(&mut self, ctx: &mut Ctx, expr: &'a Expr) -> Typed {
        let mut parts = Vec::new();
        let mut last = expr;
        let branches = ctx.branches;
        while let Expr::Ternary {
            cond,
            then,
            other,
            span,
        } = last
        {
            let before = (self.request_calls, self.histories);
            let cond = self.expr(ctx, cond);
            ctx.branches += 1;
            let then = self.expr(ctx, then);
            parts.push((before, cond, then, *span));
            last = other;
        }
        let mut value = self.expr(ctx, last);
        ctx.branches = branches;
        while let Some((before, cond, then, span)) = parts.pop() {
            value = self.ternary(cond, then, value, span);
            value.expr.has_request = self.request_calls > before.0;
            value.expr.has_history = self.histories > before.1;
        }
        value
    }

    fn ternary(&mut self, cond: Typed, then: Typed, other: Typed, span: Span) -> Typed {
        let selected = cond.constant.as_ref().map(Const::value);
        let selected = selected.and_then(|value| value.as_condition());
        let cond = self.cond(cond);
        if then.ty == Ty::Void || other.ty == Ty::Void || !self.agrees(&then.ty, &other.ty) {
            let message = format!(
                "the two values of '?:' have different types: {} and {}",
                then.ty.name(),
                other.ty.name()
            );
            self.semantic(message, span);
            return self.failed(span);
        }
        let ty = then.ty.clone().join(other.ty.clone());
        if let (Some(selected), Some(a), Some(b)) = (selected, &then.constant, &other.constant) {
            let value = if selected { a } else { b };
            return self.constant(value.clone(), ty, span);
        }
        let kind = CKind::Ternary(Box::new([cond, then.expr, other.expr]));
        Typed::new(kind, span, ty)
    }

    fn history(&mut self, ctx: &mut Ctx, base: &'a Expr, offset: &'a Expr, span: Span) -> Typed {
        if matches!(base, Expr::History { .. }) {
            let message = "a value can have only one history operator, for example x[3]";
            self.semantic(message, span);
            return self.failed(span);
        }
        // A variable has a slot, and it is not important if its value is a constant.
        let slot = match base {
            Expr::Name(name) => match self.lookup(ctx, &name.name) {
                Some(Binding::Var { slot, ty, .. }) => {
                    Some(Typed::new(CKind::Slot(slot), name.span, ty))
                }
                _ => None,
            },
            _ => None,
        };
        let base = match slot {
            Some(base) => base,
            None => self.expr(ctx, base),
        };
        let offset = self.expr(ctx, offset);
        if !(offset.ty.is_num() || offset.ty.is_open()) {
            let found = offset.ty.with_article();
            let message = format!("a history offset must be an integer, but it is {found}");
            self.semantic(message, offset.expr.span);
        }
        if base.ty == Ty::Error {
            return base;
        }
        if matches!(base.ty, Ty::Void | Ty::Tuple(_) | Ty::Plot | Ty::Hline) {
            let message = format!("{} has no history", base.ty.with_article());
            self.semantic(message, span);
            return self.failed(span);
        }
        if base.constant.is_some() && self.version >= 6 {
            // Migration guide to version 6, section "History of literal values".
            self.semantic("a constant has no history in version 6", span);
            return self.failed(span);
        }
        let is_bool = self.is_strict_bool(&base.ty);
        let offset = Box::new(offset.expr);
        let kind = match base.expr.kind {
            CKind::Var(var) => CKind::VarHistory {
                var,
                offset,
                is_bool,
            },
            CKind::Slot(slot) => {
                self.keep_history(ctx, slot);
                CKind::SlotHistory {
                    slot,
                    offset,
                    is_bool,
                }
            }
            kind => {
                let slot = self.new_slot(ctx);
                self.keep_history(ctx, slot);
                self.histories += 1;
                CKind::ExprHistory {
                    slot,
                    value: Box::new(CExpr { kind, ..base.expr }),
                    offset,
                    is_bool,
                }
            }
        };
        Typed::new(kind, span, base.ty)
    }
}

/// Structures.
impl<'a> Checker<'a> {
    fn if_expr(
        &mut self,
        ctx: &mut Ctx,
        branches: &'a [(Expr, Block)],
        other: Option<&'a Block>,
        span: Span,
    ) -> Typed {
        let mut ty = Ty::Na;
        let mut compiled = Vec::new();
        for (cond, block) in branches {
            let cond = self.expr(ctx, cond);
            let cond = self.cond(cond);
            let (block, block_ty) = self.block(ctx, block);
            ty = ty.join(block_ty);
            compiled.push((cond, block));
        }
        let other = other.map(|block| {
            let (block, block_ty) = self.block(ctx, block);
            ty = std::mem::replace(&mut ty, Ty::Na).join(block_ty);
            block
        });
        let kind = CKind::If {
            branches: compiled,
            other,
            is_bool: self.is_strict_bool(&ty),
        };
        Typed::new(kind, span, ty)
    }

    /// `bounds` has the start, the end, and the step.
    fn for_expr(
        &mut self,
        ctx: &mut Ctx,
        var: &'a Ident,
        bounds: [Option<&'a Expr>; 3],
        body: &'a Block,
        span: Span,
    ) -> Typed {
        let mut is_int = true;
        let [from, to, by] = bounds.map(|bound| {
            let bound = self.expr(ctx, bound?);
            if !(bound.ty.is_num() || bound.ty.is_open()) {
                let found = bound.ty.with_article();
                let message = format!("the range of a loop must have numbers, but this is {found}");
                self.semantic(message, bound.expr.span);
            }
            is_int &= bound.ty == Ty::Int;
            Some(Box::new(bound.expr))
        });
        let (Some(from), Some(to)) = (from, to) else {
            return self.failed(span);
        };
        ctx.scopes.push(HashMap::new());
        let ty = if is_int { Ty::Int } else { Ty::Float };
        let slot = self.new_var(ctx, var, ty, None, None);
        ctx.loops += 1;
        let (body, ty) = self.block(ctx, body);
        ctx.loops -= 1;
        ctx.scopes.pop();
        let is_bool = self.is_strict_bool(&ty);
        let kind = CKind::For {
            slot,
            from,
            to,
            by,
            body,
            is_bool,
        };
        Typed::new(kind, span, ty)
    }

    fn for_in(
        &mut self,
        ctx: &mut Ctx,
        index: Option<&'a Ident>,
        item: &'a Ident,
        iter: &'a Expr,
        body: &'a Block,
        span: Span,
    ) -> Typed {
        let iter = self.expr(ctx, iter);
        let elem = match &iter.ty {
            Ty::Array(elem) => elem.ty(),
            Ty::Error => Ty::Error,
            Ty::Unknown | Ty::Na => Ty::Unknown,
            other => {
                let found = other.with_article();
                let message =
                    format!("a 'for ... in' loop needs an array, but this value is {found}");
                self.semantic(message, iter.expr.span);
                Ty::Error
            }
        };
        ctx.scopes.push(HashMap::new());
        let index = index.map(|index| self.new_var(ctx, index, Ty::Int, None, None));
        let item = self.new_var(ctx, item, elem, None, None);
        ctx.loops += 1;
        let (body, ty) = self.block(ctx, body);
        ctx.loops -= 1;
        ctx.scopes.pop();
        let is_bool = self.is_strict_bool(&ty);
        let kind = CKind::ForIn {
            index,
            item,
            iter: Box::new(iter.expr),
            body,
            is_bool,
        };
        Typed::new(kind, span, ty)
    }

    fn switch(
        &mut self,
        ctx: &mut Ctx,
        subject: Option<&'a Expr>,
        arms: &'a [Arm],
        span: Span,
    ) -> Typed {
        let subject = subject.map(|subject| self.expr(ctx, subject));
        let mut ty = Ty::Na;
        let mut compiled = Vec::new();
        for arm in arms {
            let cond = arm.cond.as_ref().map(|cond| {
                let cond = self.expr(ctx, cond);
                let Some(subject) = &subject else {
                    return self.cond(cond);
                };
                if self.binary_type(BinOp::Eq, &subject.ty, &cond.ty).is_none() {
                    let message = format!(
                        "this value is {}, but the switch has {}",
                        cond.ty.with_article(),
                        subject.ty.with_article()
                    );
                    self.semantic(message, cond.expr.span);
                }
                cond.expr
            });
            let (body, body_ty) = self.block(ctx, &arm.body);
            ty = ty.join(body_ty);
            compiled.push((cond, body));
        }
        let kind = CKind::Switch {
            subject: subject.map(|subject| Box::new(subject.expr)),
            arms: compiled,
            is_bool: self.is_strict_bool(&ty),
        };
        Typed::new(kind, span, ty)
    }
}

/// Calls.
impl<'a> Checker<'a> {
    fn call(
        &mut self,
        ctx: &mut Ctx,
        callee: &'a [Ident],
        type_args: &[TypeRef],
        args: &'a [Arg],
        site: CallSiteId,
        span: Span,
    ) -> Typed {
        let mut name = joined(callee);
        let first = callee[0].name.as_str();
        let name_span = Span::new(span.start, callee[callee.len() - 1].span.end);
        // The name of the variable is only for an input call that is its full value.
        let input_name = self.input_name.take();
        if name == "array.new" {
            let Some(function) = self.new_array(ctx, type_args, name_span) else {
                return self.failed(span);
            };
            name = function;
        } else if let ([ty, ..], true) = (type_args, builtins::functions(&name).is_some()) {
            self.semantic(format!("the function '{name}' has no type"), ty.span);
            return self.failed(span);
        }
        if let [recv @ .., method] = callee
            && !recv.is_empty()
        {
            // The name of a built-in function wins, as in `path`.
            let is_known = builtins::functions(&name).is_some();
            let is_value =
                self.lookup(ctx, first).is_some() || is_builtin_value(&joined(recv), self.version);
            if !is_known && is_value {
                let recv = match recv {
                    [name] => self.name(ctx, name),
                    path => {
                        let end = path[path.len() - 1].span.end;
                        self.path(ctx, path, Span::new(span.start, end))
                    }
                };
                return self.method_call(ctx, recv, method, args, site, span);
            }
        } else if let Some((name, function)) = self.functions.get_key_value(first) {
            let (name, order) = (*name, function.order);
            if ctx.function == Some(order) {
                self.semantic(format!("the function '{name}' calls itself"), span);
                return self.failed(span);
            }
            if ctx.function.is_none_or(|current| order < current) {
                let args = self.args(ctx, args);
                return self.user_call(ctx, name, args, site, span);
            }
        } else if matches!(self.lookup(ctx, first), Some(Binding::Error)) {
            return self.failed(span);
        }
        let Some(signatures) = builtins::functions(&name) else {
            if vars::find(&name).is_some() || self.lookup(ctx, first).is_some() {
                if matches!(name.as_str(), "time" | "time_close") {
                    self.unsupported(&format!("{name}()"), name_span);
                } else {
                    self.semantic(format!("'{name}' is not a function"), name_span);
                }
                return self.failed(span);
            }
            return self.unknown("function", &name, name_span);
        };
        let args = self.args(ctx, args);
        if args.iter().any(|arg| arg.value.ty == Ty::Error) {
            // The type of the result is still useful, but `Error` stops wrong reports.
            return self.failed(span);
        }
        let (builtin, args) = match self.select(signatures, args, span) {
            Ok(selected) => selected,
            Err((message, span)) => {
                self.semantic(message, span);
                return self.failed(span);
            }
        };
        self.input_name = input_name;
        let result = self.builtin_call(ctx, builtin, args, site, span);
        self.input_name = None;
        result
    }

    /// Finds the function for `array.new<float>`, which has the same parameters as
    /// `array.new_float`.
    fn new_array(&mut self, ctx: &Ctx, types: &[TypeRef], span: Span) -> Option<String> {
        let [ty] = types else {
            let message = "array.new needs one type, for example array.new<float>()";
            self.semantic(message, span);
            return None;
        };
        let elem = self.type_of(ctx, ty)?;
        let elem = self.elem(&elem, ty.span)?;
        Some(format!("array.new_{}", elem.ty().name()))
    }

    /// Checks `recv.name(args)`. This is the call `array.name(recv, args)` for an array, and the
    /// same for the namespaces `line`, `label`, and `box`.
    fn method_call(
        &mut self,
        ctx: &mut Ctx,
        recv: Typed,
        name: &'a Ident,
        args: &'a [Arg],
        site: CallSiteId,
        span: Span,
    ) -> Typed {
        let mut all = vec![CArg {
            name: None,
            value: recv,
        }];
        all.extend(self.args(ctx, args));
        // The definition of a user method is already an error.
        let is_user_method = matches!(self.lookup(ctx, &name.name), Some(Binding::Error));
        if is_user_method || all.iter().any(|arg| arg.value.ty == Ty::Error) {
            return self.failed(span);
        }
        let recv = &all[0].value;
        let family = match &recv.ty {
            Ty::Array(_) => "array",
            Ty::Line | Ty::Label | Ty::Box | Ty::Table => recv.ty.name(),
            Ty::Unknown | Ty::Na => return self.open_method_call(ctx, name, all, site, span),
            other => {
                let message = format!("{} has no methods", other.with_article());
                let span = recv.expr.span;
                self.semantic(message, span);
                return self.failed(span);
            }
        };
        let function = format!("{family}.{}", name.name);
        let Some(signatures) = builtins::functions(&function) else {
            return self.unknown("function", &function, name.span);
        };
        match self.select(signatures, all, span) {
            Ok((builtin, args)) => self.builtin_call(ctx, builtin, args, site, span),
            Err((message, span)) => {
                self.semantic(message, span);
                self.failed(span)
            }
        }
    }

    /// Checks a method call on a value whose type is not known. The run selects the function.
    fn open_method_call(
        &mut self,
        ctx: &Ctx,
        name: &Ident,
        args: Vec<CArg>,
        site: CallSiteId,
        span: Span,
    ) -> Typed {
        let mut methods = Vec::new();
        let mut error = None;
        let mut ty: Option<Ty> = None;
        for family in ["array", "line", "label", "box"] {
            let function = format!("{family}.{}", name.name);
            for builtin in builtins::functions(&function).unwrap_or_default() {
                match self.fits(builtin, &args, span) {
                    Ok(positions) => {
                        let mut types = vec![None; builtin.params.len().max(args.len())];
                        for (arg, position) in args.iter().zip(&positions) {
                            types[*position] = Some(arg.value.ty.clone());
                        }
                        types[0] = Some(match family {
                            "line" => Ty::Line,
                            "label" => Ty::Label,
                            "box" => Ty::Box,
                            _ => Ty::Unknown,
                        });
                        let new = builtin.ret.ty(&types);
                        ty = Some(match ty {
                            Some(ty) => ty.join(new),
                            None => new,
                        });
                        methods.push(Method {
                            family,
                            builtin,
                            positions,
                        });
                    }
                    Err(other) => error = error.or(Some(other)),
                }
            }
        }
        let Some(ty) = ty else {
            match error {
                Some((message, span)) => self.semantic(message, span),
                // The value can have a type that this crate does not have, for example `table`.
                None => self.unsupported(&format!("the method '{}'", name.name), name.span),
            }
            return self.failed(span);
        };
        let kind = CKind::Method {
            name: name.name.clone(),
            methods,
            child: site - ctx.first_site,
            args: args.into_iter().map(|arg| arg.value.expr).collect(),
        };
        Typed::new(kind, span, ty)
    }

    fn args(&mut self, ctx: &mut Ctx, args: &'a [Arg]) -> Vec<CArg<'a>> {
        let mut result = Vec::new();
        for arg in args {
            let value = self.expr(ctx, &arg.value);
            let name = arg.name.as_ref();
            result.push(CArg { name, value });
        }
        result
    }

    fn user_call(
        &mut self,
        ctx: &mut Ctx,
        name: &'a str,
        args: Vec<CArg<'a>>,
        site: CallSiteId,
        span: Span,
    ) -> Typed {
        let params = self.functions[name].params;
        let names: Vec<&str> = params.iter().map(|p| p.name.name.as_str()).collect();
        let positions = match self.bind(name, &names, false, &args, span) {
            Ok(positions) => positions,
            Err((message, span)) => {
                self.semantic(message, span);
                return self.failed(span);
            }
        };
        let mut values: Vec<Option<Typed>> = params.iter().map(|_| None).collect();
        for (arg, position) in args.into_iter().zip(positions) {
            if values[position].is_none() {
                values[position] = Some(arg.value);
            }
        }
        let mut types = Vec::new();
        let mut exprs = Vec::new();
        for (param, value) in params.iter().zip(values) {
            let value = match (value, &param.default) {
                (Some(value), _) => value,
                (None, Some(default)) => self.default_value(default),
                (None, None) => {
                    let param = &param.name.name;
                    self.semantic(
                        format!("the call of '{name}' has no argument '{param}'"),
                        span,
                    );
                    return self.failed(span);
                }
            };
            if value.ty == Ty::Void {
                let message = format!("the argument '{}' has no value", param.name.name);
                self.semantic(message, value.expr.span);
                return self.failed(span);
            }
            types.push(value.ty);
            exprs.push(value.expr);
        }
        let (function, ty) = self.version_of(name, &types);
        let compiled = self.compiled.get(function as usize);
        if compiled.is_some_and(|function| function.has_request) {
            self.request_call(ctx, span);
        }
        // The declared types are correct only now, because `version_of` reports unknown types.
        for ((param, expr), ty) in params.iter().zip(&exprs).zip(&types) {
            let declared = param.ty.as_ref().and_then(simple_type);
            if let Some(declared) = declared
                && !self.agrees(&declared, ty)
            {
                let message = format!(
                    "the argument '{}' of '{name}' must be {}, but it is {}",
                    param.name.name,
                    declared.with_article(),
                    ty.with_article()
                );
                self.semantic(message, expr.span);
            }
        }
        let kind = CKind::User {
            function,
            child: site - ctx.first_site,
            args: exprs,
        };
        Typed::new(kind, span, ty)
    }

    /// The default value of a parameter. It is a constant or a built-in variable.
    fn default_value(&mut self, default: &'a Expr) -> Typed {
        // A plot function is not correct here, and a `?:` branch has the same rule.
        let mut ctx = Ctx {
            branches: 1,
            ..Ctx::default()
        };
        let value = self.expr(&mut ctx, default);
        let is_simple = value.constant.is_some() || matches!(value.expr.kind, CKind::Var(_));
        if !is_simple && value.ty != Ty::Error {
            let message = "a default value must be a constant or a built-in variable";
            self.semantic(message, value.expr.span);
        }
        value
    }

    /// Finds the position of the parameter for each argument.
    fn bind(
        &self,
        function: &str,
        params: &[&str],
        is_variadic: bool,
        args: &[CArg],
        span: Span,
    ) -> Result<Vec<usize>, (String, Span)> {
        let mut positions: Vec<usize> = Vec::new();
        let mut has_named = false;
        for (index, arg) in args.iter().enumerate() {
            let position = match arg.name {
                Some(name) => {
                    has_named = true;
                    let position = params.iter().position(|param| *param == name.name);
                    let message =
                        || format!("the function '{function}' has no parameter '{}'", name.name);
                    position.ok_or_else(|| (message(), name.span))?
                }
                None if has_named => {
                    let message = "an argument with no name must be before the named arguments";
                    return Err((message.to_string(), arg.value.expr.span));
                }
                None if index >= params.len() && !is_variadic => {
                    let count = args.len();
                    let max = params.len();
                    let noun = if max == 1 { "argument" } else { "arguments" };
                    let message = format!(
                        "the function '{function}' accepts {max} {noun}, but it has {count}"
                    );
                    return Err((message, span));
                }
                None => index,
            };
            // Version 5 uses the first of two arguments for the same parameter.
            if positions.contains(&position) && self.version >= 6 {
                let name = params.get(position).copied().unwrap_or_default();
                let message = format!("the argument '{name}' is in this call two times");
                return Err((message, arg.value.expr.span));
            }
            positions.push(position);
        }
        Ok(positions)
    }

    /// Selects the first signature that accepts the arguments.
    fn select(
        &self,
        signatures: &'static [&'static Builtin],
        args: Vec<CArg>,
        span: Span,
    ) -> Result<Selected, (String, Span)> {
        let mut error: Option<(String, Span)> = None;
        let mut selected = None;
        for builtin in signatures {
            match self.fits(builtin, &args, span) {
                Ok(positions) => {
                    selected = Some((*builtin, positions));
                    break;
                }
                Err(other) => error = error.or(Some(other)),
            }
        }
        let Some((builtin, positions)) = selected else {
            return Err(error.unwrap_or_else(|| ("the call is not correct".to_string(), span)));
        };
        let count = builtin.params.len().max(args.len());
        let count = if builtin.variadic {
            count
        } else {
            builtin.params.len()
        };
        let mut values: Vec<Option<Typed>> = (0..count).map(|_| None).collect();
        for (arg, position) in args.into_iter().zip(positions) {
            if values[position].is_none() {
                values[position] = Some(arg.value);
            }
        }
        Ok((builtin, values))
    }

    fn fits(
        &self,
        builtin: &Builtin,
        args: &[CArg],
        span: Span,
    ) -> Result<Vec<usize>, (String, Span)> {
        let name = builtin.name;
        let names: Vec<&str> = builtin.params.iter().map(|param| param.name).collect();
        let positions = self.bind(name, &names, builtin.variadic, args, span)?;
        for (index, param) in builtin.params.iter().enumerate() {
            if param.required && !positions.contains(&index) {
                let message = format!("the call of '{name}' has no argument '{}'", param.name);
                return Err((message, span));
            }
        }
        // The array of the call decides the type of an item.
        let first = args.iter().zip(&positions).find(|(_, index)| **index == 0);
        let elem = match first.map(|(arg, _)| &arg.value.ty) {
            Some(Ty::Array(elem)) => Some(*elem),
            _ => None,
        };
        for (arg, position) in args.iter().zip(&positions) {
            let last = builtin.params.len() - 1;
            let param = &builtin.params[(*position).min(last)];
            let kind = match (param.kind, elem) {
                (Kind::Item, Some(elem)) => Kind::Elem(elem),
                (Kind::Item, None) => Kind::Any,
                (kind, _) => kind,
            };
            if !self.accepts(kind, &arg.value.ty) {
                let message = format!(
                    "the argument '{}' of '{name}' must be {}, but it is {}",
                    param.name,
                    kind_name(kind),
                    arg.value.ty.with_article()
                );
                return Err((message, arg.value.expr.span));
            }
        }
        Ok(positions)
    }

    fn accepts(&self, kind: Kind, ty: &Ty) -> bool {
        if ty.is_open() {
            return kind != Kind::Options;
        }
        match kind {
            Kind::Num => ty.is_num(),
            Kind::Cond => *ty == Ty::Bool || (ty.is_num() && self.version < 6),
            Kind::Str => *ty == Ty::Str,
            Kind::Color => *ty == Ty::Color,
            Kind::Any | Kind::Item => !matches!(ty, Ty::Void | Ty::Tuple(_) | Ty::Plot | Ty::Hline),
            Kind::Member(family) => *ty == Ty::Member(family),
            Kind::Plot => *ty == Ty::Plot,
            Kind::Hline => *ty == Ty::Hline,
            Kind::Table => *ty == Ty::Table,
            Kind::Options => matches!(ty, Ty::Tuple(_)),
            Kind::Array(items) => matches!(ty, Ty::Array(elem) if items.accepts(*elem)),
            Kind::Elem(elem) => elem.accepts(ty),
            // User manual, page "Text and shapes", section "Text formatting".
            Kind::Size => *ty == Ty::Member("size") || (*ty == Ty::Int && self.version >= 6),
            Kind::Requested => !matches!(ty, Ty::Void | Ty::Plot | Ty::Hline),
        }
    }

    fn builtin_call(
        &mut self,
        ctx: &mut Ctx,
        builtin: &'static Builtin,
        args: Vec<Option<Typed>>,
        site: CallSiteId,
        span: Span,
    ) -> Typed {
        let name = builtin.name;
        let types: Vec<Option<Ty>> = args
            .iter()
            .map(|arg| arg.as_ref().map(|arg| arg.ty.clone()))
            .collect();
        let ty = builtin.ret.ty(&types);
        let is_na_test = matches!(name, "na" | "nz" | "fixnan");
        if is_na_test && self.version >= 6 && types[0] == Some(Ty::Bool) {
            // Migration guide to version 6, section "Boolean values cannot be na".
            let message = format!("'{name}' does not accept a bool in version 6");
            self.semantic(message, span);
            return self.failed(span);
        }
        for (param, arg) in builtin.params.iter().zip(&args) {
            if let Some(arg) = arg
                && param.is_unsupported
                && !matches!(arg.constant, Some(Const::Bool(false) | Const::Na))
            {
                self.unsupported(param.name, arg.expr.span);
            }
        }
        match builtin.action {
            Action::Ignored => {
                if matches!(name, "alert" | "alertcondition") {
                    self.warnings.push(Diagnostic::unsupported_warning(
                        name,
                        span,
                        self.source,
                        &self.lines,
                    ));
                }
                self.constant(Const::Na, Ty::Void, span)
            }
            Action::Unsupported(feature) => {
                self.unsupported(feature, span);
                self.failed(span)
            }
            Action::Indicator => self.indicator(ctx, builtin, &args, span),
            Action::Input(kind) => self.input(builtin, kind, args, ty, site, span),
            Action::Request => self.request(ctx, args, ty, site, span),
            Action::Output(kind) => self.output(ctx, builtin, kind, args, ty, span),
            Action::Pure(run) => {
                if let Some(value) = self.fold(name, run, &args) {
                    return self.constant(value, ty, span);
                }
                self.runtime_call(ctx, builtin, args, ty, site, span)
            }
            Action::Series(_) | Action::Average(_) | Action::Object(_) => {
                self.runtime_call(ctx, builtin, args, ty, site, span)
            }
        }
    }

    fn runtime_call(
        &mut self,
        ctx: &Ctx,
        builtin: &'static Builtin,
        args: Vec<Option<Typed>>,
        ty: Ty,
        site: CallSiteId,
        span: Span,
    ) -> Typed {
        let kind = CKind::Builtin {
            builtin,
            action: builtin.action,
            child: site - ctx.first_site,
            args: exprs(args),
        };
        Typed::new(kind, span, ty)
    }

    /// Runs a function with constant arguments. If it fails, the run reports the error.
    fn fold(&self, name: &'static str, run: Run, args: &[Option<Typed>]) -> Option<Const> {
        let mut values = Vec::new();
        for arg in args {
            values.push(match arg {
                Some(arg) => Some(arg.constant.as_ref()?.value()),
                None => None,
            });
        }
        let env = Env {
            market: &self.market,
            bar: 0,
        };
        let mut state = State::default();
        let args = Args {
            name,
            values: &values,
        };
        let value = run(&mut Cx::new(env, &mut state), &args).ok()?;
        Const::from_value(&value)
    }

    /// Reports a call in a local scope that is only correct in the global scope.
    fn must_be_global(&mut self, ctx: &Ctx, name: &str, span: Span) -> bool {
        let is_global = ctx.is_global();
        if !is_global {
            let message = format!("the call of '{name}' must be in the global scope");
            self.semantic(message, span);
        }
        is_global
    }

    /// The value of an argument that must be a constant.
    fn const_arg(
        &mut self,
        builtin: &Builtin,
        args: &[Option<Typed>],
        param: &str,
    ) -> Option<Const> {
        let index = builtin
            .params
            .iter()
            .position(|other| other.name == param)?;
        let arg = args[index].as_ref()?;
        if arg.constant.is_none() {
            let message = format!(
                "the argument '{param}' of '{}' must be a constant",
                builtin.name
            );
            self.semantic(message, arg.expr.span);
        }
        arg.constant.clone()
    }

    fn indicator(
        &mut self,
        ctx: &Ctx,
        builtin: &'static Builtin,
        args: &[Option<Typed>],
        span: Span,
    ) -> Typed {
        let result = self.constant(Const::Na, Ty::Void, span);
        if !self.must_be_global(ctx, builtin.name, span) {
            return result;
        }
        if self.header.is_some() {
            self.semantic("a script can have only one call of indicator()", span);
            return result;
        }
        let mut values = HashMap::new();
        for param in builtin.params {
            if let Some(value) = self.const_arg(builtin, args, param.name) {
                values.insert(param.name, value);
            }
        }
        let text = |name: &str| match values.get(name) {
            Some(Const::Str(text)) if !text.is_empty() => Some(text.to_string()),
            _ => None,
        };
        // An empty text is the time frame of the chart.
        let has_timeframe = text("timeframe").is_some();
        let name = text("shorttitle").or_else(|| text("title"));
        let cond = |name: &str| values.get(name)?.value().as_condition();
        let count = |name: &str| {
            let value = values.get(name).map(Const::value);
            Limits::count(value.and_then(|value| value.as_int()))
        };
        self.header = Some(Header {
            name: name.unwrap_or_else(|| self.fallback_name.to_string()),
            overlay: cond("overlay").unwrap_or(false),
            limits: Limits {
                lines: count("max_lines_count"),
                labels: count("max_labels_count"),
                boxes: count("max_boxes_count"),
            },
            // Migration guide to version 6, section "Dynamic requests".
            has_dynamic_requests: cond("dynamic_requests").unwrap_or(self.version >= 6),
        });
        if has_timeframe {
            self.unsupported("indicator(timeframe = ...)", span);
        }
        result
    }

    fn input(
        &mut self,
        builtin: &'static Builtin,
        kind: InputFn,
        args: Vec<Option<Typed>>,
        ty: Ty,
        site: CallSiteId,
        span: Span,
    ) -> Typed {
        let index = match self.input_sites.get(&site) {
            Some(index) => *index,
            None => {
                let Some(info) = self.input_info(builtin, kind, &args, span) else {
                    return self.failed(span);
                };
                self.inputs.push(info);
                let index = self.inputs.len() as u32 - 1;
                self.input_sites.insert(site, index);
                index
            }
        };
        Typed::new(CKind::Input(index), span, ty)
    }

    fn input_info(
        &mut self,
        builtin: &'static Builtin,
        kind: InputFn,
        args: &[Option<Typed>],
        span: Span,
    ) -> Option<InputInfo> {
        let default = args[0].as_ref()?;
        let source = match default.expr.kind {
            CKind::Var(var) if var.is_source => Some(var),
            _ => None,
        };
        let accepts_source = matches!(kind, InputFn::Any | InputFn::Source);
        let default = match source.filter(|_| accepts_source) {
            Some(var) => Setting::Source(var),
            None if kind == InputFn::Source => {
                let message = "the default of input.source must be a price, for example close";
                let span = default.expr.span;
                self.semantic(message, span);
                return None;
            }
            None => {
                let value = self.const_arg(builtin, args, "defval")?;
                Setting::Const(match (kind, value) {
                    (InputFn::Float, Const::Int(value)) => Const::Float(value as f64),
                    (InputFn::Int, Const::Float(value)) => Const::Int(value as i64),
                    (InputFn::Bool, value) => {
                        Const::Bool(value.value().as_condition().unwrap_or(false))
                    }
                    (_, value) => value,
                })
            }
        };
        let title = match self.const_arg(builtin, args, "title") {
            Some(Const::Str(title)) if !title.is_empty() => Some(title.to_string()),
            _ => None,
        };
        let name = title.or_else(|| self.input_name.map(str::to_string));
        let name = name.unwrap_or_else(|| format!("Input {}", self.inputs.len() + 1));
        // The command line finds an input without regard to case.
        let name = self.input_names.unique(name, str::to_ascii_lowercase);
        let number = |value: Option<Const>| {
            let value = value?.value().as_f64();
            Some(value).filter(|value| !value.is_nan())
        };
        let min = number(self.const_arg(builtin, args, "minval"));
        let max = number(self.const_arg(builtin, args, "maxval"));
        let options = self.options(builtin, args)?;
        Some(InputInfo {
            decl: declaration(name, kind, &default, &options),
            default,
            min,
            max,
            options,
            span,
        })
    }

    fn options(&mut self, builtin: &Builtin, args: &[Option<Typed>]) -> Option<Vec<Const>> {
        let mut params = builtin.params.iter();
        let index = params.position(|param| param.name == "options");
        let Some(options) = index.and_then(|index| args[index].as_ref()) else {
            return Some(Vec::new());
        };
        let CKind::Tuple(items) = &options.expr.kind else {
            return Some(Vec::new());
        };
        let mut values = Vec::new();
        for item in items {
            let CKind::Const(index) = item.kind else {
                self.semantic("an option of an input must be a constant", item.span);
                return None;
            };
            values.push(self.consts[index as usize].clone());
        }
        Some(values)
    }

    /// Records a call that can run a request. Such a call cannot be in a loop, because a run on a
    /// secondary series records one value for each bar.
    fn request_call(&mut self, ctx: &mut Ctx, span: Span) {
        ctx.has_request = true;
        self.request_calls += 1;
        if ctx.loops > 0 {
            self.unsupported("request.security in a loop", span);
        }
    }

    fn request(
        &mut self,
        ctx: &mut Ctx,
        args: Vec<Option<Typed>>,
        ty: Ty,
        site: CallSiteId,
        span: Span,
    ) -> Typed {
        self.request_call(ctx, span);
        let mut args = args.into_iter();
        let mut next = || args.next().flatten();
        let (Some(symbol), Some(timeframe), Some(value)) = (next(), next(), next()) else {
            return self.failed(span);
        };
        // A constant of a family has the name of the member as its value.
        let is_on = |arg: Option<Typed>| match arg.map(|arg| (arg.constant, arg.expr.span)) {
            None => Ok(false),
            Some((Some(Const::Str(member)), _)) => Ok(&*member == "on"),
            Some((_, span)) => Err(span),
        };
        let (gaps_on, lookahead_on) = match (is_on(next()), is_on(next())) {
            (Ok(gaps_on), Ok(lookahead_on)) => (gaps_on, lookahead_on),
            (Err(span), _) | (_, Err(span)) => {
                self.unsupported("a barmerge argument that is not a constant", span);
                return self.failed(span);
            }
        };
        let types = match &ty {
            Ty::Tuple(items) => items.as_slice(),
            ty => std::slice::from_ref(ty),
        };
        let is_reference = |ty: &Ty| {
            matches!(
                ty,
                Ty::Array(_) | Ty::Line | Ty::Label | Ty::Box | Ty::Table
            )
        };
        if let Some(ty) = types.iter().find(|ty| is_reference(ty)) {
            let feature = format!("{} in request.security", ty.with_article());
            self.unsupported(&feature, value.expr.span);
            return self.failed(span);
        }
        let index = match self.request_sites.get(&site) {
            Some(index) => *index,
            None => {
                let context = self.context_arg(&symbol, Origin::Symbol);
                let context = context.zip(self.context_arg(&timeframe, Origin::Timeframe));
                let Some((symbol, timeframe_arg)) = context else {
                    return self.failed(span);
                };
                self.requests.push(RequestSite {
                    symbol,
                    timeframe: timeframe_arg,
                    gaps_on,
                    lookahead_on,
                    timeframe_span: timeframe.expr.span,
                    span,
                });
                let index = self.requests.len() as u32 - 1;
                self.request_sites.insert(site, index);
                index
            }
        };
        let kind = CKind::Request {
            index,
            child: site - ctx.first_site,
            value: Box::new(value.expr),
            missing: Missing::new(&ty, self.version),
        };
        Typed::new(kind, span, ty)
    }

    /// Finds where the symbol or the time frame of a request comes from. `chart` is the origin that
    /// means the chart. `None` means that an error is in the list.
    fn context_arg(&mut self, arg: &Typed, chart: Origin) -> Option<ContextArg> {
        let error = match (&arg.constant, arg.origin) {
            (Some(Const::Str(text)), _) => {
                let is_timeframe = chart == Origin::Timeframe;
                match parse_timeframe(text).err().filter(|_| is_timeframe) {
                    None => return Some(ContextArg::Literal(text.to_string())),
                    Some(message) => message,
                }
            }
            (_, Some(Origin::Input(index))) => return Some(ContextArg::Input(index)),
            (_, Some(origin)) if origin == chart => return Some(ContextArg::Chart),
            _ => NOT_CONSTANT.to_string(),
        };
        self.error(DiagnosticCode::Unsupported, error, arg.expr.span);
        None
    }

    fn output(
        &mut self,
        ctx: &Ctx,
        builtin: &'static Builtin,
        kind: OutputFn,
        args: Vec<Option<Typed>>,
        ty: Ty,
        span: Span,
    ) -> Typed {
        if !self.must_be_global(ctx, builtin.name, span) {
            return self.failed(span);
        }
        let title = match self.const_arg(builtin, &args, "title") {
            Some(Const::Str(title)) if !title.is_empty() => title.to_string(),
            _ => match kind {
                OutputFn::Candle => "Candles",
                OutputFn::Bar => "Bars",
                OutputFn::Plot => "Plot",
                OutputFn::Shape => "Shapes",
                OutputFn::Char => "Chars",
                OutputFn::Hline => "Level",
                OutputFn::Fill => "Fill",
                OutputFn::Background => "Background",
                OutputFn::BarColor => "Bar colors",
            }
            .to_string(),
        };
        let name = self.output_names.unique(title, str::to_string);
        self.outputs.push(OutputInfo {
            builtin,
            kind,
            name,
        });
        let index = self.outputs.len() as u32 - 1;
        let args = exprs(args);
        Typed::new(CKind::Output { index, args }, span, ty)
    }
}

fn exprs(args: Vec<Option<Typed>>) -> Vec<Option<CExpr>> {
    args.into_iter().map(|arg| Some(arg?.expr)).collect()
}

/// The names of the inputs or of the outputs.
#[derive(Default)]
struct Names {
    /// Each used name as its key, with the next number to try for the same name.
    next: HashMap<String, u32>,
}

impl Names {
    /// Adds ` #2`, ` #3`, and so on to a name that is not new. Two names are equal if their keys
    /// are equal.
    ///
    /// The numbers continue from the last one, because a search from 2 is very slow for a script
    /// with thousands of equal names.
    fn unique(&mut self, name: String, key: fn(&str) -> String) -> String {
        let base = key(&name);
        let mut count = *self.next.entry(base.clone()).or_insert(1);
        let mut result = name.clone();
        if count > 1 {
            loop {
                result = format!("{name} #{count}");
                count += 1;
                if !self.next.contains_key(&key(&result)) {
                    break;
                }
            }
            self.next.insert(key(&result), 2);
        } else {
            count = 2;
        }
        self.next.insert(base, count);
        result
    }
}

fn joined(path: &[Ident]) -> String {
    let names: Vec<&str> = path.iter().map(|ident| ident.name.as_str()).collect();
    names.join(".")
}

/// The type for a type name, or `None` if the name is not correct.
fn simple_type(ty: &TypeRef) -> Option<Ty> {
    let name = joined(&ty.path);
    if !ty.is_collection {
        return named_type(&name);
    }
    let elem = match ty.args.as_slice() {
        [] => named_type(&name)?,
        [arg] if name == "array" => simple_type(arg)?,
        _ => return None,
    };
    ElemType::of(&elem).map(Ty::Array)
}

fn named_type(name: &str) -> Option<Ty> {
    Some(match name {
        "int" => Ty::Int,
        "float" => Ty::Float,
        "bool" => Ty::Bool,
        "string" => Ty::Str,
        "color" => Ty::Color,
        "line" => Ty::Line,
        "label" => Ty::Label,
        "box" => Ty::Box,
        "table" => Ty::Table,
        _ => return None,
    })
}

/// True for a name that a declaration can have as its type. This includes the types that this crate
/// cannot use.
pub(crate) fn is_type_name(name: &str) -> bool {
    named_type(name).is_some()
        || matches!(
            name,
            "array" | "linefill" | "map" | "matrix" | "polyline" | "table"
        )
}

/// The kind of the objects in `line.all`, `label.all`, or `box.all`.
fn all_objects(name: &str) -> Option<ElemType> {
    let kind = named_type(name.strip_suffix(".all")?)?;
    ElemType::of(&kind).filter(|_| matches!(kind, Ty::Line | Ty::Label | Ty::Box))
}

/// True for a built-in variable or constant.
fn is_builtin_value(name: &str, version: u32) -> bool {
    vars::find(name).is_some()
        || builtins::constant(name, version).is_some()
        || all_objects(name).is_some()
}

fn is_comparison(op: BinOp) -> bool {
    use BinOp::*;
    matches!(op, Eq | Ne | Lt | Le | Gt | Ge)
}

fn symbol(op: BinOp) -> &'static str {
    match op {
        BinOp::Or => "or",
        BinOp::And => "and",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
    }
}

fn kind_name(kind: Kind) -> String {
    match kind {
        Kind::Num => "a number".to_string(),
        Kind::Cond => "a bool".to_string(),
        Kind::Str => "a string".to_string(),
        Kind::Color => "a color".to_string(),
        Kind::Any => "a value".to_string(),
        Kind::Member(family) => format!("a constant of {family}"),
        Kind::Plot => "a plot".to_string(),
        Kind::Hline => "an hline".to_string(),
        Kind::Options => "a list of options".to_string(),
        Kind::Array(items) => items.name().to_string(),
        Kind::Elem(elem) => elem.ty().with_article(),
        Kind::Item => "an item of the array".to_string(),
        Kind::Table => "a table".to_string(),
        Kind::Size => "a constant of size".to_string(),
        Kind::Requested => "a value or a tuple".to_string(),
    }
}
