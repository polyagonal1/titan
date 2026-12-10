use std::io::{Read, BufReader};

mod token;
mod error;

pub use token::Token;
pub use error::LexerError;

pub struct Lexer<R: Read> {
	reader: BufReader<R>,
	
}

impl<R: Read> Lexer<R> {
	#[inline]
	pub fn new(reader: R) -> Self {
		Self {
			reader: BufReader::new(reader)
		}
	}
}



impl<R: Read> Iterator for Lexer<R> {
	type Item = Result<Token, LexerError>;
	
	fn next(&mut self) -> Option<Result<Token, LexerError>> {
		None
	}
}
