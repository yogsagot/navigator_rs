//! The `SubMenu` component, and the ways to change a menu after markup built
//! it.

#[allow(clippy::module_inception)]
pub mod sub_menu;

pub use sub_menu::{
    Anchor, Entry, MenuError, Place, SubMenu, add_entry, add_item, add_line, add_submenu,
    all_entries, clear, entries, entry, find, item_for, kind_of, move_entry, remove_entry, text_of,
};
