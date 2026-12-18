//! A detached window on a desktop: dragged, resized, zoomed and raised.

#[allow(clippy::module_inception)]
pub mod window;

pub use window::{Chrome, Window, WindowMarkup};
