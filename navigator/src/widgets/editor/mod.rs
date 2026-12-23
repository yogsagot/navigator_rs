//! The internal editor (F4): `FileEditor` inside `EditWindow`.
//!
//! A **group**, not a component: every member is its own component directory
//! in here, and this file re-exports none of them.  Reach a member through its
//! own directory:
//!
//! ```text
//! use crate::widgets::editor::edit_window::EditWindow;
//! ```

pub mod edit_window;
pub mod file_editor;
