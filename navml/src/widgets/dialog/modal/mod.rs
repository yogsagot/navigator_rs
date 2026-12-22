//! A fixed, centred box that holds all input until it closes.

#[allow(clippy::module_inception)]
pub mod modal;

pub use modal::{ASCII_CLOSE_ICON, CLOSE_ICON, Modal, ModalMarkup};
