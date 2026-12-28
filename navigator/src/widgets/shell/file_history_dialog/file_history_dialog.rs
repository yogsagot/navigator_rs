//! The handlers behind `file_history_dialog.nml`: what the buttons do.
//!
//! `ViewHistoryMenu`/`EditHistoryMenu` ran the dialog and opened the record
//! under the cursor on `cmOK`.  Here the answer is that record's path (an
//! [`Answer::of`] a `String`), and the caller opens it.  *Delete record*
//! stays in the dialog, as its `cmYes` broadcast did; the last record going
//! ends it, since an empty history was never shown at all.  Cancel needs no
//! handler: `Dialog`'s `on_custom_event` dismisses for any button nobody
//! claimed.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::tree_view::ChosenEvent;

use crate::widgets::shell::file_record_list::{FileRecordList, HistoryKind, RecordRow};

#[allow(dead_code)]
mod file_history_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/shell/file_history_dialog/file_history_dialog_nml.rs"
    ));
}

pub use file_history_dialog_nml::{FileHistoryDialogEvents, FileHistoryDialogMarkup};

/// The records of one history, newest first.
pub struct FileHistoryDialog {
    pub markup: FileHistoryDialogMarkup,
}

impl std::ops::Deref for FileHistoryDialog {
    type Target = FileHistoryDialogMarkup;

    fn deref(&self) -> &FileHistoryDialogMarkup {
        &self.markup
    }
}

impl FileHistoryDialog {
    /// Listing nothing: Python's `FileHistoryDialog()`.
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FileHistoryDialog::build)
    }

    /// `kind`'s records, under `title`: Python's
    /// `FileHistoryDialog(model, title=..)`.
    pub fn insert_for(tree: &mut Tree, frame: Frame, kind: HistoryKind, title: &str) -> WidgetId {
        let id = FileHistoryDialog::insert(tree, frame);
        let dialog = tree
            .get::<FileHistoryDialog>(id)
            .expect("a FileHistoryDialog");
        dialog.markup.base.modal().title.set(title.to_string());
        let records = dialog.records;
        if let Some(list) = tree.get_mut::<FileRecordList>(records) {
            list.show(kind);
        }
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FileHistoryDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = FileHistoryDialogMarkup::build(tree, id, base);
        // Dialog's bottom row and message are not in this layout.
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let selected = tree
            .get::<FileRecordList>(markup.records)
            .expect("a FileRecordList")
            .selected;
        // The path of the record under the cursor.
        markup.base.set_accept(move || {
            match selected
                .get()
                .and_then(|item| item.get::<RecordRow>().map(|row| row.path.clone()))
            {
                Some(path) => Answer::of(path),
                None => Answer::CANCEL,
            }
        });
        FileHistoryDialog { markup }
    }

    /// This dialog's own buttons, which the tab order puts after the list.
    ///
    /// No `focus_order` of its own: `Dialog` moves its hidden row last, and
    /// these are built after the list, so they already follow it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn buttons_row(&self) -> [WidgetId; 3] {
        [self.pick, self.drop, self.abandon]
    }

    /// The path of the record under the cursor.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn accept(&self) -> Option<String> {
        self.markup.base.accept().get::<String>().cloned()
    }

    fn close_with_accept(&mut self, id: WidgetId, tree: &mut Tree) {
        let answer = self.markup.base.accept();
        self.markup.base.close(id, tree, answer);
    }
}

impl FileHistoryDialogEvents for FileHistoryDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.close_with_accept(id, tree);
        true
    }

    /// Enter in the list is Open.
    async fn on_records_chosen(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ChosenEvent,
    ) -> bool {
        self.close_with_accept(id, tree);
        true
    }

    async fn on_drop_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        let records = self.records;
        let is_empty = match tree.get::<FileRecordList>(records) {
            Some(list) => {
                list.delete_selected();
                list.items.with(Vec::is_empty)
            }
            None => true,
        };
        if is_empty {
            self.markup.base.close(id, tree, Answer::CANCEL);
            return true;
        }
        tree.focus(records);
        true
    }
}

impl Widget for FileHistoryDialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        self.markup.base.focus_order(order)
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.unmounting(id, tree);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_mouse_click(id, tree, event)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_double_click(id, tree, event)
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        FileHistoryDialogMarkup::TYPE_NAMES.to_vec()
    }
}
