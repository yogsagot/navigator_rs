//! The `Panel` screen, and the `DirEntry` it lists.

#[allow(clippy::module_inception)]
pub mod panel;

// The second name is read by the tests alone, and an unused re-export warns
// in a binary.
#[cfg_attr(not(test), allow(unused_imports))]
pub use panel::{DirEntry, ExecuteFile, Panel};
