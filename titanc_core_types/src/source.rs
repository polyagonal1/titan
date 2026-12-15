use std::{fmt, path::Path};

#[derive(Clone, Debug)]
pub struct PlaceRange<'ctx> {
    pub start: Place<'ctx>,
    pub end: Place<'ctx>,
}

impl<'ctx> fmt::Display for PlaceRange<'ctx> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}:{}", &self.start.file, self.start)
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Place<'ctx> {
    pub file: &'ctx Path,
    pub line: u32,
    pub col: u32,
}

impl<'ctx> fmt::Display for Place<'ctx> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}
