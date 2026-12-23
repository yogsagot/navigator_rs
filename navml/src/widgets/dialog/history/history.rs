//! The button beside an input line that drops its history: Turbo Vision's
//! `THistory`, `THistoryWindow` and `THistoryViewer`.
//!
//! DOS Navigator's sources replace Turbo Vision's `HistList` (see
//! [`crate::history`]) and keep the three views stock, so this follows
//! Borland's `Dialogs` unit:
//!
//! * **The button is three cells, `▐↓▌`**: the arrow in the *History button*
//!   slot 53 and the half-blocks either side in *History sides* 54.  A
//!   dialog script puts it straight after its line -- `InputLine 2, 2, 44, 3`
//!   and then `History 44, 2, hsMakeDir` -- and names the list by id.
//! * **A click on it, or Down in the linked line, drops the list**, after
//!   recording what the line holds now, so the text being replaced is not
//!   lost.
//! * **The list is a framed window one column wider than the line on each
//!   side and eight rows tall**, from the row above the line, clipped to the
//!   dialog -- `Dec(R.A.X); Inc(R.B.X); Inc(R.B.Y, 7); Dec(R.A.Y)` and an
//!   intersect.  It opens on the *second* entry, because the first is the
//!   text just recorded.
//! * **Enter or a double click puts the entry in the line**, selected whole,
//!   so typing replaces it; Esc leaves the line as it was.
//! * **Accepting the dialog records every line that has a history**, which is
//!   what Turbo Vision's `cmRecordHistory` broadcast did; cancelling records
//!   nothing.
//!
//! The button, the line and the list each act while another of them is out
//! of the tree running its own handler, so what they share is a
//! [`HistoryHandle`]: the button's id, its two cells and its store.

use navkit::events::{DoubleClickEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};

use crate::history::{SharedStore, shared};
use crate::widgets::dialog::input_line::InputLine;
use crate::widgets::dialog::list_viewer::{Item, ListKey, ListViewer, ListViewerMarkup};

/// `#222 #25 #221` in code page 437, and what an ASCII terminal gets
/// instead.
pub const BUTTON: [[char; 3]; 2] = [['▐', '↓', '▌'], ['[', 'v', ']']];

/// How many rows the list adds below the line: Turbo Vision's
/// `Inc(R.B.Y, 7)`.
pub const DROP: i32 = 7;

/// Three cells beside an [`InputLine`], and the list they drop.
pub struct History {
    pub geometry: Geometry,
    /// The input line whose text this remembers and replaces.
    pub link: Reactive<Option<WidgetId>>,
    /// Which list: every button naming the same id shares one.
    pub history_id: Reactive<String>,
    /// Where the lists are kept: the thread's shared store unless a program
    /// hands in another.
    pub store: SharedStore,
}

/// What the button, its line and its list share; see the module.
#[derive(Clone)]
pub struct HistoryHandle {
    pub button: WidgetId,
    pub link: Reactive<Option<WidgetId>>,
    pub history_id: Reactive<String>,
    pub store: SharedStore,
}

impl History {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| History {
            geometry,
            link: Reactive::new(None).named("History.link"),
            history_id: Reactive::new(String::new()).named("History.history_id"),
            store: shared(),
        })
    }

    /// This button's handle, as the button `id`.
    pub fn handle(&self, id: WidgetId) -> HistoryHandle {
        HistoryHandle {
            button: id,
            link: self.link,
            history_id: self.history_id,
            store: self.store.clone(),
        }
    }

    /// The handle of the button `id`, if it is one.
    pub fn handle_of(tree: &Tree, id: WidgetId) -> Option<HistoryHandle> {
        tree.get::<History>(id).map(|history| history.handle(id))
    }
}

impl HistoryHandle {
    /// Remember what the line holds now: `RecordHistory`.
    pub fn record(&self, tree: &Tree) {
        let value = self
            .link
            .get_untracked()
            .and_then(|link| tree.get::<InputLine>(link))
            .map(|line| line.value.get_untracked());
        if let Some(value) = value {
            self.record_text(&value);
        }
    }

