//! The model and the painting behind `list_viewer.nml`.
//!
//! Lifted out of nav's `Panel`, which had all of it and was the only widget
//! in the repository that did.  What stayed behind there is everything about
//! *files*; what came here is everything about *a list*.
//!
//! **The two invariants are effects, and their declaration order is their
//! flush order.**  Clamp the cursor onto a row that exists, then scroll far
//! enough to show it.  Holding them as effects rather than doing the work in
//! whatever moved the cursor is what makes them hold no matter which path
//! changed the state -- including a terminal resize, which an imperative
//! version gets wrong.
//!
//! **They are declared in `mounted()`, not in `build`.**  Unmounting disposes
//! a widget's effects, and every widget in a dialog can be removed and put
//! back.
//!
//! **What a derived list says differently is a [`ListPainter`].**  Python's
//! `Panel` overrides `row_text`, `row_style`, `render_row`, `title_text`,
//! `footer_text` and `choose`; a Rust base cannot call a method its embedder
//! defines, so the painting ones are a trait the embedder implements and
//! hands to [`ListViewer::paint`], and `choose` is what [`ListKey::Choose`]
//! asks the embedder to do.  How a list lays its items out other than one
//! per row is the same trait's ([`ListPainter::index_at`],
//! [`ListPainter::render_items`]), the scroll's follow is an effect the
//! embedder may declare in place of [`ListViewer::declare_follow`], and how
//! many items show at once is the markup property `capacity`, rebound.

use std::any::Any;
use std::fmt;
use std::rc::Rc;

use navkit::events::{
    CustomEvent, DoubleClickEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent,
};
use navkit::reactive::{Computed, Reactive};
use navkit::screen::Surface;
use navkit::style::Style;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::component::Component;
use crate::widgets::dialog::control::{ActivateEvent, Control};
use crate::widgets::dialog::scroll_bar::ScrollEvent;

mod list_viewer_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/list_viewer/list_viewer_nml.rs"
    ));
}

pub use list_viewer_nml::{ListViewerEvents, ListViewerMarkup};

/// How many rows one wheel notch moves.
pub const WHEEL_ROWS: i32 = 3;

/// Anything a list can show: Python lists any object and shows its `str`.
pub trait ListItem: Any + fmt::Display {}

impl<T: Any + fmt::Display> ListItem for T {}

/// One listed item, shared between the list and whoever reads `selected`.
///
/// A derived list downcasts it back to what it put there ([`Item::get`]).
/// Two are equal when they are the same item, which is all the reactive
/// layer asks: whether a write replaced the list.
#[derive(Clone)]
pub struct Item(pub Rc<dyn ListItem>);

impl Item {
    pub fn new(item: impl ListItem) -> Item {
        Item(Rc::new(item))
    }

    /// The item as the `T` it was made from.
    pub fn get<T: 'static>(&self) -> Option<&T> {
        (&*self.0 as &dyn Any).downcast_ref::<T>()
    }
}

impl PartialEq for Item {
    fn eq(&self, other: &Item) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Display for Item {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl fmt::Debug for Item {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Item({})", self.0)
    }
}

/// What a key or a double click meant to the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKey {
    /// Not the list's.
    Declined,
    /// The list moved.
    Taken,
    /// Enter or a double click on a row: what Python's `choose()` is for --
    /// nothing in a bare list, descending in a panel.
    Choose,
}

/// How a list looks, row by row: Python's overridable painting methods, with
/// the list they paint for.
pub trait ListPainter {
    /// Whether row `index` is painted as the cursor's whole line.  The list's
    /// own answer unless told otherwise: a tree marks only the cursor's name.
    fn row_selected(&self, list: &ListViewer, index: usize) -> bool {
        list.row_selected(index)
    }

    /// The text for one row.  The item's `Display` unless told otherwise.
    fn row_text(&self, _list: &ListViewer, _index: usize, item: &Item) -> String {
        item.to_string()
    }

    /// How one row should look, including whether it is the cursor.
    fn row_style(&self, list: &ListViewer, index: usize, _item: &Item) -> Style {
        list.geometry
            .part_style("row", &[], &[("selected", list.row_selected(index))])
    }

    /// Paint one row into the already-filled band at `y`.
    fn render_row(
        &self,
        list: &ListViewer,
        frame: &Frame,
        surface: &mut dyn Surface,
        y: i32,
        index: usize,
        item: &Item,
    ) {
        let _ = frame;
        surface.draw_text(
            list.inset.get(),
            y,
            &self.row_text(list, index, item),
            self.row_style(list, index, item),
            Some(list.inner_width.get()),
        );
    }

