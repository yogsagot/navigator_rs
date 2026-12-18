//! What a document is told when it cannot be read.
//!
//! One error for the whole toolchain, carrying the position in the markup
//! rather than in whatever navml was doing at the time.  Every check in the
//! parser, and every check the code generator will make, names a `.nml` line:
//! a document's author is reading the markup, never the node graph and never
//! the generated Rust.
//!
//! Modelled on [`navkit::stylesheet::StylesheetError`], which solved the same
//! problem for `.nss` and reads the same way at a terminal:
//!
//! ```text
//! button.nml:12: 'parent' is reserved and cannot be an id
//! ```
//!
//! Python keeps this apart from `navml._merge.ComponentError`, an
//! `ImportError` raised when two halves disagree at import time.  Rust has no
//! such error -- the halves are joined by the compiler -- so this is navml's
//! only one.

use std::fmt;

/// A document could not be read.  Carries the source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkupError {
    pub message: String,
    /// The `.nml` line, counted from 1.  0 when the file itself could not be
    /// read, which is the one failure that has no line.
    pub line: usize,
    pub filename: String,
}

impl MarkupError {
    pub fn new(message: impl Into<String>, line: usize, filename: &str) -> MarkupError {
        MarkupError {
            message: message.into(),
            line,
            filename: filename.to_string(),
        }
    }
}

impl fmt::Display for MarkupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}:{}: {}",
            self.filename, self.line, self.message
        )
    }
}

impl std::error::Error for MarkupError {}
