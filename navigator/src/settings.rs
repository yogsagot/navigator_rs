//! Navigator's settings: `navigator.ini`, and the one object that holds them.
//!
//! DOS Navigator kept its setup in `DN.CFG`, a binary file of tagged records
//! (`DNUTIL.PAS`'s `WriteConfig`, the records in `STARTUP.PAS`).  **Storing
//! them as an ini file is a departure**: a text file under `~/.config` is what
//! a POSIX user expects to read, edit and keep in a dotfiles repository, and a
//! record layout copied byte for byte from Turbo Pascal would be none of
//! those.
//!
//! What is DN's is everything else.  The sections are DN's setup records, one
//! per *Options > Configuration* dialog, and their fields are those dialogs'
//! check boxes and lines **in the dialog's order**, so a dialog maps item *i*
//! of its `CheckBoxes` to field *i* ([`Section::to_bits`]).  The items that
//! only meant something on DOS -- XMS/EMS, video modes, overlays, Int28, the
//! CD player, the per-drive list, "fast" execution, advanced copy, blinking,
//! timeslicing, the drive line, `descript.ion` descriptions, the quick search
//! key and Alt/Ctrl difference -- are left out of both; [`OBSOLETE`] names
//! the ones an older `navigator.ini` may still hold.
//!
//! How it works:
//!
//! * [`shared`] is the thread's one instance, as `navml::history::shared` is
//!   (Python's process-wide `SETTINGS`).  `main` loads it before anything is
//!   built; each test has its own thread, and so its own defaults.
//! * Every field is a navkit [`Reactive`], so a binding can read one
//!   (`settings::shared().interface.clock.get()`) and follows a dialog's OK at
//!   once.  That replaces DN's `cmUpdateConfig` broadcast.
//! * The schema is the `section!` invocation: the field's name is the ini
//!   key, its type is how the value is read, and its doc string is the comment
//!   written on its line, at [`COMMENT_COLUMN`]; a section's title sits right
//!   under its header.
//! * [`Settings::save`] writes to a temporary file renamed over the old one.
//!   Saving one section re-reads the file first and replaces only that
//!   section, so an edit made by hand while Navigator runs survives a dialog's
//!   OK.  Keys and sections it does not know are carried over, but comments
//!   written by hand are not: the generated ones replace them.
//!
//! The file is read by hand, as Python's `configparser` reads it: `[section]`
//! headers, `key = value` or `key: value` (the key lower-cased), `#` and `;`
//! comments -- a whole line, or from a prefix at a line's start or after
//! whitespace (`inline_comment_prefixes`) -- a value continued on more-indented
//! lines, and a
//! repeated section or key refused.  Python's `[DEFAULT]` section, whose keys
//! `configparser` lends every other section, is a section like any other
//! here.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::reactive::Reactive;

/// The file's name, in the directory [`config_dir`] names.
pub const FILE_NAME: &str = "navigator.ini";

/// The column every option's comment starts at, after `key = value`.  A
/// longer line pushes its comment along, two spaces after the value.
pub const COMMENT_COLUMN: usize = 44;

/// What starts a comment after a value -- so a value cannot hold ` #` or
/// ` ;`, since everything from there on is read as the comment.
pub const INLINE_COMMENT_PREFIXES: [char; 2] = ['#', ';'];

/// Where `line`'s comment starts: the first prefix at the line's start or
/// after whitespace, as `configparser` looks for an inline one.
fn comment_start(line: &str) -> Option<usize> {
    let mut previous: Option<char> = None;
    for (at, character) in line.char_indices() {
        if INLINE_COMMENT_PREFIXES.contains(&character) && previous.is_none_or(char::is_whitespace)
        {
            return Some(at);
        }
        previous = Some(character);
    }
    None
}

/// `$XDG_CONFIG_HOME/navigator`, or `<home>/.config/navigator` without one.
///
/// The XDG Base Directory rule, which macOS terminal tools follow as well; an
/// unset or relative `XDG_CONFIG_HOME` is ignored, as the spec says.
pub fn config_dir_from(xdg_config_home: Option<&OsStr>, home: &Path) -> PathBuf {
    let root = match xdg_config_home.map(Path::new) {
        Some(base) if base.is_absolute() => base.to_path_buf(),
        _ => home.join(".config"),
    };
    root.join("navigator")
}

/// Where the settings live: [`config_dir_from`] over the environment.
///
/// A test points it at a directory of its own with [`hooks::CONFIG_DIR`],
/// where Python's conftest sets `XDG_CONFIG_HOME` -- the environment is the
/// process's, shared by the tests running beside it.  A test that forgets
/// panics rather than writing into the user's `~/.config`.
pub fn config_dir() -> PathBuf {
    if let Some(directory) = hooks::CONFIG_DIR.with(|cell| cell.borrow().clone()) {
        return directory;
    }
    if cfg!(test) {
        panic!("a test must not touch ~/.config: set settings::hooks::CONFIG_DIR");
    }
    let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    config_dir_from(std::env::var_os("XDG_CONFIG_HOME").as_deref(), &home)
}

/// Where `navigator.ini` lives unless `--config` says otherwise.
pub fn config_path() -> PathBuf {
    config_dir().join(FILE_NAME)
}

/// The database's file name, in [`state_dir`].
pub const DATABASE_NAME: &str = "navigator.db";

