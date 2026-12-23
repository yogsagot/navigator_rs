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

use crate::widgets::viewer::file_viewer::ViewMode;

// The panel's quick search and the tree's are one command, so it is the
// library's: re-exported here, where the panel's key tables name it.
pub use navml::commands::QuickSearch;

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
    /// ≡ > About: DOS Navigator's `cmAbout`, the name, version and author.
    About => "About";
    UserMenu => "User";
    View => "View";
    /// File > View > As Text: `cmViewText`, the viewer opened in text mode.
    ViewAsText => "";
    /// File > View > As Hex: `cmViewHex`, the viewer opened in hex mode.
    ViewAsHex => "";

    // -- the file viewer ------------------------------------------------------
    //
    // `StatusDef hcView`: bound in `file_window.nml`, captioned as DN captioned
    // them there, so the key bar is the viewer's while a viewer has the
    // keyboard.

    /// F2, `cmUnWrap`: wrap long lines, or stop.
    Unwrap => "(Un)Wrap";
    /// F4, `cmHexMode`: text, hex, dump, and round again.
    HexMode => "Hex/ASCII/Dump";
    /// F5, `cmGotoCell`: go to a hex address.  Hex and dump only, as in DN.
    GotoAddress => "Goto";
    /// F6, `cmAddFilter`: no filter, `{ASCII}`, `{32-255}`.
    AddFilter => "Filter";
    /// F7, `cmSearchFor`: the *Find* dialog.
    SearchFor => "Search";
    /// Ctrl+F7, `cmReverseSearch`: the last search again, the other way.
    ReverseSearch => "Reverse Search";
    /// Shift+F7, `cmContinueSearch`: the last search again.
    ContinueSearch => "Continue Search";
    /// Ctrl+L: `cmContinueSearch` again, bound with no caption as DN bound it.
    SearchAgain => "";
    /// F3 in a viewer: close it, as Midnight Commander's F3 does.
    ///
    /// Not DOS Navigator's -- its `hcView` bound nothing to F3 -- and so bound
    /// with no caption: the key that opened the viewer closes it again, and
    /// the status line stays DN's.
    CloseViewer => "";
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
    /// Ctrl+O: put the windows away to show the console, or bring them back.
    ToggleConsole => "";
    /// Enter with something on the command line: run it.
    ///
    /// DOS Navigator's `cmExecCommandLine`, which the panel's own Enter sent
    /// first and fell back from when the line was blank (`FLPANELX.PAS`).
    /// Here that is a key table's rule rather than the panel's: bound on the
    /// application, so it is asked before the panel sees Enter, and disabled
    /// while the line is empty, so the key falls through to the panel.
    ExecuteCommandLine => "";
    /// Tab with something on the command line: complete the word at the
    /// caret.
    ///
    /// Not DOS Navigator's -- `TCommandLine` completed nothing, and Tab only
    /// ever switched panels.  Bound the way Enter is, so the rule is Enter's:
    /// with the line empty the command is disabled and Tab falls through to
    /// the panels, and with text on it the shell is asked what the word could
    /// be.
    CompleteCommandLine => "";
    /// Ctrl+Enter: the name under the panel's cursor, typed onto the command
    /// line.
    ///
    /// DOS Navigator's `_CtrlEnter` (`FLPANELX.PAS`) sending `cmInsertName`.
    /// On `..` it is the panel's own directory, whole.  Alt+Enter is bound to
    /// it as well, Midnight Commander's key for the same thing, because a
    /// terminal that does not speak the kitty keyboard protocol sends
    /// Ctrl+Enter as a plain Enter.
    InsertName => "";
    /// Ctrl+Shift+Enter: as [`InsertName`], but the whole path.
    ///
    /// `_CtrlEnter` with Shift held, which prefixed the panel's directory.
    InsertPath => "";
    /// Home with something on the command line: to its start, not the
    /// list's top.
    CommandLineHome => "";
    /// End with something on the command line: to its end, not the list's
    /// bottom.
    CommandLineEnd => "";
    /// Tab: move the keyboard to the other panel.
    SwitchPanel => "";
    /// Ctrl+R: read the active panel's directory again.
    Rescan => "Re-read";
    /// Alt+T: choose a directory from a tree, and send the active panel there.
    ///
    /// DOS Navigator's `cmChangeDir`, Panel > Change directory.  Untitled, as
    /// `StatusDef hcFilePanel` left Alt-T off its Alt row.
    ChangeDirectory => "";
    /// F10 in the Copy dialog: pick where the files go from a tree.
    ///
    /// DOS Navigator's `cmTree`, which `StatusDef hcCopyDialog` put on F10
    /// and the dialog's *Tree* button sent too.
    ChooseTarget => "Tree";
    /// Ctrl+F3: another file manager window, the size of the desktop.
    ///
    /// DOS Navigator's `cmCreatePanel`, Manager > New.
    NewManager => "New Manager";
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

/// View > Text, Hex or Dump: one of the modes F4 cycles through.  A menu
/// entry each, ticked while it is the viewer's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SetViewMode(pub ViewMode);

impl CustomEvent for SetViewMode {}

impl Command for SetViewMode {
    fn title(&self) -> &'static str {
        ""
    }
}

/// View > No filter, ASCII or 32-255: one of the filters F6 cycles
/// through, by its index in `FILTER_TAGS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SetViewFilter(pub u8);

