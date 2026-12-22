//! The list inside *Windows Manager*: DOS Navigator's `TWindowList`.
//!
//! Python's `navml/widgets/window_list/window_list.py`.  A [`ListViewer`]
//! whose items are the windows themselves, so what the cursor is on is the
//! window to act on and no parallel list has to be kept in step.  A row is
//! the window's [`Window::list_name`], as `TWindowList.GetText` asked each
//! window for its `cmGetName` -- no number, no decoration.
//!
//! **The names are read once, when a window enters the list.**  A file
//! manager names itself after its active panel, and which panel is active is
//! a question the focus answers -- and while this list is up the focus is in
//! the dialog.  Asked while painting, every file manager would answer with
//! its left panel.
//!
//! Rust only, as `TreeView` is: an embedder of `ListViewer`, which it
//! `Deref`s to, so markup may set the list's own properties on it.

use std::collections::HashMap;
use std::fmt;

use navkit::events::{CustomEvent, EventType, KeyEvent, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};

use crate::widgets::dialog::list_viewer::{
    Item, ListKey, ListPainter, ListViewer, ListViewerMarkup,
};
use crate::widgets::dialog::tree_view::{ChosenEvent, TreeNode};
use crate::widgets::window::Window;

/// One row: a window, the name it had when it entered the list, and its
/// `closable` cell, which the dialog's Close button follows.
#[derive(Debug, Clone)]
pub struct WindowRow {
    pub window: WidgetId,
    pub name: String,
    pub closable: Reactive<bool>,
}

impl fmt::Display for WindowRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name)
    }
}

/// The windows of a desktop, top first.
pub struct WindowList {
    pub list: ListViewer,
    /// Each window's name, read the first time it was listed.
    names: HashMap<WidgetId, String>,
}

impl std::ops::Deref for WindowList {
    type Target = ListViewer;

    fn deref(&self) -> &ListViewer {
        &self.list
    }
}

impl WindowList {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, WindowList::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> WindowList {
        WindowList {
            list: ListViewer::build(tree, id, geometry),
            names: HashMap::new(),
        }
    }

    /// List `windows`, naming the ones not seen before; a window named
    /// nothing is left out.
    ///
    /// A new list every time, because the reactive layer counts a change
    /// only when the collection is replaced.
    pub fn show(&mut self, tree: &Tree, windows: &[WidgetId]) {
        let mut rows = Vec::new();
        for &window in windows {
            let name = self
                .names
                .entry(window)
                .or_insert_with(|| Window::list_name(tree, window))
                .clone();
            let Some(closable) = tree.find::<Window>(window).map(|on| on.closable) else {
                continue;
            };
            if !name.is_empty() {
                rows.push(Item::new(WindowRow {
                    window,
                    name,
                    closable,
                }));
            }
        }
        self.list.items.set(rows);
    }

    /// The windows listed, top first.
    pub fn windows(&self) -> Vec<WidgetId> {
        self.list.items.with(|items| {
            items
                .iter()
                .filter_map(|item| item.get::<WindowRow>().map(|row| row.window))
                .collect()
        })
    }

    /// The window under the cursor.
    pub fn selected_window(&self) -> Option<WidgetId> {
        self.list
            .selected
            .get_untracked()
            .and_then(|item| item.get::<WindowRow>().map(|row| row.window))
    }

    /// The text of row `index`, as painted.
    pub fn row_text(&self, index: usize) -> Option<String> {
        self.list
            .items
            .with(|items| items.get(index).map(|item| format!(" {item}")))
    }

    /// Enter or a double click: [`ChosenEvent`], the tree's event rather than
    /// one of its own -- a list row was chosen, and that is all it says.  Its
    /// node carries the window as its data.
    async fn choose(&mut self, id: WidgetId, tree: &mut Tree) -> bool {
        let Some(item) = self.list.selected.get_untracked() else {
            return false;
        };
        let Some(row) = item.get::<WindowRow>().cloned() else {
            return false;
        };
        let node = TreeNode::new(&row.name, Vec::new()).with_data(row.window);
        self.emit(id, tree, ChosenEvent { node }).await;
        true
    }
}

impl ListPainter for WindowList {
    fn row_text(&self, _list: &ListViewer, _index: usize, item: &Item) -> String {
        format!(" {item}")
    }
}

impl Widget for WindowList {
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ChosenEvent>()]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.list)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.list)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["WindowList"];
        names.extend(ListViewerMarkup::TYPE_NAMES);
        names
    }

    /// `ListViewer`'s: the size alone.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.list.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.list.mounted(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.list.paint(frame, surface, self);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match self.list.take_key(event) {
                ListKey::Declined => false,
                ListKey::Taken => true,
                ListKey::Choose => self.choose(id, tree).await,
            }
        })
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        navkit::handled(self.list.take_press(id, tree, event))
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match self.list.take_double_click(event) {
                ListKey::Choose => self.choose(id, tree).await,
                _ => false,
            }
        })
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.list.on_custom_event(id, tree, event)
    }
}
