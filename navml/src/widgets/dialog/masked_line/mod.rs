//! A line whose digits have fixed places: a date, a time.

#[allow(clippy::module_inception)]
pub mod masked_line;

pub use masked_line::{DIGIT, MaskError, MaskedLine, mask_for, spans};
