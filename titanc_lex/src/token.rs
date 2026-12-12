use compact_str::CompactString;

#[derive(Clone, Debug)]
#[repr(u8)]
pub enum Token {
	Ident(CompactString),
	EqualsSign,

	PrintKeyword,
	
	DollarSign,

	Newline,
	Semicolon,
}
