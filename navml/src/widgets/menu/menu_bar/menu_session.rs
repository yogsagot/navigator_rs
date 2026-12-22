//! An open menu: the modal layer that holds its boxes and all input.
//!
//! Turbo Vision ran a menu with `ExecView`, a nested event loop.  navkit has
//! one loop and a modal overlay instead, so an open menu is a widget over the
//! whole screen that paints nothing of its own but the boxes' shadows, and
//! answers every key and click itself.  The rules it answers them by are
//! `TMenuView.Execute`'s:
//!
//! * **Left and Right** move along the bar, re-opening the neighbour's box if
//!   one was open; inside a nested box Left closes it, and Right opens the
//!   selected submenu.
//! * **Up and Down** move within the top box, skipping lines and wrapping
//!   round; on the bar with nothing dropped, Down drops the box.
//! * **Enter** opens a submenu or chooses an entry; a letter chooses the
//!   entry whose marked letter it is.
//! * **Esc** closes the top box, and from the first box closes the whole
//!   menu.
//! * **The mouse** selects what it is over while the button is down, and
//!   chooses on release; a press outside every box and the bar closes the
//!   menu.
//!
//! Each method takes a [`Session`] -- the bar's cells and the widget behind
//! -- rather than the session widget, which is out of the tree while its own
//! handlers run.

use navkit::events::{KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::style::{Color, DEFAULT_STYLE};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Style, Surface, Tree, Widget, WidgetId};

use crate::widgets::dialog::control::parse_shortcut;
use crate::widgets::menu::menu_bar::menu_bar::{BarState, MenuBar};
use crate::widgets::menu::menu_box::MenuBox;
use crate::widgets::menu::menu_item::MenuItem;
use crate::widgets::menu::sub_menu::{Entry, entries, kind_of, text_of};

/// Turbo Vision's `ShadowAttr`: dark grey on black, over whatever character
/// was there.  A constant in the original too, rather than a palette slot,
/// so DOS Navigator's Colors dialog never offered it.
pub const SHADOW: Style = Style {
    fg: Some(Color::Indexed(8)),
    bg: Some(Color::Indexed(0)),
    ..DEFAULT_STYLE
};

/// What an open menu knows: its bar, and the widget that had the keyboard.
#[derive(Debug, Clone, Copy)]
pub struct Session {
    pub bar: BarState,
    /// The widget that had the keyboard before the menu took it -- what
    /// decides which entries are enabled, and where a chosen command starts.
    pub behind: Option<WidgetId>,
}

/// The open menu of one [`MenuBar`].
pub struct MenuSession {
    pub geometry: Geometry,
    pub session: Session,
}

impl MenuSession {
    /// A layer over the whole of whatever it is overlaid on.
    pub fn insert(tree: &mut Tree, session: Session) -> WidgetId {
        tree.insert_with(Frame::default(), |geometry| {
            geometry.modal.set(true);
            geometry.can_focus.set(true);
            // Bound, all four sides, so that a layout parent steps around
            // it -- which is also why it asks for no `dock`: that hint is a
            // dock layout's, and a menu must not need one to be imported.
            geometry.x.bind(|| 0);
            geometry.y.bind(|| 0);
            geometry
                .width
                .bind(move || geometry.parent.get().map_or(0, |parent| parent.width.get()));
            geometry.height.bind(move || {
                geometry
                    .parent
                    .get()
                    .map_or(0, |parent| parent.height.get())
            });
            MenuSession { geometry, session }
        })
    }

    /// The open boxes, in the order they opened.
    pub fn boxes(tree: &Tree, id: WidgetId) -> Vec<WidgetId> {
        tree.children(id)
            .iter()
            .copied()
            .filter(|&child| tree.get::<MenuBox>(child).is_some())
            .collect()
    }
}

fn a_box(tree: &Tree, id: WidgetId) -> &MenuBox {
    tree.get::<MenuBox>(id).expect("a MenuBox")
}

