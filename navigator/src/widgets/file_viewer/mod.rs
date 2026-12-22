//! F3's view: the file's rows, painted from `crate::viewer`.

#[allow(clippy::module_inception)]
pub mod file_viewer;

pub use file_viewer::{FileViewer, ViewMode};
