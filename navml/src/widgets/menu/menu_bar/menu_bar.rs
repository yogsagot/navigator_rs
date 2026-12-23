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
//! **A window can put menus of its own on the bar** while it is the one in
//! use: [`MenuBar::context`] holds a widget, and every [`SubMenu`] among its
//! children joins the bar at the place its `before`/`after` names.  Whoever
//! owns the bar binds `context` -- Navigator's shell binds it to the
//! desktop's active window -- so the entries come and go with the
//! activation.  They are shown and chosen like the bar's own, and their
//! commands start from the focus as every menu command does, which is inside
//! that window.  Only [`BarState::entries`] carries them: `all_entries` and
//! everything that changes the bar stay the bar's own.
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
use crate::widgets::menu::sub_menu::{Anchor, MenuError, SubMenu, entries, find, text_of};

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
    /// The widget whose own [`SubMenu`] children join the bar, or `None`.
    pub context: Reactive<Option<WidgetId>>,
}

/// A bar's id and its cells: everything opening, closing and listing it
/// needs.
#[derive(Debug, Clone, Copy)]
pub struct BarState {
    pub bar: WidgetId,
    pub current: Reactive<i32>,
    pub session: Reactive<Option<WidgetId>>,
    pub context: Reactive<Option<WidgetId>>,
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
            context: Reactive::new(None).named("MenuBar.context"),
        }
    }

    /// This bar's state, as the bar `id`.
    pub fn state(&self, id: WidgetId) -> BarState {
        BarState {
            bar: id,
            current: self.current,
            session: self.session,
            context: self.context,
        }
    }

    /// The state of the bar `id` is, or is built on.
    pub fn state_of(tree: &Tree, id: WidgetId) -> Option<BarState> {
        tree.find::<MenuBar>(id).map(|bar| bar.state(id))
    }

    // -- what it shows ----------------------------------------------------

    /// The entries bar `id` shows: [`BarState::entries`], or a plain menu's
    /// own for anything that is not a bar.
    pub fn entries(tree: &Tree, bar: WidgetId) -> Vec<WidgetId> {
        match MenuBar::state_of(tree, bar) {
            Some(state) => state.entries(tree),
            None => entries(tree, bar),
        }
    }

    // -- geometry ----------------------------------------------------------

    /// Where entry `index` sits on the bar: `(start, width)`, as
    /// `TMenuBar.GetItemRect` -- the caption plus a space either side.
    pub fn item_span(tree: &Tree, bar: WidgetId, index: i32) -> (i32, i32) {
        span(tree, &MenuBar::entries(tree, bar), index)
    }

    /// The entry under `column` of the bar, or -1.
    pub fn entry_at(tree: &Tree, bar: WidgetId, column: i32) -> i32 {
        at(tree, &MenuBar::entries(tree, bar), column)
    }

    /// The entry whose marked letter is `letter`, or -1.
    pub fn hotkey(tree: &Tree, bar: WidgetId, letter: &str) -> i32 {
        hotkey(tree, &MenuBar::entries(tree, bar), letter)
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

/// Where entry `index` of `shown` sits on a bar.
fn span(tree: &Tree, shown: &[WidgetId], index: i32) -> (i32, i32) {
    let mut x = 1;
    for (position, &entry) in shown.iter().enumerate() {
        let length = parse_shortcut(&text_of(tree, entry)).0.chars().count() as i32 + 2;
        if position as i32 == index {
            return (x, length);
        }
        x += length;
    }
    (x, 0)
}

/// The entry of `shown` under `column`, or -1.
fn at(tree: &Tree, shown: &[WidgetId], column: i32) -> i32 {
    (0..shown.len() as i32)
        .find(|&index| {
            let (start, length) = span(tree, shown, index);
            start <= column && column < start + length
        })
        .unwrap_or(-1)
}

/// The entry of `shown` whose marked letter is `letter`, or -1.
fn hotkey(tree: &Tree, shown: &[WidgetId], letter: &str) -> i32 {
    let letter = letter.to_lowercase();
    shown
        .iter()
        .position(|&entry| parse_shortcut(&text_of(tree, entry)).2 == letter)
        .map_or(-1, |index| index as i32)
}

impl BarState {
    /// The entries the bar shows: its own, with the context's spliced in.
    ///
    /// A contributed menu that is `hidden` is left out.  An anchor naming no
    /// entry of the bar, or a menu naming both a `before` and an `after`, is
    /// a mistake in whoever wrote the window, and panics -- Python raises,
    /// at the same moment: the first paint.  [`BarState::try_entries`] says
    /// so instead.
    pub fn entries(self, tree: &Tree) -> Vec<WidgetId> {
        self.try_entries(tree)
            .unwrap_or_else(|error| panic!("{error}"))
    }

    /// [`BarState::entries`], or what is wrong with a contributed menu.
    pub fn try_entries(self, tree: &Tree) -> Result<Vec<WidgetId>, MenuError> {
        let mut shown = entries(tree, self.bar);
        let Some(context) = self.context.get() else {
            return Ok(shown);
        };
        if !tree.contains(context) {
            return Ok(shown);
        }
        for &child in tree.children(context) {
            let Some(menu) = tree.get::<SubMenu>(child) else {
                continue;
            };
            if menu.node.hidden.get() {
                continue;
            }
            let (before, after) = (menu.before.get(), menu.after.get());
            if !before.is_empty() && !after.is_empty() {
                return Err(MenuError(format!(
                    "'{}' goes before one entry or after one, not both",
                    menu.text.get()
                )));
            }
            let anchor = if before.is_empty() { &after } else { &before };
            if anchor.is_empty() {
                shown.push(child);
                continue;
            }
            let target = find(tree, self.bar, &Anchor::Caption(anchor))?;
            match shown.iter().position(|&entry| entry == target) {
                Some(index) => {
                    let after = usize::from(!menu.after.get().is_empty());
                    shown.insert(index + after, child);
                }
                // A hidden anchor: the end.
                None => shown.push(child),
            }
        }
        Ok(shown)
    }

    /// [`MenuBar::item_span`], with the cells in hand: a bar out of the tree
    /// while its own handler runs still knows its context.
    pub fn item_span(self, tree: &Tree, index: i32) -> (i32, i32) {
        span(tree, &self.entries(tree), index)
    }

    /// [`MenuBar::entry_at`], with the cells in hand.
    pub fn entry_at(self, tree: &Tree, column: i32) -> i32 {
        at(tree, &self.entries(tree), column)
    }

    /// [`MenuBar::hotkey`], with the cells in hand.
    pub fn hotkey(self, tree: &Tree, letter: &str) -> i32 {
        hotkey(tree, &self.entries(tree), letter)
    }

    /// [`MenuBar::open`], with the cells in hand.
    pub fn open(self, tree: &mut Tree, index: i32, drop: bool) {
        if tree.root().is_none() || self.entries(tree).is_empty() {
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
        let shown = self.state(id).entries(tree);
        for (index, &entry) in shown.iter().enumerate() {
            let (start, length) = span(tree, &shown, index as i32);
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
        let index = self.state(id).entry_at(tree, event.x);
        if index < 0 {
            return handled(false);
        }
        self.state(id).open(tree, index, true);
        handled(true)
    }
}
