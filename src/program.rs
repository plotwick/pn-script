//! The compiled form of a script. The check pass makes it, and the evaluator runs it.
//!
//! A program has only owned data and references to static tables, so it can go to a different
//! thread.

use study_core::Span;

use crate::ast::{BinOp, UnOp};
use crate::builtins::array::ElemType;
use crate::builtins::input::InputInfo;
use crate::builtins::vars::Var;
use crate::builtins::{Action, Builtin};
use crate::output::{Header, OutputInfo};
use crate::security::RequestSite;
use crate::value::{Const, Ty};

#[derive(Debug)]
pub(crate) struct Program {
    pub warnings: Vec<study_core::Diagnostic>,
    pub version: u32,
    pub header: Header,
    pub consts: Vec<Const>,
    pub body: Vec<CStmt>,
    pub functions: Vec<CFunction>,
    /// The variables of the global scope, and those of the local blocks in it.
    pub globals: Vec<SlotInfo>,
    /// The count of calls in the full script.
    pub sites: u32,
    pub inputs: Vec<InputInfo>,
    pub outputs: Vec<OutputInfo>,
    /// The calls of `request.security`.
    pub requests: Vec<RequestSite>,
}

/// One variable.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SlotInfo {
    /// True if some `[]` reads the variable. Only such a variable keeps its old values.
    pub has_history: bool,
    pub intrabar: bool,
}

/// A user function for one list of argument types.
#[derive(Debug)]
pub(crate) struct CFunction {
    /// The parameters are the first slots.
    pub slots: Vec<SlotInfo>,
    pub body: Vec<CStmt>,
    /// The count of calls in the body.
    pub sites: u32,
    /// True if the body has a request, or a call of a function that has one.
    pub has_request: bool,
}

/// The place of a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotRef {
    Global(u32),
    /// A variable of the current function.
    Local(u32),
}

#[derive(Debug)]
pub(crate) enum CStmt {
    Set {
        slot: SlotRef,
        value: CExpr,
        /// True for `var`: the statement has an effect only the first time.
        once: bool,
        /// False for `:=`.
        is_declaration: bool,
    },
    /// `None` is the name `_`.
    SetTuple {
        slots: Vec<Option<SlotRef>>,
        value: CExpr,
    },
    Expr(CExpr),
    Break,
    Continue,
}

pub(crate) type CBlock = Vec<CStmt>;

#[derive(Debug)]
pub(crate) struct CExpr {
    pub kind: CKind,
    pub span: Span,
    /// True if a part of the expression can run a request.
    pub has_request: bool,
    /// True if a part of the expression can be a `CKind::ExprHistory`.
    pub has_history: bool,
}