/// `$XDG_STATE_HOME/navigator`, or `<home>/.local/state/navigator` without
/// one.
///
/// Where XDG puts what a program remembers rather than what it is told --
/// histories, recently used -- which is what the database holds.  The same
/// rule as [`config_dir_from`] for an unset or relative variable.
pub fn state_dir_from(xdg_state_home: Option<&OsStr>, home: &Path) -> PathBuf {
    let root = match xdg_state_home.map(Path::new) {
        Some(base) if base.is_absolute() => base.to_path_buf(),
        _ => home.join(".local").join("state"),
    };
    root.join("navigator")
}

/// [`state_dir_from`] over the environment; a test points it elsewhere with
/// [`hooks::STATE_DIR`], and panics rather than touch `~/.local/state`
/// without.
pub fn state_dir() -> PathBuf {
    if let Some(directory) = hooks::STATE_DIR.with(|cell| cell.borrow().clone()) {
        return directory;
    }
    if cfg!(test) {
        panic!("a test must not touch ~/.local/state: set settings::hooks::STATE_DIR");
    }
    let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    state_dir_from(std::env::var_os("XDG_STATE_HOME").as_deref(), &home)
}

/// SmartPad's file: DN's `'SmartPad' + '.DN'`.
pub const SMARTPAD_NAME: &str = "SmartPad.DN";

/// SmartPad's file: in the directory `$SMARTPAD` names, as DN read it, else
/// beside the database -- where DN's fell back to its own directory.
pub fn smartpad_path() -> PathBuf {
    smartpad_path_from(
        hooks::SMARTPAD
            .with(|cell| cell.borrow().clone())
            .or_else(|| {
                // A test names its directory through the hook, never the
                // process's environment, which the parallel tests share.
                if cfg!(test) {
                    None
                } else {
                    std::env::var_os("SMARTPAD")
                }
            }),
    )
}

/// [`smartpad_path`] with `$SMARTPAD` given: blank is unset, a leading `~`
/// is the home directory.
pub fn smartpad_path_from(variable: Option<std::ffi::OsString>) -> PathBuf {
    let directory = variable
        .map(|value| value.to_string_lossy().trim().to_string())
        .filter(|value| !value.is_empty());
    match directory {
        Some(directory) => {
            PathBuf::from(crate::filecopy::expand_user(&directory)).join(SMARTPAD_NAME)
        }
        None => state_dir().join(SMARTPAD_NAME),
    }
}

/// Where the database lives unless `--database` says otherwise.
pub fn database_path() -> PathBuf {
    state_dir().join(DATABASE_NAME)
}

/// What tests replace, where Python's monkeypatch the environment.
pub(crate) mod hooks {
    use std::cell::RefCell;
    use std::path::PathBuf;

    thread_local! {
        /// The directory [`super::config_dir`] answers in place of the
        /// environment's.
        pub static CONFIG_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
        /// The directory [`super::state_dir`] answers in place of the
        /// environment's.
        pub static STATE_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
        /// `$SMARTPAD`, as [`super::smartpad_path`] reads it in place of the
        /// environment's.
        pub static SMARTPAD: RefCell<Option<std::ffi::OsString>> = const { RefCell::new(None) };
    }
}

// -- values -------------------------------------------------------------------

/// A setting's value, whatever its type: what a dialog hands back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Text(String),
}

/// Python's `repr` of a string, for the warnings: single quotes, unless the
/// text holds one and no double quote.
fn repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// A type a setting can have: how the file spells it, and back.
pub trait SettingType: Clone + PartialEq + 'static {
    /// `text` as this type; the message if it is not one.  `choices` limits
    /// a string to a set of words.
    fn parse(text: &str, choices: Option<&[&str]>) -> Result<Self, String>;
    /// This value as the ini file spells it.
    fn format(&self) -> String;
    fn into_value(self) -> Value;
    fn from_value(value: Value) -> Option<Self>;
}

impl SettingType for bool {
    /// `configparser`'s `BOOLEAN_STATES`, case ignored.
    fn parse(text: &str, _choices: Option<&[&str]>) -> Result<bool, String> {
        let text = text.trim();
        match text.to_lowercase().as_str() {
            "1" | "yes" | "true" | "on" => Ok(true),
            "0" | "no" | "false" | "off" => Ok(false),
            _ => Err(format!("expected yes or no, not {}", repr(text))),
        }
    }

    fn format(&self) -> String {
        if *self { "yes" } else { "no" }.to_string()
    }

    fn into_value(self) -> Value {
        Value::Bool(self)
    }

    fn from_value(value: Value) -> Option<bool> {
        match value {
            Value::Bool(value) => Some(value),
            _ => None,
        }
    }
}

impl SettingType for i32 {
    fn parse(text: &str, _choices: Option<&[&str]>) -> Result<i32, String> {
        let text = text.trim();
        text.parse()
            .map_err(|_| format!("invalid literal for int() with base 10: {}", repr(text)))
    }

    fn format(&self) -> String {
        self.to_string()
    }

    fn into_value(self) -> Value {
        Value::Int(self)
    }

    fn from_value(value: Value) -> Option<i32> {
        match value {
            Value::Int(value) => Some(value),
            _ => None,
        }
    }
}

impl SettingType for String {
    fn parse(text: &str, choices: Option<&[&str]>) -> Result<String, String> {
        let text = text.trim();
        let Some(choices) = choices else {
            return Ok(text.to_string());
        };
        let word = text.to_lowercase();
        if choices.contains(&word.as_str()) {
            Ok(word)
        } else {
            Err(format!(
                "expected one of {}, not {}",
                choices.join(", "),
                repr(text)
            ))
        }
    }

