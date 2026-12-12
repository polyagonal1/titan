use std::{
	collections::VecDeque,
	io::{self, Read, ErrorKind},
	path::PathBuf,
};

use compact_str::CompactString;

use titanc_core_types::{Source, SourceRange, Place};

mod token;
pub use token::Token;

#[derive(Debug)]
#[non_exhaustive]
pub enum LexerError {
	ReaderError(io::Error),
	InvalidUtf8(SourceRange),
	LexingError(LexingError),
}

#[derive(Debug)]
#[non_exhaustive]
pub enum LexingError {
	UnexpectedToken(char),
}

enum LexerState {
	NotParsingAnything,
	ParsingAWord {
		word: CompactString,
		finished_parsing: bool
	},
}

pub struct Lexer<R: Read> {
	src: Source,
	reader: R,
	buffer: VecDeque<u8>,
	tokens: VecDeque<Token>,
}

impl<R: Read> Lexer<R> {
	#[inline]
	pub fn new(reader: R, file_path: PathBuf) -> Self {
		Self {
			src: Source {
				file: file_path,
				place: Place::default(),
			},
			reader,
			buffer: VecDeque::new(),
			tokens: VecDeque::new()
		}
	}

	fn try_parse_token(&mut self, buffer_is_at_end: bool) -> Option<Result<Token, LexingError>> {
		match self.tokens.pop_front() {
			Some(token) => return Some(Ok(token)),
			None => (),
		};

		let mut state: LexerState = LexerState::NotParsingAnything;

		let mut bytes_parsed = 0;

		let mut spaces_passed = 0;

		for c in self.buffer.iter() {
			bytes_parsed += 1;

			match state {
				LexerState::ParsingAWord { ref mut word, ref mut finished_parsing } => match c {
					b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
						word.push(*c as char);
					},
					b' ' => {
						*finished_parsing = true;
						break;
					}
					b'=' => {
						self.tokens.push_back(Token::EqualsSign);
						*finished_parsing = true;

						break;
					},
					b'$' => {
						self.tokens.push_back(Token::EqualsSign);
						*finished_parsing = true;

						break;
					}
					b';' => {
						self.tokens.push_back(Token::Semicolon);
						*finished_parsing = true;

						break;
					},
					b'\n' => {
						self.tokens.push_back(Token::Newline);
						*finished_parsing = true;

						break;
					}
					other => {
						let other = *other;
						for _ in 0..spaces_passed {
							self.buffer.pop_front();
						}
						self.buffer.pop_front();
						return Some(Err(LexingError::UnexpectedToken(other as char)))
					}
				},
				LexerState::NotParsingAnything => match c {
					b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
						let mut word = CompactString::new("");
						word.push(*c as char);

						state = LexerState::ParsingAWord {
							word,
							finished_parsing: false,
						};
					},
					b' ' => {
						spaces_passed += 1;
					},
					b'=' => {
						for _ in 0..spaces_passed {
							self.buffer.pop_front();
						}
						self.buffer.pop_front();
						return Some(Ok(Token::EqualsSign))
					},
					b'$' => {
						for _ in 0..spaces_passed {
							self.buffer.pop_front();
						}
						self.buffer.pop_front();
						return Some(Ok(Token::DollarSign))
					},
					b';' => {
						for _ in 0..spaces_passed {
							self.buffer.pop_front();
						}
						self.buffer.pop_front();
						return Some(Ok(Token::Semicolon))
					},
					b'\n' => {
						for _ in 0..spaces_passed {
							self.buffer.pop_front();
						}
						self.buffer.pop_front();
						return Some(Ok(Token::Newline))
					},
					other => {
						let other = *other;
						for _ in 0..spaces_passed {
							self.buffer.pop_front();
						}
						self.buffer.pop_front();
						return Some(Err(LexingError::UnexpectedToken(other as char)))
					}
				}
			}
		}

		match state {
			LexerState::NotParsingAnything => None,
			LexerState::ParsingAWord { word, finished_parsing } => {
				match (buffer_is_at_end, finished_parsing) {
					(false, false) => None,
					_ => {
						self.buffer.retain_back(self.buffer.len() - bytes_parsed);
						Some(Ok(match &*word {
							"print" => Token::PrintKeyword,
							_ => Token::Ident(word)
						}))
					},
				}
			},
		}
	}
}

fn retry_on_intr<T, F: FnMut() -> io::Result<T>>(mut f: F) -> io::Result<T> {
	loop {
		match f() {
			Ok(ok) => return Ok(ok),
			Err(err) if err.kind() == ErrorKind::Interrupted => continue,
			Err(err) => return Err(err)
		}
	}
}

impl<R: Read> Iterator for Lexer<R> {
	type Item = Result<Token, LexerError>;

	fn next(&mut self) -> Option<Result<Token, LexerError>> {

		let mut buffer_at_end = false;

		loop {
			match self.try_parse_token(buffer_at_end) {
				Some(Ok(token)) => {
					return Some(Ok(token))
				},
				Some(Err(err)) => {
					return Some(Err(LexerError::LexingError(err)))
				}
				None => {
					if buffer_at_end {
						return None
					}

					let mut buf: [u8; 512] = [0; 512];

					let nread = match retry_on_intr(|| self.reader.read(&mut buf)) {
						Ok(n) => n,
						Err(io_error) => return Some(Err(LexerError::ReaderError(io_error)))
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
