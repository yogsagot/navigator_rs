//! Alt+X with *Exit confirmation* ticked: whether to quit, and whether to ask again.

#[allow(clippy::module_inception)]
pub mod exit_dialog;

pub use exit_dialog::{ExitAnswer, ExitDialog};