    fn format(&self) -> String {
        self.clone()
    }

    fn into_value(self) -> Value {
        Value::Text(self)
    }

    fn from_value(value: Value) -> Option<String> {
        match value {
            Value::Text(value) => Some(value),
            _ => None,
        }
    }
}

/// One key of `navigator.ini`, as the schema declares it.
#[derive(Debug, Clone, Copy)]
pub struct FieldInfo {
    pub key: &'static str,
    /// The comment above the key.
    pub doc: &'static str,
    /// The words a string may be.
    pub choices: Option<&'static [&'static str]>,
    /// False when nothing reads the setting yet, which the comment then
    /// tells whoever edits the file.
    pub honoured: bool,
}

impl FieldInfo {
    /// The comment written above the key.
    pub fn comment(&self) -> String {
        let mut text = self.doc.to_string();
        if let Some(choices) = self.choices {
            text.push_str(&format!(" ({})", choices.join(" / ")));
        }
        if !self.honoured {
            text.push_str(" -- stored, not yet honoured");
        }
        text
    }
}

/// One `[section]` of the file, and one DN setup record.
pub trait Section {
    /// The `[name]` in the file and the field on [`Settings`].
    fn name(&self) -> &'static str;
    /// The comment above the section header: what DN called the dialog.
    fn title(&self) -> &'static str;
    /// Every key, in declaration order.
    fn fields(&self) -> &'static [FieldInfo];
    /// `key`'s value, untracked; None for a key this section has not.
    fn get(&self, key: &str) -> Option<Value>;
    /// `key`'s default.
    fn default_of(&self, key: &str) -> Option<Value>;
    /// Assign `value` to `key`: a reactive write, so bindings follow.  Err
    /// for a key this section has not, or a value of the wrong type.
    fn set(&self, key: &str, value: Value) -> Result<(), String>;
    /// `text` read as `key`'s type, and assigned; None for an unknown key.
    fn parse_into(&self, key: &str, text: &str) -> Option<Result<(), String>>;
    /// `value` as the file spells it.
    fn format(&self, value: &Value) -> String {
        match value {
            Value::Bool(value) => value.format(),
            Value::Int(value) => value.format(),
            Value::Text(value) => value.clone(),
        }
    }

    fn values(&self) -> Vec<(&'static str, Value)> {
        self.fields()
            .iter()
            .map(|field| (field.key, self.get(field.key).expect("a declared key")))
            .collect()
    }

    /// Assign `values` by key.  A key this section has not is a mistake in
    /// whoever wrote the dialog, and panics in Python's words.
    fn update(&self, values: &[(&str, Value)]) {
        for (key, value) in values {
            if let Err(error) = self.set(key, value.clone()) {
                panic!("[{}] {error}", self.name());
            }
        }
    }

    fn reset(&self) {
        for field in self.fields() {
            let default = self.default_of(field.key).expect("a declared key");
            self.set(field.key, default).expect("its own default");
        }
    }

    /// The boolean fields `names` as a `CheckBoxes` value: bit *i* is name
    /// *i*.
    fn to_bits(&self, names: &[&str]) -> i64 {
        names
            .iter()
            .enumerate()
            .filter(|(_, name)| self.get(name) == Some(Value::Bool(true)))
            .map(|(index, _)| 1i64 << index)
            .sum()
    }
}

/// What a setup dialog's OK answers: each section's name and its new values
/// by key -- one section, or two for *Editor/Viewer*.
pub type Changes = Vec<(&'static str, Vec<(&'static str, Value)>)>;

