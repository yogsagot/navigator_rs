//! The menu widgets: Turbo Vision's `TMenuBar`, `TMenuBox` and `TMenuPopup`,
//! and the tree they are read from.
//!
//! A **group**, not a component.  The tree is written in markup, one block
//! per entry:
//!
//! ```text
//! MenuBar:
//!     SubMenu:
//!         text: "~F~ile"
//!         MenuItem:
//!             text: "~M~ake directory"
//!             command: MakeDirectory
//!         MenuLine:
//! ```
//!
//! `SubMenu`, `MenuItem` and `MenuLine` are widgets that are never shown:
//! data in the tree, which the bar and the boxes it opens read and paint as
//! rows.  DOS Navigator's Colors dialog gives them the six *Menus* slots,
//! 2 to 7.  Every one is Rust only, as Python's are Python only.
//!
//! Beside them, `commands`: the commands the group's widgets handle -- a
//! module, not a component, since a command paints nothing.

pub mod commands;
pub mod menu_bar;
pub mod menu_box;
pub mod menu_item;
pub mod menu_line;
pub mod popup_menu;
pub mod sub_menu;
