//! An entry that opens a box of entries: Turbo Vision's `SubMenu`.
//!
//! Also what the bar and every submenu share, Python's `MenuContainer`: a
//! list of entries that a program can change after the markup has built it.
//! That is the plugin's way in -- find a menu by its `id` on the document
//! that declared it (`main_menu.file`), then add to it:
//!
//! ```text
//! add_item(tree, menu.file, "~Z~ip...", ZipFiles.into(), "Alt-Z",
//!          Place::After(Anchor::kind::<MakeDirectory>()))?;
//! add_submenu(tree, bar, "~P~lugins", Place::Before(Anchor::Caption("Window")))?;
//! ```
//!
//! Python's mixin is a set of free functions here, taking the container's
//! id: the bar and a submenu are unrelated widgets, and a function on the
//! tree reaches either whether or not it is the one running.
//!
//! **An anchor** -- what [`Place`] names and what [`entry`] and
//! [`remove_entry`] take -- is an entry itself, its caption (tildes and case
//! ignored: `"Make directory"`), or a command: a type, which names the item
//! asking for any command of it, or a value, which names the item asking for
//! that one.  An anchor that names nothing is an error, since a plugin placing
//! its item next to one that has moved should hear about it.  Python's
//! refusal of both `before=` and `after=` at once is the type's: a [`Place`]
//! is one or the other.
//!
//! **The entries are not reactive; their flags are.**  Adding, removing and
//! reordering take effect the next time a box opens -- an open box keeps the
//! size it was measured at -- while `hidden` and `disabled` are reactive, so
//! toggling one repaints an open menu straight away.

use std::any::TypeId;
use std::fmt;

use navkit::commands::{Command, same_command};
use navkit::reactive::Reactive;
use navkit::{Frame, Tree, Widget, WidgetId};

use crate::widgets::dialog::control::parse_shortcut;
use crate::widgets::menu::menu_item::{MenuCommand, MenuItem, MenuNode};
use crate::widgets::menu::menu_line::MenuLine;

/// Its children are the entries of the box it opens.
pub struct SubMenu {
    pub node: MenuNode,
    /// The caption, with its hotkey marked: `~F~ile`.
    pub text: Reactive<String>,
    /// Where this submenu goes when it is *contributed* to a bar -- a child
    /// of the widget a [`MenuBar`] holds as its `context` -- rather than
    /// being one of the bar's own: before or after the bar entry with this
    /// caption (tildes and case ignored), or at the end with neither.  Read
    /// nowhere else.
    ///
    /// [`MenuBar`]: crate::widgets::menu::menu_bar::MenuBar
    pub before: Reactive<String>,
    pub after: Reactive<String>,
}

impl SubMenu {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| SubMenu {
            node: MenuNode::new(geometry),
            text: Reactive::new(String::new()).named("SubMenu.text"),
            before: Reactive::new(String::new()).named("SubMenu.before"),
            after: Reactive::new(String::new()).named("SubMenu.after"),
        })
    }

    /// An empty submenu with its caption.
    pub fn with(tree: &mut Tree, text: &str) -> WidgetId {
        let id = SubMenu::insert(tree, Frame::default());
        tree.get::<SubMenu>(id)
            .expect("a SubMenu")
            .text
            .set(text.to_string());
        id
    }
}

impl Widget for SubMenu {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn type_names(&self) -> Vec<&'static str> {
        vec!["SubMenu", "MenuNode"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.node)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.node)
    }
}

// -- what an entry is ----------------------------------------------------------

/// The three kinds of entry, where Python asks `isinstance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Item,
    Line,
    Sub,
}

/// What kind of entry `id` is, or `None` for a widget that is no entry.
pub fn kind_of(tree: &Tree, id: WidgetId) -> Option<Entry> {
    if tree.get::<MenuItem>(id).is_some() {
        Some(Entry::Item)
    } else if tree.get::<SubMenu>(id).is_some() {
        Some(Entry::Sub)
    } else if tree.get::<MenuLine>(id).is_some() {
        Some(Entry::Line)
    } else {
        None
    }
}