/// A `CheckBoxes` value back into `(name, ticked)` pairs.
pub fn from_bits(names: &[&'static str], bits: i64) -> Vec<(&'static str, Value)> {
    names
        .iter()
        .enumerate()
        .map(|(index, &name)| (name, Value::Bool(bits >> index & 1 != 0)))
        .collect()
}

/// `text`, or the choice it stands for if it is a word an older file may
/// hold for one that replaced it: `aliases` maps old to new, matched as a
/// choice is, trimmed and case ignored.
fn resolve_alias<'a>(text: &'a str, aliases: &[(&str, &'static str)]) -> &'a str {
    let word = text.trim().to_lowercase();
    aliases
        .iter()
        .find(|(old, _)| *old == word)
        .map_or(text, |&(_, new)| new)
}

/// Declares a section: a struct of `Reactive` fields and its [`Section`]
/// implementation, from one line per key -- `key: type = default, "doc"`,
/// then `choices = WORDS`, `aliases = [(OLD, NEW)]` (a word an older file
/// may hold, read as the choice that replaced it, without a warning, and
/// written back new) and `honoured = false` where they apply.
macro_rules! section {
    (
        $(#[$meta:meta])*
        pub struct $name:ident($key:literal, $title:literal) {
            $(
                $(#[$field_meta:meta])*
                $field:ident: $type:ty = $default:expr, $doc:literal
                $(, choices = $choices:expr)? $(, aliases = $aliases:expr)?
                $(, honoured = $honoured:literal)?;
            )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy)]
        pub struct $name {
            $( $(#[$field_meta])* pub $field: Reactive<$type>, )*
        }

        impl $name {
            pub fn new() -> $name {
                $name {
                    $( $field: Reactive::new(<$type>::from($default))
                        .named(concat!(stringify!($name), ".", stringify!($field))), )*
                }
            }

            const FIELDS: &'static [FieldInfo] = &[
                $( FieldInfo {
                    key: stringify!($field),
                    doc: $doc,
                    choices: section!(@choices $($choices)?),
                    honoured: section!(@honoured $($honoured)?),
                }, )*
            ];
        }

        impl Default for $name {
            fn default() -> $name {
                $name::new()
            }
        }

        impl Section for $name {
            fn name(&self) -> &'static str {
                $key
            }

            fn title(&self) -> &'static str {
                $title
            }

            fn fields(&self) -> &'static [FieldInfo] {
                $name::FIELDS
            }

            fn get(&self, key: &str) -> Option<Value> {
                match key {
                    $( stringify!($field) => Some(self.$field.get_untracked().into_value()), )*
                    _ => None,
                }
            }

            fn default_of(&self, key: &str) -> Option<Value> {
                match key {
                    $( stringify!($field) => Some(<$type>::from($default).into_value()), )*
                    _ => None,
                }
            }

            fn set(&self, key: &str, value: Value) -> Result<(), String> {
                match key {
                    $( stringify!($field) => match <$type as SettingType>::from_value(value) {
                        Some(value) => {
                            self.$field.set(value);
                            Ok(())
                        }
                        None => Err(format!("{key} takes a {}", stringify!($type))),
                    }, )*
                    _ => Err(format!("has no setting {}", repr(key))),
                }
            }

            fn parse_into(&self, key: &str, text: &str) -> Option<Result<(), String>> {
                match key {
                    $( stringify!($field) => Some(
                        <$type as SettingType>::parse(
                            resolve_alias(text, section!(@aliases $($aliases)?)),
                            section!(@choices $($choices)?),
                        )
                            .map(|value| self.$field.set(value)),
                    ), )*
                    _ => None,
                }
            }
        }
    };
    (@choices) => { None };
    (@choices $choices:expr) => { Some($choices) };
    (@aliases) => { &[] };
    (@aliases $aliases:expr) => { $aliases };
    (@honoured) => { true };
    (@honoured $honoured:literal) => { $honoured };
}

// -- the sections ---------------------------------------------------------------

section! {
    /// What the command line's flags set, which DN kept under *Colors*.
    ///
    /// A flag still wins for the session it is given in, and is never
    /// written back here.
    pub struct AppearanceData(
        "appearance",
        "Appearance -- the --theme, --palette, --glyphs and --dim-modal flags"
    ) {
        theme: String = "default", "Colour scheme, one of `nav --list-themes`";
        palette: String = "dos",
            "What a colour name means: DN's VGA value, or the terminal's own scheme",
            choices = &["dos", "terminal"];
        glyphs: String = "auto", "Which characters the terminal's font draws",
            choices = &["auto", "ascii", "unicode", "nerd"];
        dim_modal: bool = true, "Paint what lies behind a dialog faint";
    }
}

section! {
    /// `dlgSystemSetup` / `TSystemData`.
    pub struct SystemData("system", "Options > Configuration > System Setup (DN's dlgSystemSetup)") {
        internal_editor: bool = true, "F4 opens the internal editor; off runs $EDITOR";
        internal_viewer: bool = true, "F3 opens the internal viewer; off runs $PAGER";
        /// DN's default was off, its own clipboard; Navigator has always used
        /// the desktop's, so on.
        system_clipboard: bool = true,
            "Copy to and paste from the desktop's clipboard; off, Navigator's own";
        /// DN's default was off; Navigator's panels have always shown them.
        show_hidden: bool = true, "A new panel shows hidden files (Ctrl+H toggles one)";
        /// DN flushed DOS's disk caches; on POSIX that is an fsync of what was written.
        flush_buffers: bool = true, "Sync each file to disk as it is copied";
        /// Not DN's: Midnight Commander's Ctrl+O, for whoever prefers it.
        internal_terminal: bool = true,
            "Ctrl+O shows the console inside Navigator; off hands the real terminal to the shell, as mc does";
        /// DN's `SwpDir`: where the shell's rc files and the user menu's script go.
        temp_dir: String = "", "Temporary directory; empty means $TMPDIR";
    }
}

impl SystemData {
    /// The *Options* cluster, in the dialog's order.
    pub const OPTIONS: &[&str] = &[
        "internal_editor",
        "internal_viewer",
        "system_clipboard",
        "show_hidden",
        "flush_buffers",
        "internal_terminal",
    ];
}

section! {
    /// `dlgStartupSetup` / `TStartupData`: its Load and Unload words.
    pub struct StartupData("startup", "Options > Configuration > Startup (DN's dlgStartupSetup)") {
        auto_user_menu: bool = false, "Auto run the User Menu", honoured = false;
        clear_history: bool = false, "Clear history on startup", honoured = false;
        inactivity_exit: bool = false, "Exit after an hour of inactivity", honoured = false;
        autosave_desktop: bool = false, "Save the desktop on exit", honoured = false;
        preserve_directory: bool = false,
            "Leave the shell in the active panel's directory", honoured = false;
    }
}

impl StartupData {
    pub const STARTUP: &[&str] = &["auto_user_menu", "clear_history"];
    pub const SHUTDOWN: &[&str] = &["inactivity_exit", "autosave_desktop", "preserve_directory"];
}

section! {
    /// `dlgInterfaceSetup` / `TInterfaceData.Options`.
    pub struct InterfaceData(
        "interface",
        "Options > Configuration > Interface (DN's dlgInterfaceSetup)"
    ) {
        clock: bool = true, "Show the clock at the menu bar's right end";
        /// DN's default hid it; Navigator has always shown it.
        hide_menu_bar: bool = false, "Hide the menu bar until F10";
        hide_status_line: bool = false, "Hide the key bar";
        esc_user_screen: bool = false, "Esc on an empty command line toggles the console";
        hide_command_line: bool = false, "Hide the command line, and type nothing on it";
        auto_hide_command_line: bool = false, "Hide the command line while it is empty";
        block_insert_cursor: bool = false, "Block cursor on the command line";
        /// Track records a file and lists it; these put a tracked file's
        /// window, scroll and cursor back when it opens again.  On by default,
        /// as the Track pair is, for the same reason.
        store_editor_position: bool = true,
            "Reopen a tracked file in the editor at its window, scroll and cursor";
        store_viewer_position: bool = true,
            "Reopen a tracked file in the viewer at its window, scroll and cursor";
        /// On by default, a departure from the option's place in the setup
        /// dialog's original record: a history nobody turned on is one nobody
        /// knows exists.
        track_editing: bool = true, "Track editing history: Alt+PgUp, modes restored";
        track_viewing: bool = true, "Track viewing history: Alt+PgDn, modes restored";
        track_directories: bool = false, "Track directories", honoured = false;
        /// A departure: DN fixed these at 20 (`MaxHistorySize`,
        /// `MaxEditHistorySize`), when every list sat in 64K of DOS memory.
        /// One size for every history; pinned entries are never counted out.
        history_size: i32 = 50,
            "Entries kept per history list: input lines, viewed and edited files";
    }
}

impl InterfaceData {
    pub const OPTIONS: &[&str] = &[
        "clock",
        "hide_menu_bar",
        "hide_status_line",
        "esc_user_screen",
        "hide_command_line",
        "auto_hide_command_line",
        "block_insert_cursor",
        "store_editor_position",
        "store_viewer_position",
        "track_editing",
        "track_viewing",
        "track_directories",
    ];
}

section! {
    /// `dlgConfirmations` / the `Confirms` word.
    pub struct ConfirmsData(
        "confirmations",
        "Options > Configuration > Confirmations (DN's dlgConfirmations)"
    ) {
        erase_single: bool = true, "Ask before erasing a single file";
        erase_multiple: bool = true, "Ask before erasing several files";
        erase_non_empty_dir: bool = true, "Ask before erasing a non-empty directory";
        erase_read_only: bool = true, "Ask before erasing a read-only file";
        create_dir: bool = false, "Ask before creating a missing target directory";
        drag_and_drop: bool = false, "Ask before drag-and-drop operations", honoured = false;
        exit: bool = true, "Ask before quitting Navigator";
    }
}

impl ConfirmsData {
    pub const OPTIONS: &[&str] = &[
        "erase_single",
        "erase_multiple",
        "erase_non_empty_dir",
        "erase_read_only",
        "create_dir",
        "drag_and_drop",
        "exit",
    ];
}

section! {
    /// `dlgEditorDefaults`' editor half / `TEditorDefaultsData`.
    pub struct EditorDefaultsData(
        "editor",
        "Options > Configuration > Editor/Viewer -- the editor (DN's dlgEditorDefaults)"
    ) {
        create_backup: bool = false, "F2 keeps the old file as NAME.bak";
        backspace_unindents: bool = true,
            "Backspace in the leading blanks goes back to the indent of a line above";
        auto_brackets: bool = false, "A new editor types ( { [ with their partner after them";
        auto_indent: bool = true, "Enter indents the new line as the one above";
        autowrap: bool = false, "A new editor wraps a line typed past the right margin";
        justify_on_wrap: bool = false, "A new editor widens the line a wrap leaves to the margin";
        vertical_blocks: bool = false, "Column blocks rather than stream ones";
        optimal_fill: bool = false, "A new editor writes blanks reaching a tab stop as a tab";
        highlight_line: bool = false, "A new editor highlights the cursor's line";
        highlight_column: bool = false, "A new editor highlights the cursor's column";
        persistent_blocks: bool = true,
            "The block stays when the cursor moves; off, typing replaces it";
        overwrite_blocks: bool = false, "With persistent blocks off, typing, pasting and Del replace the block";
        lock_file: bool = false,
            "An editor holds its file with an advisory lock other programs can see";
        left_margin: i32 = 0, "Left margin a new editor formats paragraphs to";
        right_margin: i32 = 78, "Right margin a new editor formats paragraphs to";
        paragraph: i32 = 5, "A justified paragraph's first-line indent in a new editor";
        /// DN's default was CR+LF; on POSIX a new line is LF.
        line_divisor: String = "lf", "Line ending of a file with none yet, a new one",
            choices = EditorDefaultsData::LINE_DIVISORS;
        tab_size: i32 = 8, "Tab size";
    }
}

impl EditorDefaultsData {
    pub const OPTIONS: &[&str] = &[
        "create_backup",
        "backspace_unindents",
        "auto_brackets",
        "auto_indent",
        "autowrap",
        "justify_on_wrap",
        "vertical_blocks",
        "optimal_fill",
        "highlight_line",
        "highlight_column",
        "persistent_blocks",
        "overwrite_blocks",
        "lock_file",
    ];
    /// DN's order was CR+LF, CR, LF; POSIX's own ending comes first here.
    pub const LINE_DIVISORS: &[&str] = &["lf", "crlf", "cr"];
    /// The three-digit masked lines.
    pub const NUMBERS: &[&str] = &["left_margin", "right_margin", "paragraph", "tab_size"];
}

section! {
    /// `dlgEditorDefaults`' viewer half / `ViOpt`.
    pub struct ViewerDefaultsData(
        "viewer",
        "Options > Configuration > Editor/Viewer -- the viewer (DN's dlgEditorDefaults)"
    ) {
        hex_mode: bool = false, "F3 opens in hex mode";
        wrap_lines: bool = false, "Wrap long lines";
    }
}

impl ViewerDefaultsData {
    pub const OPTIONS: &[&str] = &["hex_mode", "wrap_lines"];
}

section! {
    /// `dlgFMSetup` / `TFMSetup`.
    pub struct FMSetupData("file_manager", "Options > File Manager > Setup (DN's dlgFMSetup)") {
        auto_change_dir: bool = true, "Auto change directory", honoured = false;
        drag_drop_columns: bool = false, "Drag-and-drop from columns", honoured = false;
        beep_after_copy: bool = false, "Ring the terminal's bell after a copy", honoured = false;
        enter_opens_archive: bool = true, "Enter opens an archive", honoured = false;
        space_toggles_selection: bool = true,
            "Space tags the cursor's file while the command line is empty";
        del_erases: bool = true, "Del erases files while the command line is empty";
        use_arrows: bool = true, "Use the arrow keys", honoured = false;
        /// DN's default was off; Navigator's Backspace has always gone up.
        bs_upper_dir: bool = true,
            "Backspace goes to the parent directory while the command line is empty";
        column_titles: bool = true, "Column titles in the detailed and list modes";
        info_divider: bool = true, "Info divider", honoured = false;
        tag_character: bool = true, "Mark a tagged file with the tag sign";
        tag_sign: String = "√", "Tag sign; empty means √";
    }
}

impl FMSetupData {
    pub const BEHAVIOR: &[&str] = &[
        "auto_change_dir",
        "drag_drop_columns",
        "beep_after_copy",
        "enter_opens_archive",
        "space_toggles_selection",
        "del_erases",
        "use_arrows",
        "bs_upper_dir",
    ];
    pub const DISPLAY: &[&str] = &["column_titles", "info_divider", "tag_character"];
}

section! {
    /// `dlgFMDefaults` / `TPanelDefaultsData`: *New Manager defaults*.
    pub struct PanelDefaultsData(
        "panel_defaults",
        "Options > File Manager > New Manager defaults (DN's dlgFMDefaults)"
    ) {
        /// DN's default was the extension; Navigator's panels sort by name.
        sort_by: String = "name", "A new panel's order (Alt+B changes one panel's)",
            choices = PanelDefaultsData::SORT_BY, aliases = &[("group", "type")];
        directory_length: bool = false, "Directory length", honoured = false;
        current_file: bool = true, "The info line names the current file";
        selected_files: bool = true, "The info line totals the selected files";
        totals: bool = false, "Totals", honoured = false;
        free_space: bool = true, "Free space", honoured = false;
        files_highlight: bool = true, "Colour files by type";
        executables_first: bool = true,
            "Executables before the other files, by name, extension and type";
        archives_first: bool = true,
            "Archives before the other files, by name, extension and type";
        left_panel: String = "files", "Left panel in a new Manager",
            choices = PanelDefaultsData::LEFT_PANEL, aliases = &[("drive", "files")],
            honoured = false;
    }
}

impl PanelDefaultsData {
    /// DN's *Group* was the file-type group; "type" says so, where "group"
    /// would read as the file's Unix group.
    pub const SORT_BY: &[&str] = &["name", "extension", "size", "time", "type", "unsorted"];
    pub const DISPLAY: &[&str] = &[
        "directory_length",
        "current_file",
        "selected_files",
        "totals",
        "free_space",
        "files_highlight",
        "executables_first",
        "archives_first",
    ];
    /// DN's first choice was *Drive*, a panel of files; there are no drives here.
    pub const LEFT_PANEL: &[&str] = &["files", "info", "tree", "absent"];
}

section! {
    /// `dlgDriveInfoSetup` / `DriveInfoData`: what Ctrl+L's information panel
    /// shows.
    ///
    /// DN's eleven boxes less its *EMS* and *XMS Information*, which only
    /// meant something on DOS; the memory three are read for POSIX
    /// (`InfoPanel`).
    pub struct DriveInfoData(
        "drive_info",
        "Options > File Manager > Information panel (DN's dlgDriveInfoSetup)"
    ) {
        directory_title: bool = true, "The directory's name";
        totals: bool = true, "How many files it holds, and their bytes";
        volume_size: bool = true, "The file system's size";
        volume_free: bool = true, "Its free space";
        volume_label: bool = true, "Its label, or its device and type";
        total_memory: bool = true, "The machine's memory (DN's conventional memory)";
        user_memory: bool = true, "Memory available to programs (DN's memory for user)";
        navigator_memory: bool = true, "Memory Navigator takes";
        information_file: bool = true, "The directory's DirInfo or File_ID.DIZ";
    }
}

impl DriveInfoData {
    pub const OPTIONS: &[&str] = &[
        "directory_title",
        "totals",
        "volume_size",
        "volume_free",
        "volume_label",
        "total_memory",
        "user_memory",
        "navigator_memory",
        "information_file",
    ];
}

/// `(section, keys)` an older `navigator.ini` may hold for DN options that
/// only meant something on DOS.  [`Settings::load`] drops them rather than
/// keeping them as extras, so the next save leaves them out of the file.
pub const OBSOLETE: &[(&str, &[&str])] = &[
    ("system", &["fast_execution", "advanced_copy"]),
    ("startup", &["enable_blinking", "sleep_when_inactive"]),
    (
        "file_manager",
        &[
            "alt_difference",
            "ctrl_difference",
            "keep_descriptions",
            "drive_line",
            "quick_search",
            "description_files",
        ],
    ),
];

/// Whether `key` of section `name` is one of the [`OBSOLETE`] options.
fn is_obsolete(name: &str, key: &str) -> bool {
    OBSOLETE
        .iter()
        .any(|(section, keys)| *section == name && keys.contains(&key))
}

// -- reading an ini file --------------------------------------------------------

/// What reading a file can fail on: the file itself, or its not being an ini
/// file at all (Python's `configparser.Error`).
#[derive(Debug)]
pub enum LoadError {
    Io(io::Error),
    Format(String),
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Io(error) => write!(formatter, "{error}"),
            LoadError::Format(message) => formatter.write_str(message),
        }
    }
}

