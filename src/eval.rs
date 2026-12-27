//! The evaluator: runs the full script one time for each bar, from the first bar to the last bar.
//!
//! An `Instance` has all data of one run, so more than one can exist at the same time. A script with
//! `request.security` runs one time on each series that it needs, and then on the chart.

mod alerts;
mod live;
pub(crate) use live::Cache;

use std::collections::HashMap;
use std::rc::Rc;

use study_core::{DataContext, DiagnosticCode, InputValues, Span, StudyOutput};

use crate::ast::{BinOp, UnOp};
use crate::builtins::array::{Access, ArrayData, Heap, text_weight};
use crate::builtins::input::{InputInfo, Setting, resolve};
use crate::builtins::plot::OutputFn;
use crate::builtins::vars::{Env, Market};
use crate::builtins::{Action, Args, Builtin, Cx, Fault, State};
use crate::check::{MAX_STACK, stack_address};
use crate::objects::ObjectStore;
use crate::output::{self, Column};
use crate::program::*;
use crate::security::{Plan, Role};
use crate::value::{Value, arithmetic, compare, text_limit};

/// The limit for the loop iterations at one bar.
const MAX_ITERATIONS: u32 = 1_000_000;

/// The limit for the work of one run, in evaluated expressions. It stops a script with large loops
/// on many bars. The runs on the secondary series are a part of it.
const MAX_STEPS: u64 = 500_000_000;

/// The limit for the function calls that keep state. A function that calls another one two times
/// doubles the count at each level.
const MAX_FRAMES: usize = 10_000;

/// An error of a script during a run.
#[derive(Debug)]
pub(crate) struct EvalError {
    pub code: DiagnosticCode,
    pub message: String,
    pub span: Span,
}

type EvalResult<T> = Result<T, Box<EvalError>>;

/// One variable during a run.
#[derive(Debug, Default, Clone)]
struct Slot {
    intrabar: bool,
    current: Option<Value>,
    /// The last value of each bar on which the variable got a value. `None` if no `[]` reads the
    /// variable.
    history: Option<Vec<(usize, Value)>>,
}

impl Slot {
    fn new(info: &SlotInfo) -> Self {
        Self {
            current: None,
            intrabar: info.intrabar,
            history: info.has_history.then(Vec::new),
        }
    }

    /// The old strings of the variable count as memory of `heap`.
    fn set(&mut self, bar: usize, mut value: Value, heap: &Heap) -> Result<(), Fault> {
        if let Some(history) = &mut self.history {
            if let Some((_, old)) = history.pop_if(|(last, _)| *last == bar) {
                let before = history.last().map(|(_, value)| value);
                heap.shrink(kept_weight(before, &old));
            }
            let before = history.last().map(|(_, value)| value);
            // A script often makes the same string on each bar. All these bars share one text.
            if let (Value::Str(new), Some(Value::Str(old))) = (&value, before)
                && new == old
            {
                value = Value::Str(Rc::clone(old));
            }
            heap.grow(kept_weight(before, &value), "strings")?;
            history.push((bar, value.clone()));
        }
        self.current = Some(value);
        Ok(())
    }

    fn get(&self) -> Value {
        self.current.clone().unwrap_or(Value::Na)
    }

    /// The value that the variable had at the end of an earlier bar.
    ///
    /// If its scope did not run on that bar, this is the last value before it (user manual, page
    /// "Execution model", section "Time series in scopes"). It is not the value of `offset`
    /// executions ago.
    fn at(&self, bar: usize) -> Option<Value> {
        let history = self.history.as_ref()?;
        let after = history.partition_point(|(other, _)| *other <= bar);
        Some(history[after.checked_sub(1)?].1.clone())
    }
}

/// The weight of a value in the history of a variable. A value that shares its text with the value
/// before it needs no more memory.
fn kept_weight(before: Option<&Value>, value: &Value) -> usize {
    match (before, value) {
        (Some(Value::Str(a)), Value::Str(b)) if Rc::ptr_eq(a, b) => 0,
        _ => text_weight(value),
    }
}

/// The variables of a function call, and the state of the calls in it. Each written call has its
/// own frame, and the frame stays from bar to bar.
#[derive(Default, Clone)]
struct Frame {
    slots: Vec<Slot>,
    /// One for each call in the body.
    children: Vec<Child>,
}

impl Frame {
    fn new(slots: &[SlotInfo], sites: u32) -> Self {
        Self {
            slots: slots.iter().map(Slot::new).collect(),
            children: (0..sites).map(|_| Child::Empty).collect(),
        }
    }
}

#[derive(Default, Clone)]
enum Child {
    /// The call did not run yet.
    #[default]
    Empty,
    User(Box<Frame>),
    Builtin(Box<State>),
}

/// How a block ended, with the value of its last statement.
enum Flow {
    Next(Value),
    Break,
    Continue,
}

/// The values of the requests: one for each bar of the secondary series. The key is the place of the
/// call in the tree of the frames, because a function with a request can have more than one call.
type Records = HashMap<Vec<u32>, Vec<Value>>;

/// What a run does with a call of `request.security`.
enum Mode<'a> {
    /// The run on the chart reads the values.
    Primary {
        records: Records,
        /// The secondary bar for each chart bar, for each call in `Program::requests`.
        sources: Vec<Vec<Option<usize>>>,
    },
    /// A run on a secondary series records them.
    Secondary { roles: &'a [Role], records: Records },
}

