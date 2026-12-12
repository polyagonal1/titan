use std::{
	io::{self, Read, Cursor},
	path::PathBuf,
	fs::File,
};

use titanc_lex::{Token, Lexer, LexerError};

fn main() -> io::Result<()> {
	let bytes = include_bytes!("../../test.titan");
	
	let reader = Cursor::new(bytes);
	
	let file = File::open("test.titan")?;

	let lexer = Lexer::new(reader, PathBuf::from("in-memory buffer"));

	for result in lexer {
		let _ = dbg!(result);
	}
	
	Ok(())
}