impl Session {
    /// The session `id` holds, or one with nobody behind it while it is
    /// running and cannot be read.
    pub fn of(tree: &Tree, id: WidgetId, bar: BarState) -> Session {
        tree.get::<MenuSession>(id)
            .map_or(Session { bar, behind: None }, |session| session.session)
    }

    // -- the bar -----------------------------------------------------------

    /// Highlight bar entry `index`, closing every box; `drop` opens its box.
    pub fn select(self, tree: &mut Tree, id: WidgetId, index: i32, drop: bool) {
        let entries = entries(tree, self.bar.bar);
        if entries.is_empty() {
            return;
        }
        let index = index.rem_euclid(entries.len() as i32);
        for open in MenuSession::boxes(tree, id) {
            tree.discard(open);
        }
        self.bar.current.set(index);
        let entry = entries[index as usize];
        if drop && kind_of(tree, entry) == Some(Entry::Sub) && !tree.geometry(entry).disabled.get()
        {
            let (start, _) = MenuBar::item_span(tree, self.bar.bar, index);
            let (x, y) = self.bar_origin(tree);
            self.drop_box(tree, id, entry, x + start - 1, y + 1);
        }
    }

    /// Where the bar is on this layer, which covers the screen.
    fn bar_origin(self, tree: &Tree) -> (i32, i32) {
        let (dx, dy) = tree.offset(self.bar.bar);
        let geometry = tree.geometry(self.bar.bar);
        (dx + geometry.x.get(), dy + geometry.y.get())
    }

    /// Open a box for `menu` with its corner at `x`, `y`, kept on screen.
    fn drop_box(self, tree: &mut Tree, id: WidgetId, menu: WidgetId, x: i32, y: i32) -> WidgetId {
        let asker = self.asker(tree);
        let (width, height) = MenuBox::measure(tree, menu, asker);
        let layer = tree.geometry(id);
        let x = x.min(layer.width.get() - width).max(0);
        let y = y.min(layer.height.get() - height).max(0);
        let frame = Frame {
            x,
            y,
            width,
            height,
            ..Frame::default()
        };
        let opened = MenuBox::with(tree, frame, Some(menu), asker);
        tree.add(id, opened);
        let menu_box = a_box(tree, opened);
        menu_box.current.set(-1);
        menu_box.step(tree, 1);
        opened
    }

    /// Whose point of view the entries are judged from.
    fn asker(self, tree: &Tree) -> Option<WidgetId> {
        self.behind.or(tree.root())
    }

    // -- choosing ----------------------------------------------------------

    /// Enter on entry `index` of `opened`: open it, or close and run it.
    pub async fn choose(self, tree: &mut Tree, id: WidgetId, opened: WidgetId, index: i32) {
        let entries = a_box(tree, opened).entries(tree);
        let Some(&entry) = usize::try_from(index)
            .ok()
            .and_then(|index| entries.get(index))
        else {
            return;
        };
        let (behind, current) = {
            let menu_box = a_box(tree, opened);
            (menu_box.behind, menu_box.current)
        };
        current.set(index);
        if !MenuBox::enabled(tree, entry, behind) {
            return;
        }
        match kind_of(tree, entry) {
            Some(Entry::Sub) => {
                let boxes = MenuSession::boxes(tree, id);
                if let Some(at) = boxes.iter().position(|&open| open == opened) {
                    for later in &boxes[at + 1..] {
                        tree.discard(*later);
                    }
                }
                let geometry = tree.geometry(opened);
                let (x, y) = (geometry.x.get(), geometry.y.get());
                self.drop_box(tree, id, entry, x + 2, y + index + 2);
            }
            Some(Entry::Item) => self.run(tree, entry).await,
            _ => {}
        }
    }

    /// Close the menu, then ask for the command from where the keys were.
    async fn run(self, tree: &mut Tree, item: WidgetId) {
        let binding = tree
            .get::<MenuItem>(item)
            .and_then(|item| item.command.binding().cloned());
        self.bar.close(tree);
        if let Some(binding) = binding {
            tree.run_command(&binding).await;
        }
    }

