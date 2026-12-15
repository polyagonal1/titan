use std::{
    fmt::{self, Write as _},
    str::FromStr,
};

use titanc_core_types::CompactString;

#[derive(Clone, Debug)]
pub enum Token {
    Ident(CompactString),
    Keyword(Keyword),
    Punctuation(Punctuation),
    Literal(Literal),
    Newline {
        indent_after_newline_tabs: u16,
        indent_after_newline_extra_spaces: u8,
    },
}

impl Token {
    #[inline]
    pub(super) fn from_word(ident: CompactString) -> Self {
        Keyword::try_from_ident(&*ident).map_or(Token::Ident(ident), Token::Keyword)
    }

    /// Creates a `Token::Literal(Literal::Integer(int))`, where `int` is an
    /// integer parsed from `literal_text`.
    ///
    /// This function panics when `literal_text` holds any data other than
    /// digits.
    pub(super) fn int_literal(literal_text: &str) -> Self {
        Token::Literal(Literal::Integer(i32::from_str(&*literal_text).expect(
            "All characters should have been checked if they are a digit before parsing.",
        )))
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Token::Ident(s) => fmt::Display::fmt(s, f),
            Token::Keyword(keyword) => fmt::Display::fmt(keyword, f),
            Token::Punctuation(p) => fmt::Display::fmt(p, f),
            Token::Literal(l) => fmt::Display::fmt(l, f),
            Token::Newline {
                indent_after_newline_tabs,
                indent_after_newline_extra_spaces,
            } => {
                f.write_str("\n")?;

                for _ in 0..(*indent_after_newline_tabs as usize) {
                    f.write_str("    ")?;
                }
                for _ in 0..(*indent_after_newline_extra_spaces as usize) {
                    f.write_str(" ")?;
                }

                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum Literal {
    Number(f32),
    Integer(i32),
    String(CompactString),
}

impl fmt::Display for Literal {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Number(n) => write!(f, "{n}"),
            Literal::Integer(n) => write!(f, "{n}"),
            Literal::String(s) => write!(f, "\"{s}\""),
        }
    }
}

// The values for each of the enum items is the same as the ASCII value, and so
// this type is convertable directly to a printable `u8`.
#[derive(Copy, Clone, Debug)]
#[repr(u8)]
pub enum Punctuation {
    OpenParen = 40,
    CloseParen = 41,
    Asterisk = 42,
    Plus = 43,
    Comma = 44,
    Minus = 45,
    FullStop = 46,
    ForwardSlash = 47,

    Colon = 58,
    Semicolon = 59,
    OpenAngleBracket = 60,
    Equals = 61,
    CloseAngleBracket = 62,

    OpenSquareBracket = 91,

    CloseSquareBracket = 93,

    OpenBrace = 123,
    CloseBrace = 125,
}

impl Punctuation {
    #[inline]
    pub(super) fn try_from_u8(n: u8) -> Option<Self> {
        match n {
            b'('..=b'/' | b':'..=b'>' | b'[' | b']' | b'{'..=b'}' => unsafe {
                // SAFETY: Safe because the representation of `self` matches
                // that of a `u8` and all possible values that `self` can
                // have have been checked for inequality with `n`.
                Some(core::mem::transmute(n))
            },
            _ => None,
        }
    }
}

impl fmt::Display for Punctuation {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char(*self as u8 as char)
    }
}

#[derive(Clone, Debug)]
pub enum Keyword {
    Print,
    If,
    Else,
    Loop,
    While,
}

impl Keyword {
    #[inline]
    pub(super) fn try_from_ident(ident: &str) -> Option<Self> {
        match ident {
            "print" => Some(Self::Print),
            "if" => Some(Self::If),
            "else" => Some(Self::Else),
            "loop" => Some(Self::Loop),
            "while" => Some(Self::While),
            _ => None,
        }
    }
}

impl fmt::Display for Keyword {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Keyword::Print => "print",
            Keyword::If => "if",
            Keyword::Else => "else",
            Keyword::Loop => "loop",
            Keyword::While => "while",
        })
    }
}
