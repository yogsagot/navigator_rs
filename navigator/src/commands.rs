//! The application's own commands: what `Navigator` (`main.rs`) handles.
//!
//! Python's `navigator/commands.py`.  Help, the way out and Ctrl+O mean the
//! same wherever the focus is, so they are the application's, bound on its
//! key table.  Every other command lives with the widgets that handle it, one
//! `commands.rs` per group of `navigator/src/widgets/` -- `shell`, `manager`,
//! `viewer`, `editor` and `file_ops` -- and a command nobody handles yet
//! lives where its key table binds it.  A command is only a name; its code is
//! the handler.

use navkit::commands::Command;
use navkit::events::CustomEvent;

/// Declare unit-struct commands, each with its title.
///
/// Every group's `commands.rs` declares its own with it.
macro_rules! commands {
    ($($(#[$doc:meta])* $name:ident => $title:expr;)*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name;

        impl ::navkit::events::CustomEvent for $name {}

        impl ::navkit::commands::Command for $name {
            fn title(&self) -> &'static str {
                $title
            }
        }
    )*};
}

pub(crate) use commands;

commands! {
    Help => "Help";
    /// `cmPrintFile`: one command, as in DN, answered by whichever window
    /// has it -- the editor's F8 prints its text, the file manager's Ctrl+F9
    /// the file under the cursor.
    PrintFile => "Print";
    /// `cmASCIITable`: *ASCII Chart*, and the character picked typed where
    /// the keyboard is -- Ctrl+B and Utilities > *Character table* for the
    /// command line, Ctrl+P (and the info line's code, `cmSpecChar`) in the
    /// editor, which answers it nearer the keyboard.
    AsciiTable => "Character table";
    /// `cmOpenSmartpad`: Alt+Q, ≡ > *SmartPad (TM)* -- the notepad, opened or
    /// brought up.
    OpenSmartpad => "SmartPad";
    /// Ctrl+O: put the windows away to show the console, or bring them back.
    ToggleConsole => "";
}

/// Leave Navigator.
///
/// `desktop` marks the Alt+X binding, which quits only while the desktop is
/// what the user is looking at: with Ctrl+O's console over the windows,
/// Meta+X belongs to the program in it.  One command with a field rather
/// than two commands, because both mean *quit* and a key bar shows them as
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Quit {
    pub desktop: bool,
}

impl CustomEvent for Quit {}

impl Command for Quit {
    fn title(&self) -> &'static str {
        "Exit"
    }
}
