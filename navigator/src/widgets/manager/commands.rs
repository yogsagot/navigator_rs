//! The file manager's commands: what `Manager` handles, and DOS Navigator's
//! panel keys that nothing handles yet.
//!
//! Python's `navigator/widgets/manager/commands.py`.  The key bar commands
//! carry DOS Navigator's own captions as their titles -- the file panel's
//! status line, `StatusDef hcFilePanel` in `DN.DNR` -- because the key bar is
//! where they are read.  A command nobody handles is a disabled one, so the
//! key bar shows the unwritten ones in the status line's *Disabled* colour
//! until they exist.  That is the original behaving as it did whenever a
//! command was unavailable, not a placeholder look.  `Rescan` is the tree
//! window's Ctrl+R too.

use navkit::commands::Command;
use navkit::events::CustomEvent;

use crate::commands::commands;
// Shared with the editor, which answers it too; named here as well for the
// key table and the menu that bind it.
pub use crate::commands::PrintFile;

commands! {
    UserMenu => "User";
    View => "View";
    /// File > View > As Text: `cmViewText`, the viewer opened in text mode.
    ViewAsText => "";
    /// File > View > As Hex: `cmViewHex`, the viewer opened in hex mode.
    ViewAsHex => "";
    Edit => "Edit";
    Copy => "Copy";
    RenameMove => "Ren";
    /// Shift+F5: a symbolic link to each selected entry.  A departure.
    ///
    /// DOS Navigator had no such command -- DOS had no links -- and the key
    /// was `cmPanelLongCopy`'s, *Split/combine*, which spread a file too big
    /// for one floppy across several and is not ported.
    MakeLink => "SymLnk";
    /// Alt+E: *File Attributes*, DN's `cmSetFAttr`, read for Linux.
    ///
    /// The mode bits, owner, group and modification time of the selection --
    /// a departure in what it edits, since DN's were the four DOS attributes.
    /// On the key bar's Alt row, which `StatusDef hcFilePanel`'s never was --
    /// and which, at 80 columns, now closes before *Exit*.
    ChangeAttributes => "Attr";
    MakeDirectory => "MkDir";
    /// Tab: move the keyboard to the other panel.
    SwitchPanel => "";
    /// Ctrl+R: read the active panel's directory again.
    Rescan => "Re-read";
    /// Alt+T: choose a directory from a tree, and send the active panel there.
    ///
    /// DOS Navigator's `cmChangeDir`, Panel > Change directory.  Untitled, as
    /// `StatusDef hcFilePanel` left Alt-T off its Alt row.
    ChangeDirectory => "";
    /// Ctrl+T: the passive panel becomes a directory tree, or a panel again.
    ///
    /// DOS Navigator's `cmDirTree`, Manager > Directory tree.
    ToggleTree => "Tree";
    /// Ctrl+F1: hide the left side of the file manager, or show it again.
    ///
    /// DOS Navigator's `cmHideLeft`, Manager > Show/hide left panel.
    /// Untitled, as `StatusDef hcFilePanel` left Ctrl-F1 off its Ctrl row.
    HideLeft => "";
    /// Ctrl+F2: hide the right side of the file manager, or show it again.
    ///
    /// DOS Navigator's `cmHideRight`, Manager > Show/hide right panel.
    HideRight => "";
    /// Alt+G: the bytes under the directory at the cursor and the tagged
    /// ones.
    ///
    /// DOS Navigator's `cmCountLen`, Panel > Count directory length.
    CountLength => "";
    /// Panel > Compare directories: tag what each panel has that the other
    /// lacks or has older.
    ///
    /// DOS Navigator's `cmCompareDir`.  Its Ctrl+C is not bound: that key is
    /// kept for copying to the clipboard.
    CompareDir => "";
    /// Shift+Enter in a *Find:* listing: the other panel goes to the file.
    /// DOS Navigator's `cmChangeInactive`, `cmFindGotoFile` sent to the
    /// passive panel.
    ChangeInactive => "";
    /// Alt+V, Panel > Read file list: the list file at the cursor as a
    /// listing.
    ///
    /// DOS Navigator's `cmPanelMakeList` (`TFindDrive.InitList`).
    ReadFileList => "";
    /// Ctrl+U: the two sides change places.
    ///
    /// DOS Navigator's `cmSwapPanels`, Manager > Swap panels.
    SwapPanels => "";
    /// Ctrl+P: hide the side without the keyboard, or show it again.
    ///
    /// DOS Navigator's `cmSwitchOther`, Manager > Show/hide inactive panel.
    HideInactive => "";
    /// Shift+F4: edit a file whose name is asked for, new or not.
    ///
    /// DOS Navigator's `cmXEditFile`, File > Edit > Edit new file.
    EditNamed => "Edit...";
}

