//! A bar showing where a view sits in something longer than itself.

#[allow(clippy::module_inception)]
pub mod scroll_bar;

pub use scroll_bar::{CHARS, ScrollBar, ScrollBarMarkup, ScrollEvent};
