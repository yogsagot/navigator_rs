//! The `MenuItem` component, and `MenuNode`, what every menu entry is.

#[allow(clippy::module_inception)]
pub mod menu_item;

pub use menu_item::{MenuCommand, MenuItem, MenuNode};