/// `is_bool` is true for a bool of version 6. Such a value is never `na`, so a missing value is
/// `false`.
#[derive(Debug)]
pub(crate) enum CKind {
    /// An index in `Program::consts`.
    Const(u32),
    Var(&'static Var),
    Slot(SlotRef),
    Input(u32),
    /// A price or a different built-in variable at an earlier bar.
    VarHistory {
        var: &'static Var,
        offset: Box<CExpr>,
        is_bool: bool,
    },
    SlotHistory {
        slot: SlotRef,
        offset: Box<CExpr>,
        is_bool: bool,
    },
    /// The history of an expression. Its values go to a slot that has no name.
    ExprHistory {
        slot: SlotRef,
        value: Box<CExpr>,
        offset: Box<CExpr>,
        is_bool: bool,
    },
    Unary(UnOp, Box<CExpr>),
    Arithmetic(BinOp, Box<CExpr>, Box<CExpr>),
    Compare(BinOp, Box<CExpr>, Box<CExpr>),
    /// `and` or `or`. If it is lazy, it stops at the first operand that decides the result.
    Logic {
        op: BinOp,
        is_lazy: bool,
        operands: Box<[CExpr; 2]>,
    },
    Ternary(Box<[CExpr; 3]>),
    Tuple(Vec<CExpr>),
    /// A call of a user function. `child` is the position of the call in its frame.
    User {
        function: u32,
        child: u32,
        args: Vec<CExpr>,
    },
    Builtin {
        builtin: &'static Builtin,
        action: Action,
        child: u32,
        args: Vec<Option<CExpr>>,
    },
    /// A call of `request.security`.
    Request {
        /// An index in `Program::requests`.
        index: u32,
        child: u32,
        /// The expression, which only a run on a secondary series evaluates.
        value: Box<CExpr>,
        missing: Missing,
    },
    /// `line.all`, `label.all`, or `box.all`.
    AllObjects(ElemType),
    /// A method call on a value whose type is not known before the run.
    Method {
        name: String,
        methods: Vec<Method>,
        child: u32,
        /// The first one is the value that has the method. The order is that of the script.
        args: Vec<CExpr>,
    },
    Output {
        index: u32,
        args: Vec<Option<CExpr>>,
    },
    If {
        branches: Vec<(CExpr, CBlock)>,
        other: Option<CBlock>,
        is_bool: bool,
    },
    For {
        slot: SlotRef,
        from: Box<CExpr>,
        to: Box<CExpr>,
        by: Option<Box<CExpr>>,
        body: CBlock,
        is_bool: bool,
    },
    ForIn {
        /// The variable for the index.
        index: Option<SlotRef>,
        item: SlotRef,
        iter: Box<CExpr>,
        body: CBlock,
        is_bool: bool,
    },
    While {
        cond: Box<CExpr>,
        body: CBlock,
        is_bool: bool,
    },
    Switch {
        subject: Option<Box<CExpr>>,
        arms: Vec<(Option<CExpr>, CBlock)>,
        is_bool: bool,
    },
}

/// The value of a request on a chart bar that has no secondary bar. Each item is true for a bool of
/// version 6, which is never `na` (user manual, page "Type system", section "bool").
#[derive(Debug)]
pub(crate) enum Missing {
    One(bool),
    Tuple(Vec<bool>),
}

impl Missing {
    pub fn new(ty: &Ty, version: u32) -> Self {
        let is_bool = |ty: &Ty| version >= 6 && *ty == Ty::Bool;
        match ty {
            Ty::Tuple(items) => Self::Tuple(items.iter().map(is_bool).collect()),
            ty => Self::One(is_bool(ty)),
        }
    }
}

impl CStmt {
    pub fn value(&self) -> Option<&CExpr> {
        match self {
            Self::Set { value, .. } | Self::SetTuple { value, .. } | Self::Expr(value) => {
                Some(value)
            }
            Self::Break | Self::Continue => None,
        }
    }
}

impl CExpr {
    /// The left side of a binary operator. The left side of a chain such as `a + b + c` is deep.
    pub fn left(&self) -> Option<&CExpr> {
        match &self.kind {
            CKind::Arithmetic(_, left, _) | CKind::Compare(_, left, _) => Some(left),
            CKind::Logic { operands, .. } => Some(&operands[0]),
            _ => None,
        }
    }

    /// The expressions and the blocks directly below this expression.
    pub fn parts(&self) -> (Vec<&CExpr>, Vec<&CBlock>) {
        let mut exprs: Vec<&CExpr> = Vec::new();
        let mut blocks = Vec::new();
        match &self.kind {
            CKind::Const(_)
            | CKind::Var(_)
            | CKind::Slot(_)
            | CKind::Input(_)
            | CKind::AllObjects(_) => {}
            CKind::VarHistory { offset, .. } | CKind::SlotHistory { offset, .. } => {
                exprs.push(offset);
            }
            CKind::ExprHistory { value, offset, .. } => exprs.extend([&**value, &**offset]),
            CKind::Unary(_, value) | CKind::Request { value, .. } => exprs.push(value),
            CKind::Arithmetic(_, a, b) | CKind::Compare(_, a, b) => exprs.extend([&**a, &**b]),
            CKind::Logic { operands, .. } => exprs.extend(operands.iter()),
            CKind::Ternary(parts) => exprs.extend(parts.iter()),
            CKind::Tuple(items) => exprs.extend(items),
            CKind::User { args, .. } | CKind::Method { args, .. } => exprs.extend(args),
            CKind::Builtin { args, .. } | CKind::Output { args, .. } => {
                exprs.extend(args.iter().flatten());
            }
            CKind::If {
                branches, other, ..
            } => {
                for (cond, block) in branches {
                    exprs.push(cond);
                    blocks.push(block);
                }
                blocks.extend(other);
            }
            CKind::For {
                from, to, by, body, ..
            } => {
                exprs.extend([&**from, &**to]);
                exprs.extend(by.as_deref());
                blocks.push(body);
            }
            CKind::ForIn { iter, body, .. } => {
                exprs.push(iter);
                blocks.push(body);
            }
            CKind::While { cond, body, .. } => {
                exprs.push(cond);
                blocks.push(body);
            }
            CKind::Switch { subject, arms, .. } => {
                exprs.extend(subject.as_deref());
                for (cond, block) in arms {
                    exprs.extend(cond);
                    blocks.push(block);
                }
            }
        }
        (exprs, blocks)
    }
}

/// One function that a method call can select.
#[derive(Debug)]
pub(crate) struct Method {
    /// The namespace, which is also the kind of the value: `array`, `line`, `label`, or `box`.
    pub family: &'static str,
    pub builtin: &'static Builtin,
    /// The position of the parameter for each argument.
    pub positions: Vec<usize>,
}

const _: () = {
    const fn is_send_and_sync<T: Send + Sync>() {}
    is_send_and_sync::<Program>();
};
