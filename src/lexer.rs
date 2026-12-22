//! The lexer. It never fails: a bad character becomes an `Unknown` token and a diagnostic.
//!
//! The layout rules come from the user manual, page "Script structure":
//!
//! - One level of a local block is 4 spaces or 1 tab.
//! - A line with an indentation that is not a multiple of 4 continues the line before it.
//! - Inside `(` or `[`, a line can have any indentation. This rule is newer than the one that the
//!   version 6 migration guide had at first, and it applies to version 5 and version 6.

use barscope_core::{Color, Diagnostic, DiagnosticCode, LineIndex, Span};

use crate::token::{Keyword, Op, Token, TokenKind};

/// The spaces of one block level. A tab is the same as one level.
const LEVEL: usize = 4;

/// Splits the source into tokens. The last token is always `Eof`. Comments are tokens too.
pub fn lex(source: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut lexer = Lexer {
        source,
        lines: LineIndex::new(source),
        pos: 0,
        tokens: Vec::new(),
        diagnostics: Vec::new(),
        last: None,
        line: None,
        depth: 0,
        blocks: Vec::new(),
    };
    lexer.run();
    (lexer.tokens, lexer.diagnostics)
}

/// Reads the version from the compiler annotation `//@version=N`.
pub fn version(source: &str) -> Option<u32> {
    let (tokens, _) = lex(source);
    let comments = tokens.iter().filter(|t| t.kind == TokenKind::Comment);
    comments
        .filter_map(|token| version_annotation(token.span.text(source)))
        .next()
}

fn version_annotation(comment: &str) -> Option<u32> {
    let text = comment.trim_start_matches('/').trim_start();
    let text = text.strip_prefix("@version")?.trim_start();
    let text = text.strip_prefix('=')?.trim_start();
    text[..prefix_len(text, |b| b.is_ascii_digit())]
        .parse()
        .ok()
}

struct Lexer<'a> {
    source: &'a str,
    lines: LineIndex,
    pos: usize,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
    /// The index of the last token that is not a comment and not a layout token.
    last: Option<usize>,
    /// The indentation of the current line, if the line has no token yet.
    line: Option<usize>,
    /// The count of open `(` and `[`.
    depth: usize,
    /// The indentation of each open local block.
    blocks: Vec<usize>,
}

