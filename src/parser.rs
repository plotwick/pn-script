//! The parser: recursive descent, with precedence climbing for the binary operators.
//!
//! The parser never fails. After an error it records one diagnostic, skips to the next line of the
//! same block, and continues there.
//!
//! The parser also reads the syntax of features that this crate cannot run, for example `type` and
//! `import`. Such a script thus gives an `Unsupported` diagnostic and no syntax error.

use study_core::{Diagnostic, DiagnosticCode, LineIndex, Span};

use crate::ast::*;
use crate::lexer::{lex, version};
use crate::token::{Keyword, Op, Token, TokenKind};

/// The limit for blocks and expressions inside each other. It protects the stack.
const MAX_NESTING: usize = 64;

/// The limit for operators in one statement. A chain of operators makes a deep tree, and code
/// that walks the tree (also its drop code) recurses.
const MAX_OPERATORS: usize = 1_000;

/// The versions of Pine Script that this crate can run.
const VERSIONS: std::ops::RangeInclusive<u32> = 5..=6;

pub(crate) const OBJECT_FIELD: &str = "a field of an object";

/// Parses a script. The diagnostics include those of the lexer and are in source order.
///
/// A script for a different version of Pine Script gives one `Unsupported` diagnostic and no
/// statements.
pub fn parse(source: &str) -> (Script, Vec<Diagnostic>) {
    let lines = LineIndex::new(source);
    let version = version(source);
    let version = match version {
        Some(version) if VERSIONS.contains(&version) => version,
        _ => {
            let message = match version {
                Some(version) => format!("Pine Script version {version} is not supported"),
                None => "a script with no //@version line is not supported".to_string(),
            };
            let code = DiagnosticCode::Unsupported;
            let error = Diagnostic::error(code, message, Span::new(0, 0), source, &lines);
            let script = Script {
                version: version.unwrap_or(0),
                stmts: Vec::new(),
                sites: 0,
            };
            return (script, vec![error]);
        }
    };
    let (mut tokens, mut diagnostics) = lex(source);
    tokens.retain(|token| token.kind != TokenKind::Comment);
    let mut parser = Parser {
        source,
        lines,
        tokens,
        pos: 0,
        lexer_errors: diagnostics.iter().map(|d| d.span.start).collect(),
        diagnostics: Vec::new(),
        statement: 0,
        nesting: 0,
        operators: 0,
        sites: 0,
    };
    let stmts = parser.statements();
    let sites = parser.sites;
    diagnostics.append(&mut parser.diagnostics);
    diagnostics.sort_by_key(|d| d.span.start);
    let script = Script {
        version,
        stmts,
        sites,
    };
    (script, diagnostics)
}

/// A rule stopped. The diagnostic is already in the list.
struct Failed;

type PResult<T> = Result<T, Failed>;

struct Parser<'a> {
    source: &'a str,
    lines: LineIndex,
    /// Never empty. The last token is `Eof`.
    tokens: Vec<Token>,
    pos: usize,
    /// The byte offset of each lexer diagnostic, in ascending order.
    lexer_errors: Vec<u32>,
    diagnostics: Vec<Diagnostic>,
    /// The byte offset of the current statement.
    statement: u32,
    nesting: usize,
    /// Operators in the current statement.
    operators: usize,
    /// The number of the next call.
    sites: CallSiteId,
}

