//! The base every focusable widget shares.

#[allow(clippy::module_inception)]
pub mod control;

pub use control::{ActivateEvent, Control, parse_shortcut};
