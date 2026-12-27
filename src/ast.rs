//! The syntax tree. Each node has the span of its source text.

use std::ops::Range;

use study_core::{Color, Span};

/// The number of a call in the source. Each written call has its own number, and the calls in the
/// body of a function have numbers without a gap.
pub type CallSiteId = u32;

#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub version: u32,
    pub stmts: Vec<Stmt>,
    /// The count of calls in the script.
    pub sites: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclMode {
    /// The variable starts again on each bar.
    Plain,
    /// The variable keeps its value from bar to bar.
    Var,
    /// The variable also keeps its value between the updates of the live bar.
    Varip,
}

/// A type before a name, for example `series float`. The qualifier is not in the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeRef {
    pub path: Vec<Ident>,
    /// The types between `<` and `>`, for example `float` in `array<float>`.
    pub args: Vec<TypeRef>,
    /// True for `float[]`, and for a type with arguments such as `array<float>`.
    pub is_collection: bool,
    pub span: Span,
}

/// The statements of a local block or of a function body.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub ty: Option<TypeRef>,
    pub name: Ident,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    /// `x = 1`, `var float x = na`
    VarDecl {
        mode: DeclMode,
        ty: Option<TypeRef>,
        name: Ident,
        value: Expr,
        span: Span,
    },
    /// `[a, b] = f()`
    TupleDecl {
        names: Vec<Ident>,
        value: Expr,
        span: Span,
    },
    /// `x := 1`, or `x += 1` with an operator.
    Reassign {
        name: Ident,
        op: Option<BinOp>,
        value: Expr,
        span: Span,
    },
    /// `f(x, int n = 2) => x * n`
    FuncDef {
        name: Ident,
        params: Vec<Param>,
        body: Block,
        /// The numbers of the calls in the body.
        sites: Range<CallSiteId>,
        span: Span,
    },
    Expr(Expr),
    Break(Span),
    Continue(Span),
    /// A statement that this crate can read but not run, for example `type`.
    Unsupported {
        feature: &'static str,
        /// The name that the statement declares.
        name: Option<Ident>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Lit {
    Int(i64),
    Float(f64),
    Str(String),
    Color(Color),
    Bool(bool),
    Na,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Plus,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

/// An argument of a call. `name` is present for `title = "x"`.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub name: Option<Ident>,
    pub value: Expr,
}

/// One arm of a `switch`. The default arm has no condition.
#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub cond: Option<Expr>,
    pub body: Block,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Literal(Lit, Span),
    Name(Ident),
    /// `color.red`, `barstate.islast`
    Path(Vec<Ident>, Span),
    Unary {
        op: UnOp,
        rhs: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        span: Span,
    },
    Ternary {
        cond: Box<Expr>,
        then: Box<Expr>,
        other: Box<Expr>,
        span: Span,
    },
    /// `x[1]`
    History {
        base: Box<Expr>,
        offset: Box<Expr>,
        span: Span,
    },
    /// `ta.sma(close, 14)`. The callee of `x.push(1)` is `[x, push]`, and the check pass finds out
    /// that `x` is a variable.
    Call {
        callee: Vec<Ident>,
        /// The type in `array.new<float>(0)`.
        type_args: Vec<TypeRef>,
        args: Vec<Arg>,
        site: CallSiteId,
        span: Span,
    },
    /// A method call after an expression, for example `f(x).get(0)`.
    MethodCall {
        recv: Box<Expr>,
        name: Ident,
        args: Vec<Arg>,
        site: CallSiteId,
        span: Span,
    },
    Tuple(Vec<Expr>, Span),
    /// `if`, with one branch for each `else if`.
    If {
        branches: Vec<(Expr, Block)>,
        other: Option<Block>,
        span: Span,
    },
    For {
        var: Ident,
        from: Box<Expr>,
        to: Box<Expr>,
        by: Option<Box<Expr>>,
        body: Block,
        span: Span,
    },
    /// `for x in a`, or `for [i, x] in a` with an index.
    ForIn {
        index: Option<Ident>,
        item: Ident,
        iter: Box<Expr>,
        body: Block,
        span: Span,
    },
    While {
        cond: Box<Expr>,
        body: Block,
        span: Span,
    },
    Switch {
        subject: Option<Box<Expr>>,
        arms: Vec<Arm>,
        span: Span,
    },
    /// An expression that this crate can read but not run, for example a field of an
    /// object.
    Unsupported {
        feature: &'static str,
        /// The expression before the dot.
        base: Box<Expr>,
        span: Span,
    },
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Self::Name(name) => name.span,
            Self::Literal(_, span)
            | Self::Path(_, span)
            | Self::Tuple(_, span)
            | Self::Unary { span, .. }
            | Self::Binary { span, .. }
            | Self::Ternary { span, .. }
            | Self::History { span, .. }
            | Self::Call { span, .. }
            | Self::MethodCall { span, .. }
            | Self::If { span, .. }
            | Self::For { span, .. }
            | Self::ForIn { span, .. }
            | Self::While { span, .. }
            | Self::Switch { span, .. }
            | Self::Unsupported { span, .. } => *span,
        }
    }
}