    fn title_text(&self, _list: &ListViewer) -> String {
        String::new()
    }

    fn footer_text(&self, _list: &ListViewer) -> String {
        String::new()
    }

    /// The band between the top frame and the rows.  Empty by default.
    fn render_header(&self, _list: &ListViewer, _frame: &Frame, _surface: &mut dyn Surface) {}

    /// Which item is painted at `x`, `y`.  The row's, unless told otherwise.
    fn index_at(&self, list: &ListViewer, _x: i32, y: i32) -> Option<usize> {
        list.row_at(y)
    }

    /// Paint the items on show: one per row, unless told otherwise.
    fn render_items(&self, list: &ListViewer, frame: &Frame, surface: &mut dyn Surface) {
        list.render_rows(frame, surface, self);
    }
}

/// A list that says nothing differently.
struct Plain;

impl ListPainter for Plain {}

/// A framed list with a cursor, a title and a footer.
pub struct ListViewer {
    pub markup: ListViewerMarkup,
    /// The item the cursor is on, if the list has one.
    pub selected: Computed<Option<Item>>,
}

impl std::ops::Deref for ListViewer {
    type Target = ListViewerMarkup;

    fn deref(&self) -> &ListViewerMarkup {
        &self.markup
    }
}

impl ListViewer {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, ListViewer::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> ListViewer {
        let base = Control::build(tree, id, geometry);
        let markup = ListViewerMarkup::build(tree, id, base);
        let (items, cursor) = (markup.items, markup.cursor);
        let selected = Computed::new(move || {
            let cursor = cursor.get();
            items.with(|items| {
                usize::try_from(cursor)
                    .ok()
                    .and_then(|at| items.get(at).cloned())
            })
        })
        .named("ListViewer.selected");
        ListViewer { markup, selected }
    }

    /// The base every control shares: the tab order, the shortcut.
    pub fn control(&self) -> &Control {
        &self.markup.base
    }

    // -- the model ----------------------------------------------------------

    /// The two invariants, in flush order: what `mounted` declares, and what
    /// a derived list declares after an effect of its own.
    pub fn declare_effects(&self, id: WidgetId, tree: &mut Tree) {
        self.declare_clamp(id, tree);
        self.declare_follow(id, tree);
    }

    /// The first invariant: keep the cursor on a row that exists.  A list
    /// that follows the cursor its own way declares this, then its follow.
    pub fn declare_clamp(&self, id: WidgetId, tree: &mut Tree) {
        let (items, cursor) = (self.items, self.cursor);
        // Keep the cursor on a row that exists, however the list changed.
        // Assigning what it also reads is allowed here: an effect's own
        // writes are part of the run it is in and do not wake it again.
        tree.effect(id, move || {
            let last = items.with(Vec::len) as i32 - 1;
            let current = cursor.get();
            cursor.set(if last >= 0 { current.clamp(0, last) } else { 0 });
        })
        .named("ListViewer.clamp_cursor");
    }

    /// The second invariant: scroll just far enough to keep the cursor on
    /// screen -- Python's `_follow_cursor`, which a subclass overrides.
    pub fn declare_follow(&self, id: WidgetId, tree: &mut Tree) {
        let (cursor, scroll, rows) = (self.cursor, self.scroll, self.rows);
        tree.effect(id, move || follow_rows(cursor, scroll, rows))
            .named("ListViewer.follow_cursor");
    }

    pub fn move_cursor(&self, delta: i32) {
        if self.items.with(Vec::is_empty) {
            return;
        }
        // Deliberately unclamped: the clamping effect owns that invariant.
        self.cursor.update(|cursor| cursor + delta);
    }

    /// How far PageUp and PageDown move.
    pub fn page(&self) -> i32 {
        (self.capacity.get() - 1).max(1)
    }

    /// Whether row `index` is the one under the cursor, showing.
    ///
    /// The cursor shows only on the list that has the keyboard, so the two
    /// conditions are ANDed here rather than left to a `:focused` selector --
    /// the row *fill* is gated on the same answer and has to agree.
    pub fn row_selected(&self, index: usize) -> bool {
        index as i32 == self.cursor.get() && self.geometry.is_focused()
    }

