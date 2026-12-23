//! The menu group's commands: what whoever holds a `MenuBar` handles.
//!
//! Python's `navml/widgets/menu/commands.py`.

use crate::commands::commands;

commands! {
    /// Highlight the menu bar's first entry and give it the keyboard:
    /// `cmMenu`.  Handled by whoever holds the bar, since a bar is nowhere
    /// near the focus.
    OpenMenu => "Menu";
}
