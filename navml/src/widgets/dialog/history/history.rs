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
//!
//! And one thing Turbo Vision's did not do: **a button given `choices` drops
//! those instead** -- a fixed list the program hands in, such as the users a
//! file may be given to.  It records nothing, because what the line held is
//! not something to remember, and it opens on the entry the line already
//! names.  A history is capped at twenty and shared by id, and neither suits
//! a list read from `/etc/passwd`.
//!
//! **Typing in such a list searches it**: the panel's quick search, the name
//! beginning with what was typed (case folded, `*` and `?` wildcards), the
//! first from the top and then onward as the text grows, a character that
//! would name nothing refused, Backspace taking one back.  `Search: ...`
//! shows on the list's bottom edge with the caret after it.  A history list
//! does not search, as Turbo Vision's did not.
//!
//! The button, the line and the list each act while another of them is out
//! of the tree running its own handler, so what they share is a
//! [`HistoryHandle`]: the button's id, its cells and its store.  A button
//! that drops something else -- a calendar, a clock face -- says so with a
//! [`Picker`], Python's overridden `open` and `step`: a Rust base cannot call
//! a method its embedder defines.

use std::rc::Rc;

use navkit::events::{DoubleClickEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};

use crate::history::{SharedStore, shared};
use crate::quick_search::begins_with;
use crate::widgets::dialog::choice_line::ChoiceLine;
use crate::widgets::dialog::input_line::InputLine;
use crate::widgets::dialog::list_viewer::{
    Item, ListKey, ListPainter, ListViewer, ListViewerMarkup,
};
use crate::widgets::dialog::masked_line::MaskedLine;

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
    /// A fixed list to drop instead of the history, when not empty.
    pub choices: Reactive<Vec<String>>,
    /// What a derived button drops instead of a list, and how it steps its
    /// line; `None` for a plain history button.
    pub picker: Option<Picker>,
}

/// What a picker drops over the line, which holds the text given.
pub type OpenPicker = Rc<dyn Fn(&HistoryHandle, &mut Tree, &str) -> Option<WidgetId>>;

/// A text stepped by a delta at a place, or `None` where the picker does not
/// cover it.
pub type StepText = Rc<dyn Fn(&str, usize, i32) -> Option<String>>;

/// What a list hands its chosen entry to, when no button gets it.
pub type Chooser = Rc<dyn Fn(&mut Tree, String)>;

/// What a button that drops something other than a list does in place of
/// [`HistoryHandle::open`] and [`HistoryHandle::step`]: Python's
/// `DateButton`/`TimeButton` overriding `open`, `step` and `record`.
#[derive(Clone)]
pub struct Picker {
    /// Drop the picker over the line, which holds `text`.
    pub open: OpenPicker,
    /// `text` stepped by `delta` at the place `index`, or `None` for a place
    /// the picker does not cover.
    pub step: StepText,
}

/// What the button, its line and its list share; see the module.
#[derive(Clone)]
pub struct HistoryHandle {
    pub button: WidgetId,
    pub link: Reactive<Option<WidgetId>>,
    pub history_id: Reactive<String>,
    pub store: SharedStore,
    pub choices: Reactive<Vec<String>>,
    pub picker: Option<Picker>,
}

impl History {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, History::new)
    }

    /// A button on `geometry`: what a derived button's own `insert` builds on.
    pub fn new(geometry: Geometry) -> History {
        History {
            geometry,
            link: Reactive::new(None).named("History.link"),
            history_id: Reactive::new(String::new()).named("History.history_id"),
            store: shared(),
            choices: Reactive::new(Vec::new()).named("History.choices"),
            picker: None,
        }
    }

    /// This button's handle, as the button `id`.
    pub fn handle(&self, id: WidgetId) -> HistoryHandle {
        HistoryHandle {
            button: id,
            link: self.link,
            history_id: self.history_id,
            store: self.store.clone(),
            choices: self.choices,
            picker: self.picker.clone(),
        }
    }

    /// The handle of the button `id`, if it is one or is built on one.
    pub fn handle_of(tree: &Tree, id: WidgetId) -> Option<HistoryHandle> {
        tree.find::<History>(id).map(|history| history.handle(id))
    }
}

/// The text of line `link`, whatever kind of input line it is.
fn line_value(tree: &Tree, link: WidgetId) -> Option<String> {
    tree.find::<InputLine>(link)
        .map(|line| line.value.get_untracked())
}

