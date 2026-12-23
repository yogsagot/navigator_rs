//! The base every drop-down shares: a modal box over a dialog's line.

#[allow(clippy::module_inception)]
pub mod drop_down;

pub use drop_down::{DropDown, close};
