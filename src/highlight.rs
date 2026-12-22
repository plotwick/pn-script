//! The color classes of a script for the editor.

use barscope_core::{HighlightClass, HighlightSpan, Span};

use crate::builtins::{is_namespace, vars};
use crate::check::is_type_name;
use crate::lexer::lex;
use crate::parser::is_qualifier;
use crate::token::{Keyword, Op, Token, TokenKind};

/// The longest list of types that the search for its end reads. Without a limit, a text with many
/// `<` is slow.
const MAX_TYPE_TOKENS: usize = 64;

/// Gives a class to each part of a script that has one.
///
/// The spans are in source order. They do not overlap, and they start and end between characters.
/// White space, punctuation, and characters that are not part of the language have no span. A script
/// with errors gives spans too.
pub fn highlight(source: &str) -> Vec<HighlightSpan> {
    let (tokens, _) = lex(source);
    // A comment can be between two parts of an expression.
    let (comments, tokens): (Vec<Token>, Vec<Token>) = tokens
        .into_iter()
        .partition(|token| token.kind == TokenKind::Comment);
    let mut painter = Painter {
        tokens,
        types_end: 0,
        spans: Vec::new(),
    };
    for comment in comments {
        painter.add(comment.span, HighlightClass::Comment);
    }
    painter.run();
    painter.spans.sort_by_key(|span| span.span.start);
    painter.spans
}

struct Painter {
    /// All tokens but the comments. The last one is always `Eof`.
    tokens: Vec<Token>,
    /// The index after the last list of types, for example after `<float>`.
    types_end: usize,
    spans: Vec<HighlightSpan>,
}

impl Painter {
    fn run(&mut self) {
        let mut index = 0;
        while index < self.tokens.len() {
            if self.name(index).is_some() {
                index = self.path(index);
                continue;
            }
            let token = &self.tokens[index];
            if let Some(class) = symbol(&token.kind) {
                self.add(token.span, class);
            }
            index += 1;
        }
    }

    fn add(&mut self, span: Span, class: HighlightClass) {
        self.spans.push(HighlightSpan { span, class });
    }

    fn kind(&self, index: usize) -> &TokenKind {
        self.tokens
            .get(index)
            .map_or(&TokenKind::Eof, |token| &token.kind)
    }

    /// The text of a token that can be a name.
    fn name(&self, index: usize) -> Option<&str> {
        match self.kind(index) {
            TokenKind::Ident(name) => Some(name),
            TokenKind::Keyword(word) if word.can_be_name() => Some(word.as_str()),
            _ => None,
        }
    }

    /// Adds the spans of a name, or of a name with dots. Gives the index after it.
    fn path(&mut self, first: usize) -> usize {
        let mut end = first + 1;
        while *self.kind(end) == TokenKind::Dot && self.name(end + 1).is_some() {
            end += 2;
        }
        // The name is a member of an expression, for example of `f(x).y`.
        let is_member = first > 0 && *self.kind(first - 1) == TokenKind::Dot;
        let is_single = end == first + 1;
        let types_end = self.type_arguments(end);
        if !is_member && is_single && self.is_keyword(first, types_end.is_some()) {
            self.types_end = types_end.unwrap_or(self.types_end);
            self.add(self.tokens[first].span, HighlightClass::Keyword);
            return end;
        }
        // `array.new<float>(0)` is a call too.
        let is_call = *self.kind(types_end.unwrap_or(end)) == TokenKind::LParen;
        let name = self.name(first).unwrap_or_default();
        let is_constant = !is_member
            && if is_single {
                vars::find(name).is_some()
            } else {
                is_namespace(name)
            };
        if is_call {
            self.types_end = types_end.unwrap_or(self.types_end);
            self.add_path(first, end, HighlightClass::Function);
        } else if is_constant {
            self.add_path(first, end, HighlightClass::Constant);
        } else {
            for index in (first..end).step_by(2) {
                self.add(self.tokens[index].span, HighlightClass::Identifier);
            }
        }
        end
    }

    /// Adds one span for the tokens. White space or a comment in the path makes more than one span.
    fn add_path(&mut self, first: usize, end: usize, class: HighlightClass) {
        let mut span = self.tokens[first].span;
        for index in first + 1..end {
            let next = self.tokens[index].span;
            if next.start == span.end {
                span.end = next.end;
                continue;
            }
            self.add(span, class);
            span = next;
        }
        self.add(span, class);
    }

    /// True if a single name is a keyword, a type, or a word before a type.
    ///
    /// The names of the types are also usual names. In `plot(x, color = color.red)`, the first
    /// `color` is an argument, so the tokens after a name decide.
    fn is_keyword(&self, index: usize, has_types: bool) -> bool {
        let name = match self.kind(index) {
            TokenKind::Ident(name) => name,
            kind => return matches!(kind, TokenKind::Keyword(_)),
        };
        let next = index + 1;
        // In `for line in lines`, the name `line` is a variable.
        let is_declaration = self.name(next).is_some()
            && !matches!(
                self.kind(next),
                TokenKind::Keyword(Keyword::In | Keyword::To | Keyword::By)
            );
        let is_array =
            *self.kind(next) == TokenKind::LBracket && *self.kind(next + 1) == TokenKind::RBracket;
        let is_type = is_declaration || is_array || has_types || index < self.types_end;
        is_type && is_type_name(name) || is_declaration && is_qualifier(name)
    }

    /// The index after a list of types such as `<string, float>`, if one starts at `first`.
    fn type_arguments(&self, first: usize) -> Option<usize> {
        if *self.kind(first) != TokenKind::Op(Op::Lt) {
            return None;
        }
        let mut depth = 0;
        for index in first..first + MAX_TYPE_TOKENS {
            match self.kind(index) {
                TokenKind::Op(Op::Lt) => depth += 1,
                TokenKind::Op(Op::Gt) if depth == 1 => return Some(index + 1),
                TokenKind::Op(Op::Gt) => depth -= 1,
                TokenKind::Dot | TokenKind::Comma => {}
                TokenKind::LBracket | TokenKind::RBracket => {}
                _ if self.name(index).is_some() => {}
                _ => return None,
            }
        }
        None
    }
}

/// The class of a token that is not a name.
fn symbol(kind: &TokenKind) -> Option<HighlightClass> {
    use TokenKind::*;
    match kind {
        Int(_) | Float(_) => Some(HighlightClass::Number),
        Str(_) => Some(HighlightClass::String),
        ColorLit(_) | Keyword(self::Keyword::True | self::Keyword::False | self::Keyword::Na) => {
            Some(HighlightClass::Constant)
        }
        Keyword(_) => Some(HighlightClass::Keyword),
        Op(_) | Question | Colon | Arrow | Assign | Reassign | CompoundAssign(_) => {
            Some(HighlightClass::Operator)
        }
        Comment => Some(HighlightClass::Comment),
        Ident(_) | LParen | RParen | LBracket | RBracket | Comma | Dot | Newline | Indent
        | Dedent | Unknown | Eof => None,
    }
}
