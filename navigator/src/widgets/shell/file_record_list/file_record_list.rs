//! The list inside *File View History* and *File Edit History*: DN's
//! `TTHistList`.
//!
//! A [`ListViewer`] over a history model's records, newest first.  A row is
//! the record's flag and its path, the flag painted `■` for a pinned record
//! as `TTHistList.GetText` painted it.  The keys are `TTHistList.HandleEvent`'s:
//!
//! * **Space** (and Insert) pins or unpins the record under the cursor:
//!   `SelectItem` flipping the `'+'`.
//! * **Delete** forgets it, unless it is pinned -- DN beeped, here nothing
//!   happens.
//! * **Shift+Up / Shift+Down** move it a row, trading places with its
//!   neighbour.
//! * **Left / Right** jump to the previous or next pinned record.
//! * **Enter** and a double click open it -- the dialog's default *Open*.
//!
//! Every change goes to the table at once, and the rows are read back from it.
//!
//! Python's list holds the model class it reads (`ViewRecord` or
//! `EditRecord`); a Rust type is no value, so it holds a [`HistoryKind`],
//! which answers for the model.  Rust only, as `WindowList` is: an embedder
//! of `ListViewer`, which it `Deref`s to, so markup may set the list's own
//! properties on it.

use std::fmt;

use navkit::events::{CustomEvent, EventType, KeyEvent, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::widgets::dialog::list_viewer::{
    Item, ListKey, ListPainter, ListViewer, ListViewerMarkup,
};
use navml::widgets::dialog::tree_view::{ChosenEvent, TreeNode};

use navkit::database::Model;

use crate::file_history::recorded;
use crate::models::edit_record::EditRecord;
use crate::models::file_record::FileRecord;
use crate::models::view_record::ViewRecord;

/// Which history: the model the rows come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryKind {
    /// *File View History*, `ViewRecord`.
    View,
    /// *File Edit History*, `EditRecord`.
    Edit,
}

impl HistoryKind {
    /// Every record, newest first.
    pub fn rows(self) -> Vec<RecordRow> {
        fn rows_of<R: FileRecord>() -> Vec<RecordRow> {
            recorded(R::ordered())
                .into_iter()
                .map(|record| RecordRow {
                    path: record.path().to_string(),
                    pinned: record.pinned(),
                })
                .collect()
        }
        match self {
            HistoryKind::View => rows_of::<ViewRecord>(),
            HistoryKind::Edit => rows_of::<EditRecord>(),
        }
    }

    /// How many records there are.
    pub fn count(self) -> usize {
        recorded(match self {
            HistoryKind::View => <ViewRecord as Model>::count(&[]),
            HistoryKind::Edit => <EditRecord as Model>::count(&[]),
        })
    }

    pub fn toggle_pin(self, path: &str) {
        recorded(match self {
            HistoryKind::View => ViewRecord::toggle_pin(path),
            HistoryKind::Edit => EditRecord::toggle_pin(path),
        });
    }

    /// Forget `path`'s record, unless it is pinned.  Whether it went.
    pub fn forget(self, path: &str) -> bool {
        recorded(match self {
            HistoryKind::View => ViewRecord::forget(path),
            HistoryKind::Edit => EditRecord::forget(path),
        })
    }

    pub fn swap(self, first: &str, second: &str) {
        recorded(match self {
            HistoryKind::View => ViewRecord::swap(first, second),
            HistoryKind::Edit => EditRecord::swap(first, second),
        });
    }
}

/// One row: a record's path and its flag, as read from the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRow {
    pub path: String,
    pub pinned: bool,
}

impl fmt::Display for RecordRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.path)
    }
}

/// The records of one history model, newest first.
pub struct FileRecordList {
    pub list: ListViewer,
    /// The history the rows come from; none lists nothing.
    pub kind: Option<HistoryKind>,
}

impl std::ops::Deref for FileRecordList {
    type Target = ListViewer;

    fn deref(&self) -> &ListViewer {
        &self.list
    }
}

impl FileRecordList {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FileRecordList::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FileRecordList {
        FileRecordList {
            list: ListViewer::build(tree, id, geometry),
            kind: None,
        }
    }

