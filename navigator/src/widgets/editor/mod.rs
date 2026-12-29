//! The internal editor (F4): `FileEditor` inside `EditWindow`.
//!
//! A **group**, not a component: every member is its own component directory
//! in here, and this file re-exports none of them.  Reach a member through its
//! own directory:
//!
//! ```text
//! use crate::widgets::editor::edit_window::EditWindow;
//! ```
//!
//! Beside them, `commands`: the commands the group's widgets handle -- a
//! module, not a component, since a command paints nothing -- and `loading`,
//! which reads and writes a file for the editor on a thread.

pub mod commands;
pub mod edit_file_dialog;
pub mod edit_window;
pub mod file_editor;
pub mod find_dialog;
pub mod goto_line_dialog;
pub mod loading;
pub mod margins_dialog;
pub mod replace_query;
