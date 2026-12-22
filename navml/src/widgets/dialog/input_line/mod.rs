//! One line of editable text, with a caret.

#[allow(clippy::module_inception)]
pub mod input_line;

pub use input_line::{InputLine, InputLineMarkup, TEXT_ORIGIN, split_lines};
