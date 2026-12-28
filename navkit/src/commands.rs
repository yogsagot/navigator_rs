//! Commands, and the key tables that bind keys to them.
//!
//! Python's `navkit/commands.py`.  A **command** is something the user can ask
//! for -- *make a directory*, *close this window*, *quit* -- named apart from
//! any key that asks for it, so that a key, a key bar button and a menu item
//! can all ask for the same thing, and grey out together when it cannot be
//! done.  Turbo Vision's `cmXXX` constants are the model; what is not taken
//! from it is the global command *set*, because whether a command can run
//! here is a question the widget that would run it can answer, and a set
//! somebody has to keep in step cannot.
//!
//! **A command is an event.**  `struct MakeDirectory;` with `impl Command`
//! travels by [`Tree::emit`] and reaches [`Widget::on_custom_event`] (or an
//! instance handler, [`Tree::set_handler`]) like every other event.  It starts
//! where the keyboard is -- the focused widget -- and walks up to the
//! application, which is Turbo Vision's `evCommand` routing: the command goes
//! to whoever holds the state it acts on, wherever the key that asked for it
//! was bound.
//!
//! **A key table is [`Widget::keys`]**, `vec![("f7", binding(MakeDirectory))]`,
//! merged down [`Widget::base`] the way [`crate::events::emitted`] is --
//! except that two tables naming one key are two answers to one question, so
//! the derived component's wins.  A binding is a command *value*: Python's
//! table holds a class or an instance, and a Rust command with no fields is a
//! unit struct, so its value is the class.  One with a field carries it:
//! `binding(Quit { desktop: true })`.  Python refuses a bad table when its
//! class is made; Rust has no such moment, so the tree checks it when the
//! widget is inserted ([`key_table`] panics there).
//!
//! **A command is enabled** if some widget on the way from the focus to the
//! application handles it, and the nearest such widget does not veto it
//! through [`Widget::enables`].  Python asks whether the widget has a method
//! of the handler's name; Rust cannot look a method up by name, so a widget
//! *says* which commands its `on_custom_event` runs ([`Widget::handles`],
//! unioned down `base` by [`handled_commands`]), and an instance handler for the type
//! counts too.  A disabled command's key is not consumed: it carries on to
//! the next table and to `on_key`, the way a key nobody bound would.  The
//! check reads reactive state, so a key bar asking it while it paints is
//! repainted when the answer changes (any reactive write marks the tree
//! dirty).
//!
//! **The application is the end of every chain**, and a widget reaches only
//! the tree.  So the application's part -- its key table, the commands its
//! [`crate::Hooks::on_custom_event`] runs and its veto -- is registered on the
//! tree when the application is made ([`ApplicationCommands`]), from the
//! hooks' associated functions, which need no hooks value to answer.  A
//! command bound for the application travels the tree's unclaimed-event
//! queue, which the hooks hear once the dispatch returns.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;

use crate::events::{CustomEvent, EventType, normalize};
use crate::widget::{Tree, Widget};

/// Something the user can ask for, whatever asked.
///
/// Implement it once per command, beside [`CustomEvent`].  A command with no
/// fields is a unit struct; one that carries a field -- which panel, which
/// drive -- is a struct with it.
pub trait Command: CustomEvent {
    /// What a key bar or a menu shows for this command.  Empty for a command
    /// nothing displays.
    fn title(&self) -> &'static str {
        ""
    }
}

/// What a key table maps a key to: a command value, shared.
pub type Binding = Rc<dyn Command>;

/// `command` as a [`Binding`].
pub fn binding(command: impl Command) -> Binding {
    Rc::new(command)
}

/// Every key a widget binds, canonical spelling to binding, **in the order
/// the table declared them** -- what a key bar shows a row of letters in.
///
/// Python's tables are dicts, which keep their order; std's maps do not, and
/// a table is a handful of keys, so this is a list looked up by a scan.
/// [`KeyTable::insert`] of a key already present replaces its binding where
/// it stands, as a dict's update does, so a derived component's binding takes
/// its base's place.
#[derive(Clone, Default)]
pub struct KeyTable {
    entries: Vec<(String, Binding)>,
}

