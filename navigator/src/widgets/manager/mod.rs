//! The file manager window: `Manager`, the two `Panel`s it holds, and the
//! *Select group* dialog the panels ask their masks with.
//!
//! A **group**, not a component: every member is its own component directory
//! in here, and this file re-exports none of them.  Reach a member through its
//! own directory:
//!
//! ```text
//! use crate::widgets::manager::panel::Panel;
//! ```

#[allow(clippy::module_inception)]
pub mod manager;
pub mod panel;
pub mod select_dialog;
