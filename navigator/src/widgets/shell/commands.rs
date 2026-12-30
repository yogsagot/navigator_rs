//! The shell's commands: what `Shell` handles.
//!
//! Python's `navigator/widgets/shell/commands.py`.  The command line's own --
//! run, complete, Home and End, the name typed onto it -- and the screen-wide
//! ones: About, a new file manager, the tree window, Space's tag, which is
//! the command line's rule, and the Options setup dialogs.  See [`crate::commands`] for where the rest
//! live.

use crate::commands::commands;

commands! {
    /// ≡ > About: DOS Navigator's `cmAbout`, the name, version and author.
    About => "About";
    /// Options > Global menu definition: the global `dn.mnu` in an editor.
    ///
    /// DOS Navigator's `cmMenuFileEdit`; F4 in the global user menu too.
    MenuFileEdit => "";
    /// Options > Local menu definition: the active panel's `dn.mnu` in an
    /// editor.
    ///
    /// DOS Navigator's `cmLocalMenuFileEdit`; F4 in a local user menu too.
    LocalMenuFileEdit => "";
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
    /// Ctrl+F3: another file manager window, the size of the desktop.
    ///
    /// DOS Navigator's `cmCreatePanel`, Manager > New.
    NewManager => "New Manager";
    /// Alt+PgDn: *File View History*, DOS Navigator's `cmViewHistory`.
    ///
    /// The files viewed, newest first; *Open* views one again as it was left.
    ViewHistory => "View History";
    /// Alt+PgUp: *File Edit History*, DOS Navigator's `cmEditHistory`.
    EditHistory => "Edit History";
    /// Disk > Directory tree: a *Directory Tree* window on the desktop.
    ///
    /// DOS Navigator's `cmCreateTree` -- here opening the `TTreeWindow` that
    /// 1.51 defined and never used.
    OpenTreeWindow => "Tree";
    /// Space with the command line empty: [`ToggleMark`].
    ///
    /// [`ToggleMark`]: crate::widgets::manager::commands::ToggleMark
    ///
    /// DN's `fmoSpaceToggle`, on by default: `kbSpace` shared `kbIns`'s
    /// branch but gave up whenever `CmdLine.Str` was not empty, so that a
    /// blank typed into a command still reached it.  A command of its own
    /// because that condition is the command line's, and `Shell` -- which
    /// owns the line -- is what handles it.
    ToggleMarkBySpace => "";
}

// -- Options > Configuration and Options > File Manager ------------------------
//
// Each opens one setup dialog over a section of `navigator.ini`
// (`crate::settings`) and saves that section when it is accepted.

commands! {
    /// Options > Configuration > System Setup: DOS Navigator's
    /// `cmSystemSetup`.
    SystemSetup => "System Setup";
    /// Options > Configuration > Startup: DOS Navigator's `cmStartup`.
    StartupSetup => "Startup";
    /// Options > Configuration > Interface: DOS Navigator's
    /// `cmInterfaceSetup`.
    InterfaceSetup => "Interface";
    /// Options > Configuration > Confirmations: DOS Navigator's
    /// `cmSetupConfirmation`.
    SetupConfirmation => "Confirmations";
    /// Options > Configuration > Editor/Viewer: DOS Navigator's
    /// `cmEditorDefaults`.
    EditorDefaults => "Editor/Viewer";
    /// Options > File Manager > Setup: DOS Navigator's `cmFMSetup`.
    ///
    /// Spelled out, as Python's is, whose handler name `FMSetup` would turn
    /// into `on_f_m_setup`.
    FileManagerSetup => "File Manager Setup";
    /// Options > File Manager > Information panel: DOS Navigator's
    /// `cmDriveInfoSetup`.
    DriveInfoSetup => "Information Panel";
    /// Options > File Manager > New Manager defaults: DOS Navigator's
    /// `cmFMDefaults`.
    FileManagerDefaults => "Panel Defaults";
}
