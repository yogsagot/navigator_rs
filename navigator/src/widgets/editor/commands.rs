//! The editor's commands: what `FileEditor` and `EditWindow` handle.
//!
//! Python's `navigator/widgets/editor/commands.py`.
//!
//! `EDITOR COMMANDS` in `DN.DNR` and `StatusDef hcEditor`: one command per `cm*`
//! the editor answers, named after it.  The movements carry `extend`, which is
//! what Shift held with the key makes of them -- DN read the shift state off
//! the BIOS (`BMarking`); a key table says it with a second binding.

use navkit::commands::Command;
// Shared with the shell, which answers it too; named here as well for the
// key table and the menu that bind it.
pub use crate::commands::AsciiTable;
use navkit::events::CustomEvent;

use crate::commands::commands;

/// Declare cursor movements: Python's `EditorMovement` subclasses, each with
/// `extend`, untitled.  Rust has no base class to share the field, so each
/// carries its own.
macro_rules! movements {
    ($($(#[$doc:meta])* $name:ident;)*) => {
        /// The `extend` of `command` if it is a movement: what Python's
        /// `_marking` reads off the event.
        pub fn movement_extend(command: &dyn std::any::Any) -> Option<bool> {
            $(
                if let Some(movement) = command.downcast_ref::<$name>() {
                    return Some(movement.extend);
                }
            )*
            None
        }
        $(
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
        )*
    };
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
    /// `cmDuplicateLine`: F6, Editor > Misc > *Duplicate line* -- a copy of
    /// the cursor's line under it, the cursor staying put.
    DuplicateLine => "Dupe";
    /// `cmDeleteLine`: ^Y.
    DeleteLine => "";
    /// `cmDeltoEOLN`: ^Q^Y.
    DeleteToEnd => "";
    /// `cmSwitchIns`: Ins, ^V -- insert and overwrite.
    SwitchInsert => "";
    /// `cmCut`: Shift+Del -- the block to the clipboard, and out of the text.
    ///
    /// Not `Cut`/`Copy`/`Paste`: `Copy` is F5's.
    ClipboardCut => "Cut";
    /// `cmCopy`: Ctrl+Ins -- the block to the clipboard.
    ClipboardCopy => "Copy";
    /// `cmPaste`: Shift+Ins -- the clipboard at the cursor.
    ClipboardPaste => "Paste";
    /// `cmClear`: Ctrl+Del, ^K^Y -- the block out of the text, the clipboard
    /// untouched.
    Clear => "Clear";
    // -- the ^K and ^Q block commands --
    //
    // WordStar's two-key commands, which DN's `EDITOR COMMANDS` kept: Ctrl+K
    // then a letter, the letter with or without Ctrl.  Each named after its
    // `cm*` in that table.
    /// `cmBlockStart`: ^K^B -- the block begins at the cursor.
    BlockStart => "Block start";
    /// `cmBlockEnd`: ^K^K -- the block ends at the cursor.
    BlockEnd => "Block end";
    /// `cmHideBlock`: ^K^H, Alt+H -- the block hidden, or shown again.
    HideBlock => "Hide block";
    /// `cmCopyBlock`: ^K^C -- a copy of the block at the cursor, marked in
    /// its place.
    CopyBlock => "Copy block";
    /// `cmMoveBlock`: ^K^V -- the block moved to the cursor.
    MoveBlock => "Move block";
    /// `cmIndentBlock`: ^K^I -- every line of the block a column further
    /// right.
    IndentBlock => "Indent";
    /// `cmUnindentBlock`: ^K^U -- every line of the block a column further
    /// left, where a blank allows.
    UnindentBlock => "Unindent";
    /// `cmUpcaseBlock`: ^K^[ -- the block in upper case.
    UpcaseBlock => "Uppercase";
    /// `cmLowcaseBlock`: ^K^] -- the block in lower case.
    LowcaseBlock => "Lowercase";
    /// `cmCapitalizeBlock`: ^K^\\ -- each word of the block capitalised.
    CapitalizeBlock => "Capitalize";
    /// `cmUpWord`: Ctrl+[, Editor > Misc > Uppercase > *Word*.
    UpWord => "Uppercase word";
    /// `cmLowWord`: Ctrl+], Editor > Misc > Lowercase > *Word*.
    LowWord => "Lowercase word";
    /// `cmCapWord`: Ctrl+\\, Alt+/, Editor > Misc > Capitalize > *Word*.
    CapWord => "Capitalize word";
    /// `cmUpString`: Ctrl+Shift+[, Editor > Misc > Uppercase > *Line*.
    UpString => "Uppercase line";
    /// `cmLowString`: Ctrl+Shift+], Editor > Misc > Lowercase > *Line*.
    LowString => "Lowercase line";
    /// `cmCapString`: Ctrl+Shift+\\, Editor > Misc > Capitalize > *Line*.
    CapString => "Capitalize line";
    /// `cmSortBlock`: ^K^S, Alt+T -- the column block's lines sorted by its
    /// columns.
    SortBlock => "Sort";
    /// `cmCalcBlock`: Alt+Ins, Block > *Calculate sum* -- the column block's
    /// numbers added up, the sum to the clipboard.  (DN's table also gave it
    /// ^K^U, which `cmUnindentBlock` had first and its menu shows.)
    CalcBlock => "Calculate sum";
    /// `cmPrintBlock`: ^K^P, Shift+F8 -- the block to the printer.
    PrintBlock => "Print Block";
    /// `cmBracketPair`: Alt+Left, Alt+Right, ^Q[, ^Q^] -- the cursor to the
    /// bracket that pairs with the one under it.
    BracketPair => "Bracket pair";
    /// `cmStartSearch`: F7, ^Q^F, Editor > Search > *Find...*.
    StartSearch => "Search";
    /// `cmReplace`: Ctrl+F7, ^Q^A, Editor > Search > *Replace...*.
    Replace => "Replace";
    /// `cmContSearch`: Shift+F7, Editor > Search > *Search again* -- the last
    /// search, its replacement included, from the cursor.
    ContSearch => "Cont. Search";
    /// `cmReverseSearch`: Alt+F7, ^Q^R, Editor > Search > *Reversed search*
    /// -- the last search once the other way.
    ReverseSearch => "Rev. Search";
    /// `cmFJustify`: Alt+J, ^B^J -- the block one paragraph, justified to the
    /// margins.
    FJustify => "Justify";
    /// `cmFRight`: Alt+R, ^B^R -- the block one paragraph, against the right
    /// margin.
    FRight => "Right";
    /// `cmFLeft`: Alt+L, ^B^L -- the block one paragraph, from the left
    /// margin.
    FLeft => "Left";
    /// `cmFCenter`: Alt+C, ^B^C -- the block one paragraph, centred between
    /// the margins.
    FCenter => "Center";
    /// `cmSwitchDrawMode`: F4, ^Q^M, Editor > Misc > *Line Drawing* -- off,
    /// single lines, double lines, and off again.
    SwitchDrawMode => "Line Drawing";
    /// `cmSwitchIndent`: Editor > Options > *Autoindent* (`AutoIndent`).
    SwitchIndent => "Autoindent";
    /// `cmSwitchBack`: Editor > Options > *Backspace indents* (`BackIndent`).
    SwitchBack => "Backspace indents";
    /// `cmSwitchFill`: Editor > Options > *Optimal fill* -- blanks written as
    /// tabs where they reach a tab stop (`OptimalFill`).
    SwitchFill => "Optimal fill";
    /// `cmSwitchHiLine`: Editor > Options > *Current line highlight*
    /// (`HiliteLine`).
    SwitchHiLine => "Current line highlight";
    /// `cmSwitchHiColumn`: Editor > Options > *Current column highlight*
    /// (`HiliteColumn`).
    SwitchHiColumn => "Current column highlight";
    /// `cmSwitchBrackets`: Editor > Options > *AutoBrackets* -- `(`, `{` and
    /// `[` typed with their closing partner (`AutoBrackets`).
    SwitchBrackets => "AutoBrackets";
    /// `cmSwitchSave`: Editor > Options > *Auto wrap* -- DN's name for the
    /// switch that wraps a line typed past the right margin (`AutoWrap`).
    SwitchSave => "Auto wrap";
    /// `cmSwitchWrap`: Editor > Options > *Justify on wrap* -- the line a wrap
    /// leaves behind widened to the margin (`AutoJustify`).
    SwitchWrap => "Justify on wrap";
    /// `cmSetMargins`: Editor > Paragraph > *Margins...* -- this editor's
    /// margins.
    SetMargins => "Margins";
    /// `cmGotoLineNumber`: Alt+G, Editor > Search > *Go to line number...*,
    /// or a click on the info line's line and column -- the cursor to a line
    /// asked for.
    GotoLineNumber => "Go to line";
    /// `cmMarkWord`: ^K^T -- the word at the cursor, marked.
    MarkWord => "Mark word";
    /// `cmMarkLine`: ^K^L -- the cursor's line, marked.
    MarkLine => "Mark line";
    /// `cmMoveBlockStart`: ^Q^B -- the cursor to the block's start.
    MoveBlockStart => "Block start";
    /// `cmMoveBlockEnd`: ^Q^K -- the cursor to the block's end.
    MoveBlockEnd => "Block end";
    /// `cmBlockRead`: ^K^R -- Editor > Edit > *Paste from...*: a file's text
    /// at the cursor, marked.
    BlockRead => "Read block";
    /// `cmBlockWrite`: ^K^W -- Editor > Edit > *Copy to...*: the block
    /// written to a file.
    BlockWrite => "Write block";
    /// `cmInsertDate`: ^Q^D -- Editor > Misc > *Insert date*: today's date at
    /// the cursor.
    InsertDate => "Insert date";
    /// `cmInsertTime`: ^Q^T -- Editor > Misc > *Insert time*: the time now at
    /// the cursor.
    InsertTime => "Insert time";
    /// `cmSwitchBlock`: ^B^V, Editor > Options > *Vertical blocks* -- column
    /// blocks or stream ones (`VertBlock`), the block marked kept and read
    /// the other way.
    SwitchBlock => "Vertical blocks";
    /// `cmUndo`: Alt+Backspace, ^Q^L.
    Undo => "Undo";
    /// `cmLoadText`: F3, Editor > File > *Open...* -- another file into this
    /// window.
    LoadText => "Open";
    /// `cmSaveTextAs`: Shift+F2, Editor > File > *Save as...* -- the text
    /// under a new name.
    SaveTextAs => "Save as";
    /// `cmSaveAll`: Ctrl+F2, Editor > File > *Save all* -- every editor's
    /// text saved.
    SaveAll => "Save all";
    /// `cmSaveText`: F2.
    SaveText => "Save";
}

/// `cmPlaceMarker`: ^K1 to ^K9 -- the cursor's place kept as marker *n*,
/// counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceMarker(pub usize);

impl Default for PlaceMarker {
    fn default() -> PlaceMarker {
        PlaceMarker(1)
    }
}

impl CustomEvent for PlaceMarker {}

impl Command for PlaceMarker {
    fn title(&self) -> &'static str {
        "Place marker"
    }
}

/// `cmGotoMarker`: ^Q1 to ^Q9 -- the cursor to marker *n*, centred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GotoMarker(pub usize);

impl Default for GotoMarker {
    fn default() -> GotoMarker {
        GotoMarker(1)
    }
}

impl CustomEvent for GotoMarker {}

impl Command for GotoMarker {
    fn title(&self) -> &'static str {
        "Go to marker"
    }
}