/// An entry's caption as written, tildes and all; empty for a line.
pub fn text_of(tree: &Tree, id: WidgetId) -> String {
    if let Some(item) = tree.get::<MenuItem>(id) {
        return item.text.get();
    }
    if let Some(menu) = tree.get::<SubMenu>(id) {
        return menu.text.get();
    }
    String::new()
}

// -- anchors -------------------------------------------------------------------

/// What names an entry: the entry, its caption, or the command it asks for.
pub enum Anchor<'a> {
    /// The entry itself.
    Entry(WidgetId),
    /// Its caption, tildes and case ignored.
    Caption(&'a str),
    /// Any item asking for a command of this type; see [`Anchor::kind`].
    Kind(TypeId, &'static str),
    /// The item asking for this very command.
    Command(&'a dyn Command),
}

impl Anchor<'_> {
    /// The anchor naming any item asking for a `C`: Python's command class.
    pub fn kind<C: Command>() -> Anchor<'static> {
        Anchor::Kind(TypeId::of::<C>(), std::any::type_name::<C>())
    }

    /// Whether this anchor names `entry`.
    pub fn names(&self, tree: &Tree, entry: WidgetId) -> bool {
        match self {
            Anchor::Entry(id) => *id == entry,
            Anchor::Caption(caption) => {
                let shown = parse_shortcut(&text_of(tree, entry)).0;
                !shown.is_empty() && shown.to_lowercase() == caption.replace('~', "").to_lowercase()
            }
            Anchor::Kind(kind, _) => tree
                .get::<MenuItem>(entry)
                .and_then(|item| item.command.get())
                .is_some_and(|command| (command as &dyn std::any::Any).type_id() == *kind),
            Anchor::Command(wanted) => tree
                .get::<MenuItem>(entry)
                .and_then(|item| item.command.get())
                .is_some_and(|command| same_command(command, *wanted)),
        }
    }
}

impl fmt::Display for Anchor<'_> {
    /// As Python's `repr` names it in a refusal.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Anchor::Entry(id) => write!(formatter, "{id:?}"),
            Anchor::Caption(caption) => write!(formatter, "'{caption}'"),
            Anchor::Kind(_, name) => formatter.write_str(name),
            Anchor::Command(command) => write!(formatter, "{command:?}"),
        }
    }
}