    /// Which item is painted at `y`, in this widget's coordinates.
    pub fn row_at(&self, y: i32) -> Option<usize> {
        let row = y - self.inset.get() - self.header.get();
        if (0..self.rows.get()).contains(&row) {
            let index = (self.scroll.get() + row).max(0) as usize;
            if index < self.items.with(Vec::len) {
                return Some(index);
            }
        }
        None
    }

    // -- input --------------------------------------------------------------

    /// The list's keys.  Enter asks the embedder to choose.
    pub fn take_key(&self, event: &KeyEvent) -> ListKey {
        self.take_key_paging(event, self.page())
    }

    /// [`ListViewer::take_key`] with PageUp and PageDown moving `page`: what
    /// a list that pages other than by its rows hands in.
    pub fn take_key_paging(&self, event: &KeyEvent, page: i32) -> ListKey {
        if self.control().geometry.inert.get() {
            return ListKey::Declined;
        }
        let count = self.items.with(Vec::len) as i32;
        match event.key.as_str() {
            "up" => self.move_cursor(-1),
            "down" => self.move_cursor(1),
            // Not Ctrl+PgUp: a file panel's "parent directory", which a list
            // taking it as PgUp would hide from every key table behind it.
            "pageup" if !event.ctrl => self.move_cursor(-page),
            "pagedown" => self.move_cursor(page),
            "home" => self.move_cursor(-count),
            "end" => self.move_cursor(count),
            // A bare Enter only: Ctrl+Enter and Alt+Enter are other
            // commands, and a list that took them as Enter would hide them
            // from every key table behind it.
            "enter" if event.matches(&["enter"]) => return ListKey::Choose,
            _ => return ListKey::Declined,
        }
        ListKey::Taken
    }

    /// The press: take the keyboard, then the wheel or the row under it.
    pub fn take_press(&self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) -> bool {
        self.take_press_with(id, tree, event, &Plain)
    }

    /// [`ListViewer::take_press`], the item under the pointer as `painter`
    /// lays them out.
    pub fn take_press_with(
        &self,
        id: WidgetId,
        tree: &mut Tree,
        event: &MouseClickEvent,
        painter: &dyn ListPainter,
    ) -> bool {
        self.control().press_focus(id, tree, event);
        if self.control().geometry.inert.get() {
            return false;
        }
        if event.is_wheel() {
            let step = if event.button == MouseButton::WheelUp {
                -WHEEL_ROWS
            } else {
                WHEEL_ROWS
            };
            self.move_cursor(step);
            return true;
        }
        if event.action != MouseAction::Press || event.button != MouseButton::Left {
            return false;
        }
        match painter.index_at(self, event.x, event.y) {
            Some(index) => {
                self.cursor.set(index as i32);
                true
            }
            None => false,
        }
    }

    /// Open the row that was double-clicked.
    ///
    /// It only has to open it: navkit delivers the press that completed the
    /// double click *as well*, and that press has already moved the cursor
    /// onto this row -- which is what the additive delivery is for.
    pub fn take_double_click(&self, event: &DoubleClickEvent) -> ListKey {
        self.take_double_click_with(event, &Plain)
    }

    /// [`ListViewer::take_double_click`], the item under the pointer as
    /// `painter` lays them out.
    pub fn take_double_click_with(
        &self,
        event: &DoubleClickEvent,
        painter: &dyn ListPainter,
    ) -> ListKey {
        if event.button != MouseButton::Left || painter.index_at(self, event.x, event.y).is_none() {
            return ListKey::Declined;
        }
        ListKey::Choose
    }

    // -- painting -----------------------------------------------------------

    /// The frame, the title and footer, the header band and the rows, as
    /// `painter` says each looks.
    pub fn paint(&self, frame: &Frame, surface: &mut dyn Surface, painter: &dyn ListPainter) {
        let geometry = self.geometry;
        let inset = self.inset.get();
        if self.framed.get() {
            if frame.width < 2 || frame.height < 2 {
                return;
            }
            surface.draw_box(
                0,
                0,
                frame.width,
                frame.height,
                frame.style,
                geometry.box_charset(),
                Some(' '),
            );
            self.render_label(frame, surface, 0, &painter.title_text(self), "title");
            self.render_label(
                frame,
                surface,
                frame.height - 1,
                &painter.footer_text(self),
                "footer",
            );
        } else {
            // The rows' columns only: the scroll bar paints its own, and
            // below its end the cells are whatever the list stands on -- a
            // window's frame, when the bar sits on it.
            surface.fill(0, 0, self.inner_width.get(), frame.height, ' ', frame.style);
        }
        painter.render_header(self, frame, surface);
        let header = self.header.get();
        if let Some(error) = self.error.get() {
            surface.draw_text(
                inset + 1,
                inset + header,
                &error,
                geometry.part_style("error", &[], &[]),
                Some((frame.width - 4).max(0)),
            );
            return;
        }
        painter.render_items(self, frame, surface);
    }