impl From<LoadError> for io::Error {
    fn from(error: LoadError) -> io::Error {
        match error {
            LoadError::Io(error) => error,
            LoadError::Format(message) => io::Error::new(io::ErrorKind::InvalidData, message),
        }
    }
}

/// Every section of an ini file and its `(key, value)` pairs, in order.
type Ini = Vec<(String, Vec<(String, String)>)>;

/// Read `text` as `configparser` reads it; the message if it will not do.
fn parse_ini(text: &str) -> Result<Ini, String> {
    let mut sections: Ini = Vec::new();
    // The option a more-indented line continues, and its line's indent.
    let mut current: Option<usize> = None;
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        // A comment, whole-line or inline, is cut off first; a line that was
        // only a comment does not end a continued value, a blank one does.
        let start = comment_start(raw);
        let raw = &raw[..start.unwrap_or(raw.len())];
        let stripped = raw.trim();
        if stripped.is_empty() {
            if start.is_none() {
                current = None;
            }
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        if let (Some(option_indent), Some((_, options))) = (current, sections.last_mut())
            && indent > option_indent
        {
            let (_, value) = options.last_mut().expect("the option being continued");
            value.push('\n');
            value.push_str(stripped);
            continue;
        }
        if stripped.starts_with('[') && stripped.ends_with(']') && stripped.len() > 2 {
            let name = &stripped[1..stripped.len() - 1];
            if sections.iter().any(|(existing, _)| existing == name) {
                return Err(format!(
                    "While reading from line {number}: section {} already exists",
                    repr(name)
                ));
            }
            sections.push((name.to_string(), Vec::new()));
            current = None;
            continue;
        }
        let Some((_, options)) = sections.last_mut() else {
            return Err(format!(
                "File contains no section headers.\nline: {number}\n{}",
                repr(raw)
            ));
        };
        let Some(at) = stripped.find(['=', ':']) else {
            return Err(format!(
                "Source contains parsing errors:\n\t[line {number:2}]: {}",
                repr(raw)
            ));
        };
        let key = stripped[..at].trim().to_lowercase();
        let value = stripped[at + 1..].trim().to_string();
        if options.iter().any(|(existing, _)| *existing == key) {
            let section = sections.last().map(|(name, _)| name.clone());
            return Err(format!(
                "While reading from line {number}: option {} in section {} already exists",
                repr(&key),
                repr(&section.unwrap_or_default())
            ));
        }
        let (_, options) = sections.last_mut().expect("a section");
        options.push((key, value));
        current = Some(indent);
    }
    Ok(sections)
}

