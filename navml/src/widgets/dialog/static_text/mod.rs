//! The `StaticText` component, and the caption painting it shares.

#[allow(clippy::module_inception)]
pub mod static_text;

pub use static_text::{StaticText, StaticTextMarkup, draw_caption, wrapped};
