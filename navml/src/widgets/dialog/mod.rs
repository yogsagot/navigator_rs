//! The dialog widgets: the Colors dialog's *Dialogs* group, one component
//! each.
//!
//! A **group**, not a component: every control a dialog is made of lives in
//! here beside `Modal` and `Dialog` themselves.  Reach a component through
//! `navml::widgets` or through its own directory:
//!
//! ```text
//! use navml::widgets::Button;
//! use navml::widgets::dialog::button::Button;
//! ```
//!
//! Beside them, `commands`: the commands the group's widgets handle -- a
//! module, not a component, since a command paints nothing.

pub mod button;
pub mod check_boxes;
pub mod choice_field;
pub mod choice_line;
pub mod cluster;
pub mod commands;
pub mod control;
pub mod date_button;
pub mod date_field;
#[allow(clippy::module_inception)]
pub mod dialog;
pub mod drop_down;
pub mod field;
pub mod file_dialog;
pub mod file_list;
pub mod history;
pub mod input_line;
pub mod label;
pub mod list_viewer;
pub mod masked_field;
pub mod masked_line;
pub mod modal;
pub mod radio_buttons;
pub mod scroll_bar;
pub mod static_text;
pub mod time_button;
pub mod time_field;
pub mod tree_view;