impl Lexer<'_> {
    fn run(&mut self) {
        // A byte order mark at the file start is not part of the script.
        if self.source.starts_with('\u{feff}') {
            self.pos = '\u{feff}'.len_utf8();
        }
        self.start_line();
        while let Some(c) = self.source[self.pos..].chars().next() {
            match c {
                '\n' | '\r' => {
                    self.pos += 1;
                    self.start_line();
                }
                c if c.is_whitespace() => self.pos += c.len_utf8(),
                _ => self.token(c),
            }
        }
        if self.last.is_some() {
            self.layout(TokenKind::Newline);
        }
        while self.blocks.pop().is_some() {
            self.layout(TokenKind::Dedent);
        }
        let end = self.source.len() as u32;
        self.tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(end, end),
        });
    }

    /// Measures the indentation of the next line.
    fn start_line(&mut self) {
        let mut width = 0;
        for byte in self.source[self.pos..].bytes() {
            width += match byte {
                b' ' => 1,
                b'\t' => LEVEL,
                _ => break,
            };
            self.pos += 1;
        }
        self.line = Some(width);
    }

    /// Adds a token with no length after the last real token.
    fn layout(&mut self, kind: TokenKind) {
        let at = match self.last {
            Some(last) => self.tokens[last].span.end,
            None => self.pos as u32,
        };
        self.tokens.push(Token {
            kind,
            span: Span::new(at, at),
        });
    }

    fn error(&mut self, message: impl Into<String>, span: Span) {
        let code = DiagnosticCode::Syntax;
        let error = Diagnostic::error(code, message, span, self.source, &self.lines);
        self.diagnostics.push(error);
    }

    /// Adds the layout tokens before the first token of a line.
    fn first_of_line(&mut self, kind: &TokenKind, width: usize) {
        if self.depth > 0 {
            // Two operands side by side are never correct, so a bracket has no end. The new line
            // is then a new statement. Without this rule, one missing `)` spoils the full script.
            let last = self.last.map(|last| &self.tokens[last].kind);
            if !(last.is_some_and(ends_operand) && starts_operand(kind)) {
                return;
            }
            self.depth = 0;
        }
        if self.last.is_some() {
            if !width.is_multiple_of(LEVEL) {
                return;
            }
            self.layout(TokenKind::Newline);
        }
        if width > self.blocks.last().copied().unwrap_or(0) {
            self.blocks.push(width);
            self.layout(TokenKind::Indent);
            return;
        }
        while self.blocks.last().is_some_and(|&block| block > width) {
            self.blocks.pop();
            self.layout(TokenKind::Dedent);
        }
        if self.blocks.last().copied().unwrap_or(0) != width {
            let at = self.pos as u32;
            let message = "the indentation does not agree with a block before it";
            self.error(message, Span::new(at, at));
        }
    }

    fn token(&mut self, c: char) {
        let start = self.pos;
        let rest = &self.source[start..];
        if rest.starts_with("//") {
            self.pos += line_len(rest);
            self.tokens.push(Token {
                kind: TokenKind::Comment,
                span: Span::new(start as u32, self.pos as u32),
            });
            return;
        }
        let mut error = None;
        let (kind, len) = match c {
            '"' | '\'' => {
                let (text, len, closed) = string(rest, c);
                if !closed {
                    error = Some("the string has no end quote".to_string());
                }
                (TokenKind::Str(text), len)
            }
            '#' => {
                let len = 1 + prefix_len(&rest[1..], |b| b.is_ascii_alphanumeric());
                match parse_color(&rest[..len]) {
                    Some(color) => (TokenKind::ColorLit(color), len),
                    None => {
                        error = Some("a color has the form #RRGGBB or #RRGGBBAA".to_string());
                        (TokenKind::Unknown, len)
                    }
                }
            }
            'a'..='z' | 'A'..='Z' | '_' => {
                let len = prefix_len(rest, |b| b.is_ascii_alphanumeric() || b == b'_');
                let word = &rest[..len];
                match Keyword::from_word(word) {
                    Some(keyword) => (TokenKind::Keyword(keyword), len),
                    None => (TokenKind::Ident(word.to_string()), len),
                }
            }
            c if c.is_ascii_digit() || (c == '.' && next_is_digit(&rest[1..])) => {
                let (kind, len) = number(rest);
                if kind.is_none() {
                    error = Some("the number is too large".to_string());
                }
                (kind.unwrap_or(TokenKind::Unknown), len)
            }
            _ => match symbol(rest) {
                Some(symbol) => symbol,
                None => {
                    error = Some(format!("unexpected character '{}'", c.escape_debug()));
                    (TokenKind::Unknown, c.len_utf8())
                }
            },
        };
        if let Some(width) = self.line.take() {
            self.first_of_line(&kind, width);
        }
        let span = Span::new(start as u32, (start + len) as u32);
        if let Some(message) = error {
            self.error(message, span);
        }
        match kind {
            TokenKind::LParen | TokenKind::LBracket => self.depth += 1,
            TokenKind::RParen | TokenKind::RBracket => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        self.last = Some(self.tokens.len());
        self.tokens.push(Token { kind, span });
        self.pos = start + len;
    }
}

fn ends_operand(kind: &TokenKind) -> bool {
    use TokenKind::*;
    match kind {
        Int(_) | Float(_) | Str(_) | ColorLit(_) | Ident(_) | RParen | RBracket => true,
        Keyword(word) => {
            word.can_be_name()
                || matches!(
                    word,
                    crate::token::Keyword::True
                        | crate::token::Keyword::False
                        | crate::token::Keyword::Na
                )
        }
        _ => false,
    }
}

fn starts_operand(kind: &TokenKind) -> bool {
    use TokenKind::*;
    match kind {
        Int(_) | Float(_) | Str(_) | ColorLit(_) | Ident(_) => true,
        Keyword(word) => !matches!(
            word,
            crate::token::Keyword::And
                | crate::token::Keyword::Or
                | crate::token::Keyword::To
                | crate::token::Keyword::By
                | crate::token::Keyword::In
                | crate::token::Keyword::Else
        ),
        _ => false,
    }
}

/// The length of the first line of `text`, without the line end.
fn line_len(text: &str) -> usize {
    text.find(['\n', '\r']).unwrap_or(text.len())
}

