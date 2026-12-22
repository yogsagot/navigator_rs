//! What the user can ask Navigator for, by name rather than by key.
//!
//! Python's `navigator/commands.py`.  The key bar commands carry DOS
//! Navigator's own captions as their titles -- the file panel's status line,
//! `StatusDef hcFilePanel` in `DN.DNR` -- because the key bar is where they
//! are read.  Most of them have no handler yet -- View, Edit, Copy and
//! the rest are the file operations still to be written -- and a command
//! nobody handles is a disabled one, so the key bar shows them in the status
//! line's *Disabled* colour until they exist.  That is the original behaving
//! as it did whenever a command was unavailable, not a placeholder look.
//!
//! Where each is bound says whose it is: the panel commands on `Manager`,
//! since they act on a panel; Help, the menu and the way out on the
//! application, since they mean the same wherever the focus is.

use navkit::commands::Command;
use navkit::events::CustomEvent;

/// Declare unit-struct commands, each with its title.
macro_rules! commands {
    ($($(#[$doc:meta])* $name:ident => $title:expr;)*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name;

        impl CustomEvent for $name {}

        impl Command for $name {
            fn title(&self) -> &'static str {
                $title
            }
        }
    )*};
}

commands! {
    Help => "Help";
    UserMenu => "User";
    View => "View";
    Edit => "Edit";
    Copy => "Copy";
    RenameMove => "Ren";
    MakeDirectory => "MkDir";
    Delete => "Del";
    /// Ctrl+O: put the windows away to show the console, or bring them back.
    ToggleConsole => "";
    /// Tab: move the keyboard to the other panel.
    SwitchPanel => "";
    /// Ctrl+R: read the active panel's directory again.
    Rescan => "";
    /// Alt+T: choose a directory from a tree, and send the active panel there.
    ///
    /// DOS Navigator's `cmChangeDir`, Panel > Change directory.
    ChangeDirectory => "ChDir";
    /// Ctrl+F3: another file manager window, the size of the desktop.
    ///
    /// DOS Navigator's `cmCreatePanel`, Manager > New.
    NewManager => "New";
    /// Disk > Directory tree: a *Directory Tree* window on the desktop.
    ///
    /// DOS Navigator's `cmCreateTree` -- here opening the `TTreeWindow` that
    /// 1.51 defined and never used.
    OpenTreeWindow => "Tree";
    /// Ctrl+T: the passive panel becomes a directory tree, or a panel again.
    ///
    /// DOS Navigator's `cmDirTree`, Manager > Directory tree.
    ToggleTree => "Tree";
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