/// Where an entry goes: at the end, or next to an anchor.
pub enum Place<'a> {
    End,
    Before(Anchor<'a>),
    After(Anchor<'a>),
}

/// An anchor that names no entry: Python's `LookupError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuError(pub String);

impl fmt::Display for MenuError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for MenuError {}

// -- reading -------------------------------------------------------------------

/// Every entry of `menu` -- the bar or a submenu -- hidden ones included, in
/// order.
pub fn all_entries(tree: &Tree, menu: WidgetId) -> Vec<WidgetId> {
    tree.children(menu)
        .iter()
        .copied()
        .filter(|&child| tree.find::<MenuNode>(child).is_some())
        .collect()
}

/// The entries a menu shows: every one that is not `hidden`.
pub fn entries(tree: &Tree, menu: WidgetId) -> Vec<WidgetId> {
    all_entries(tree, menu)
        .into_iter()
        .filter(|&entry| {
            !tree
                .find::<MenuNode>(entry)
                .is_some_and(|node| node.hidden.get())
        })
        .collect()
}

/// The entry directly in `menu` that `anchor` names.
pub fn entry(tree: &Tree, menu: WidgetId, anchor: &Anchor<'_>) -> Option<WidgetId> {
    all_entries(tree, menu)
        .into_iter()
        .find(|&entry| anchor.names(tree, entry))
}

/// The item asking for `command`, searched through every submenu.
pub fn item_for(tree: &Tree, menu: WidgetId, command: &Anchor<'_>) -> Option<WidgetId> {
    for entry in all_entries(tree, menu) {
        match kind_of(tree, entry) {
            Some(Entry::Item) if command.names(tree, entry) => return Some(entry),
            Some(Entry::Sub) => {
                if let Some(found) = item_for(tree, entry, command) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

// -- changing ------------------------------------------------------------------

/// Add an item asking for `command`; at the end unless anchored.
pub fn add_item(
    tree: &mut Tree,
    menu: WidgetId,
    text: &str,
    command: MenuCommand,
    key: &str,
    place: Place<'_>,
) -> Result<WidgetId, MenuError> {
    let target = target(tree, menu, &place)?;
    let item = MenuItem::with(tree, text, command, key);
    Ok(put(tree, menu, item, target, &place))
}

/// Add an empty submenu, to be filled with its own `add_*` calls.
pub fn add_submenu(
    tree: &mut Tree,
    menu: WidgetId,
    text: &str,
    place: Place<'_>,
) -> Result<WidgetId, MenuError> {
    let target = target(tree, menu, &place)?;
    let submenu = SubMenu::with(tree, text);
    Ok(put(tree, menu, submenu, target, &place))
}

/// Add a separator.
pub fn add_line(tree: &mut Tree, menu: WidgetId, place: Place<'_>) -> Result<WidgetId, MenuError> {
    let target = target(tree, menu, &place)?;
    let line = MenuLine::insert(tree, Frame::default());
    Ok(put(tree, menu, line, target, &place))
}

/// Put `entry` in `menu` -- at the end, or next to an anchor.
pub fn add_entry(
    tree: &mut Tree,
    menu: WidgetId,
    entry: WidgetId,
    place: Place<'_>,
) -> Result<WidgetId, MenuError> {
    let target = target(tree, menu, &place)?;
    Ok(put(tree, menu, entry, target, &place))
}

/// Take the entry `anchor` names out of `menu`, and return it.
pub fn remove_entry(
    tree: &mut Tree,
    menu: WidgetId,
    anchor: &Anchor<'_>,
) -> Result<WidgetId, MenuError> {
    let entry = find(tree, menu, anchor)?;
    tree.remove(menu, entry);
    Ok(entry)
}

/// Move an entry of `menu` next to another one.
pub fn move_entry(
    tree: &mut Tree,
    menu: WidgetId,
    anchor: &Anchor<'_>,
    place: Place<'_>,
) -> Result<WidgetId, MenuError> {
    let entry = remove_entry(tree, menu, anchor)?;
    add_entry(tree, menu, entry, place)
}

/// Take every entry out of `menu`.
pub fn clear(tree: &mut Tree, menu: WidgetId) {
    for entry in all_entries(tree, menu) {
        tree.remove(menu, entry);
    }
}

/// The entry a place is next to, found before anything changes.
fn target(tree: &Tree, menu: WidgetId, place: &Place<'_>) -> Result<Option<WidgetId>, MenuError> {
    match place {
        Place::End => Ok(None),
        Place::Before(anchor) | Place::After(anchor) => find(tree, menu, anchor).map(Some),
    }
}

fn put(
    tree: &mut Tree,
    menu: WidgetId,
    entry: WidgetId,
    target: Option<WidgetId>,
    place: &Place<'_>,
) -> WidgetId {
    tree.add(menu, entry);
    if let Some(target) = target {
        let index = tree
            .children(menu)
            .iter()
            .filter(|&&child| child != entry)
            .position(|&child| child == target)
            .expect("the anchor is in this menu");
        let after = usize::from(matches!(place, Place::After(_)));
        tree.place_child(menu, entry, index + after);
    }
    tree.invalidate();
    entry
}

/// The entry `anchor` names in `menu`, or the error naming what it has.
pub fn find(tree: &Tree, menu: WidgetId, anchor: &Anchor<'_>) -> Result<WidgetId, MenuError> {
    entry(tree, menu, anchor).ok_or_else(|| {
        let captions: Vec<String> = all_entries(tree, menu)
            .into_iter()
            .map(|entry| {
                let caption = parse_shortcut(&text_of(tree, entry)).0;
                format!(
                    "'{}'",
                    if caption.is_empty() {
                        "---".to_string()
                    } else {
                        caption
                    }
                )
            })
            .collect();
        MenuError(format!(
            "no entry {anchor} in this menu; it has {}",
            captions.join(", ")
        ))
    })
}
