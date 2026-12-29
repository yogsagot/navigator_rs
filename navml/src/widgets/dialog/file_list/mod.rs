//! A file dialog's lists and its info pane: DOS Navigator's `TFileList`,
//! `TDirectoryList` and `TFileInfoPane`.

#[allow(clippy::module_inception)]
pub mod file_list;

pub use file_list::{FileInfoPane, FileItem, FileList, ListCells, scan};
