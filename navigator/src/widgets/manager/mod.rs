//! The file manager window: `Manager`, the two `Panel`s it holds, the
//! *Select group* dialog the panels ask their masks with, and the bookmarks'
//! label dialog.
//!
//! A **group**, not a component: every member is its own component directory
//! in here, and this file re-exports none of them.  Reach a member through its
//! own directory:
//!
//! ```text
//! use crate::widgets::manager::panel::Panel;
//! ```
//!
//! Beside them, `commands`: the commands the group's widgets handle -- a
//! module, not a component, since a command paints nothing.

pub mod bookmark_label_dialog;
pub mod commands;
pub mod compare_dialog;
#[allow(clippy::module_inception)]
pub mod manager;
pub mod panel;
pub mod panel_setup_dialog;
pub mod select_dialog;