// -- the whole file ---------------------------------------------------------------

/// Every section, plus what the file held that no section claims.
pub struct Settings {
    pub appearance: AppearanceData,
    pub system: SystemData,
    pub startup: StartupData,
    pub interface: InterfaceData,
    pub confirmations: ConfirmsData,
    pub editor: EditorDefaultsData,
    pub viewer: ViewerDefaultsData,
    pub file_manager: FMSetupData,
    pub panel_defaults: PanelDefaultsData,
    pub drive_info: DriveInfoData,
    /// `(section, [(key, text)])` the file held and no field claims, kept
    /// verbatim so a save does not lose them.
    extras: RefCell<Ini>,
    /// The file this was last loaded from or saved to.
    path: RefCell<Option<PathBuf>>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings::new()
    }
}

impl Settings {
    pub fn new() -> Settings {
        Settings {
            appearance: AppearanceData::new(),
            system: SystemData::new(),
            startup: StartupData::new(),
            interface: InterfaceData::new(),
            confirmations: ConfirmsData::new(),
            editor: EditorDefaultsData::new(),
            viewer: ViewerDefaultsData::new(),
            file_manager: FMSetupData::new(),
            panel_defaults: PanelDefaultsData::new(),
            drive_info: DriveInfoData::new(),
            extras: RefCell::new(Vec::new()),
            path: RefCell::new(None),
        }
    }