pub(crate) struct Instance<'a> {
    mode: Mode<'a>,
    /// The calls of user functions around the current expression.
    path: Vec<u32>,
    program: &'a Program,
    market: &'a Market<'a>,
    bar: usize,
    consts: Vec<Value>,
    inputs: Vec<Setting<Value>>,
    globals: Vec<Slot>,
    root: Frame,
    columns: Vec<Column>,
    objects: ObjectStore,
    alerts: Vec<study_core::Alert>,
    /// The position of the color argument of each output.
    colors: Vec<Option<usize>>,
    /// The chains of binary operators that are in progress.
    chains: Vec<&'a CExpr>,
    /// Loop iterations at the current bar.
    iterations: u32,
    steps: u64,
    frames: usize,
    /// The memory of the strings in the records.
    record_heap: Heap,
    stack_base: usize,
}

pub(crate) fn zone(
    data: &dyn DataContext,
    series: &study_core::BarSeries,
) -> Result<chrono_tz::Tz, EvalError> {
    let zone = data.exchange_zone(series);
    zone.parse().map_err(|_| EvalError {
        code: DiagnosticCode::Runtime,
        message: format!("unknown exchange time zone '{zone}'"),
        span: Span::new(0, 0),
    })
}

/// Runs a program on the bars of the chart.
pub(crate) fn run(
    program: &Program,
    data: &dyn DataContext,
    inputs: &InputValues,
) -> Result<StudyOutput, EvalError> {
    evaluate(program, data, inputs, None)
}

pub(crate) fn evaluate(
    program: &Program,
    data: &dyn DataContext,
    inputs: &InputValues,
    cache: Option<&mut Cache>,
) -> Result<StudyOutput, EvalError> {
    let Plan { groups, sources } = Plan::new(program, data, inputs)?;
    let (mut records, mut steps) = (Records::new(), 0);
    // The strings in the records of all runs.
    let texts = Heap::default();
    for group in &groups {
        let mut market = Market::new(
            group.series,
            data.series_tick_size(group.series),
            program.version,
        );
        market.zone = zone(data, group.series)?;
        let roles = &group.roles;
        let mode = Mode::Secondary { roles, records };
        let mut instance = Instance::new(program, &market, inputs, mode, steps)?;
        instance.record_heap = texts.clone();
        instance.run_all()?;
        // The plots and the objects of this run have no use.
        steps = instance.steps;
        records = instance.mode.into_records();
    }
    let mut market = Market::new(data.primary(), data.tick_size(), program.version);
    market.zone = zone(data, data.primary())?;
    market.live = data.live_bar();
    let mode = Mode::Primary { records, sources };
    let mut instance = Instance::new(program, &market, inputs, mode, steps)?;
    if let (Some(cache), Some(tick)) = (cache, market.live)
        && !market.series.bars.is_empty()
    {
        cache.update(&mut instance, tick, inputs)?;
    } else {
        instance.run_all()?;
    }
    let Instance {
        columns,
        objects,
        alerts,
        ..
    } = instance;
    let mut result = output::study(&program.header, &program.outputs, columns, &objects);
    result.alerts = alerts;
    Ok(result)
}

/// Finds the value of an input for one run.
pub(crate) fn setting(
    info: &InputInfo,
    inputs: &InputValues,
    version: u32,
) -> Result<Setting<Value>, EvalError> {
    resolve(info, inputs, version).map_err(|message| EvalError {
        code: DiagnosticCode::Runtime,
        message: format!("{message} (bar 0)"),
        span: info.span,
    })
}

impl Mode<'_> {
    fn into_records(self) -> Records {
        match self {
            Self::Primary { records, .. } | Self::Secondary { records, .. } => records,
        }
    }
}

impl<'a> Instance<'a> {
    /// `steps` is the work of the runs before this one.
    fn new(
        program: &'a Program,
        market: &'a Market<'a>,
        inputs: &InputValues,
        mode: Mode<'a>,
        steps: u64,
    ) -> Result<Self, EvalError> {
        let mut settings = Vec::new();
        for info in &program.inputs {
            settings.push(setting(info, inputs, program.version)?);
        }
        let bars = market.series.bars.len();
        let columns = program.outputs.iter().map(|_| Column {
            candles: Vec::new(),
            values: vec![f64::NAN; bars],
            colors: None,
            settings: Vec::new(),
        });
        let colors = program.outputs.iter().map(|info| info.param("color"));
        Ok(Self {
            mode,
            path: Vec::new(),
            program,
            market,
            bar: 0,
            consts: program.consts.iter().map(|value| value.value()).collect(),
            inputs: settings,
            globals: program.globals.iter().map(Slot::new).collect(),
            root: Frame::new(&[], program.sites),
            columns: columns.collect(),
            objects: ObjectStore::new(program.header.limits),
            alerts: Vec::new(),
            colors: colors.collect(),
            chains: Vec::new(),
            iterations: 0,
            steps,
            frames: 0,
            record_heap: Heap::default(),
            stack_base: stack_address(),
        })
    }

    fn run_all(&mut self) -> Result<(), EvalError> {
        self.run_bars(0..self.market.series.bars.len())
    }

