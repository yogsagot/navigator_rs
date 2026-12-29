//! *Reading file* and *Writing file*: the box a slow read or write puts up.

#[allow(clippy::module_inception)]
pub mod write_win;

pub use write_win::WriteWin;
