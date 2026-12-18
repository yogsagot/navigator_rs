//! A framed box with a title, and the thing a dialog is made of.

#[allow(clippy::module_inception)]
pub mod window;

pub use window::{ASCII_CLOSE_ICON, CLOSE_ICON, Window, WindowMarkup};