    /// Paint the items on show, one per row: what
    /// [`ListPainter::render_items`] does unless told otherwise.
    pub fn render_rows<P: ListPainter + ?Sized>(
        &self,
        frame: &Frame,
        surface: &mut dyn Surface,
        painter: &P,
    ) {
        let (inset, header) = (self.inset.get(), self.header.get());
        let scroll = self.scroll.get();
        let items = self.items.get();
        for row in 0..self.rows.get() {
            let Some(index) = usize::try_from(scroll + row)
                .ok()
                .filter(|&at| at < items.len())
            else {
                break;
            };
            let y = inset + header + row;
            let item = &items[index];
            // **Filled only when it is the cursor row.**  An unselected row is
            // drawn as text on whatever the list already painted, and the
            // gaps between its columns keep the list's own style.  Filling
            // them instead would change the style of cells that are blank --
            // which looks identical and is not: `render_diff` compares cells
            // by style and emits an SGR sequence for every run that differs,
            // so a fill nobody can see is real bytes on the wire.
            if painter.row_selected(self, index) {
                surface.fill(
                    inset,
                    y,
                    self.inner_width.get(),
                    1,
                    ' ',
                    painter.row_style(self, index, item),
                );
            }
            painter.render_row(self, frame, surface, y, index, item);
        }
    }

    /// Where a title or footer of `text` starts in a list `width` wide:
    /// centred on the frame.
    pub fn label_x(width: i32, text: &str) -> i32 {
        let length = text.chars().count() as i32;
        ((width - length).div_euclid(2)).max(1)
    }

    fn render_label(
        &self,
        frame: &Frame,
        surface: &mut dyn Surface,
        y: i32,
        text: &str,
        part: &str,
    ) {
        if text.is_empty() {
            return;
        }
        surface.draw_text(
            ListViewer::label_x(frame.width, text),
            y,
            text,
            self.geometry.part_style(part, &[], &[]),
            None,
        );
    }
}

/// Scroll just far enough to keep `cursor` among the `rows` on show.
/// `scroll` is read untracked because the effect running this assigns it;
/// subscribing to it would be a loop.
pub fn follow_rows(cursor: Reactive<i32>, scroll: Reactive<i32>, rows: Reactive<i32>) {
    let (current, rows) = (cursor.get(), rows.get());
    let offset = scroll.get_untracked();
    if current < offset {
        scroll.set(current);
    } else if rows > 0 && current >= offset + rows {
        scroll.set(current - rows + 1);
    }
}

impl ListViewerEvents for ListViewer {
    /// The user worked the scrollbar: move the cursor where it asked.
    ///
    /// Named by the generator's `on_<id>_<event>` convention.  The bar's
    /// value is the cursor, so this is the whole of it -- the scroll follows.
    async fn on_bar_scroll(
        &mut self,
        _id: WidgetId,
        _tree: &mut Tree,
        event: &ScrollEvent,
    ) -> bool {
        self.cursor.set(event.value);
        true
    }
}

impl Widget for ListViewer {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// The path across the top frame, one row, the summary along the bottom,
    /// a message in place of the rows, and the rule between two columns.
    fn parts(&self) -> &'static [&'static str] {
        &["title", "row", "footer", "error", "divider"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.declare_effects(id, tree);
    }

    /// Enter chooses nothing here, until a list built on this one says.
    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(self.take_key(event) == ListKey::Taken)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        handled(self.take_press(id, tree, event))
    }

    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        // Choosing means nothing in a bare list: Python's `choose()` is False.
        handled(false)
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match event.downcast_ref::<ActivateEvent>() {
                Some(activate)
                    if activate.reaches(self.control().shortcut_match(&activate.letter)) =>
                {
                    self.control().activate(id, tree, &activate.letter).await
                }
                _ => false,
            }
        })
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.paint(frame, surface, &Plain);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ListViewerMarkup::TYPE_NAMES.to_vec()
    }
}
