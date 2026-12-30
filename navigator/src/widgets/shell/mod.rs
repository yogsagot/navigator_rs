//! The screen around the windows: the root `Shell`, the console behind the
//! desktop, the menu bar's `MainMenu` and `Clock`, the key bar, the command
//! line with its completion drop-down, the exit question, the file
//! histories' dialog, *ASCII Chart* with its grid, and the calculator window.
//!
//! A **group**, not a component: every member is its own component directory
//! in here, and this file re-exports none of them.  Reach a member through its
//! own directory:
//!
//! ```text
//! use crate::widgets::shell::shell::Shell;
//! ```
//!
//! Beside them, `commands`: the commands the group's widgets handle -- a
//! module, not a component, since a command paints nothing.

pub mod ascii_chart;
pub mod calculator_window;
pub mod char_table;
pub mod clock;
pub mod command_line;
pub mod commands;
pub mod completion_list;
pub mod console;
pub mod exit_dialog;
pub mod file_history_dialog;
pub mod file_record_list;
pub mod keybar;
pub mod main_menu;
pub mod menu_params_dialog;
#[allow(clippy::module_inception)]
pub mod shell;