impl KeyTable {
    pub fn new() -> KeyTable {
        KeyTable::default()
    }

    /// Bind `key`, in place if it is bound already; the binding it replaced.
    pub fn insert(&mut self, key: String, binding: Binding) -> Option<Binding> {
        match self.entries.iter_mut().find(|(bound, _)| *bound == key) {
            Some((_, old)) => Some(std::mem::replace(old, binding)),
            None => {
                self.entries.push((key, binding));
                None
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&Binding> {
        self.entries
            .iter()
            .find(|(bound, _)| bound == key)
            .map(|(_, binding)| binding)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The keys, in the table's order.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.entries.iter().map(|(key, _)| key)
    }

    pub fn into_keys(self) -> impl Iterator<Item = String> {
        self.entries.into_iter().map(|(key, _)| key)
    }

    pub fn values(&self) -> impl Iterator<Item = &Binding> {
        self.entries.iter().map(|(_, binding)| binding)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Binding)> {
        self.entries.iter().map(|(key, binding)| (key, binding))
    }
}

impl fmt::Debug for KeyTable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_map()
            .entries(self.entries.iter().map(|(key, binding)| (key, binding)))
            .finish()
    }
}

impl Extend<(String, Binding)> for KeyTable {
    fn extend<I: IntoIterator<Item = (String, Binding)>>(&mut self, entries: I) {
        for (key, binding) in entries {
            self.insert(key, binding);
        }
    }
}

impl FromIterator<(String, Binding)> for KeyTable {
    fn from_iter<I: IntoIterator<Item = (String, Binding)>>(entries: I) -> KeyTable {
        let mut table = KeyTable::new();
        table.extend(entries);
        table
    }
}

impl IntoIterator for KeyTable {
    type Item = (String, Binding);
    type IntoIter = std::vec::IntoIter<(String, Binding)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl std::ops::Index<&str> for KeyTable {
    type Output = Binding;

    fn index(&self, key: &str) -> &Binding {
        self.get(key)
            .unwrap_or_else(|| panic!("no binding for '{key}'"))
    }
}

/// A key table that cannot mean anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyTableError(pub String);

impl fmt::Display for KeyTableError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for KeyTableError {}

/// The modifiers a key spec may carry, in the order a canonical spec writes
/// them.
pub const MODIFIERS: [&str; 3] = ["ctrl", "alt", "shift"];

/// `spec` in its canonical spelling, or why it is not a key.
///
/// A chord -- keys separated by blanks, `"ctrl+k b"` -- is each of its keys
/// so checked and spelled: WordStar's way of having more commands than keys.
/// The tree holds the keys that begin a chord some table on the current path
/// binds ([`crate::Tree::chord`]), and the key that completes it is looked
/// up as the whole chord.
///
/// `"Ctrl+Shift+F6"` is `"ctrl+shift+f6"`, which is what
/// [`crate::KeyEvent::name`] reports, so a table keyed by this is looked up
/// directly.  Refused: an empty spec, a space inside one, a modifier navkit
/// does not know -- `"cmd+s"` would never match a key and would otherwise
/// say so only by never working -- and a modifier with no key after it,
/// `"ctrl+"`, which would otherwise be read as a key called `ctrl`.
pub fn parse_key(spec: &str) -> Result<String, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(format!("'{spec}' is not a key"));
    }
    if trimmed.contains(char::is_whitespace) {
        let parts: Result<Vec<String>, String> =
            trimmed.split_whitespace().map(parse_key).collect();
        return Ok(parts?.join(" "));
    }
    if trimmed.split('+').any(str::is_empty) {
        return Err(format!("'{spec}' is not a key: it has an empty part"));
    }
    let normal = normalize(trimmed);
    let mut parts: Vec<&str> = normal.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    if parts.iter().any(|part| !MODIFIERS.contains(part)) || MODIFIERS.contains(&key) {
        return Err(format!(
            "'{spec}' is not a key: modifiers are {}, joined to the key with '+'",
            MODIFIERS.join(", ")
        ));
    }
    Ok(normal)
}