/// Token cursor.
impl Parser<'_> {
    fn peek(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn peek_at(&self, pos: usize) -> &TokenKind {
        &self.tokens[pos.min(self.tokens.len() - 1)].kind
    }

    /// Consumes one token. `Eof` is never consumed.
    fn bump(&mut self) {
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
    }

    fn at_keyword(&self, keyword: Keyword) -> bool {
        *self.peek() == TokenKind::Keyword(keyword)
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        let found = self.peek() == kind;
        if found {
            self.bump();
        }
        found
    }

    fn eat_keyword(&mut self, keyword: Keyword) -> bool {
        self.eat(&TokenKind::Keyword(keyword))
    }

    fn expect(&mut self, kind: &TokenKind, text: &str) -> PResult<()> {
        if self.eat(kind) {
            Ok(())
        } else {
            Err(self.expected(text))
        }
    }

    /// The byte offset of the next token.
    fn start(&self) -> u32 {
        self.tokens[self.pos].span.start
    }

    /// The span from `start` to the end of the last consumed token.
    fn span_from(&self, start: u32) -> Span {
        let end = match self.pos {
            0 => start,
            pos => self.tokens[pos - 1].span.end,
        };
        Span::new(start, end.max(start))
    }

    /// The name at a position, or `None` if the token is not a name.
    fn name_at(&self, pos: usize) -> Option<Ident> {
        let token = &self.tokens[pos.min(self.tokens.len() - 1)];
        let name = match &token.kind {
            TokenKind::Ident(name) => name.clone(),
            TokenKind::Keyword(word) if word.can_be_name() => word.as_str().to_string(),
            _ => return None,
        };
        Some(Ident {
            name,
            span: token.span,
        })
    }

    fn name(&mut self) -> PResult<Ident> {
        match self.name_at(self.pos) {
            Some(name) => {
                self.bump();
                Ok(name)
            }
            None => Err(self.expected("a name")),
        }
    }

    /// Runs `rule` one nesting level deeper.
    fn nested<T>(&mut self, rule: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        if self.nesting == MAX_NESTING {
            return Err(self.fail(format!("more than {MAX_NESTING} levels of nesting")));
        }
        self.nesting += 1;
        let result = rule(self);
        self.nesting -= 1;
        result
    }

    fn count_operator(&mut self) -> PResult<()> {
        self.operators += 1;
        if self.operators > MAX_OPERATORS {
            let message = format!("more than {MAX_OPERATORS} operators in one statement");
            return Err(self.fail(message));
        }
        Ok(())
    }
}

/// Errors and recovery.
impl Parser<'_> {
    /// Reports an error at the next token. A statement with a lexer error gets no second report.
    fn fail(&mut self, message: String) -> Failed {
        let span = self.tokens[self.pos].span;
        let first = self
            .lexer_errors
            .partition_point(|&error| error < self.statement);
        let has_lexer_error = self
            .lexer_errors
            .get(first)
            .is_some_and(|&error| error <= span.start);
        if !has_lexer_error {
            let code = DiagnosticCode::Syntax;
            let error = Diagnostic::error(code, message, span, self.source, &self.lines);
            self.diagnostics.push(error);
        }
        Failed
    }

    fn expected(&mut self, what: &str) -> Failed {
        let token = &self.tokens[self.pos];
        let found = match token.kind {
            TokenKind::Eof => "the end of the script".to_string(),
            TokenKind::Newline => "the end of the line".to_string(),
            TokenKind::Indent => "an indented line".to_string(),
            TokenKind::Dedent => "the end of the block".to_string(),
            TokenKind::Str(_) => "a string".to_string(),
            _ => format!("'{}'", token.span.text(self.source)),
        };
        self.fail(format!("expected {what} but found {found}"))
    }

    /// Skips to the next line of the current block. A block below the bad line goes away too, and
    /// also the `else` parts after it.
    fn recover(&mut self) {
        loop {
            self.skip_line();
            if !self.at_keyword(Keyword::Else) {
                return;
            }
        }
    }

    fn skip_line(&mut self) {
        let mut depth = 0;
        loop {
            match self.peek() {
                TokenKind::Eof => return,
                TokenKind::Indent => depth += 1,
                TokenKind::Dedent if depth == 0 => return,
                TokenKind::Dedent => {
                    depth -= 1;
                    if depth == 0 {
                        self.bump();
                        return;
                    }
                }
                TokenKind::Newline if depth == 0 => {
                    self.bump();
                    if *self.peek() != TokenKind::Indent {
                        return;
                    }
                    continue;
                }
                _ => {}
            }
            self.bump();
        }
    }
}