// The file panel's modifier rows: the `-` (Alt), `+` (Ctrl) and `:` (Shift)
// items of `StatusDef hcFilePanel`, each titled as the original captioned it
// and none handled yet, so the key bar shows them greyed while the modifier
// is held.  The DOS Navigator command each stands for is named beside it.
commands! {
    /// Alt+B, `cmSortBy`.
    SortBy => "Sort";
    /// Alt+C, `cmChangeDrive`: the bookmarks, for the active panel.
    ///
    /// DOS Navigator's drive letters; [`crate::bookmarks`] has the
    /// departure.
    ChangeDrive => "Drive";
    /// Alt+F1, `cmChangeLeft`: the bookmarks, for the left panel.
    ///
    /// Untitled, as `StatusDef hcFilePanel` left Alt-F1 off its Alt row.
    ChangeLeft => "";
    /// Alt+F2, `cmChangeRight`: the bookmarks, for the right panel.
    ChangeRight => "";
    /// Alt+S, `cmPanelSetup`.
    PanelSetup => "Setup";
    /// Alt+L, `cmMakeList`.
    MakeList => "List";
    /// Alt+F6, `cmFastRename`.
    FastRename => "Ren";
    /// Alt+F7, `cmFindFile`.
    FindFile => "Find";
    /// Ctrl+F6, `cmCalculator`.
    Calculator => "Calc";
    /// Ctrl+L, `cmDiskInfo`.
    DiskInfo => "Info";
    /// Ctrl+Q, `cmQuickView`.
    QuickView => "Preview";
    /// Ctrl+Y, `cmToggleShowMode`.
    ToggleShowMode => "Show";
    /// Ctrl+H: show or hide the active panel's dot-files.
    ///
    /// DOS Navigator's nearest is `ossShowHidden`, a system option for every
    /// panel; this is per panel, as Ctrl+Y's show mode is, and the key is
    /// ours.  It was DN's *Directory Branch*, which does not exist yet and so
    /// gave it up.  A legacy terminal sends Ctrl+H as the byte 0x08, which
    /// reaches this only where the tty says Backspace is 0x7F --
    /// xfce4-terminal, GNOME Terminal, xterm -- and is Backspace anywhere
    /// else, where the menu is the way in.
    ToggleHidden => "Hidden";
    /// Shift+F1, `cmPanelArcFiles`.
    ArchiveFiles => "Arc";
    /// Shift+F2, `cmExtractArchive`.
    ExtractArchive => "Ext";
}

// -- tagging ------------------------------------------------------------------

commands! {
    /// Insert: tag the file under the cursor, or untag it, and step down.
    ///
    /// DN handled `kbIns` in `TFilePanel.HandleEvent` rather than through a
    /// command; it is one here so the key lives in a key table like the rest.
    ToggleMark => "";
}

/// Declare the group-tagging commands: each has `by_key` beside its own flag.
macro_rules! group_commands {
    ($($(#[$doc:meta])* $name:ident { $(#[$field_doc:meta])* $field:ident };)*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub struct $name {
            $(#[$field_doc])*
            pub $field: bool,
            /// The Gray key sent it rather than the menu: the key is also a
            /// character, and with text on the command line it types there
            /// instead (a departure -- DN's panel always took it).
            pub by_key: bool,
        }

        impl CustomEvent for $name {}

        impl Command for $name {
            fn title(&self) -> &'static str {
                ""
            }
        }
    )*};
}

group_commands! {
    /// Gray `+`, `cmPanelSelect`: tag every file a mask matches.
    SelectGroup {
        /// Shift held, which opened DN's dialog with *Except mask* already
        /// ticked (`SelectFiles`'s `XORs`).
        invert
    };
    /// Gray `-`, `cmPanelUnselect`: untag everything a mask matches.  The
    /// fields are [`SelectGroup`]'s.
    UnselectGroup {
        /// As [`SelectGroup::invert`].
        invert
    };
    /// Gray `*`, `cmPanelInvertSel`: tag what is untagged, and untag the rest.
    InvertSelection {
        /// Ctrl held (`kbCtrlGAst`), which took directories in too; the plain
        /// key and the menu leave them as they are.
        directories
    };
}

/// Ctrl+PgUp, `_CtrlPgUp`: the parent directory, the cursor on the one just
/// left.
///
/// Backspace too, DN's `kbBack` under `fmoBackGoesBack`, which ran
/// `_CtrlPgUp` when `CmdLine.Str` was empty or Shift was held (`ShiftState
/// and 3 <> 0`) and otherwise left the key to the command line.  `by_key` is
/// that Backspace, as it is for [`SelectGroup`]: with text on the line it
/// steps aside.  Ctrl+PgUp and Shift+Backspace never do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GoParent {
    pub by_key: bool,
}

impl CustomEvent for GoParent {}

impl Command for GoParent {
    fn title(&self) -> &'static str {
        ""
    }
}

/// F8, `cmPanelErase`: the selection, after the Delete dialog asks.
///
/// Del too, DN's `fmoDelErase`, on by default, which erased only while
/// `CmdLine.Str` was empty.  `by_key` is that Del, as it is for
/// [`GoParent`]'s Backspace: with text on the line it steps aside and the key
/// deletes a character there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Delete {
    pub by_key: bool,
}

impl CustomEvent for Delete {}

impl Command for Delete {
    fn title(&self) -> &'static str {
        "Del"
    }
}

/// Shift+F8, `cmSingleDel`: the file under the cursor, not the selection.
///
/// Shift+Del too, the File menu's key for it.  `by_key` is that Shift+Del,
/// which steps aside while the command line has text, where it cuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeleteSingle {
    pub by_key: bool,
}

impl CustomEvent for DeleteSingle {}

impl Command for DeleteSingle {
    fn title(&self) -> &'static str {
        "Del"
    }
}

/// Left and Right in the simple and the detailed modes: scroll every name in
/// the active panel a cell along, so a name cut short can be read to its
/// end.  Not DN's -- its names were 8.3 and always fitted.
///
/// `step` is -1 for Left and 1 for Right.  Like Backspace's [`GoParent`],
/// the key steps aside while the command line has text, and it does when
/// there is nothing to scroll that way, so the caret moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollNames {
    pub step: i32,
}

impl Default for ScrollNames {
    fn default() -> ScrollNames {
        ScrollNames { step: 1 }
    }
}

impl CustomEvent for ScrollNames {}

impl Command for ScrollNames {
    fn title(&self) -> &'static str {
        ""
    }
}