/// One table, checked: every spec a key, no key twice under two spellings
/// -- `"Ctrl+R"` and `"ctrl+r"` -- since one of the two would be lost
/// without a word.  `owner` names the widget in the message.
fn checked(owner: &str, table: Vec<(&'static str, Binding)>) -> Result<KeyTable, KeyTableError> {
    let mut found = KeyTable::new();
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for (spec, binding) in table {
        let normal =
            parse_key(spec).map_err(|error| KeyTableError(format!("{owner}.keys: {error}")))?;
        if let Some(first) = seen.get(&normal) {
            return Err(KeyTableError(format!(
                "{owner}.keys binds '{normal}' twice, as '{first}' and '{spec}'"
            )));
        }
        if let Some((first_key, _)) = normal.split_once(' ')
            && seen.contains_key(first_key)
        {
            return Err(alone_and_chord(owner, first_key, &normal));
        }
        if let Some(chord) = seen.keys().find(|key| {
            key.split_once(' ')
                .is_some_and(|(first, _)| first == normal)
        }) {
            return Err(alone_and_chord(owner, &normal, chord));
        }
        seen.insert(normal.clone(), spec);
        found.insert(normal, binding);
    }
    Ok(found)
}

/// A table binding `key` alone and as the start of `chord`, which could
/// never run the chord.
fn alone_and_chord(owner: &str, key: &str, chord: &str) -> KeyTableError {
    KeyTableError(format!(
        "{owner}.keys binds '{key}' both alone and as the start of the chord '{chord}'"
    ))
}

/// Every key sequence that begins one of `table`'s chords without ending it.
pub fn chord_prefixes(table: &KeyTable) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for spec in table.keys() {
        let keys: Vec<&str> = spec.split(' ').collect();
        for length in 1..keys.len() {
            found.insert(keys[..length].join(" "));
        }
    }
    found
}

/// Every key `widget` binds, with a derived component's binding winning over
/// its base's -- [`Widget::keys`] down [`Widget::base`].  Keyed by the
/// canonical spelling, so a lookup by [`crate::KeyEvent::name`] finds a key
/// however the table spelled it.
pub fn key_table(widget: &dyn Widget) -> Result<KeyTable, KeyTableError> {
    let mut levels = Vec::new();
    let mut current = Some(widget);
    while let Some(level) = current {
        levels.push(level);
        current = level.base();
    }
    let owner = widget.type_names().first().copied().unwrap_or("Widget");
    let mut merged = KeyTable::new();
    for level in levels.into_iter().rev() {
        merged.extend(checked(owner, level.keys())?);
    }
    Ok(merged)
}

/// Every command `widget`'s [`Widget::on_custom_event`] runs: what its
/// [`Widget::handles`] says, and its bases'.
pub fn handled_commands(widget: &dyn Widget) -> BTreeSet<EventType> {
    let mut found = BTreeSet::new();
    let mut current = Some(widget);
    while let Some(level) = current {
        found.extend(level.handles());
        current = level.base();
    }
    found
}

/// The application's part in every command, registered on its tree by
/// [`crate::Application::new`] from the hooks' associated functions
/// ([`crate::Hooks::keys`], [`crate::Hooks::handles`],
/// [`crate::Hooks::enables`]).
#[derive(Clone)]
pub struct ApplicationCommands {
    /// The application's key table, consulted before any widget's and never
    /// past a modal.
    pub keys: KeyTable,
    /// The commands the hooks' `on_custom_event` runs.
    pub handles: BTreeSet<EventType>,
    /// The application's veto; asked only when it is the nearest handler.
    pub enables: fn(&Tree, &dyn Command) -> bool,
    /// Whether a toggle the application runs is on; see
    /// [`crate::Tree::command_checked`].
    pub checks: fn(&Tree, &dyn Command) -> Option<bool>,
}

impl Default for ApplicationCommands {
    fn default() -> ApplicationCommands {
        ApplicationCommands {
            keys: KeyTable::new(),
            handles: BTreeSet::new(),
            enables: |_, _| true,
            checks: |_, _| None,
        }
    }
}

impl fmt::Debug for ApplicationCommands {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ApplicationCommands")
            .field("keys", &self.keys.keys().collect::<Vec<_>>())
            .field("handles", &self.handles)
            .finish()
    }
}

