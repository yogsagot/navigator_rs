//! F4: a file in an editor window of its own.

#[allow(clippy::module_inception)]
pub mod edit_window;

pub use edit_window::{EditWindow, FileSaved};
