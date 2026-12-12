use std::{
	io::{self, Read, Cursor},
	path::PathBuf,
	fs::File,
	error,
};

use titanc_lex::{Token, Lexer, LexerError};

fn main() -> Result<(), Box<dyn error::Error>> {
	let bytes = include_bytes!("../../test.titan");

	let reader = Cursor::new(bytes);

	let file = File::open("test.titan")?;

	let lexer = Lexer::new(reader, PathBuf::from("in-memory buffer"));

	for result in lexer {
		let token = match result {
			Ok(t) => t,
			Err(error) => return Err(Box::new(error))
		};

		print!("|{token}");
	}
	println!();

	Ok(())
}