    /// Every section, in the order the file lists them.
    pub fn sections(&self) -> [&dyn Section; 10] {
        [
            &self.appearance,
            &self.system,
            &self.startup,
            &self.interface,
            &self.confirmations,
            &self.editor,
            &self.viewer,
            &self.file_manager,
            &self.panel_defaults,
            &self.drive_info,
        ]
    }

    /// The section called `name`; a name no section has is a mistake in the
    /// caller, and panics.
    pub fn section(&self, name: &str) -> &dyn Section {
        self.find(name)
            .unwrap_or_else(|| panic!("no settings section {}", repr(name)))
    }

    fn find(&self, name: &str) -> Option<&dyn Section> {
        self.sections()
            .into_iter()
            .find(|section| section.name() == name)
    }

    /// The file this was last loaded from or saved to.
    pub fn path(&self) -> Option<PathBuf> {
        self.path.borrow().clone()
    }

    pub fn set_path(&self, path: Option<PathBuf>) {
        *self.path.borrow_mut() = path;
    }

    /// Every setting back to its default, and nothing remembered of a file.
    pub fn reset(&self) {
        for section in self.sections() {
            section.reset();
        }
        self.extras.borrow_mut().clear();
        self.set_path(None);
    }

    /// Read `path` over the current values; one warning per line that will
    /// not do.
    ///
    /// A missing key keeps what it had, and a value that does not parse keeps
    /// it too -- a typo in the file must not stop Navigator starting.  A file
    /// that is not an ini file at all is a [`LoadError::Format`].
    pub fn load(&self, path: &Path) -> Result<Vec<String>, LoadError> {
        let text = std::fs::read_to_string(path).map_err(LoadError::Io)?;
        let ini = parse_ini(&text).map_err(LoadError::Format)?;
        let mut warnings = Vec::new();
        let mut extras: Ini = Vec::new();
        for (name, options) in ini {
            let Some(section) = self.find(&name) else {
                extras.push((name, options));
                continue;
            };
            for (key, text) in options {
                if is_obsolete(&name, &key) {
                    continue;
                }
                match section.parse_into(&key, &text) {
                    None => match extras.iter_mut().find(|(extra, _)| *extra == name) {
                        Some((_, kept)) => kept.push((key, text)),
                        None => extras.push((name.clone(), vec![(key, text)])),
                    },
                    Some(Ok(())) => {}
                    Some(Err(error)) => {
                        let default = section.default_of(&key).expect("a declared key");
                        warnings.push(format!(
                            "{}: [{name}] {key}: {error}; using {}",
                            path.display(),
                            section.format(&default)
                        ));
                    }
                }
            }
        }
        *self.extras.borrow_mut() = extras;
        self.set_path(Some(path.to_path_buf()));
        Ok(warnings)
    }

