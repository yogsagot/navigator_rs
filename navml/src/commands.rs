//! The library's top-level commands: Turbo Vision's window set, which
//! `Desktop` runs.
//!
//! Python's `navml/commands.py`.  Named after `cmClose`, `cmZoom`,
//! `cmResize`, `cmNext` and `cmPrev`, with `Window` spelled out where the
//! bare word would be a handler name somebody else already means -- `Resize`
//! would be `on_resize`, which is [`navkit::events::ResizeEvent`]'s.
//!
//! A module rather than a component directory, because a command paints
//! nothing and is no component; it sits beside [`crate::component`] as the
//! library's other piece of support.  It holds the commands of the
//! components at the top of `widgets/` -- `Window` and `Desktop` -- and every
//! other command lives with the group whose widget handles it, in that
//! group's `commands.rs`: [`crate::widgets::dialog::commands`],
//! [`crate::widgets::menu::commands`].  The application's own commands --
//! Copy, Mkdir, Quit -- are the application's, and live with it.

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
}