    fn run_bars(&mut self, bars: std::ops::Range<usize>) -> Result<(), EvalError> {
        let mut root = std::mem::take(&mut self.root);
        let mut body = &self.program.body[..];
        if let Mode::Secondary { .. } = self.mode {
            // A request does not see the code after its call (user manual, page "Other timeframes
            // and data", section "Declared variables"). Only the last call has this rule in full.
            let has_request = |stmt: &CStmt| stmt.value().is_some_and(|value| value.has_request);
            let last = body.iter().rposition(has_request);
            body = &body[..last.map_or(0, |last| last + 1)];
        }
        for bar in bars {
            self.bar = bar;
            self.iterations = 0;
            self.block(&mut root, body).map_err(|error| *error)?;
        }
        self.root = root;
        Ok(())
    }

    fn env(&self) -> Env<'a> {
        Env {
            market: self.market,
            bar: self.bar,
        }
    }

    /// Makes an error that has the index of the bar.
    #[cold]
    fn error<T>(&self, fault: impl Into<Fault>, span: Span) -> EvalResult<T> {
        let Fault { code, message } = fault.into();
        let separator = if message.is_empty() { "" } else { " " };
        Err(Box::new(EvalError {
            code,
            message: format!("{message}{separator}(bar {})", self.bar),
            span,
        }))
    }

    fn slot<'b>(&'b mut self, frame: &'b mut Frame, slot: SlotRef) -> &'b mut Slot {
        match slot {
            SlotRef::Global(index) => &mut self.globals[index as usize],
            SlotRef::Local(index) => &mut frame.slots[index as usize],
        }
    }

    fn set(
        &mut self,
        frame: &mut Frame,
        slot: SlotRef,
        value: Value,
        span: Span,
    ) -> EvalResult<()> {
        let (bar, heap) = (self.bar, &self.market.heap);
        self.steps += value.text_work();
        match self.slot(frame, slot).set(bar, value, heap) {
            Ok(()) => Ok(()),
            Err(fault) => self.error(fault, span),
        }
    }
}

/// Statements.
impl<'a> Instance<'a> {
    fn block(&mut self, frame: &mut Frame, block: &'a [CStmt]) -> EvalResult<Flow> {
        let mut last = Value::Na;
        for stmt in block {
            last = match stmt {
                // `break` in an `if` belongs to the loop around it, so it must pass through here.
                CStmt::Expr(expr) if is_structure(expr) => match self.structure(frame, expr)? {
                    Flow::Next(value) => value,
                    flow => return Ok(flow),
                },
                CStmt::Expr(expr) => self.eval(frame, expr)?,
                CStmt::Set {
                    slot, value, once, ..
                } => {
                    if *once && self.slot(frame, *slot).current.is_some() {
                        self.slot(frame, *slot).get()
                    } else {
                        let span = value.span;
                        let value = self.eval(frame, value)?;
                        self.set(frame, *slot, value.clone(), span)?;
                        value
                    }
                }
                CStmt::SetTuple { slots, value } => {
                    let span = value.span;
                    let value = self.eval(frame, value)?;
                    self.set_tuple(frame, slots, &value, span)?;
                    value
                }
                CStmt::Break => return Ok(Flow::Break),
                CStmt::Continue => return Ok(Flow::Continue),
            };
        }
        Ok(Flow::Next(last))
    }

    fn set_tuple(
        &mut self,
        frame: &mut Frame,
        slots: &[Option<SlotRef>],
        value: &Value,
        span: Span,
    ) -> EvalResult<()> {
        for (index, slot) in slots.iter().enumerate() {
            let item = match value {
                Value::Tuple(items) => items.get(index).cloned(),
                _ => None,
            };
            if let Some(slot) = slot {
                self.set(frame, *slot, item.unwrap_or(Value::Na), span)?;
            }
        }
        Ok(())
    }

    /// Counts one iteration of a loop.
    fn iterate(&mut self, span: Span) -> EvalResult<()> {
        self.iterations += 1;
        if self.iterations > MAX_ITERATIONS {
            let message = format!("the loops have more than {MAX_ITERATIONS} iterations");
            return self.error(message, span);
        }
        Ok(())
    }
}

fn is_structure(expr: &CExpr) -> bool {
    matches!(
        expr.kind,
        CKind::If { .. }
            | CKind::For { .. }
            | CKind::ForIn { .. }
            | CKind::While { .. }
            | CKind::Switch { .. }
    )
}

/// The value of a structure that no branch gives a value.
fn missing(is_bool: bool) -> Value {
    if is_bool {
        Value::Bool(false)
    } else {
        Value::Na
    }
}

impl Missing {
    fn value(&self) -> Value {
        match self {
            Self::One(is_bool) => missing(*is_bool),
            Self::Tuple(items) => Value::Tuple(items.iter().map(|item| missing(*item)).collect()),
        }
    }
}

