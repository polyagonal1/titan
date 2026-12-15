use std::{fmt, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Source {
    pub file: PathBuf,
    pub place: Place,
}

impl From<SourceRange> for Source {
    #[inline]
    fn from(range: SourceRange) -> Self {
        Self {
            file: range.file,
            place: range.start,
        }
    }
}

impl fmt::Display for Source {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}:{}", &self.file, self.place)
    }
}

#[derive(Clone, Debug)]
pub struct SourceRange {
    pub file: PathBuf,
    pub start: Place,
    pub end: Place,
}

impl fmt::Display for SourceRange {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}:{}", &self.file, self.start)
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Place {
    pub line: u32,
    pub col: u32,
}

impl fmt::Display for Place {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

impl Default for Place {
    #[inline]
    fn default() -> Self {
        Self { line: 1, col: 1 }
    }
}