    /// The whole file, comments and all.
    pub fn render(&self) -> String {
        let mut lines: Vec<String> = vec![
            "# Navigator settings.".into(),
            "# Read when nav starts, and rewritten by the dialogs under Options. Edit it".into(),
            "# freely: values and unknown keys are kept, but these comments are regenerated."
                .into(),
        ];
        let extras = self.extras.borrow();
        for section in self.sections() {
            lines.push(String::new());
            lines.push(format!("[{}]", section.name()));
            lines.push(format!("# {}", section.title()));
            for field in section.fields() {
                let value = section.get(field.key).expect("a declared key");
                let option = format!("{} = {}", field.key, section.format(&value));
                // Characters, as Python's `len` counts.
                let padding = COMMENT_COLUMN.saturating_sub(option.chars().count()).max(2);
                lines.push(format!(
                    "{option}{}# {}",
                    " ".repeat(padding),
                    field.comment()
                ));
            }
            if let Some((_, kept)) = extras.iter().find(|(name, _)| name == section.name()) {
                for (key, text) in kept {
                    lines.push(format!("{key} = {text}"));
                }
            }
        }
        for (name, kept) in extras.iter() {
            if self.find(name).is_some() {
                continue;
            }
            lines.push(String::new());
            lines.push(format!("[{name}]"));
            for (key, text) in kept {
                lines.push(format!("{key} = {text}"));
            }
        }
        lines.iter().map(|line| format!("{line}\n")).collect()
    }

    /// Write the file; with `section`, only that section's values replace
    /// the file's.
    ///
    /// The file on disk is read first in that case, so whatever was edited in
    /// it by hand since Navigator started is what the other sections keep.
    /// Written to a temporary file in the same directory and renamed over the
    /// old one, so a crash mid-write leaves the old file whole.
    pub fn save(&self, path: Option<&Path>, section: Option<&str>) -> io::Result<PathBuf> {
        let target = match path {
            Some(path) => path.to_path_buf(),
            None => self.path().unwrap_or_else(config_path),
        };
        let content = match section {
            Some(name) if target.exists() => {
                let content = Settings::new();
                content.load(&target)?;
                content.section(name).update(
                    &self
                        .section(name)
                        .values()
                        .iter()
                        .map(|(key, value)| (*key, value.clone()))
                        .collect::<Vec<_>>(),
                );
                Some(content)
            }
            _ => None,
        };
        let text = content.as_ref().unwrap_or(self).render();
        let directory = target.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(directory)?;
        let name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| FILE_NAME.to_string());
        let (mut file, temporary) = crate::editor::save::temporary_in(directory, &name)?;
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| std::fs::rename(&temporary, &target));
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        self.set_path(Some(target.clone()));
        Ok(target)
    }
}

thread_local! {
    static SETTINGS: Rc<Settings> = Rc::new(Settings::new());
}

/// The settings, shared by everything that reads one: Python's `SETTINGS`.
pub fn shared() -> Rc<Settings> {
    SETTINGS.with(Rc::clone)
}