/// Requests.
impl<'a> Instance<'a> {
    #[inline(never)]
    fn request(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Value> {
        let CKind::Request {
            index,
            child,
            value,
            missing,
        } = &expr.kind
        else {
            return Ok(Value::Na);
        };
        let index = *index as usize;
        let role = match &self.mode {
            Mode::Primary { records, sources } => {
                self.path.push(*child);
                let source = sources[index][self.bar];
                let record = records.get(&self.path);
                let value = source.and_then(|bar| record?.get(bar).cloned());
                self.path.pop();
                return Ok(value.unwrap_or_else(|| missing.value()));
            }
            Mode::Secondary { roles, .. } => roles[index],
        };
        if role == Role::Other {
            return Ok(missing.value());
        }
        let result = self.eval(frame, value)?;
        if role == Role::Record {
            let items = match &result {
                Value::Tuple(items) => &items[..],
                other => std::slice::from_ref(other),
            };
            let is_reference = |item: &&Value| {
                use Value::{Array, Box, Label, Line};
                matches!(item, Array(_) | Line(_) | Label(_) | Box(_))
            };
            if let Some(item) = items.iter().find(is_reference) {
                let feature = format!("{} in request.security", item.ty().with_article());
                return self.error(Fault::unsupported(&feature), value.span);
            }
            let weight = text_weight(&result);
            if let Err(fault) = self.record_heap.grow(weight, "strings") {
                return self.error(fault, value.span);
            }
            self.record(*child, missing, &result);
        }
        Ok(result)
    }

    fn record(&mut self, child: u32, missing: &Missing, value: &Value) {
        let (bar, bars) = (self.bar, self.market.series.bars.len());
        let Mode::Secondary { records, .. } = &mut self.mode else {
            return;
        };
        self.path.push(child);
        match records.get_mut(&self.path) {
            Some(values) => values[bar] = value.clone(),
            None => {
                let mut values = vec![missing.value(); bars];
                values[bar] = value.clone();
                records.insert(self.path.clone(), values);
            }
        }
        self.path.pop();
    }

    /// Runs the requests in an expression that the script does not evaluate at this bar.
    ///
    /// A condition such as `timeframe.isintraday` can be true on the chart and false on the
    /// secondary series. The value of a request does not depend on the conditions around it: the
    /// request evaluates its expression on each bar of its series (user manual, page "Other
    /// timeframes and data", section "Behavior").
    fn skip(&mut self, frame: &mut Frame, mut expr: &'a CExpr) -> EvalResult<()> {
        if !expr.has_request || matches!(self.mode, Mode::Primary { .. }) {
            return Ok(());
        }
        // The last part of `a ? b : c ? d : e` and the left side of `a + b + c` are deep, so they
        // must not use the stack.
        while let CKind::Ternary(parts) = &expr.kind {
            self.skip(frame, &parts[0])?;
            self.skip(frame, &parts[1])?;
            expr = &parts[2];
        }
        let mut rights = Vec::new();
        while let Some(left) = expr.left() {
            let (parts, _) = expr.parts();
            rights.extend(parts.last().copied());
            expr = left;
        }
        if !rights.is_empty() {
            self.skip(frame, expr)?;
            while let Some(right) = rights.pop() {
                self.skip(frame, right)?;
            }
            return Ok(());
        }
        let program = self.program;
        let is_request = match &expr.kind {
            CKind::Request { .. } => true,
            CKind::User { function, .. } => program.functions[*function as usize].has_request,
            _ => false,
        };
        if is_request {
            return self.attempt(frame, expr).map(|_| ());
        }
        self.check_stack(expr.span)?;
        let (exprs, blocks) = expr.parts();
        for expr in exprs {
            self.skip(frame, expr)?;
        }
        for block in blocks {
            self.skip_block(frame, block)?;
        }
        Ok(())
    }

    /// The same for a block. A request can use the variables that the block declares before it.
    fn skip_block(&mut self, frame: &mut Frame, block: &'a CBlock) -> EvalResult<()> {
        if matches!(self.mode, Mode::Primary { .. }) {
            return Ok(());
        }
        let has_request = |stmt: &CStmt| stmt.value().is_some_and(|value| value.has_request);
        let Some(last) = block.iter().rposition(has_request) else {
            return Ok(());
        };
        for stmt in &block[..=last] {
            match stmt {
                CStmt::Set {
                    slot,
                    value,
                    once,
                    is_declaration: true,
                } => {
                    if !*once || self.slot(frame, *slot).current.is_none() {
                        let span = value.span;
                        let value = self.attempt(frame, value)?;
                        self.set(frame, *slot, value, span)?;
                    }
                }
                CStmt::SetTuple { slots, value } => {
                    let span = value.span;
                    let value = self.attempt(frame, value)?;
                    self.set_tuple(frame, slots, &value, span)?;
                }
                CStmt::Set { value, .. } | CStmt::Expr(value) => self.skip(frame, value)?,
                CStmt::Break | CStmt::Continue => {}
            }
        }
        Ok(())
    }

    /// Evaluates an expression that the script guards with a condition, for example with the size
    /// of an array. An error gives `na`, because the condition is there to prevent it.
    fn attempt(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Value> {
        let depth = self.path.len();
        match self.eval(frame, expr) {
            Err(error) if error.code == DiagnosticCode::Runtime => {
                self.path.truncate(depth);
                Ok(Value::Na)
            }
            result => result,
        }
    }
}

/// Expressions.
impl<'a> Instance<'a> {
    fn eval(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Value> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return self.error("the script needs too much time".to_string(), expr.span);
        }
        self.check_stack(expr.span)?;
        match &expr.kind {
            CKind::Const(index) => Ok(self.consts[*index as usize].clone()),
            CKind::Var(var) => Ok((var.read)(self.env())),
            CKind::Slot(slot) => Ok(self.slot(frame, *slot).get()),
            CKind::Input(index) => Ok(match &self.inputs[*index as usize] {
                Setting::Const(value) => value.clone(),
                Setting::Source(var) => (var.read)(self.env()),
            }),
            CKind::VarHistory { .. } | CKind::SlotHistory { .. } | CKind::ExprHistory { .. } => {
                self.history(frame, expr)
            }
            CKind::Unary(op, operand) => {
                let value = self.eval(frame, operand)?;
                self.unary(*op, &value, expr.span)
            }
            CKind::Arithmetic(..) | CKind::Compare(..) | CKind::Logic { .. } => {
                // Most expressions are not a chain, and they do not need the loop.
                if let Some(left) = expr.left().filter(|left| left.left().is_none()) {
                    let left = self.eval(frame, left)?;
                    return self.binary(frame, expr, left);
                }
                let base = self.chains.len();
                let result = self.binary_chain(frame, expr);
                // After an error, a part of the chain is still there.
                self.chains.truncate(base);
                result
            }
            CKind::Ternary(_) => self.ternary_chain(frame, expr),
            CKind::Tuple(items) => {
                let items: EvalResult<Vec<Value>> =
                    items.iter().map(|item| self.eval(frame, item)).collect();
                Ok(Value::Tuple(items?.into()))
            }
            CKind::User {
                function,
                child,
                args,
            } => self.user_call(frame, *function, *child, args, expr.span),
            CKind::Builtin {
                builtin,
                action,
                child,
                args,
            } => {
                let values = self.args(frame, args)?;
                self.builtin_call(frame, builtin, *action, *child, &values, expr.span)
            }
            CKind::Request { .. } => self.request(frame, expr),
            CKind::AllObjects(kind) => {
                let items = self.objects.all(*kind);
                self.steps += items.len() as u64;
                match ArrayData::new(&self.market.heap, *kind, Access::ReadOnly, items) {
                    Ok(array) => Ok(Value::Array(array)),
                    Err(fault) => self.error(fault, expr.span),
                }
            }
            CKind::Method { .. } => self.method_call(frame, expr),
            CKind::Output { index, args } => self.output(frame, *index, args),
            // `block` runs a structure that is a statement. This one is a value.
            CKind::If { .. }
            | CKind::For { .. }
            | CKind::ForIn { .. }
            | CKind::While { .. }
            | CKind::Switch { .. } => Ok(match self.structure(frame, expr)? {
                Flow::Next(value) => value,
                Flow::Break | Flow::Continue => Value::Na,
            }),
        }
    }

    /// Evaluates `a + b + c`. The left side of such a chain is deep, so this is a loop.
    fn binary_chain(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Value> {
        let base = self.chains.len();
        let mut first = expr;
        while let Some(left) = first.left() {
            self.chains.push(first);
            first = left;
        }
        let mut value = self.eval(frame, first)?;
        while self.chains.len() > base
            && let Some(expr) = self.chains.pop()
        {
            self.steps += 1;
            value = self.binary(frame, expr, value)?;
        }
        Ok(value)
    }

    /// Evaluates the right side of a binary operator, and then the operator.
    fn binary(&mut self, frame: &mut Frame, expr: &'a CExpr, left: Value) -> EvalResult<Value> {
        match &expr.kind {
            CKind::Arithmetic(op, _, right) => {
                let right = self.eval(frame, right)?;
                match arithmetic(*op, &left, &right) {
                    Some(value) if value.is_too_long() => self.error(text_limit(), expr.span),
                    Some(value) => {
                        self.steps += value.text_work();
                        Ok(value)
                    }
                    None => self.wrong_operands(expr.span),
                }
            }
            CKind::Compare(op, _, right) => {
                let right = self.eval(frame, right)?;
                self.steps += left.text_work();
                match compare(*op, &left, &right) {
                    Some(value) => Ok(Value::Bool(value)),
                    None => self.wrong_operands(expr.span),
                }
            }
            CKind::Logic {
                op,
                is_lazy,
                operands,
            } => {
                let decides = *op == BinOp::Or;
                let first = self.condition(&left, operands[0].span)?;
                if *is_lazy && first == decides {
                    self.keep_histories(frame, &operands[1])?;
                    self.skip(frame, &operands[1])?;
                    return Ok(Value::Bool(decides));
                }
                let second = self.cond(frame, &operands[1])?;
                Ok(Value::Bool(match op {
                    BinOp::Or => first || second,
                    _ => first && second,
                }))
            }
            _ => Ok(left),
        }
    }

    /// Evaluates `a ? b : c ? d : e`. The last part of such a chain is deep, so this is a loop.
    ///
    /// Only the selected value is calculated, so the state in the other one does not move.
    fn ternary_chain(&mut self, frame: &mut Frame, mut expr: &'a CExpr) -> EvalResult<Value> {
        while let CKind::Ternary(parts) = &expr.kind {
            self.steps += 1;
            let selected = if self.cond(frame, &parts[0])? { 1 } else { 2 };
            self.keep_histories(frame, &parts[3 - selected])?;
            self.skip(frame, &parts[3 - selected])?;
            expr = &parts[selected];
        }
        self.eval(frame, expr)
    }

    /// Calculates each `x` of an `(x)[1]` in an expression that `?:`, `and`, or `or` does not
    /// evaluate at this bar.
    ///
    /// On TradingView, such an `x` has a value on each bar on which its statement runs, also if the
    /// part of the statement around it does not run. This is not in the user manual, and it is not
    /// so for an `if`, for a `switch`, or for a call such as `ta.sma` with no `[]` (2026-12-26).
    #[inline(never)]
    fn keep_histories(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<()> {
        // The chains of `?:` and of the binary operators are deep, so this is a loop.
        let mut waiting = vec![expr];
        while let Some(expr) = waiting.pop() {
            if !expr.has_history {
                continue;
            }
            self.steps += 1;
            if let CKind::ExprHistory { slot, value, .. } = &expr.kind {
                let result = self.attempt(frame, value)?;
                self.set(frame, *slot, result, value.span)?;
            }
            let (mut parts, _) = expr.parts();
            if let CKind::ExprHistory { offset, .. } = &expr.kind {
                // The evaluation of the value found the histories in it.
                parts = vec![offset];
            }
            parts.reverse();
            waiting.extend(parts);
        }
        Ok(())
    }

    fn check_stack(&self, span: Span) -> EvalResult<()> {
        if self.stack_base.abs_diff(stack_address()) > MAX_STACK {
            let message = "the script has too many levels of nesting";
            return self.error(message.to_string(), span);
        }
        Ok(())
    }

    #[cold]
    fn wrong_operands(&self, span: Span) -> EvalResult<Value> {
        let message = "the operator does not accept these values";
        self.error(message.to_string(), span)
    }

    fn cond(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<bool> {
        let value = self.eval(frame, expr)?;
        self.condition(&value, expr.span)
    }

    fn condition(&self, value: &Value, span: Span) -> EvalResult<bool> {
        match value.as_condition() {
            Some(value) => Ok(value),
            None => self.error("a condition must be a bool".to_string(), span),
        }
    }

    fn unary(&self, op: UnOp, value: &Value, span: Span) -> EvalResult<Value> {
        let result = match (op, value) {
            (UnOp::Not, value) => value.as_condition().map(|value| Value::Bool(!value)),
            (_, Value::Na) => Some(Value::Na),
            (UnOp::Neg, Value::Int(value)) => Some(Value::Int(value.wrapping_neg())),
            (UnOp::Neg, Value::Float(value)) => Some(Value::Float(-value)),
            (UnOp::Plus, Value::Int(_) | Value::Float(_)) => Some(value.clone()),
            _ => None,
        };
        match result {
            Some(value) => Ok(value),
            None => self.wrong_operands(span),
        }
    }

    #[inline(never)]
    fn history(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Value> {
        let (offset, is_bool) = match &expr.kind {
            CKind::VarHistory {
                offset, is_bool, ..
            }
            | CKind::SlotHistory {
                offset, is_bool, ..
            } => (offset, *is_bool),
            CKind::ExprHistory {
                slot,
                value,
                offset,
                is_bool,
            } => {
                let span = value.span;
                let value = self.eval(frame, value)?;
                self.set(frame, *slot, value, span)?;
                (offset, *is_bool)
            }
            _ => return Ok(Value::Na),
        };
        let Some(offset) = self.eval(frame, offset)?.as_int() else {
            return Ok(missing(is_bool));
        };
        let Ok(offset) = usize::try_from(offset) else {
            let message = format!("the history offset must be 0 or more, but it is {offset}");
            return self.error(message, expr.span);
        };
        let Some(bar) = self.bar.checked_sub(offset) else {
            return Ok(missing(is_bool));
        };
        let value = match &expr.kind {
            CKind::VarHistory { var, .. } => Some((var.read)(Env {
                market: self.market,
                bar,
            })),
            CKind::SlotHistory { slot, .. } | CKind::ExprHistory { slot, .. } => {
                let slot = self.slot(frame, *slot);
                if offset == 0 {
                    slot.current.clone()
                } else {
                    slot.at(bar)
                }
            }
            _ => None,
        };
        Ok(value.unwrap_or_else(|| missing(is_bool)))
    }

    #[inline(never)]
    fn user_call(
        &mut self,
        frame: &mut Frame,
        function: u32,
        child: u32,
        args: &'a [CExpr],
        span: Span,
    ) -> EvalResult<Value> {
        let program = self.program;
        let function = &program.functions[function as usize];
        // The frame leaves its place during the call. The arguments cannot use it, because it
        // belongs to this call only.
        let mut callee = match std::mem::take(&mut frame.children[child as usize]) {
            Child::User(callee) => callee,
            _ => {
                self.frames += 1;
                if self.frames > MAX_FRAMES {
                    let message = "the functions of this script have too many calls";
                    return self.error(message.to_string(), span);
                }
                Box::new(Frame::new(&function.slots, function.sites))
            }
        };
        let mut call = || {
            for (index, arg) in args.iter().enumerate() {
                let value = self.eval(frame, arg)?;
                self.set(&mut callee, SlotRef::Local(index as u32), value, arg.span)?;
            }
            self.path.push(child);
            let flow = self.block(&mut callee, &function.body)?;
            self.path.pop();
            Ok(flow)
        };
        let flow: EvalResult<Flow> = call();
        // The run can continue after an error in a call (see `attempt`), so the frame must stay.
        frame.children[child as usize] = Child::User(callee);
        Ok(match flow? {
            Flow::Next(value) => value,
            Flow::Break | Flow::Continue => Value::Na,
        })
    }

    #[inline(never)]
    fn builtin_call(
        &mut self,
        frame: &mut Frame,
        builtin: &'static Builtin,
        action: Action,
        child: u32,
        values: &[Option<Value>],
        span: Span,
    ) -> EvalResult<Value> {
        let is_secondary = matches!(self.mode, Mode::Secondary { .. });
        if matches!(action, Action::Alert) {
            if !is_secondary
                && self.market.live.is_some()
                && self.bar + 1 == self.market.series.bars.len()
            {
                self.record_alert(
                    &Args {
                        name: builtin.name,
                        values,
                    },
                    span,
                )?;
            }
            return Ok(Value::Na);
        }
        let place = &mut frame.children[child as usize];
        if !matches!(place, Child::Builtin(_)) {
            *place = Child::Builtin(Box::default());
        }
        let Child::Builtin(state) = place else {
            return Ok(Value::Na);
        };
        let mut cx = Cx::new(self.env(), state);
        let args = Args {
            name: builtin.name,
            values,
        };
        let result = match action {
            // The run on the chart evaluates the same condition for its own bars.
            _ if builtin.name == "runtime.error" && is_secondary => Ok(Value::Na),
            Action::Pure(run) | Action::Series(run) => run(&mut cx, &args),
            Action::Object(run) => run(&mut self.objects, &mut cx, &args),
            Action::Average(run) => args
                .length(1)
                .map(|length| Value::num(run(&mut cx, args.num(0), length))),
            _ => Ok(Value::Na),
        };
        // A window with many values is as much work as many expressions.
        self.steps += cx.work;
        // The same is true for a long string.
        for value in values.iter().flatten().chain(&result) {
            self.steps += value.text_work();
        }
        match result {
            Ok(value) if value.is_too_long() => self.error(text_limit(), span),
            Ok(value) => Ok(value),
            Err(fault) => self.error(fault, span),
        }
    }

    /// Runs a method of a value whose type was not known before the run.
    #[inline(never)]
    fn method_call(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Value> {
        let CKind::Method {
            name,
            methods,
            child,
            args,
        } = &expr.kind
        else {
            return Ok(Value::Na);
        };
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            values.push(self.eval(frame, arg)?);
        }
        let family = match &values[0] {
            Value::Array(_) => "array",
            Value::Line(_) => "line",
            Value::Label(_) => "label",
            Value::Box(_) => "box",
            // A function of an object does nothing with `na`. An array function gives an error.
            Value::Na if methods.iter().any(|method| method.family != "array") => {
                return Ok(Value::Na);
            }
            Value::Na => "array",
            other => {
                let message = format!("{} has no methods", other.ty().with_article());
                return self.error(message, args[0].span);
            }
        };
        let Some(method) = methods.iter().find(|method| method.family == family) else {
            let found = values[0].ty().with_article();
            return self.error(format!("{found} has no method '{name}'"), args[0].span);
        };
        let builtin = method.builtin;
        let mut placed = vec![None; builtin.params.len().max(values.len())];
        for (value, position) in values.into_iter().zip(&method.positions) {
            // The first of two arguments for the same parameter wins, as in the check pass.
            placed[*position].get_or_insert(value);
        }
        self.builtin_call(frame, builtin, builtin.action, *child, &placed, expr.span)
    }

    fn args(
        &mut self,
        frame: &mut Frame,
        args: &'a [Option<CExpr>],
    ) -> EvalResult<Vec<Option<Value>>> {
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            values.push(match arg {
                Some(arg) => Some(self.eval(frame, arg)?),
                None => None,
            });
        }
        Ok(values)
    }

    /// Records the values of a plot function at this bar.
    #[inline(never)]
    fn output(
        &mut self,
        frame: &mut Frame,
        index: u32,
        args: &'a [Option<CExpr>],
    ) -> EvalResult<Value> {
        let values = self.args(frame, args)?;
        let kind = self.program.outputs[index as usize].kind;
        let color = self.colors[index as usize].and_then(|color| values[color].as_ref());
        let column = &mut self.columns[index as usize];
        if let Some(color) = color
            && !matches!(kind, OutputFn::Bar | OutputFn::Candle)
        {
            let bars = column.values.len();
            let colors = column.colors.get_or_insert_with(|| vec![None; bars]);
            colors[self.bar] = color.as_color();
        }
        let first = values[0].as_ref();
        Ok(match kind {
            OutputFn::Candle | OutputFn::Bar => {
                let info = &self.program.outputs[index as usize];
                let component = |name| {
                    let arg = info.param(name).and_then(|i| values[i].as_ref());
                    arg.map_or(Some(crate::builtins::color::DEFAULT), Value::as_color)
                };
                let prices =
                    std::array::from_fn(|i| values[i].as_ref().map_or(f64::NAN, Value::as_f64));
                let body = component("color");
                let (wick, border) = if kind == OutputFn::Bar {
                    (body, body)
                } else {
                    (component("wickcolor"), component("bordercolor"))
                };
                column.candles.resize(column.values.len(), None);
                column.candles[self.bar] = study_core::Candle::new(prices, body, wick, border);
                column.settings = values;
                Value::Na
            }
            OutputFn::Plot | OutputFn::Shape | OutputFn::Char | OutputFn::Hline => {
                column.values[self.bar] = first.map_or(f64::NAN, Value::as_f64);
                column.settings = values;
                if kind == OutputFn::Hline {
                    Value::Hline(index)
                } else {
                    Value::Plot(index)
                }
            }
            OutputFn::Fill | OutputFn::Background | OutputFn::BarColor => {
                column.settings = values;
                Value::Na
            }
        })
    }

    #[inline(never)]
    fn structure(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Flow> {
        match &expr.kind {
            CKind::If {
                branches,
                other,
                is_bool,
            } => {
                for (index, (cond, block)) in branches.iter().enumerate() {
                    if self.cond(frame, cond)? {
                        for (cond, block) in &branches[index + 1..] {
                            self.skip(frame, cond)?;
                            self.skip_block(frame, block)?;
                        }
                        if let Some(other) = other {
                            self.skip_block(frame, other)?;
                        }
                        return self.block(frame, block);
                    }
                    self.skip_block(frame, block)?;
                }
                match other {
                    Some(block) => self.block(frame, block),
                    None => Ok(Flow::Next(missing(*is_bool))),
                }
            }
            CKind::Switch {
                subject,
                arms,
                is_bool,
            } => {
                let subject = match subject {
                    Some(subject) => Some(self.eval(frame, subject)?),
                    None => None,
                };
                let mut default = None;
                for (index, (cond, block)) in arms.iter().enumerate() {
                    let Some(cond) = cond else {
                        default = Some(block);
                        continue;
                    };
                    let is_selected = match &subject {
                        None => self.cond(frame, cond)?,
                        Some(subject) => {
                            let value = self.eval(frame, cond)?;
                            match compare(BinOp::Eq, subject, &value) {
                                Some(is_equal) => is_equal,
                                None => return self.wrong_operands(cond.span).map(Flow::Next),
                            }
                        }
                    };
                    if is_selected {
                        for (cond, block) in &arms[index + 1..] {
                            if let Some(cond) = cond {
                                self.skip(frame, cond)?;
                            }
                            self.skip_block(frame, block)?;
                        }
                        if let Some(default) = default {
                            self.skip_block(frame, default)?;
                        }
                        return self.block(frame, block);
                    }
                    self.skip_block(frame, block)?;
                }
                match default {
                    Some(block) => self.block(frame, block),
                    None => Ok(Flow::Next(missing(*is_bool))),
                }
            }
            CKind::While {
                cond,
                body,
                is_bool,
            } => {
                let mut last = missing(*is_bool);
                while self.cond(frame, cond)? {
                    self.iterate(expr.span)?;
                    match self.block(frame, body)? {
                        Flow::Next(value) => last = value,
                        Flow::Break => break,
                        Flow::Continue => {}
                    }
                }
                Ok(Flow::Next(last))
            }
            CKind::For { .. } => self.for_loop(frame, expr),
            CKind::ForIn { .. } => self.for_in(frame, expr),
            _ => Ok(Flow::Next(Value::Na)),
        }
    }

    fn for_loop(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Flow> {
        let CKind::For {
            slot,
            from,
            to,
            by,
            body,
            is_bool,
        } = &expr.kind
        else {
            return Ok(Flow::Next(Value::Na));
        };
        let mut last = missing(*is_bool);
        let mut counter = self.eval(frame, from)?;
        let mut end = self.eval(frame, to)?;
        let mut step = Value::Int(1);
        if let Some(by) = by {
            step = self.eval(frame, by)?;
            if step.as_f64() == 0.0 {
                let message = "the step of a loop must not be 0";
                return self.error(message.to_string(), by.span);
            }
            // The sign has no effect, because the limits give the direction (reference manual of
            // version 5, entry "for").
            if step.as_f64() < 0.0 {
                step = self.unary(UnOp::Neg, &step, by.span)?;
            }
        }
        // The direction comes from the first values and does not change (user manual, page
        // "Loops", section "for loops").
        let is_up = counter.as_f64() <= end.as_f64();
        let op = if is_up { BinOp::Add } else { BinOp::Sub };
        loop {
            let (now, end_now) = (counter.as_f64(), end.as_f64());
            // A comparison with NaN is false, so a `na` limit gives no iteration.
            let is_inside = if is_up {
                now <= end_now
            } else {
                now >= end_now
            };
            if !is_inside || step.is_na() {
                break;
            }
            self.iterate(expr.span)?;
            self.set(frame, *slot, counter.clone(), expr.span)?;
            match self.block(frame, body)? {
                Flow::Next(value) => last = value,
                Flow::Break => break,
                Flow::Continue => {}
            }
            counter = arithmetic(op, &counter, &step).unwrap_or(Value::Na);
            // Version 6 calculates the limit again before each iteration (migration guide to
            // version 6, section "for loop boundaries").
            if self.program.version >= 6 {
                end = self.eval(frame, to)?;
            }
        }
        Ok(Flow::Next(last))
    }

    fn for_in(&mut self, frame: &mut Frame, expr: &'a CExpr) -> EvalResult<Flow> {
        let CKind::ForIn {
            index,
            item,
            iter,
            body,
            is_bool,
        } = &expr.kind
        else {
            return Ok(Flow::Next(Value::Na));
        };
        let array = match self.eval(frame, iter)? {
            Value::Array(array) => array,
            other => {
                let found = other.ty().with_article();
                let message =
                    format!("a 'for ... in' loop needs an array, but this value is {found}");
                return self.error(message, iter.span);
            }
        };
        let mut last = missing(*is_bool);
        for position in 0.. {
            // The body can change the size of the array, and the loop uses the new size (user
            // manual, page "Loops", section "for...in loops").
            let value = array.borrow().items().get(position).cloned();
            let Some(value) = value else {
                break;
            };
            self.iterate(expr.span)?;
            if let Some(index) = index {
                self.set(frame, *index, Value::Int(position as i64), expr.span)?;
            }
            self.set(frame, *item, value, expr.span)?;
            match self.block(frame, body)? {
                Flow::Next(value) => last = value,
                Flow::Break => break,
                Flow::Continue => {}
            }
        }
        Ok(Flow::Next(last))
    }
}