    fn record_text(&self, text: &str) {
        let history_id = self.history_id.get_untracked();
        if !history_id.is_empty() {
            self.store.borrow_mut().add(&history_id, text);
        }
    }

    /// Record the line, then drop the list over it.  `None` if it cannot.
    ///
    /// `value` is the line's text when the line itself is asking -- it is
    /// out of the tree then, running its own `on_key` -- and `None` to read
    /// it from the tree.
    pub fn open(&self, tree: &mut Tree, value: Option<String>) -> Option<WidgetId> {
        tree.root()?;
        let link = self.link.get_untracked()?;
        let history_id = self.history_id.get_untracked();
        if history_id.is_empty() || tree.geometry(link).inert.get_untracked() {
            return None;
        }
        let value = match value {
            Some(value) => value,
            None => tree.get::<InputLine>(link)?.value.get_untracked(),
        };
        self.record_text(&value);
        let entries = self.store.borrow().entries(&history_id);
        if entries.is_empty() {
            return None;
        }
        let (x, y, width, height) = self.drop_rect(tree, link);
        let window = HistoryList::insert(tree, Frame::default(), self.clone());
        let list = tree.get::<HistoryList>(window).expect("a HistoryList");
        let count = entries.len();
        list.list
            .items
            .set(entries.into_iter().map(Item::new).collect());
        list.list.cursor.set(i32::from(count > 1));
        let geometry = tree.geometry(window);
        geometry.x.bind(move || x);
        geometry.y.bind(move || y);
        geometry.width.bind(move || width);
        geometry.height.bind(move || height);
        tree.overlay(window);
        Some(window)
    }

    /// Where the list goes, in screen coordinates, as `THistory` works it
    /// out.
    ///
    /// One column wider than the line on either side, from the row above it
    /// to seven rows below it, clipped to the modal the line is in -- or to
    /// the screen, when it is in none.
    fn drop_rect(&self, tree: &Tree, link: WidgetId) -> (i32, i32, i32, i32) {
        let on_screen = |id: WidgetId| {
            let (dx, dy) = tree.offset(id);
            let geometry = tree.geometry(id);
            (
                dx + geometry.x.get_untracked(),
                dy + geometry.y.get_untracked(),
                geometry.width.get_untracked(),
                geometry.height.get_untracked(),
            )
        };
        let (lx, ly, line_width, _) = on_screen(link);
        let (left, top) = (lx - 1, ly - 1);
        let (right, bottom) = (lx + line_width + 1, ly + 1 + DROP);
        let owner = modal_of(tree, link)
            .or(tree.root())
            .expect("a root, checked by open");
        let (ox, oy, owner_width, owner_height) = on_screen(owner);
        let (left, top) = (left.max(ox), top.max(oy));
        let right = right.min(ox + owner_width);
        let bottom = bottom.min(oy + owner_height) - 1;
        (left, top, (right - left).max(0), (bottom - top).max(0))
    }

    /// Put `text` in the line, selected whole so typing replaces it.
    pub fn choose(&self, tree: &mut Tree, text: String) {
        let Some(link) = self.link.get_untracked() else {
            return;
        };
        if let Some(line) = tree.get::<InputLine>(link) {
            line.value.set(text);
            line.select_all();
        }
        tree.focus(link);
    }
}

/// The nearest ancestor that is a modal, which is what the list is clipped
/// to.
fn modal_of(tree: &Tree, widget: WidgetId) -> Option<WidgetId> {
    let mut node = tree.parent(widget);
    while let Some(id) = node {
        if tree.geometry(id).modal.get_untracked() {
            return Some(id);
        }
        node = tree.parent(id);
    }
    None
}