/// The count of bytes at the start of `text` that agree with `test`.
fn prefix_len(text: &str, test: impl Fn(u8) -> bool) -> usize {
    text.bytes().take_while(|&b| test(b)).count()
}

fn next_is_digit(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
}

fn symbol(text: &str) -> Option<(TokenKind, usize)> {
    use TokenKind::*;
    // A longer symbol is before a shorter one with the same start.
    const SYMBOLS: &[(&str, TokenKind)] = &[
        ("=>", Arrow),
        ("==", Op(self::Op::EqEq)),
        ("!=", Op(self::Op::Ne)),
        ("<=", Op(self::Op::Le)),
        (">=", Op(self::Op::Ge)),
        (":=", Reassign),
        ("+=", CompoundAssign(self::Op::Plus)),
        ("-=", CompoundAssign(self::Op::Minus)),
        ("*=", CompoundAssign(self::Op::Star)),
        ("/=", CompoundAssign(self::Op::Slash)),
        ("%=", CompoundAssign(self::Op::Percent)),
        ("=", Assign),
        ("<", Op(self::Op::Lt)),
        (">", Op(self::Op::Gt)),
        ("+", Op(self::Op::Plus)),
        ("-", Op(self::Op::Minus)),
        ("*", Op(self::Op::Star)),
        ("/", Op(self::Op::Slash)),
        ("%", Op(self::Op::Percent)),
        ("(", LParen),
        (")", RParen),
        ("[", LBracket),
        ("]", RBracket),
        (",", Comma),
        (".", Dot),
        ("?", Question),
        (":", Colon),
    ];
    let mut symbols = SYMBOLS.iter();
    let (symbol, kind) = symbols.find(|(symbol, _)| text.starts_with(symbol))?;
    Some((kind.clone(), symbol.len()))
}

/// Reads a string. Gives the text, the length in the source, and `false` if it has no end.
///
/// Three quotes start a string that can have more than one line.
fn string(source: &str, quote: char) -> (String, usize, bool) {
    let long = [quote; 3].iter().collect::<String>();
    let end: &str = if source.starts_with(&long) {
        &long
    } else {
        &long[..1]
    };
    let mut text = String::new();
    let mut pos = end.len();
    while let Some(c) = source[pos..].chars().next() {
        if source[pos..].starts_with(end) {
            return (text, pos + end.len(), true);
        }
        if end.len() == 1 && matches!(c, '\n' | '\r') {
            break;
        }
        pos += c.len_utf8();
        let escaped = source[pos..].chars().next().filter(|_| c == '\\');
        match escaped {
            Some('\n' | '\r') if end.len() == 1 => break,
            Some(escaped) => {
                pos += escaped.len_utf8();
                text.push(match escaped {
                    'n' => '\n',
                    't' => '\t',
                    other => other,
                });
            }
            None => text.push(c),
        }
    }
    (text, pos, false)
}

/// Reads a number. The kind is `None` if the value is too large.
fn number(text: &str) -> (Option<TokenKind>, usize) {
    let digits = |from: usize| prefix_len(&text[from..], |b| b.is_ascii_digit());
    let mut len = digits(0);
    let mut is_float = false;
    if text[len..].starts_with('.') && !text[len + 1..].starts_with(is_name_start) {
        is_float = true;
        len += 1;
        len += digits(len);
    }
    if text[len..].starts_with(['e', 'E']) {
        let sign = usize::from(text[len + 1..].starts_with(['+', '-']));
        let exponent = digits(len + 1 + sign);
        if exponent > 0 {
            is_float = true;
            len += 1 + sign + exponent;
        }
    }
    let kind = if is_float {
        let value: Option<f64> = text[..len].parse().ok();
        value.filter(|v| v.is_finite()).map(TokenKind::Float)
    } else {
        text[..len].parse().ok().map(TokenKind::Int)
    };
    (kind, len)
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

/// Reads `#RRGGBB` or `#RRGGBBAA`.
pub(crate) fn parse_color(text: &str) -> Option<Color> {
    let hex = text.strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
    Some(Color {
        r: channel(0)?,
        g: channel(2)?,
        b: channel(4)?,
        a: if hex.len() == 8 { channel(6)? } else { 255 },
    })
}
