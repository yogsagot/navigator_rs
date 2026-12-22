//! The menu bar: Turbo Vision's `TMenuBar`, and the menus it opens.
//!
//! The bar's entries are its children -- [`SubMenu`] and [`MenuItem`] blocks
//! in markup -- and it paints them the way `TMenuBar.Draw` does: from column
//! 1, each caption with a space either side, the selected one in the
//! *Selected* slot across all three.
//!
//! **While a menu is open it holds all input**, as Turbo Vision's
//! `TMenuView.Execute` did by running modally: [`MenuBar::open`] overlays a
//! [`MenuSession`] over the whole screen, which paints the open boxes and
//! their shadows and takes every key and every click until it closes.
//! **Choosing an entry closes the menu first and asks for the command
//! second**, so the command starts from the widget that had the keyboard
//! before the menu took it -- exactly where its key would have.
//!
//! What the bar and its session share is a [`BarState`] of `Copy` cells, so
//! that either can open or close the menu while the other is the widget
//! running -- a widget is out of the tree while its own handler runs.
//!
//! [`SubMenu`]: crate::widgets::menu::sub_menu::SubMenu
//! [`MenuItem`]: crate::widgets::menu::menu_item::MenuItem

use navkit::events::{KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};

use crate::widgets::dialog::control::parse_shortcut;
use crate::widgets::menu::menu_bar::menu_session::{MenuSession, Session};
use crate::widgets::menu::sub_menu::{entries, text_of};

/// A row of menu captions, and the menus they open.
///
/// Changed like any submenu -- see [`crate::widgets::menu::sub_menu`] -- so a
/// plugin can put a menu of its own on the bar with `add_submenu`.
pub struct MenuBar {
    pub geometry: Geometry,
    /// Which entry is highlighted, as an index into its entries; -1 while
    /// the menu is closed.
    pub current: Reactive<i32>,
    /// The open menu, if any.
    pub session: Reactive<Option<WidgetId>>,
}

/// A bar's id and its two cells: everything opening and closing it needs.
#[derive(Debug, Clone, Copy)]
pub struct BarState {
    pub bar: WidgetId,
    pub current: Reactive<i32>,
    pub session: Reactive<Option<WidgetId>>,
}

impl MenuBar {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, MenuBar::build)
    }

    /// What a markup component built on the bar calls first.
    pub fn build(_tree: &mut Tree, _id: WidgetId, geometry: Geometry) -> MenuBar {
        MenuBar {
            geometry,
            current: Reactive::new(-1).named("MenuBar.current"),
            session: Reactive::new(None).named("MenuBar.session"),
        }
    }

    /// This bar's state, as the bar `id`.
    pub fn state(&self, id: WidgetId) -> BarState {
        BarState {
            bar: id,
            current: self.current,
            session: self.session,
        }
    }

    /// The state of the bar `id` is, or is built on.
    pub fn state_of(tree: &Tree, id: WidgetId) -> Option<BarState> {
        tree.find::<MenuBar>(id).map(|bar| bar.state(id))
    }

    // -- geometry ----------------------------------------------------------

    /// Where entry `index` sits on the bar: `(start, width)`, as
    /// `TMenuBar.GetItemRect` -- the caption plus a space either side.
    pub fn item_span(tree: &Tree, bar: WidgetId, index: i32) -> (i32, i32) {
        let mut x = 1;
        for (position, entry) in entries(tree, bar).into_iter().enumerate() {
            let length = parse_shortcut(&text_of(tree, entry)).0.chars().count() as i32 + 2;
            if position as i32 == index {
                return (x, length);
            }
            x += length;
        }
        (x, 0)
    }

    /// The entry under `column` of the bar, or -1.
    pub fn entry_at(tree: &Tree, bar: WidgetId, column: i32) -> i32 {
        (0..entries(tree, bar).len() as i32)
            .find(|&index| {
                let (start, length) = MenuBar::item_span(tree, bar, index);
                start <= column && column < start + length
            })
            .unwrap_or(-1)
    }

    /// The entry whose marked letter is `letter`, or -1.
    pub fn hotkey(tree: &Tree, bar: WidgetId, letter: &str) -> i32 {
        let letter = letter.to_lowercase();
        entries(tree, bar)
            .into_iter()
            .position(|entry| parse_shortcut(&text_of(tree, entry)).2 == letter)
            .map_or(-1, |index| index as i32)
    }

    // -- opening and closing -----------------------------------------------

    pub fn is_open(&self) -> bool {
        self.session.get().is_some()
    }

    /// Take the input and highlight entry `index`; `drop` opens its box.
    ///
    /// F10 highlights the first entry and drops nothing, as `cmMenu` did;
    /// Alt+letter and a click drop the box straight away.
    pub fn open(tree: &mut Tree, bar: WidgetId, index: i32, drop: bool) {
        if let Some(state) = MenuBar::state_of(tree, bar) {
            state.open(tree, index, drop);
        }
    }

    /// Put the menu away and give the keyboard back.
    pub fn close(tree: &mut Tree, bar: WidgetId) {
        if let Some(state) = MenuBar::state_of(tree, bar) {
            state.close(tree);
        }
    }

    /// Alt+letter: drop the entry whose marked letter it is.
    ///
    /// For whoever holds the bar to call from its `on_key`: the letters are
    /// read off the captions, so they cannot be a key table, which is fixed
    /// when its type is.
    pub fn open_hotkey(tree: &mut Tree, bar: WidgetId, event: &KeyEvent) -> bool {
        if !event.alt || event.ctrl || event.key.chars().count() != 1 {
            return false;
        }
        let index = MenuBar::hotkey(tree, bar, &event.key);
        if index < 0 {
            return false;
        }
        MenuBar::open(tree, bar, index, true);
        true
    }
}