impl Widget for History {
    /// The arrow; the sides are the widget's own style.
    fn parts(&self) -> &'static [&'static str] {
        &["arrow"]
    }

    /// The line has to know its button, because Down arrives at the line: it
    /// holds the keyboard, and a button beside it is not on the way up.
    ///
    /// Done once, when mounted, where Python keeps an effect on `link`: an
    /// effect cannot hold the tree, and a line is linked by the markup that
    /// builds both, before either is mounted.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        if let Some(link) = self.link.get_untracked()
            && let Some(line) = tree.get_mut::<InputLine>(link)
        {
            line.history = Some(id);
        }
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        if let Some(link) = self.link.get_untracked()
            && let Some(line) = tree.get_mut::<InputLine>(link)
            && line.history == Some(id)
        {
            line.history = None;
        }
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let glyphs = BUTTON[usize::from(self.geometry.glyphs() < GLYPHS_UNICODE)];
        let arrow = self.geometry.part_style("arrow", &[], &[]);
        surface.draw_text(0, 0, &glyphs[0].to_string(), frame.style, None);
        surface.draw_text(1, 0, &glyphs[1].to_string(), arrow, None);
        surface.draw_text(2, 0, &glyphs[2].to_string(), frame.style, None);
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["History"]
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if event.action != MouseAction::Press || event.button != MouseButton::Left {
            return handled(false);
        }
        self.handle(id).open(tree, None);
        handled(true)
    }
}

/// The dropped list: a framed, modal [`ListViewer`] of one history.
///
/// Turbo Vision built it from a window, a viewer and a scroll bar; a
/// `ListViewer` is all three already -- its frame, its rows and a scroll bar
/// on its right edge.
pub struct HistoryList {
    pub list: ListViewer,
    /// The button that dropped this, and the line it fills; `None` for a
    /// list that puts its entry somewhere of its own (nav's completions,
    /// Python's `HistoryList(None)`).
    pub button: Option<HistoryHandle>,
}

impl HistoryList {
    pub fn insert(tree: &mut Tree, frame: Frame, button: HistoryHandle) -> WidgetId {
        tree.insert_building(frame, move |tree, id, geometry| {
            HistoryList::build(tree, id, geometry, Some(button))
        })
    }

    /// A modal list under `id`, for a widget that embeds one.
    pub fn build(
        tree: &mut Tree,
        id: WidgetId,
        geometry: Geometry,
        button: Option<HistoryHandle>,
    ) -> HistoryList {
        geometry.modal.set(true);
        HistoryList {
            list: ListViewer::build(tree, id, geometry),
            button,
        }
    }

    /// The entry the cursor is on, as text.
    pub fn selected(&self) -> Option<String> {
        self.list
            .selected
            .get_untracked()
            .map(|item| item.to_string())
    }

    /// Enter or a double click: the entry goes into the line.
    fn choose(&self, id: WidgetId, tree: &mut Tree) {
        let text = self.selected();
        close(id, tree);
        if let (Some(text), Some(button)) = (text, &self.button) {
            button.choose(tree, text);
        }
    }
}

/// Take list `id` down.  It leaves the arena once the dispatch is over, since
/// it is the widget whose key is being handled.
pub fn close(id: WidgetId, tree: &mut Tree) {
    if let Some(parent) = tree.parent(id) {
        tree.remove(parent, id);
    }
    if let Some(waker) = tree.waker() {
        waker.call(move |context| context.tree.discard(id));
    }
}

impl Widget for HistoryList {
    /// `THistoryWindow` was a window, and cast a window's shadow.
    fn has_shadow(&self) -> bool {
        true
    }

    /// Keep the rectangle the button worked out; a cascade must not refit it.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.list)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.list)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["HistoryList"];
        names.extend(ListViewerMarkup::TYPE_NAMES);
        names
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.list.mounted(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.list.render(frame, surface);
    }

    /// A modal list keeps every key: nothing behind it may act.
    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if event.matches(&["escape"]) {
            close(id, tree);
        } else if self.list.take_key(event) == ListKey::Choose {
            self.choose(id, tree);
        }
        handled(true)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        handled(self.list.take_press(id, tree, event))
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        if self.list.take_double_click(event) != ListKey::Choose {
            return handled(false);
        }
        self.choose(id, tree);
        handled(true)
    }
}
