use std::{
    collections::VecDeque,
    error, fmt,
    io::{self, ErrorKind, Read},
};

use parser::LexerState;

mod parser;
mod token;

pub use token::{Keyword, Literal, Punctuation, Token};

#[derive(Debug)]
#[non_exhaustive]
pub enum LexerError {
    ReaderError(io::Error),
    LexingError(LexingError),
}

impl fmt::Display for LexerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Error lexing: ")?;

        match self {
            LexerError::ReaderError(io_error) => io_error.fmt(f),
            LexerError::LexingError(lexing_error) => lexing_error.fmt(f),
        }
    }
}

impl error::Error for LexerError {
    #[inline]
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            LexerError::ReaderError(io_error) => Some(io_error),
            LexerError::LexingError(error) => Some(error),
        }
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub enum LexingError {
    UnexpectedToken(char),
    UnterminatedStringLiteral,
}

impl fmt::Display for LexingError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LexingError::UnexpectedToken(c) => write!(f, "Unexpected character: {c}"),
            LexingError::UnterminatedStringLiteral => write!(f, "Unterminated string literal."),
        }
    }
}

impl error::Error for LexingError {}

pub struct Lexer<R: Read> {
    reader: R,
    buffer: VecDeque<u8>,
    tokens: VecDeque<Token>,
    state: LexerState,
}

impl<R: Read> Lexer<R> {
    #[inline]
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            buffer: VecDeque::new(),
            tokens: VecDeque::new(),
            state: LexerState::InMiddleOfLine,
        }
    }
}

fn retry_on_intr<T, F: FnMut() -> io::Result<T>>(mut f: F) -> io::Result<T> {
    loop {
        match f() {
            Ok(ok) => return Ok(ok),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

impl<R: Read> Iterator for Lexer<R> {
    type Item = Result<Token, LexerError>;

    fn next(&mut self) -> Option<Result<Token, LexerError>> {
        let mut buffer_at_end = false;

        loop {
            match self.try_parse_token(buffer_at_end) {
                Ok(Some(token)) => return Some(Ok(token)),
                Err(err) => return Some(Err(LexerError::LexingError(err))),
                Ok(None) => {
                    if buffer_at_end {
                        return None;
                    }

                    let mut buf: [u8; 512] = [0; 512];

                    let nread = match retry_on_intr(|| self.reader.read(&mut buf)) {
                        Ok(n) => n,
                        Err(io_error) => return Some(Err(LexerError::ReaderError(io_error))),
                    };

                    if nread == 0 {
                        buffer_at_end = true;
                    } else {
                        let buf = &buf[..nread];

                        self.buffer.extend(buf);
                    }
                }
            }
        }
    }
}
