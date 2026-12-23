//! The commands the widget library runs: Turbo Vision's window and dialog set.
//!
//! Python's `navml/commands.py`.  Named after `cmClose`, `cmZoom`,
//! `cmResize`, `cmNext`, `cmPrev`, `cmCancel`, `cmDefault` and `cmMenu`, with `Window`
//! spelled out where the bare word would be a handler name somebody else
//! already means -- `Resize` would be `on_resize`, which is
//! [`navkit::events::ResizeEvent`]'s.  Tab and Shift+Tab are commands here
//! too, where Turbo Vision had `TGroup` select the next view directly: as
//! commands they are rebindable, and a dialog that wants Tab for itself can
//! take the key without overriding a method.
//!
//! A module rather than a component directory, because a command paints
//! nothing and is no component; it sits beside [`crate::component`] as the
//! library's other piece of support.  The application's own commands -- Copy,
//! Mkdir, Quit -- are the application's, and live with it.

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
    /// Close the active window.  Vetoed by a window that is not closable.
    CloseWindow => "Close";
    /// Zoom the active window, or restore it.
    ZoomWindow => "Zoom";
    /// Move and size the active window from the keyboard.
    ///
    /// Untitled, like the two below: Turbo Vision's status lines bind
    /// `kbCtrlF5`, `kbF6` and `kbShiftF6` with an empty caption, and DOS
    /// Navigator's `kbCtrlF5`, `kbF9` and `kbShiftF9` likewise, so a key bar
    /// never shows them.
    SizeMoveWindow => "";
    /// Bring the next window forward.
    NextWindow => "";
    /// Bring the previous window forward.
    PreviousWindow => "";
    /// List the windows on the desktop, to switch to one or close one.
    ///
    /// DOS Navigator's `cmWindowManager`, Window > List (Alt-0).
    WindowManager => "List";
    /// Lay the tileable windows side by side over the whole desktop.
    ///
    /// DOS Navigator's `cmTile`, Window > Tile.  Like the two below it has no
    /// key, because the original bound none.
    TileWindows => "Tile";
    /// Stack the tileable windows, each one cell down and right of the one
    /// under it.
    ///
    /// DOS Navigator's `cmCascade`, Window > Cascade.
    CascadeWindows => "Cascade";
    /// Close every window that can be closed.
    ///
    /// DOS Navigator's `cmClearDesktop`, Window > Close all: a `cmClose`
    /// broadcast, so a window without a close icon stays.
    CloseAllWindows => "Close all";
    /// Dismiss a dialog without an answer.
    Cancel => "Cancel";
    /// Press a dialog's default button, wherever the focus is.
    Default => "OK";
    /// Highlight the menu bar's first entry and give it the keyboard:
    /// `cmMenu`.  Handled by whoever holds the bar, since a bar is nowhere
    /// near the focus.
    OpenMenu => "Menu";
    /// Move the keyboard to the next control.
    SelectNext => "";
    /// Move the keyboard to the previous control.
    SelectPrevious => "";
    /// Ctrl+S: type the start of a name and the cursor jumps to it.
    ///
    /// Midnight Commander's key and its rules -- a file panel's and a tree's
    /// alike, which is why it is the library's.  DOS Navigator 1.51's panel
    /// quick search -- the *Quick search* choice in `dlgPanelSetup`, started
    /// by an Alt+letter -- has no handler in the published source to follow;
    /// its tree's does (`TREE.PAS`), and the tree follows it.
    QuickSearch => "Search";
}