/// Statements.
impl Parser<'_> {
    /// Parses lines up to the end of the block or of the script.
    fn statements(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        loop {
            match self.peek() {
                TokenKind::Eof | TokenKind::Dedent => return stmts,
                TokenKind::Newline => self.bump(),
                _ => {
                    if self.line(&mut stmts).is_err() {
                        self.recover();
                    }
                }
            }
        }
    }

    /// Parses one line. A comma separates the statements of a line.
    fn line(&mut self, stmts: &mut Vec<Stmt>) -> PResult<()> {
        loop {
            self.statement = self.start();
            self.operators = 0;
            let stmt = self.stmt()?;
            stmts.push(stmt);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        // The statement ends with a block, and the block consumed the end of the line.
        if self.pos > 0 && self.tokens[self.pos - 1].kind == TokenKind::Dedent {
            return Ok(());
        }
        match self.peek() {
            TokenKind::Newline => {
                self.bump();
                Ok(())
            }
            TokenKind::Eof | TokenKind::Dedent => Ok(()),
            _ => Err(self.expected("the end of the line")),
        }
    }

    fn stmt(&mut self) -> PResult<Stmt> {
        let start = self.start();
        if let Some(stmt) = self.unsupported_stmt()? {
            return Ok(stmt);
        }
        match self.peek() {
            TokenKind::Keyword(Keyword::Break) => {
                self.bump();
                return Ok(Stmt::Break(self.span_from(start)));
            }
            TokenKind::Keyword(Keyword::Continue) => {
                self.bump();
                return Ok(Stmt::Continue(self.span_from(start)));
            }
            TokenKind::LBracket if self.is_tuple_decl() => return self.tuple_decl(),
            _ => {}
        }
        if self.is_function(self.pos) {
            return self.function();
        }
        let mode = if self.eat_keyword(Keyword::Var) {
            DeclMode::Var
        } else if self.eat_keyword(Keyword::Varip) {
            DeclMode::Varip
        } else {
            DeclMode::Plain
        };
        if let Some((ty, name)) = self.type_and_name(&TokenKind::Assign) {
            return self.declaration(start, mode, ty, name);
        }
        if mode != DeclMode::Plain {
            self.name()?;
            return Err(self.expected("'='"));
        }
        self.assignment_or_expr(start)
    }

    fn declaration(
        &mut self,
        start: u32,
        mode: DeclMode,
        ty: Option<TypeRef>,
        name: Ident,
    ) -> PResult<Stmt> {
        self.expect(&TokenKind::Assign, "'='")?;
        let value = self.value()?;
        Ok(Stmt::VarDecl {
            mode,
            ty,
            name,
            value,
            span: self.span_from(start),
        })
    }

    fn assignment_or_expr(&mut self, start: u32) -> PResult<Stmt> {
        let value = self.value()?;
        let op = match self.peek() {
            TokenKind::Reassign => None,
            TokenKind::CompoundAssign(op) => Some(binary(*op)),
            _ => return Ok(Stmt::Expr(value)),
        };
        let name = match value {
            Expr::Name(name) => name,
            // A write to a field of an object.
            Expr::Path(..) | Expr::Unsupported { .. } => {
                self.bump();
                self.value()?;
                return Ok(Stmt::Expr(Expr::Unsupported {
                    feature: OBJECT_FIELD,
                    span: value.span(),
                    base: Box::new(value),
                }));
            }
            _ => return Err(self.expected("the end of the line")),
        };
        self.bump();
        let value = self.value()?;
        Ok(Stmt::Reassign {
            name,
            op,
            value,
            span: self.span_from(start),
        })
    }

    /// Finds the position after the bracket that closes the one at `pos`.
    fn after_bracket(&self, pos: usize) -> Option<usize> {
        let mut depth = 0;
        for (index, token) in self.tokens.iter().enumerate().skip(pos) {
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBracket => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(index + 1);
                    }
                }
                TokenKind::Newline | TokenKind::Eof => return None,
                _ => {}
            }
        }
        None
    }

    fn is_tuple_decl(&self) -> bool {
        let end = self.after_bracket(self.pos);
        end.is_some_and(|end| *self.peek_at(end) == TokenKind::Assign)
    }

    fn tuple_decl(&mut self) -> PResult<Stmt> {
        let start = self.start();
        self.bump();
        let mut names = vec![self.name()?];
        while self.eat(&TokenKind::Comma) {
            names.push(self.name()?);
        }
        self.expect(&TokenKind::RBracket, "',' or ']'")?;
        self.expect(&TokenKind::Assign, "'='")?;
        let value = self.value()?;
        Ok(Stmt::TupleDecl {
            names,
            value,
            span: self.span_from(start),
        })
    }

    /// True for `name(...) =>`.
    fn is_function(&self, pos: usize) -> bool {
        if self.name_at(pos).is_none() || *self.peek_at(pos + 1) != TokenKind::LParen {
            return false;
        }
        let end = self.after_bracket(pos + 1);
        end.is_some_and(|end| *self.peek_at(end) == TokenKind::Arrow)
    }

    fn function(&mut self) -> PResult<Stmt> {
        let start = self.start();
        let name = self.name()?;
        let first_site = self.sites;
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        while *self.peek() != TokenKind::RParen {
            params.push(self.param()?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "',' or ')'")?;
        self.expect(&TokenKind::Arrow, "'=>'")?;
        let body = self.body()?;
        Ok(Stmt::FuncDef {
            name,
            params,
            body,
            sites: first_site..self.sites,
            span: self.span_from(start),
        })
    }

    fn param(&mut self) -> PResult<Param> {
        let ends = [TokenKind::Assign, TokenKind::Comma, TokenKind::RParen];
        let found = ends.iter().find_map(|end| self.type_and_name(end));
        let Some((ty, name)) = found else {
            self.name()?;
            return Err(self.expected("',' or ')'"));
        };
        let default = if self.eat(&TokenKind::Assign) {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(Param { ty, name, default })
    }

    /// Reads the body of a function or of a `switch` arm: statements on one line, or a block.
    fn body(&mut self) -> PResult<Block> {
        if *self.peek() == TokenKind::Newline {
            return self.block();
        }
        let start = self.start();
        self.nested(|parser| {
            let mut stmts = Vec::new();
            loop {
                stmts.push(parser.stmt()?);
                if !parser.eat(&TokenKind::Comma) {
                    break;
                }
            }
            Ok(Block {
                stmts,
                span: parser.span_from(start),
            })
        })
    }

    /// Consumes the end of a line and the start of a block.
    fn start_block(&mut self) -> PResult<()> {
        self.bump();
        if self.eat(&TokenKind::Indent) {
            return Ok(());
        }
        let failed = self.expected("an indented block");
        // The next line is a correct statement, so the recovery must not skip it.
        self.pos -= 1;
        Err(failed)
    }

    /// Reads an indented block after the end of a line.
    fn block(&mut self) -> PResult<Block> {
        if *self.peek() != TokenKind::Newline {
            return Err(self.expected("the end of the line"));
        }
        self.start_block()?;
        let start = self.start();
        self.nested(|parser| {
            let outer = (parser.statement, parser.operators);
            let stmts = parser.statements();
            (parser.statement, parser.operators) = outer;
            let span = parser.span_from(start);
            // `statements` stops only at `Dedent` or at the end of the script.
            parser.eat(&TokenKind::Dedent);
            Ok(Block { stmts, span })
        })
    }
}

/// True for a word that can come before the type in a declaration.
pub(crate) fn is_qualifier(name: &str) -> bool {
    matches!(name, "const" | "input" | "simple" | "series")
}

/// Types, and statements that this crate cannot run.
impl Parser<'_> {
    /// Reads `[type] name` if `end` is directly after it. If not, the position does not change.
    fn type_and_name(&mut self, end: &TokenKind) -> Option<(Option<TypeRef>, Ident)> {
        let first = self.pos;
        if self.peek_at(first + 1) == end {
            let name = self.name_at(first)?;
            self.pos += 1;
            return Some((None, name));
        }
        let mut pos = first;
        let first_name = self.name_at(pos);
        if first_name.is_some_and(|name| is_qualifier(&name.name))
            && self.name_at(pos + 1).is_some()
            && *self.peek_at(pos + 1) != TokenKind::Dot
        {
            pos += 1;
        }
        let (ty, after) = if self.peek_at(pos + 1) == end {
            (None, pos)
        } else {
            let (ty, after) = self.type_at(pos, 0)?;
            (Some(ty), after)
        };
        let name = self.name_at(after)?;
        if self.peek_at(after + 1) != end {
            return None;
        }
        self.pos = after + 1;
        Some((ty, name))
    }

    /// Reads a type at a position. Gives the position after it.
    fn type_at(&self, first: usize, depth: usize) -> Option<(TypeRef, usize)> {
        let mut path = vec![self.name_at(first)?];
        let mut pos = first + 1;
        while *self.peek_at(pos) == TokenKind::Dot {
            path.push(self.name_at(pos + 1)?);
            pos += 2;
        }
        let mut is_collection = false;
        let mut args = Vec::new();
        if *self.peek_at(pos) == TokenKind::Op(Op::Lt) {
            (args, pos) = self.type_arguments(pos, depth)?;
            is_collection = true;
        } else if *self.peek_at(pos) == TokenKind::LBracket
            && *self.peek_at(pos + 1) == TokenKind::RBracket
        {
            pos += 2;
            is_collection = true;
        }
        let span = Span::new(path[0].span.start, self.tokens[pos - 1].span.end);
        let ty = TypeRef {
            path,
            args,
            is_collection,
            span,
        };
        Some((ty, pos))
    }

    /// Reads `<float>` or `<string, float>`. Gives the types and the position after them.
    fn type_arguments(&self, first: usize, depth: usize) -> Option<(Vec<TypeRef>, usize)> {
        if depth == MAX_NESTING {
            return None;
        }
        let mut pos = first;
        let mut types = Vec::new();
        loop {
            let (ty, after) = self.type_at(pos + 1, depth + 1)?;
            types.push(ty);
            pos = after;
            match self.peek_at(pos) {
                TokenKind::Comma => {}
                TokenKind::Op(Op::Gt) => return Some((types, pos + 1)),
                _ => return None,
            }
        }
    }

    /// Reads a statement that starts with `import`, `export`, `method`, `type`, or `enum`. These
    /// words can also be names, so the next token decides.
    fn unsupported_stmt(&mut self) -> PResult<Option<Stmt>> {
        let start = self.start();
        let TokenKind::Keyword(word) = *self.peek() else {
            return Ok(None);
        };
        let next = self.name_at(self.pos + 1);
        // `type x = 1` does not exist, so a name with a line end after it starts a definition.
        let starts_block = next.is_some() && *self.peek_at(self.pos + 2) == TokenKind::Newline;
        match word {
            Keyword::Import if next.is_some() => {
                let mut name = None;
                while !matches!(
                    self.peek(),
                    TokenKind::Newline | TokenKind::Comma | TokenKind::Eof
                ) {
                    // The name is the last one: the alias, or the name of the library.
                    name = self.name_at(self.pos).or(name);
                    self.bump();
                }
                Ok(Some(self.unsupported("import", name, start)))
            }
            Keyword::Type | Keyword::Enum if starts_block => {
                self.bump();
                let name = self.name()?;
                self.skip_block()?;
                Ok(Some(self.unsupported(word.as_str(), Some(name), start)))
            }
            Keyword::Method if self.is_function(self.pos + 1) => {
                self.bump();
                let name = self.name_at(self.pos);
                self.function()?;
                Ok(Some(self.unsupported("method", name, start)))
            }
            Keyword::Export if next.is_some() || self.keyword_after_export() => {
                self.bump();
                // Without a limit, a long list of `export` words overflows the stack.
                let name = match self.nested(Self::stmt)? {
                    Stmt::FuncDef { name, .. } | Stmt::VarDecl { name, .. } => Some(name),
                    Stmt::Unsupported { name, .. } => name,
                    _ => None,
                };
                Ok(Some(self.unsupported("export", name, start)))
            }
            _ => Ok(None),
        }
    }

    fn keyword_after_export(&self) -> bool {
        matches!(self.peek_at(self.pos + 1), TokenKind::Keyword(_))
    }

    fn unsupported(&self, feature: &'static str, name: Option<Ident>, start: u32) -> Stmt {
        // Only the first word, because the span is the position of the diagnostic.
        let first = self.tokens.partition_point(|t| t.span.start < start);
        Stmt::Unsupported {
            feature,
            name,
            span: self.tokens[first].span,
        }
    }

    /// Skips the block of a `type` or of an `enum`.
    fn skip_block(&mut self) -> PResult<()> {
        self.start_block()?;
        let mut depth = 1;
        while depth > 0 && *self.peek() != TokenKind::Eof {
            match self.peek() {
                TokenKind::Indent => depth += 1,
                TokenKind::Dedent => depth -= 1,
                _ => {}
            }
            self.bump();
        }
        Ok(())
    }
}

