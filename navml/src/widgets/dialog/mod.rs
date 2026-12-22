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

pub mod button;
pub mod check_boxes;
pub mod cluster;
pub mod control;
#[allow(clippy::module_inception)]
pub mod dialog;
pub mod field;
pub mod history;
pub mod input_line;
pub mod label;
pub mod list_viewer;
pub mod modal;
pub mod radio_buttons;
pub mod scroll_bar;
pub mod static_text;
pub mod tree_view;
