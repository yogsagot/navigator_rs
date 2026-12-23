//! The file operations' commands: what their dialogs handle.
//!
//! Python's `navigator/widgets/file_ops/commands.py`.

use crate::commands::commands;

commands! {
    /// F10 in the Copy dialog: pick where the files go from a tree.
    ///
    /// DOS Navigator's `cmTree`, which `StatusDef hcCopyDialog` put on F10
    /// and the dialog's *Tree* button sent too.
    ChooseTarget => "Tree";
}