    /// List `kind`'s records.
    pub fn show(&mut self, kind: HistoryKind) {
        self.kind = Some(kind);
        self.refresh();
    }

    /// Read the records again; a new list, so the change counts.
    pub fn refresh(&self) {
        let rows = self.kind.map(HistoryKind::rows).unwrap_or_default();
        self.list
            .items
            .set(rows.into_iter().map(Item::new).collect());
    }

    /// The rows listed, newest first.
    pub fn rows(&self) -> Vec<RecordRow> {
        self.list.items.with(|items| {
            items
                .iter()
                .filter_map(|item| item.get::<RecordRow>().cloned())
                .collect()
        })
    }

    /// The record under the cursor.
    pub fn selected_row(&self) -> Option<RecordRow> {
        self.list
            .selected
            .get_untracked()
            .and_then(|item| item.get::<RecordRow>().cloned())
    }

    /// The text of a row, as painted: the flag, then the path.
    pub fn row_text_of(&self, row: &RecordRow) -> String {
        let mark = match (row.pinned, self.list.geometry.glyphs() >= GLYPHS_UNICODE) {
            (false, _) => ' ',
            (true, true) => '■',
            (true, false) => '+',
        };
        format!("{mark}{}", row.path)
    }

    // -- TTHistList's keys ----------------------------------------------------

    pub fn toggle_pin(&self) {
        if let (Some(kind), Some(row)) = (self.kind, self.selected_row()) {
            kind.toggle_pin(&row.path);
            self.refresh();
        }
    }

    /// Forget the record under the cursor; a pinned one stays.  Whether it
    /// went.
    pub fn delete_selected(&self) -> bool {
        let (Some(kind), Some(row)) = (self.kind, self.selected_row()) else {
            return false;
        };
        if !kind.forget(&row.path) {
            return false;
        }
        self.refresh();
        true
    }

    /// Trade the record under the cursor with the one `delta` rows away.
    pub fn move_selected(&self, delta: i32) {
        let other = self.list.cursor.get_untracked() + delta;
        let rows = self.rows();
        let (Some(kind), Some(row)) = (self.kind, self.selected_row()) else {
            return;
        };
        if !(0..rows.len() as i32).contains(&other) {
            return;
        }
        kind.swap(&row.path, &rows[other as usize].path);
        self.refresh();
        self.list.cursor.set(other);
    }

    /// `ScanMarked`: the nearest pinned record that way, if there is one.
    pub fn jump_pinned(&self, step: i32) {
        let rows = self.rows();
        let mut index = self.list.cursor.get_untracked() + step;
        while (0..rows.len() as i32).contains(&index) {
            if rows[index as usize].pinned {
                self.list.cursor.set(index);
                return;
            }
            index += step;
        }
    }

    /// Enter or a double click: [`ChosenEvent`], its node carrying the
    /// record's path as its data.
    async fn choose(&mut self, id: WidgetId, tree: &mut Tree) -> bool {
        let Some(row) = self.selected_row() else {
            return false;
        };
        let node = TreeNode::new(&row.path, Vec::new()).with_data(row.path.clone());
        self.emit(id, tree, ChosenEvent { node }).await;
        true
    }
}

impl ListPainter for FileRecordList {
    fn row_text(&self, _list: &ListViewer, _index: usize, item: &Item) -> String {
        match item.get::<RecordRow>() {
            Some(row) => self.row_text_of(row),
            None => item.to_string(),
        }
    }
}

impl Widget for FileRecordList {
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
        let mut names = vec!["FileRecordList"];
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
            if self.list.geometry.inert.get_untracked() {
                return false;
            }
            if event.matches(&["space", "insert"]) {
                self.toggle_pin();
            } else if event.matches(&["delete"]) {
                self.delete_selected();
            } else if event.matches(&["shift+up"]) {
                self.move_selected(-1);
            } else if event.matches(&["shift+down"]) {
                self.move_selected(1);
            } else if event.matches(&["left"]) {
                self.jump_pinned(-1);
            } else if event.matches(&["right"]) {
                self.jump_pinned(1);
            } else {
                return match self.list.take_key(event) {
                    ListKey::Declined => false,
                    ListKey::Taken => true,
                    ListKey::Choose => self.choose(id, tree).await,
                };
            }
            true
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