impl BarState {
    /// [`MenuBar::open`], with the cells in hand.
    pub fn open(self, tree: &mut Tree, index: i32, drop: bool) {
        if tree.root().is_none() || entries(tree, self.bar).is_empty() {
            return;
        }
        let session = match self.session.get_untracked() {
            Some(session) => session,
            None => {
                let behind = tree.focused();
                let session = MenuSession::insert(tree, Session { bar: self, behind });
                self.session.set(Some(session));
                tree.overlay(session);
                session
            }
        };
        Session::of(tree, session, self).select(tree, session, index, drop);
    }

    /// [`MenuBar::close`], with the cells in hand.
    ///
    /// The layer comes down at once, which pops the modal and gives the
    /// focus back; it leaves the arena once the dispatch is over, since the
    /// session may be the very widget whose key is being handled.
    pub fn close(self, tree: &mut Tree) {
        let session = self.session.get_untracked();
        self.session.set(None);
        self.current.set(-1);
        let Some(session) = session else {
            return;
        };
        if let Some(parent) = tree.parent(session) {
            tree.remove(parent, session);
        }
        match tree.waker() {
            Some(waker) => waker.call(move |context| context.tree.discard(session)),
            None if tree.get::<MenuSession>(session).is_some() => tree.discard(session),
            None => {}
        }
    }
}

impl Widget for MenuBar {
    /// A caption, and its marked letter.  Both take `:selected` and
    /// `:disabled`.
    fn parts(&self) -> &'static [&'static str] {
        &["item", "hotkey"]
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["MenuBar"]
    }

    /// Take the size offered and hand none of it on: the entries are data.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        if !self.geometry.width.is_bound() {
            self.geometry.width.set(width);
        }
        if !self.geometry.height.is_bound() {
            self.geometry.height.set(height);
        }
    }

    fn render_in_tree(&self, id: WidgetId, tree: &Tree, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, 1, ' ', frame.style);
        let current = self.current.get();
        for (index, entry) in entries(tree, id).into_iter().enumerate() {
            let (start, length) = MenuBar::item_span(tree, id, index as i32);
            if start + length > frame.width {
                break;
            }
            let states = [
                ("selected", index as i32 == current),
                ("disabled", tree.geometry(entry).disabled.get()),
            ];
            let style = self.geometry.part_style("item", &[], &states);
            let (caption, mark, _) = parse_shortcut(&text_of(tree, entry));
            surface.draw_text(start, 0, &format!(" {caption} "), style, None);
            if let Some(mark) = mark
                && let Some(letter) = caption.chars().nth(mark)
            {
                surface.draw_text(
                    start + 1 + mark as i32,
                    0,
                    &letter.to_string(),
                    self.geometry.part_style("hotkey", &[], &states),
                    None,
                );
            }
        }
    }

    /// A press on a caption opens its menu there and then.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if event.action != MouseAction::Press || event.button != MouseButton::Left {
            return handled(false);
        }
        let index = MenuBar::entry_at(tree, id, event.x);
        if index < 0 {
            return handled(false);
        }
        self.state(id).open(tree, index, true);
        handled(true)
    }
}