impl HistoryHandle {
    /// Remember what the line holds now: `RecordHistory`.
    ///
    /// Nothing for a button with `choices`, whose list is not a history, nor
    /// for one with a picker.
    pub fn record(&self, tree: &Tree) {
        let value = self
            .link
            .get_untracked()
            .and_then(|link| line_value(tree, link));
        if let Some(value) = value {
            self.record_text(&value);
        }
    }

    fn record_text(&self, text: &str) {
        let history_id = self.history_id.get_untracked();
        if !history_id.is_empty()
            && self.picker.is_none()
            && self.choices.get_untracked().is_empty()
        {
            self.store.borrow_mut().add(&history_id, text);
        }
    }

    /// `text` stepped by `delta` at the place `index`, as the picker steps
    /// it; `None` with no picker, or for a place it does not cover.
    pub fn step(&self, text: &str, index: usize, delta: i32) -> Option<String> {
        self.picker
            .as_ref()
            .and_then(|picker| (picker.step)(text, index, delta))
    }

    /// Record the line, then drop the list over it.  `None` if it cannot.
    ///
    /// With `choices`, drop those, on the one the line holds; with a picker,
    /// what it drops.  `value` is the line's text when the line itself is
    /// asking -- it is out of the tree then, running its own `on_key` -- and
    /// `None` to read it from the tree.
    pub fn open(&self, tree: &mut Tree, value: Option<String>) -> Option<WidgetId> {
        tree.root()?;
        let link = self.link.get_untracked()?;
        if tree.geometry(link).inert.get_untracked() {
            return None;
        }
        let value = match value {
            Some(value) => value,
            None => line_value(tree, link)?,
        };
        if let Some(picker) = &self.picker {
            return (picker.open)(self, tree, &value);
        }
        let choices = self.choices.get_untracked();
        let history_id = self.history_id.get_untracked();
        let (entries, cursor) = if !choices.is_empty() {
            let cursor = choices
                .iter()
                .position(|entry| *entry == value)
                .unwrap_or(0);
            (choices, cursor as i32)
        } else if !history_id.is_empty() {
            self.record_text(&value);
            let entries = self.store.borrow().entries(&history_id);
            let cursor = i32::from(entries.len() > 1);
            (entries, cursor)
        } else {
            return None;
        };
        if entries.is_empty() {
            return None;
        }
        let searching = !self.choices.get_untracked().is_empty();
        let (x, y, width, height) = self.drop_rect(tree, link);
        let window = HistoryList::insert(tree, Frame::default(), self.clone());
        let list = tree.get::<HistoryList>(window).expect("a HistoryList");
        list.list
            .items
            .set(entries.into_iter().map(Item::new).collect());
        list.list.cursor.set(cursor);
        list.type_to_search.set(searching);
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

    /// Where a popup `width` by `height` goes, in screen coordinates.
    ///
    /// Under the line, from the column left of it, when it fits on the
    /// screen; over it when it does not; and pushed in from the screen's
    /// edges either way.  Not clipped to the dialog, as the history list is:
    /// a calendar is a fixed size, and cut short it would lose its weeks.
    pub fn popup_origin(&self, tree: &Tree, width: i32, height: i32) -> (i32, i32) {
        let Some(link) = self.link.get_untracked() else {
            return (0, 0);
        };
        let (dx, dy) = tree.offset(link);
        let line = tree.geometry(link);
        let (lx, ly) = (dx + line.x.get_untracked(), dy + line.y.get_untracked());
        let (screen_width, screen_height) = tree.root().map_or((0, 0), |root| {
            let root = tree.geometry(root);
            (root.width.get_untracked(), root.height.get_untracked())
        });
        let (x, mut y) = (lx - 1, ly + 1);
        if y + height > screen_height && ly - height >= 0 {
            y = ly - height;
        }
        (
            x.min(screen_width - width).max(0),
            y.min(screen_height - height).max(0),
        )
    }

    /// Put `text` in the line, selected whole so typing replaces it -- or as
    /// the kind of line selects all: a masked line puts its caret on the
    /// first place, a choice line selects nothing.
    pub fn choose(&self, tree: &mut Tree, text: String) {
        let Some(link) = self.link.get_untracked() else {
            return;
        };
        if let Some(line) = tree.get::<MaskedLine>(link) {
            line.value.set(text);
            line.select_all();
        } else if let Some(line) = tree.get::<ChoiceLine>(link) {
            line.value.set(text);
            line.select_all();
        } else if let Some(line) = tree.find::<InputLine>(link) {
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
            && let Some(line) = tree.find_mut::<InputLine>(link)
        {
            line.history = Some(id);
        }
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        if let Some(link) = self.link.get_untracked()
            && let Some(line) = tree.find_mut::<InputLine>(link)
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
    /// What a chosen entry is handed to instead of a button: the calendar's
    /// month and year lists (Python's `_Choice`).
    pub chooser: Option<Chooser>,
    /// Whether a printable key searches the list: on for a button's
    /// `choices`, off for a history.
    pub type_to_search: Reactive<bool>,
    /// What has been typed, or `None` while no search is on.
    pub search: Reactive<Option<String>>,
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
            chooser: None,
            type_to_search: Reactive::new(false).named("HistoryList.type_to_search"),
            search: Reactive::new(None).named("HistoryList.search"),
        }
    }

    /// A list that hands its chosen entry to `chooser`, made but not shown.
    pub fn insert_choosing(tree: &mut Tree, frame: Frame, chooser: Chooser) -> WidgetId {
        tree.insert_building(frame, move |tree, id, geometry| {
            let mut list = HistoryList::build(tree, id, geometry, None);
            list.chooser = Some(chooser);
            list
        })
    }

    /// What the footer reads while searching.
    pub const SEARCH_LABEL: &'static str = " Search: ";

    // -- the quick search ---------------------------------------------------

    /// The first row from `start` on, wrapping, whose text `text` begins.
    fn find(&self, text: &str, start: usize) -> Option<usize> {
        let rows = self.list.items.get_untracked();
        (0..rows.len())
            .map(|step| (start + step) % rows.len())
            .find(|&index| begins_with(&rows[index].to_string(), text))
    }

    /// Move to the first row `text` begins, and remember it; false if none.
    ///
    /// A new search looks from the top, a longer one from where the last
    /// stopped -- so the row it is on still matches if it can.
    pub fn search_for(&self, text: &str) -> bool {
        let current = self.search.get_untracked();
        let start = match current {
            Some(current) if !current.is_empty() && text.starts_with(&current) => {
                self.list.cursor.get_untracked().max(0) as usize
            }
            _ => 0,
        };
        let Some(found) = self.find(text, start) else {
            return false;
        };
        self.list.cursor.set(found as i32);
        self.search.set(Some(text.to_string()));
        true
    }

    /// The bottom edge's text: the search while one is on.
    pub fn footer(&self) -> String {
        match self.search.get() {
            Some(search) => format!("{}{search} ", HistoryList::SEARCH_LABEL),
            None => String::new(),
        }
    }

    /// The keys a searching list takes before the list's own: a printable
    /// character searches, Backspace takes one back, any other key ends the
    /// search and goes on.  Whether the key was taken.
    fn search_key(&self, event: &KeyEvent) -> bool {
        if !self.type_to_search.get_untracked() {
            return false;
        }
        let text = self.search.get_untracked().unwrap_or_default();
        if event.is_printable()
            && let Some(char) = event.char
            && !event.ctrl
            && !event.alt
        {
            self.search_for(&format!("{text}{char}"));
            return true;
        }
        if event.matches(&["backspace"]) && self.search.get_untracked().is_some() {
            let mut shorter: Vec<char> = text.chars().collect();
            shorter.pop();
            self.search
                .set((!shorter.is_empty()).then(|| shorter.into_iter().collect()));
            return true;
        }
        self.search.set(None);
        false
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
        let Some(text) = text else {
            return;
        };
        if let Some(button) = &self.button {
            button.choose(tree, text);
        } else if let Some(chooser) = &self.chooser {
            chooser(tree, text);
        }
    }
}

impl ListPainter for HistoryList {
    fn footer_text(&self, _list: &ListViewer) -> String {
        self.footer()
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
        self.list.paint(frame, surface, self);
    }

    /// While searching, the caret after what has been typed, on the bottom
    /// edge.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        let search = self.search.get()?;
        if !self.list.framed.get() {
            return None;
        }
        let width = self.list.geometry.width.get();
        let x = ListViewer::label_x(width, &self.footer())
            + HistoryList::SEARCH_LABEL.chars().count() as i32
            + search.chars().count() as i32;
        Some((x.min(width - 2), self.list.geometry.height.get() - 1))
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
        } else if !self.search_key(event) && self.list.take_key(event) == ListKey::Choose {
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