    /// Enter on a bar entry: drop a submenu, run an item.
    async fn choose_bar(self, tree: &mut Tree, id: WidgetId, index: i32) {
        let Some(&entry) = entries(tree, self.bar.bar).get(index as usize) else {
            return;
        };
        if tree.geometry(entry).disabled.get() {
            return;
        }
        match kind_of(tree, entry) {
            Some(Entry::Sub) => self.select(tree, id, index, true),
            Some(Entry::Item) if MenuBox::enabled(tree, entry, self.asker(tree)) => {
                self.run(tree, entry).await;
            }
            _ => {}
        }
    }

    // -- keys --------------------------------------------------------------

    async fn key(self, tree: &mut Tree, id: WidgetId, event: &KeyEvent) -> bool {
        let boxes = MenuSession::boxes(tree, id);
        let bar = self.bar;
        if event.matches(&["f10"]) {
            bar.close(tree);
            return true;
        }
        if event.alt && event.key.chars().count() == 1 {
            let index = MenuBar::hotkey(tree, bar.bar, &event.key);
            if index >= 0 {
                self.select(tree, id, index, true);
            }
            return true;
        }
        let Some(&top) = boxes.last() else {
            return self.bar_key(tree, id, event).await;
        };
        let current = a_box(tree, top).current;
        if event.matches(&["escape"]) {
            if boxes.len() > 1 {
                tree.discard(top);
            } else {
                bar.close(tree);
            }
        } else if event.matches(&["up"]) {
            a_box(tree, top).step(tree, -1);
        } else if event.matches(&["down"]) {
            a_box(tree, top).step(tree, 1);
        } else if event.matches(&["home"]) {
            current.set(-1);
            a_box(tree, top).step(tree, 1);
        } else if event.matches(&["end"]) {
            current.set(a_box(tree, top).entries(tree).len() as i32);
            a_box(tree, top).step(tree, -1);
        } else if event.matches(&["enter"]) {
            self.choose(tree, id, top, current.get_untracked()).await;
        } else if event.matches(&["right"]) {
            let entries = a_box(tree, top).entries(tree);
            let selected = usize::try_from(current.get_untracked())
                .ok()
                .and_then(|index| entries.get(index).copied());
            if selected.is_some_and(|entry| kind_of(tree, entry) == Some(Entry::Sub)) {
                self.choose(tree, id, top, current.get_untracked()).await;
            } else if boxes.len() == 1 {
                self.select(tree, id, bar.current.get_untracked() + 1, true);
            }
        } else if event.matches(&["left"]) {
            if boxes.len() > 1 {
                tree.discard(top);
            } else {
                self.select(tree, id, bar.current.get_untracked() - 1, true);
            }
        } else if let Some(char) = event.char
            && !event.ctrl
        {
            let index = letter(tree, &a_box(tree, top).entries(tree), char);
            if index >= 0 {
                self.choose(tree, id, top, index).await;
            }
        }
        true
    }

    /// A key while the bar is highlighted and nothing is dropped.
    async fn bar_key(self, tree: &mut Tree, id: WidgetId, event: &KeyEvent) -> bool {
        let bar = self.bar;
        if event.matches(&["escape"]) {
            bar.close(tree);
        } else if event.matches(&["left"]) {
            self.select(tree, id, bar.current.get_untracked() - 1, false);
        } else if event.matches(&["right"]) {
            self.select(tree, id, bar.current.get_untracked() + 1, false);
        } else if event.matches(&["down", "enter"]) {
            self.choose_bar(tree, id, bar.current.get_untracked()).await;
        } else if let Some(char) = event.char
            && !event.ctrl
        {
            let index = MenuBar::hotkey(tree, bar.bar, &char.to_string());
            if index >= 0 {
                bar.current.set(index);
                self.choose_bar(tree, id, index).await;
            }
        }
        true
    }

    // -- the mouse ---------------------------------------------------------

