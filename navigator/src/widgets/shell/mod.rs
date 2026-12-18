//! The `Shell` screen: the bars, the console and the desktop.

#[allow(clippy::module_inception)]
pub mod shell;

// The second name is read by the tests alone, and an unused re-export warns
// in a binary.
#[cfg_attr(not(test), allow(unused_imports))]
pub use shell::{Shell, ShellMarkup};