impl CustomEvent for SetViewFilter {}

impl Command for SetViewFilter {
    fn title(&self) -> &'static str {
        ""
    }
}

// The file panel's modifier rows: the `-` (Alt), `+` (Ctrl) and `:` (Shift)
// items of `StatusDef hcFilePanel`, each titled as the original captioned it
// and none handled yet, so the key bar shows them greyed while the modifier
// is held.  The DOS Navigator command each stands for is named beside it.
commands! {
    /// Alt+B, `cmSortBy`.
    SortBy => "Sort";
    /// Alt+C, `cmChangeDrive`.
    ChangeDrive => "Drive";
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
    /// Ctrl+F9, `cmPrintFile`.
    PrintFile => "Print";
    /// Ctrl+K, `cmToggleDescriptions`.
    ToggleDescriptions => "Desc";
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
    /// Shift+F3, `cmPhoneBook`.
    PhoneBook => "Phones";
    /// Shift+F4, `cmXEditFile`: edit a file whose name is asked for.
    EditNamed => "Edit...";
    /// Shift+F6, `cmReanimator`.
    Reanimate => "Reanimate";
}

// -- tagging ------------------------------------------------------------------

commands! {
    /// Insert: tag the file under the cursor, or untag it, and step down.
    ///
    /// DN handled `kbIns` in `TFilePanel.HandleEvent` rather than through a
    /// command; it is one here so the key lives in a key table like the rest.
    ToggleMark => "";
    /// Space with the command line empty: [`ToggleMark`].
    ///
    /// DN's `fmoSpaceToggle`, on by default: `kbSpace` shared `kbIns`'s
    /// branch but gave up whenever `CmdLine.Str` was not empty, so that a
    /// blank typed into a command still reached it.  A command of its own
    /// because that condition is the command line's, and `Shell` -- which
    /// owns the line -- is what handles it.
    ToggleMarkBySpace => "";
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

// -- the editor --------------------------------------------------------------
//
// `EDITOR COMMANDS` in `DN.DNR` and `StatusDef hcEditor`: one command per `cm*`
// the editor answers, named after it.  The movements carry `extend`, which is
// what Shift held with the key makes of them -- DN read the shift state off
// the BIOS (`BMarking`); a key table says it with a second binding.

/// Declare cursor movements: Python's `EditorMovement` subclasses, each with
/// `extend`, untitled.  Rust has no base class to share the field, so each
/// carries its own.
macro_rules! movements {
    ($($(#[$doc:meta])* $name:ident;)*) => {$(
        $(#[$doc])*
        ///
        /// With `extend` it drags the block's end along.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub struct $name {
            pub extend: bool,
        }

        impl $name {
            /// The movement with Shift held.
            pub const EXTEND: $name = $name { extend: true };
        }

        impl CustomEvent for $name {}

        impl Command for $name {
            fn title(&self) -> &'static str {
                ""
            }
        }
    )*};
}

movements! {
    /// `cmMoveLeft`: Left, ^S.
    MoveLeft;
    /// `cmMoveRight`: Right, ^D.
    MoveRight;
    /// `cmMoveUp`: Up, ^E.
    MoveUp;
    /// `cmMoveDown`: Down, ^X.
    MoveDown;
    /// `cmWordLeft`: Ctrl+Left, ^A.
    WordLeft;
    /// `cmWordRight`: Ctrl+Right, ^F.
    WordRight;
    /// Home: the horizontal scroll bar's minimum in DN, the line's first
    /// column.
    LineStart;
    /// `cmEnd`: End, after the line's last non-blank.
    LineEnd;
    /// `cmPgUp`: PgUp, ^R.
    PageUp;
    /// `cmPgDn`: PgDn, ^C.
    PageDown;
    /// `cmCtrlHome`: Ctrl+Home, the top row on screen.
    ScreenTop;
    /// `cmCtrlEnd`: Ctrl+End, the bottom row on screen.
    ScreenBottom;
    /// Ctrl+PgUp: the vertical scroll bar's minimum in DN, the first line.
    TextStart;
    /// Ctrl+PgDn: the last line.
    TextEnd;
}

commands! {
    /// `cmScrollUp`: ^W, the text one line down under a cursor that stays.
    ScrollUp => "";
    /// `cmScrollDn`: ^Z.
    ScrollDown => "";
    /// `cmEnter`: Enter, and Ctrl+Enter, which DN kept for it whatever else.
    NewLine => "";
    /// `cmInsLine`: ^N, a line break after the cursor, which stays.
    InsertLine => "";
    /// `cmTab`: Tab, ^I.
    TabKey => "";
    /// `cmDelBackChar`: Backspace, ^H.
    DeleteBack => "";
    /// `cmDelChar`: Del, ^G.
    DeleteChar => "";
    /// `cmDelWordLeft`: Ctrl+Backspace.
    DeleteWordLeft => "";
    /// `cmDelWordRight`: ^T.
    DeleteWordRight => "";
    /// `cmDeleteLine`: ^Y.
    DeleteLine => "";
    /// `cmDeltoEOLN`: ^Q^Y.
    DeleteToEnd => "";
    /// `cmSwitchIns`: Ins, ^V -- insert and overwrite.
    SwitchInsert => "";
    /// `cmUndo`: Alt+Backspace, ^Q^L.
    Undo => "Undo";
    /// `cmSaveText`: F2.
    SaveText => "Save";
}