    async fn click(self, tree: &mut Tree, id: WidgetId, event: &MouseClickEvent) -> bool {
        if event.button != MouseButton::Left || event.is_wheel() {
            return true;
        }
        let (x, y) = self.bar_origin(tree);
        let bar_width = tree.geometry(self.bar.bar).width.get();
        if event.y == y && x <= event.x && event.x < x + bar_width {
            let index = MenuBar::entry_at(tree, self.bar.bar, event.x - x);
            let releasing = event.action == MouseAction::Release;
            if index >= 0
                && !releasing
                && (index != self.bar.current.get_untracked()
                    || MenuSession::boxes(tree, id).is_empty())
            {
                self.select(tree, id, index, true);
            } else if index >= 0 && releasing {
                let entry = entries(tree, self.bar.bar)[index as usize];
                if kind_of(tree, entry) != Some(Entry::Sub) {
                    self.choose_bar(tree, id, index).await;
                }
            }
            return true;
        }
        for opened in MenuSession::boxes(tree, id).into_iter().rev() {
            let frame = tree.frame(opened);
            if !frame.contains(event.x, event.y) {
                continue;
            }
            let menu_box = a_box(tree, opened);
            let row = menu_box.entry_at(tree, event.y - frame.y);
            let inside = frame.x + 2 <= event.x && event.x < frame.x + frame.width - 2;
            if row >= 0 && inside && menu_box.selectable(tree, row) {
                if event.action == MouseAction::Release {
                    self.choose(tree, id, opened, row).await;
                } else {
                    menu_box.current.set(row);
                }
            }
            return true;
        }
        if event.action == MouseAction::Press {
            self.bar.close(tree);
        }
        true
    }
}

impl Widget for MenuSession {
    /// The boxes are placed by the session, never by a cascade.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    /// An open menu leaves the screen behind it at full strength, as Turbo
    /// Vision's did: Python's session paints its own tree and so never
    /// reaches the dimming.
    fn dims_beneath(&self) -> bool {
        false
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        let session = self.session;
        Box::pin(session.key(tree, id, event))
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        let session = self.session;
        Box::pin(session.click(tree, id, event))
    }

    /// Each box over its own shadow, the boxes in the order they opened.
    ///
    /// Not every shadow first and the boxes after, which would let a parent
    /// box paint over the shadow of the box nested in it.  Turbo Vision drew
    /// a view's shadow as part of drawing that view, so a nested box shades
    /// its parent; a shadow laid down just before its box is the same order.
    ///
    /// Two columns down the right and one row along the bottom, offset by
    /// one row and two columns, as Turbo Vision's `sfShadow` falls, over
    /// whatever is already on the screen beneath it.
    fn render_before_child(
        &self,
        _id: WidgetId,
        tree: &Tree,
        child: WidgetId,
        surface: &mut dyn Surface,
    ) {
        if tree.get::<MenuBox>(child).is_none() {
            return;
        }
        let frame = tree.frame(child);
        let mut cells: Vec<(i32, i32)> = (1..=frame.height)
            .flat_map(|y| {
                [
                    (frame.x + frame.width, frame.y + y),
                    (frame.x + frame.width + 1, frame.y + y),
                ]
            })
            .collect();
        cells.extend((2..frame.width).map(|x| (frame.x + x, frame.y + frame.height)));
        for (x, y) in cells {
            if 0 <= x && x < surface.width() && 0 <= y && y < surface.height() {
                let cell = surface.get(x, y);
                if let Some(char) = cell.text.chars().next() {
                    surface.set_cell(x, y, char, SHADOW);
                }
            }
        }
    }
}

/// The entry whose marked letter is `char`, or -1.
fn letter(tree: &Tree, entries: &[WidgetId], char: char) -> i32 {
    let char = char.to_lowercase().to_string();
    entries
        .iter()
        .position(|&entry| {
            kind_of(tree, entry) != Some(Entry::Line)
                && parse_shortcut(&text_of(tree, entry)).2 == char
        })
        .map_or(-1, |index| index as i32)
}
