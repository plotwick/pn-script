//! Tokens, keywords, and operators.

use barscope_core::{Color, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    /// Digits, for example `12`.
    Int(i64),
    /// A number with a dot or an exponent, for example `1.5`, `.5`, or `1e5`.
    Float(f64),
    /// The text of a string, after the escape sequences are replaced.
    Str(String),
    /// `#RRGGBB` or `#RRGGBBAA`.
    ColorLit(Color),
    Ident(String),
    Keyword(Keyword),
    Op(Op),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Dot,
    Question,
    Colon,
    /// `=>`
    Arrow,
    /// `=`
    Assign,
    /// `:=`
    Reassign,
    /// `+=`, `-=`, `*=`, `/=`, or `%=`.
    CompoundAssign(Op),
    /// The end of a statement line. It has no length, and it is directly after the last token.
    Newline,
    /// The start of a local block.
    Indent,
    /// The end of a local block.
    Dedent,
    /// From `//` to the line end. The parser does not see it.
    Comment,
    /// A character that is not part of the language.
    Unknown,
    /// The end of the source. It is always the last token.
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

/// A binary or unary operator that is not a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Makes the `Keyword` enum and its text table from one list, so that they always agree.
macro_rules! keywords {
    ($($variant:ident = $text:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Keyword { $($variant),* }

        impl Keyword {
            /// All keywords.
            pub const ALL: &'static [Keyword] = &[$(Keyword::$variant),*];

            pub const fn as_str(self) -> &'static str {
                match self { $(Keyword::$variant => $text),* }
            }
        }
    };
}

keywords! {
    If = "if", Else = "else", For = "for", To = "to", By = "by", In = "in", While = "while",
    Switch = "switch", Var = "var", Varip = "varip", True = "true", False = "false", Na = "na",
    And = "and", Or = "or", Not = "not", Break = "break", Continue = "continue",
    Import = "import", Export = "export", Method = "method", Type = "type", Enum = "enum",
}

impl Keyword {
    /// Finds the keyword for a word. Case is important.
    pub fn from_word(word: &str) -> Option<Self> {
        let mut all = Self::ALL.iter().copied();
        all.find(|keyword| keyword.as_str() == word)
    }

    /// True for the keywords that have a meaning only at one position of the grammar. Version 5
    /// scripts use these words as names, for example `type = input.string("EMA")`.
    pub const fn can_be_name(self) -> bool {
        use Keyword::*;
        matches!(self, To | By | In | Import | Export | Method | Type | Enum)
    }
}