/// Expressions.
impl Parser<'_> {
    /// Reads the right side of an assignment, or a full statement: an expression or a structure.
    fn value(&mut self) -> PResult<Expr> {
        match self.peek() {
            TokenKind::Keyword(Keyword::If) => self.if_expr(),
            TokenKind::Keyword(Keyword::For) => self.for_expr(),
            TokenKind::Keyword(Keyword::While) => self.while_expr(),
            TokenKind::Keyword(Keyword::Switch) => self.switch_expr(),
            _ => self.expr(),
        }
    }

    fn if_expr(&mut self) -> PResult<Expr> {
        let start = self.start();
        let mut branches = Vec::new();
        let mut other = None;
        loop {
            self.bump();
            let cond = self.expr()?;
            branches.push((cond, self.block()?));
            if !self.eat_keyword(Keyword::Else) {
                break;
            }
            if !self.at_keyword(Keyword::If) {
                other = Some(self.block()?);
                break;
            }
        }
        Ok(Expr::If {
            branches,
            other,
            span: self.span_from(start),
        })
    }

    fn for_expr(&mut self) -> PResult<Expr> {
        let start = self.start();
        self.bump();
        let is_tuple = *self.peek() == TokenKind::LBracket;
        if is_tuple || *self.peek_at(self.pos + 1) == TokenKind::Keyword(Keyword::In) {
            return self.for_in(start);
        }
        // The counter can have a type.
        let Some((_, var)) = self.type_and_name(&TokenKind::Assign) else {
            self.name()?;
            return Err(self.expected("'=' or 'in'"));
        };
        self.expect(&TokenKind::Assign, "'='")?;
        let from = self.expr()?;
        self.expect(&TokenKind::Keyword(Keyword::To), "'to'")?;
        let to = self.expr()?;
        let by = if self.eat_keyword(Keyword::By) {
            Some(Box::new(self.expr()?))
        } else {
            None
        };
        let body = self.block()?;
        Ok(Expr::For {
            var,
            from: Box::new(from),
            to: Box::new(to),
            by,
            body,
            span: self.span_from(start),
        })
    }

    /// Reads the part of `for x in a` or of `for [i, x] in a` after the `for`.
    fn for_in(&mut self, start: u32) -> PResult<Expr> {
        let (index, item) = if self.eat(&TokenKind::LBracket) {
            let index = self.name()?;
            self.expect(&TokenKind::Comma, "','")?;
            let item = self.name()?;
            self.expect(&TokenKind::RBracket, "']'")?;
            (Some(index), item)
        } else {
            (None, self.name()?)
        };
        self.expect(&TokenKind::Keyword(Keyword::In), "'in'")?;
        let iter = Box::new(self.expr()?);
        let body = self.block()?;
        Ok(Expr::ForIn {
            index,
            item,
            iter,
            body,
            span: self.span_from(start),
        })
    }

    fn while_expr(&mut self) -> PResult<Expr> {
        let start = self.start();
        self.bump();
        let cond = Box::new(self.expr()?);
        let body = self.block()?;
        Ok(Expr::While {
            cond,
            body,
            span: self.span_from(start),
        })
    }

    fn switch_expr(&mut self) -> PResult<Expr> {
        let start = self.start();
        self.bump();
        let subject = if *self.peek() == TokenKind::Newline {
            None
        } else {
            Some(Box::new(self.expr()?))
        };
        if *self.peek() != TokenKind::Newline {
            return Err(self.expected("the end of the line"));
        }
        self.start_block()?;
        let arms = self.nested(|parser| Ok(parser.arms()))?;
        Ok(Expr::Switch {
            subject,
            arms,
            span: self.span_from(start),
        })
    }

    /// Reads the arms of a `switch` and the end of its block.
    fn arms(&mut self) -> Vec<Arm> {
        let outer = (self.statement, self.operators);
        let mut arms = Vec::new();
        loop {
            if self.eat(&TokenKind::Dedent) || *self.peek() == TokenKind::Eof {
                (self.statement, self.operators) = outer;
                return arms;
            }
            if self.eat(&TokenKind::Newline) {
                continue;
            }
            self.statement = self.start();
            self.operators = 0;
            match self.arm() {
                Ok(arm) => arms.push(arm),
                Err(Failed) => self.recover(),
            }
        }
    }

    fn arm(&mut self) -> PResult<Arm> {
        let cond = if *self.peek() == TokenKind::Arrow {
            None
        } else {
            Some(self.expr()?)
        };
        self.expect(&TokenKind::Arrow, "'=>'")?;
        let body = self.body()?;
        let ended = self.tokens[self.pos - 1].kind == TokenKind::Dedent
            || matches!(
                self.peek(),
                TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
            );
        if !ended {
            return Err(self.expected("the end of the line"));
        }
        Ok(Arm { cond, body })
    }

    fn expr(&mut self) -> PResult<Expr> {
        self.nested(Self::ternary)
    }

    /// Reads `a ? b : c`. A chain in the last part is a loop here, so it does not use the stack.
    fn ternary(&mut self) -> PResult<Expr> {
        let mut parts = Vec::new();
        let mut last = self.binary(0)?;
        while self.eat(&TokenKind::Question) {
            self.count_operator()?;
            let then = self.expr()?;
            self.expect(&TokenKind::Colon, "':'")?;
            parts.push((last, then));
            last = self.binary(0)?;
        }
        while let Some((cond, then)) = parts.pop() {
            last = Expr::Ternary {
                span: Span::new(cond.span().start, last.span().end),
                cond: Box::new(cond),
                then: Box::new(then),
                other: Box::new(last),
            };
        }
        Ok(last)
    }

    /// Reads binary operators that bind at least as strong as `min`.
    ///
    /// The levels come from the user manual, page "Operators", section "Operator precedence".
    fn binary(&mut self, min: u8) -> PResult<Expr> {
        let mut lhs = self.unary()?;
        while let Some((op, level)) = self.binary_operator().filter(|(_, level)| *level >= min) {
            self.count_operator()?;
            self.bump();
            let rhs = self.binary(level + 1)?;
            lhs = Expr::Binary {
                op,
                span: Span::new(lhs.span().start, rhs.span().end),
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn binary_operator(&self) -> Option<(BinOp, u8)> {
        let op = match self.peek() {
            TokenKind::Keyword(Keyword::Or) => BinOp::Or,
            TokenKind::Keyword(Keyword::And) => BinOp::And,
            TokenKind::Op(op) => binary(*op),
            _ => return None,
        };
        let level = match op {
            BinOp::Or => 1,
            BinOp::And => 2,
            BinOp::Eq | BinOp::Ne => 3,
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 4,
            BinOp::Add | BinOp::Sub => 5,
            BinOp::Mul | BinOp::Div | BinOp::Rem => 6,
        };
        Some((op, level))
    }

    /// Reads the unary operators. They bind stronger than each binary operator, also `not`.
    fn unary(&mut self) -> PResult<Expr> {
        let start = self.start();
        let op = match self.peek() {
            TokenKind::Keyword(Keyword::Not) => UnOp::Not,
            TokenKind::Op(Op::Minus) => UnOp::Neg,
            TokenKind::Op(Op::Plus) => UnOp::Plus,
            _ => return self.postfix(),
        };
        self.bump();
        let rhs = Box::new(self.nested(Self::unary)?);
        Ok(Expr::Unary {
            op,
            rhs,
            span: self.span_from(start),
        })
    }

    fn postfix(&mut self) -> PResult<Expr> {
        let start = self.start();
        let mut expr = self.primary()?;
        loop {
            match self.peek() {
                TokenKind::LBracket => {
                    self.count_operator()?;
                    self.bump();
                    let offset = Box::new(self.expr()?);
                    self.expect(&TokenKind::RBracket, "']'")?;
                    expr = Expr::History {
                        base: Box::new(expr),
                        offset,
                        span: self.span_from(start),
                    };
                }
                // A name after a call or after a bracket is a method or a field.
                TokenKind::Dot => {
                    self.count_operator()?;
                    self.bump();
                    let name = self.name()?;
                    let base = Box::new(expr);
                    expr = if *self.peek() == TokenKind::LParen {
                        let (site, args) = self.call_arguments()?;
                        Expr::MethodCall {
                            recv: base,
                            name,
                            args,
                            site,
                            span: self.span_from(start),
                        }
                    } else {
                        Expr::Unsupported {
                            feature: OBJECT_FIELD,
                            base,
                            span: self.span_from(start),
                        }
                    };
                }
                _ => return Ok(expr),
            }
        }
    }

    fn primary(&mut self) -> PResult<Expr> {
        let start = self.start();
        let literal = match self.peek() {
            TokenKind::Int(value) => Some(Lit::Int(*value)),
            TokenKind::Float(value) => Some(Lit::Float(*value)),
            TokenKind::Str(text) => Some(Lit::Str(text.clone())),
            TokenKind::ColorLit(color) => Some(Lit::Color(*color)),
            TokenKind::Keyword(Keyword::True) => Some(Lit::Bool(true)),
            TokenKind::Keyword(Keyword::False) => Some(Lit::Bool(false)),
            TokenKind::Keyword(Keyword::Na) => Some(Lit::Na),
            _ => None,
        };
        if let Some(literal) = literal {
            self.bump();
            let span = self.span_from(start);
            // `na` is a value and also a function.
            if literal == Lit::Na && *self.peek() == TokenKind::LParen {
                let name = "na".to_string();
                return self.call(vec![Ident { name, span }], Vec::new(), start);
            }
            return Ok(Expr::Literal(literal, span));
        }
        match self.peek() {
            TokenKind::LParen => {
                self.bump();
                let expr = self.expr()?;
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(expr)
            }
            TokenKind::LBracket => {
                self.bump();
                let mut items = Vec::new();
                while *self.peek() != TokenKind::RBracket {
                    items.push(self.expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBracket, "',' or ']'")?;
                Ok(Expr::Tuple(items, self.span_from(start)))
            }
            _ => self.path(),
        }
    }

    /// Reads a name, a name with dots, or a call.
    fn path(&mut self) -> PResult<Expr> {
        let start = self.start();
        let Some(first) = self.name_at(self.pos) else {
            return Err(self.expected("an expression"));
        };
        self.bump();
        let mut path = vec![first];
        while self.eat(&TokenKind::Dot) {
            path.push(self.name()?);
        }
        // `array.new<float>(0)`
        let mut type_args = Vec::new();
        if *self.peek() == TokenKind::Op(Op::Lt)
            && let Some((types, after)) = self.type_arguments(self.pos, 0)
            && *self.peek_at(after) == TokenKind::LParen
        {
            self.pos = after;
            type_args = types;
        }
        if *self.peek() == TokenKind::LParen {
            return self.call(path, type_args, start);
        }
        if path.len() == 1 {
            return Ok(Expr::Name(path.remove(0)));
        }
        Ok(Expr::Path(path, self.span_from(start)))
    }

    fn call(&mut self, callee: Vec<Ident>, type_args: Vec<TypeRef>, start: u32) -> PResult<Expr> {
        let (site, args) = self.call_arguments()?;
        Ok(Expr::Call {
            callee,
            type_args,
            args,
            site,
            span: self.span_from(start),
        })
    }

    /// Gives the call its number, and reads its arguments.
    fn call_arguments(&mut self) -> PResult<(CallSiteId, Vec<Arg>)> {
        let site = self.sites;
        self.sites += 1;
        Ok((site, self.arguments()?))
    }

    fn arguments(&mut self) -> PResult<Vec<Arg>> {
        self.expect(&TokenKind::LParen, "'('")?;
        let mut args = Vec::new();
        while *self.peek() != TokenKind::RParen {
            let mut name = None;
            if *self.peek_at(self.pos + 1) == TokenKind::Assign {
                name = Some(self.name()?);
                self.bump();
            }
            let value = self.expr()?;
            args.push(Arg { name, value });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "',' or ')'")?;
        Ok(args)
    }
}

fn binary(op: Op) -> BinOp {
    match op {
        Op::Plus => BinOp::Add,
        Op::Minus => BinOp::Sub,
        Op::Star => BinOp::Mul,
        Op::Slash => BinOp::Div,
        Op::Percent => BinOp::Rem,
        Op::EqEq => BinOp::Eq,
        Op::Ne => BinOp::Ne,
        Op::Lt => BinOp::Lt,
        Op::Le => BinOp::Le,
        Op::Gt => BinOp::Gt,
        Op::Ge => BinOp::Ge,
    }
}
