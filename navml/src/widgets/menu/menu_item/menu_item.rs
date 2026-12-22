//! One entry in a menu: a caption, the command it asks for, and a key.
//!
//! Also [`MenuNode`], what every entry in a menu tree is: a widget that is
//! never shown.  A menu is written as blocks in markup, and a block is a
//! widget, so the entries are widgets -- but they are *data*, read by the
//! [`MenuBar`](crate::widgets::menu::menu_bar::MenuBar) and the boxes it
//! opens and painted by them as rows, the way a listing paints its entries.
//! So a node is invisible from its constructor on, which also takes it out of
//! every walk that would otherwise find it: painting, hit-testing, focus.

use std::fmt;

use navkit::commands::{Binding, Command};
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Tree, Widget, WidgetId};

/// An entry in a menu tree: laid out nowhere, painted by its menu.
///
/// Two flags a program may set on any entry, both reactive so an open menu
/// repaints: `hidden` leaves it out of its menu altogether, and `disabled`
/// -- the geometry's own -- greys it whatever its command says.  `visible` is
/// not the way to hide one: every node is invisible already, because a node
/// is never painted as a widget.
///
/// The base every entry embeds, where Python's entries subclass it; find it
/// on any entry with [`Tree::find`].
pub struct MenuNode {
    /// Left out of its menu: not shown, not counted, not reachable by letter.
    pub hidden: Reactive<bool>,
}

impl MenuNode {
    /// A node, and its geometry made invisible.
    pub fn new(geometry: Geometry) -> MenuNode {
        geometry.visible.set(false);
        MenuNode {
            hidden: Reactive::new(false).named("MenuNode.hidden"),
        }
    }
}

impl Widget for MenuNode {
    /// Nothing to fit: a node has no rectangle of its own.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}
}

/// What a menu item asks for: a command, or nothing yet.
///
/// A plain field markup writes as `command: MakeDirectory`, which the
/// generated half converts with `Into`; this is what it converts to.  Python
/// keeps a reactive holding a command class or instance; nothing here reads
/// it reactively, since an item's command is fixed once the markup has built
/// it.
#[derive(Clone, Default)]
pub struct MenuCommand(pub Option<Binding>);

impl MenuCommand {
    /// The command, if there is one.
    pub fn get(&self) -> Option<&dyn Command> {
        self.0.as_deref()
    }

    /// The command, shared.
    pub fn binding(&self) -> Option<&Binding> {
        self.0.as_ref()
    }
}

impl<C: Command> From<C> for MenuCommand {
    fn from(command: C) -> MenuCommand {
        MenuCommand(Some(std::rc::Rc::new(command)))
    }
}

impl fmt::Debug for MenuCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(command) => write!(formatter, "{command:?}"),
            None => formatter.write_str("None"),
        }
    }
}

/// Asks for [`MenuItem::command`] when chosen; greyed while it cannot run.
pub struct MenuItem {
    pub node: MenuNode,
    /// The caption, with its hotkey marked Turbo Vision's way: `~M~ake`.
    pub text: Reactive<String>,
    /// The command, or none for an entry whose feature does not exist yet --
    /// which is shown, and disabled, like any command nobody handles.
    pub command: MenuCommand,
    /// The key to show when no key table binds the command: DOS Navigator's
    /// own caption for it.  A key that *is* bound is read off the binding
    /// instead, so the menu cannot claim a key that does something else.
    pub key: Reactive<String>,
}

impl MenuItem {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| MenuItem {
            node: MenuNode::new(geometry),
            text: Reactive::new(String::new()).named("MenuItem.text"),
            command: MenuCommand::default(),
            key: Reactive::new(String::new()).named("MenuItem.key"),
        })
    }

    /// An item with its caption, command and key: what
    /// [`add_item`](crate::widgets::menu::sub_menu::add_item) builds.
    pub fn with(tree: &mut Tree, text: &str, command: MenuCommand, key: &str) -> WidgetId {
        let id = MenuItem::insert(tree, Frame::default());
        let item = tree.get_mut::<MenuItem>(id).expect("a MenuItem");
        item.text.set(text.to_string());
        item.key.set(key.to_string());
        item.command = command;
        id
    }
}

impl Widget for MenuItem {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn type_names(&self) -> Vec<&'static str> {
        vec!["MenuItem", "MenuNode"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.node)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.node)
    }
}
