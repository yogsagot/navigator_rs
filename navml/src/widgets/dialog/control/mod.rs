//! The base every focusable widget shares.

#[allow(clippy::module_inception)]
pub mod control;

pub use control::{ActivateEvent, Control, caption_runs, escape_caption, parse_shortcut};
