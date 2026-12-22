//! The layout containers: widgets whose one job is placing their children.
//!
//! A **group**, not a component: every layout is its own component directory
//! in here, beside the `layout` base they share.  Reach a layout through
//! `navml::widgets` or through its own directory:
//!
//! ```text
//! use navml::widgets::HorizontalLayout;
//! use navml::widgets::layout::horizontal_layout::HorizontalLayout;
//! ```

pub mod dock_layout;
pub mod grid_layout;
pub mod horizontal_layout;
#[allow(clippy::module_inception)]
pub mod layout;
pub mod stack_layout;
pub mod vertical_layout;

pub use layout::{BASIS, GROW};
