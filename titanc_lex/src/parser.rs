use core::str::FromStr;
use std::io::Read;

use titanc_core_types::CompactString;

use super::{Lexer, LexingError, Literal, Punctuation, Token};

pub(super) enum LexerState {
    ParsingIdent {
        ident: CompactString,
    },
    ParsingNumberLiteral {
        literal_text: CompactString,
    },
    ParsingStringLiteral {
        literal_text: CompactString,
    },
    AtStartOfLine {
        indentation_in_tabs: u16,
        extra_spaces_after_indent: u8,
    },
    InMiddleOfLine,
}

impl<R: Read> Lexer<R> {
    fn start_parsing_ident(&mut self, first_char: char) {
        let mut ident = CompactString::const_new("");
        ident.push(first_char);
        self.state = LexerState::ParsingIdent { ident };
    }

    #[inline]
    fn replace_state(&mut self, new_state: LexerState) -> LexerState {
        core::mem::replace(&mut self.state, new_state)
    }

    pub(super) fn try_parse_token(
        &mut self,
        buffer_is_at_end: bool,
    ) -> Result<Option<Token>, LexingError> {
        // This match statement can only be outside the loop when all calls to
        // `self.tokens.push_back()` are followed by immediately returning from
        // the function.
        match self.tokens.pop_front() {
            Some(t) => return Ok(Some(t)),
            None => {}
        };

        loop {
            let c = match self.buffer.pop_front() {
                Some(c) => c,
                None => break,
            };

            match &mut self.state {
                LexerState::InMiddleOfLine => match c {
                    // idents
                    b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.start_parsing_ident(c as char),

                    // punctuation
                    c if let Some(punct) = Punctuation::try_from_u8(c) => {
                        return Ok(Some(Token::Punctuation(punct)));
                    }

                    // literals
                    b'"' => {
                        let literal_text = CompactString::const_new("");
                        self.state = LexerState::ParsingStringLiteral { literal_text };
                    }
                    c if c.is_ascii_digit() => {
                        let mut literal_text = CompactString::const_new("");
                        literal_text.push(c as char);
                        self.state = LexerState::ParsingNumberLiteral { literal_text };
                    }

                    // ignore whitespace in the middle of a line
                    b' ' | b'\t' => {}

                    // newline
                    b'\n' => {
                        self.state = LexerState::AtStartOfLine {
                            indentation_in_tabs: 0,
                            extra_spaces_after_indent: 0,
                        }
                    }

                    other => return Err(LexingError::UnexpectedToken(other as char)),
                },

                LexerState::AtStartOfLine {
                    indentation_in_tabs,
                    extra_spaces_after_indent,
                } => match c {
                    // idents
                    b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                        let indentation_in_tabs = *indentation_in_tabs;
                        let extra_spaces_after_indent = *extra_spaces_after_indent;

                        self.start_parsing_ident(c as char);

                        return Ok(Some(Token::Newline {
                            indent_after_newline_tabs: indentation_in_tabs,
                            indent_after_newline_extra_spaces: extra_spaces_after_indent,
                        }));
                    }

                    // punctuation
                    c if let Some(punct) = Punctuation::try_from_u8(c) => {
                        self.tokens.push_back(Token::Punctuation(punct));

                        return Ok(Some(Token::Newline {
                            indent_after_newline_tabs: *indentation_in_tabs,
                            indent_after_newline_extra_spaces: *extra_spaces_after_indent,
                        }));
                    }

                    // literals
                    b'"' => {
                        let indentation_in_tabs = *indentation_in_tabs;
                        let extra_spaces_after_indent = *extra_spaces_after_indent;

                        let literal_text = CompactString::const_new("");
                        self.state = LexerState::ParsingStringLiteral { literal_text };

                        return Ok(Some(Token::Newline {
                            indent_after_newline_tabs: indentation_in_tabs,
                            indent_after_newline_extra_spaces: extra_spaces_after_indent,
                        }));
                    }
                    c if c.is_ascii_digit() => {
                        let indentation_in_tabs = *indentation_in_tabs;
                        let extra_spaces_after_indent = *extra_spaces_after_indent;

                        let mut literal_text = CompactString::const_new("");
                        literal_text.push(c as char);
                        self.state = LexerState::ParsingNumberLiteral { literal_text };

                        return Ok(Some(Token::Newline {
                            indent_after_newline_tabs: indentation_in_tabs,
                            indent_after_newline_extra_spaces: extra_spaces_after_indent,
                        }));
                    }

                    b' ' => {
                        if *extra_spaces_after_indent == 3 {
                            *extra_spaces_after_indent = 0;
                            *indentation_in_tabs += 1;
                        } else {
                            *extra_spaces_after_indent += 1;
                        }
                    }
                    b'\t' => {
                        *indentation_in_tabs += 1;
                    }

                    b'\n' => {
                        let original_indentation_in_tabs = *indentation_in_tabs;
                        let original_extra_spaces_after_indent = *extra_spaces_after_indent;

                        *indentation_in_tabs = 0;
                        *extra_spaces_after_indent = 0;

                        return Ok(Some(Token::Newline {
                            indent_after_newline_tabs: original_indentation_in_tabs,
                            indent_after_newline_extra_spaces: original_extra_spaces_after_indent,
                        }));
                    }

                    other => return Err(LexingError::UnexpectedToken(other as char)),
                },
                LexerState::ParsingIdent { ident } => match c {
                    b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'0'..=b'9' => ident.push(c as char),

                    c if let Some(punct) = Punctuation::try_from_u8(c) => {
                        let prev_state = self.replace_state(LexerState::InMiddleOfLine);
                        let ident = match prev_state {
                            LexerState::ParsingIdent { ident } => ident,
                            _ => unreachable!(),
                        };

                        self.tokens.push_back(Token::Punctuation(punct));

                        return Ok(Some(Token::from_word(ident)));
                    }

                    b'"' => {
                        let literal_text = CompactString::const_new("");

                        let prev_state =
                            self.replace_state(LexerState::ParsingStringLiteral { literal_text });

                        let LexerState::ParsingIdent { ident } = prev_state else {
                            unreachable!()
                        };

                        return Ok(Some(Token::from_word(ident)));
                    }

                    b' ' | b'\t' => {
                        let prev_state = self.replace_state(LexerState::InMiddleOfLine);
                        let LexerState::ParsingIdent { ident } = prev_state else {
                            unreachable!()
                        };

                        return Ok(Some(Token::from_word(ident)));
                    }

                    b'\n' => {
                        let prev_state = self.replace_state(LexerState::AtStartOfLine {
                            indentation_in_tabs: 0,
                            extra_spaces_after_indent: 0,
                        });

                        let LexerState::ParsingIdent { ident } = prev_state else {
                            unreachable!()
                        };

                        return Ok(Some(Token::from_word(ident)));
                    }

                    other => return Err(LexingError::UnexpectedToken(other as char)),
                },
                LexerState::ParsingStringLiteral { literal_text } => match c {
                    b'"' => {
                        let prev_state = self.replace_state(LexerState::InMiddleOfLine);

                        let LexerState::ParsingStringLiteral { literal_text } = prev_state else {
                            unreachable!()
                        };

                        return Ok(Some(Token::Literal(Literal::String(literal_text))));
                    }

                    b'\n' => return Err(LexingError::UnterminatedStringLiteral),

                    other => literal_text.push(other as char),
                },
                LexerState::ParsingNumberLiteral { literal_text } => match c {
                    c if c.is_ascii_digit() => literal_text.push(c as char),

                    c if let Some(punct) = Punctuation::try_from_u8(c) => {
                        self.tokens.push_back(Token::Punctuation(punct));

                        let prev_state = self.replace_state(LexerState::InMiddleOfLine);
                        let LexerState::ParsingNumberLiteral { literal_text } = prev_state else {
                            unreachable!()
                        };

                        return Ok(Some(
							Token::Literal(Literal::Integer(
								i32::from_str(&*literal_text)
									.expect("All characters have been checked if they are a digit before parsing.")
							))
						));
                    }

                    b' ' | b'\t' => return Ok(Some(Token::Literal(Literal::Integer(
                        i32::from_str(literal_text).expect(
                            "All characters have been checked if they are a digit before parsing.",
                        ),
                    )))),

                    b'\n' => {
                        let prev_state = self.replace_state(LexerState::AtStartOfLine {
                            indentation_in_tabs: 0,
                            extra_spaces_after_indent: 0,
                        });
                        let LexerState::ParsingNumberLiteral { literal_text } = prev_state else {
                            unreachable!()
                        };

                        return Ok(Some(Token::int_literal(&*literal_text)));
                    }

                    other => return Err(LexingError::UnexpectedToken(other as char)),
                },
            }
        }
        if buffer_is_at_end {
            let state = self.replace_state(LexerState::InMiddleOfLine);
            match state {
                LexerState::AtStartOfLine {
                    indentation_in_tabs,
                    extra_spaces_after_indent,
                } => Ok(Some(Token::Newline {
                    indent_after_newline_tabs: indentation_in_tabs,
                    indent_after_newline_extra_spaces: extra_spaces_after_indent,
                })),

                LexerState::ParsingNumberLiteral { literal_text } => {
                    Ok(Some(Token::int_literal(&*literal_text)))
                }

                LexerState::ParsingStringLiteral { literal_text: _ } => {
                    Err(LexingError::UnterminatedStringLiteral)
                }

                LexerState::ParsingIdent { ident } => Ok(Some(Token::Ident(ident))),

                _ => Ok(None),
            }
        } else {
            Ok(None)
        }
    }
}
