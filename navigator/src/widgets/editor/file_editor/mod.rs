//! F4's text: the editor inside an `EditWindow`, editing what
//! `crate::editor` holds, and its info line.

#[allow(clippy::module_inception)]
pub mod file_editor;

pub use file_editor::{FileEditor, InfoLine};
