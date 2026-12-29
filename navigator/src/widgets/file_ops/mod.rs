//! The file operations over a panel's selection: Copy and Rename/move (F5/F6)
//! with their progress box and overwrite query, Create symlink (Shift+F5), Make
//! directory (F7), erase (F8/Del) with its progress box and query, and File
//! Attributes (Alt+E), and the box a slow read or write of one file puts up.
//!
//! A **group**, not a component: every member is its own component directory
//! in here, and this file re-exports none of them.  Reach a member through its
//! own directory:
//!
//! ```text
//! use crate::widgets::file_ops::copy_dialog::CopyDialog;
//! ```
//!
//! Beside them, `commands`: the commands the group's widgets handle -- a
//! module, not a component, since a command paints nothing.

pub mod attr_dialog;
pub mod commands;
pub mod copy_dialog;
pub mod copy_progress;
pub mod delete_dialog;
pub mod delete_progress;
pub mod erase_query;
pub mod link_dialog;
pub mod mkdir_dialog;
pub mod overwrite_query;
pub mod write_win;