/// Who would run a command now: Python's `target`, which answers an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A widget in the tree.
    Widget(crate::WidgetId),
    /// The application, at the end of the chain.
    Application,
}

/// Whether two commands are the same request: one type, one value.
///
/// Python compares commands with `==`, which a dataclass derives field by
/// field.  A `dyn Command` has no `PartialEq`, and every command derives
/// `Debug` (an event must), so two commands are the same when their types
/// agree and they print alike -- field by field, as the derived `==` would
/// compare them.
pub fn same_command(first: &dyn Command, second: &dyn Command) -> bool {
    (first as &dyn std::any::Any).type_id() == (second as &dyn std::any::Any).type_id()
        && format!("{first:?}") == format!("{second:?}")
}

/// How [`key_label`] spells the keys whose names are not their caption.
const KEY_LABELS: [(&str, &str); 20] = [
    ("pageup", "PgUp"),
    ("pagedown", "PgDn"),
    ("delete", "Del"),
    ("insert", "Ins"),
    ("backspace", "BkSp"),
    ("escape", "Esc"),
    ("enter", "Enter"),
    ("tab", "Tab"),
    ("space", "Space"),
    ("plus", "+"),
    ("kp_plus", "Gray \"+\""),
    ("kp_minus", "Gray \"-\""),
    ("kp_multiply", "Gray \"*\""),
    ("kp_divide", "Gray \"/\""),
    ("home", "Home"),
    ("end", "End"),
    ("up", "Up"),
    ("down", "Down"),
    ("left", "Left"),
    ("right", "Right"),
];

/// `key` with `modifiers` held, in the canonical spelling.
///
/// `layer_key(["shift", "ctrl"], "f6")` is `"ctrl+shift+f6"` -- what a key
/// table is keyed by, so a key bar showing the row for the modifiers held
/// looks its keys up with this rather than spelling one by hand.  Panics on
/// what is no key, as [`key_label`] does.
pub fn layer_key<S: AsRef<str>>(modifiers: impl IntoIterator<Item = S>, key: &str) -> String {
    let mut parts: Vec<String> = modifiers
        .into_iter()
        .map(|name| name.as_ref().to_string())
        .collect();
    parts.push(key.to_string());
    let spec = parts.join("+");
    parse_key(&spec).unwrap_or_else(|error| panic!("{error}"))
}

/// A key as a menu or a status line shows it: `"ctrl+f5"` is `Ctrl-F5`.
///
/// Turbo Vision's spelling, which DOS Navigator's menus use throughout --
/// modifiers capitalised and joined with a hyphen, function keys and letters
/// upper case; a chord as DN's menus wrote one, `Ctrl-K C`.  Panics on a
/// spec [`parse_key`] refuses, as Python raises.
pub fn key_label(spec: &str) -> String {
    let normal = parse_key(spec).unwrap_or_else(|error| panic!("{error}"));
    if normal.contains(' ') {
        return normal
            .split(' ')
            .map(key_label)
            .collect::<Vec<_>>()
            .join(" ");
    }
    let mut parts: Vec<&str> = normal.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let title = |word: &str| {
        let mut chars = word.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
            None => String::new(),
        }
    };
    let name = match KEY_LABELS.iter().find(|(name, _)| *name == key) {
        Some((_, label)) => label.to_string(),
        None if key.chars().count() <= 3 => key.to_uppercase(),
        None => title(key),
    };
    let mut words: Vec<String> = parts.into_iter().map(title).collect();
    words.push(name);
    words.join("-")
}

/// The key that asks for `command` right now, or `None`: what a menu item
/// shows beside its caption, read off the same tables a key press is, so the
/// caption cannot claim a key that does something else.
///
/// The first such key in [`Tree::bindings_from`]'s order, which is the
/// keys' own order where Python's is the tables' insertion order: a command
/// bound to two keys may show the other one.
pub fn key_for(
    tree: &Tree,
    command: &dyn Command,
    start: Option<crate::WidgetId>,
) -> Option<String> {
    tree.bindings_from(start)
        .into_iter()
        .find(|(_, bound)| same_command(&**bound, command))
        .map(|(key, _)| key)
}
