//! What OK answers: the label, empty for none.
//!
//! Python overrides `accept()`; as in `BookmarkLabelDialog`, `build` hands the dialog
//! a closure ([`Dialog::set_accept`]) and every other `Widget` method is the
//! base's.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;

#[allow(dead_code)]
mod bookmark_label_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/bookmark_label_dialog/bookmark_label_dialog_nml.rs"
    ));
}

pub use bookmark_label_dialog_nml::BookmarkLabelDialogMarkup;

/// F2 in the bookmarks box: name a bookmark.
pub struct BookmarkLabelDialog {
    pub markup: BookmarkLabelDialogMarkup,
}

impl std::ops::Deref for BookmarkLabelDialog {
    type Target = BookmarkLabelDialogMarkup;

    fn deref(&self) -> &BookmarkLabelDialogMarkup {
        &self.markup
    }
}

impl BookmarkLabelDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, BookmarkLabelDialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> BookmarkLabelDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = BookmarkLabelDialogMarkup::build(tree, id, base);
        // The label, stripped -- `""` takes it away, where Cancel answers
        // none.
        let value = tree.get::<Field>(markup.entry).expect("a Field").value;
        markup
            .base
            .set_accept(move || Answer::of(value.get().trim().to_string()));
        BookmarkLabelDialog { markup }
    }
}

impl Widget for BookmarkLabelDialog {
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
        BookmarkLabelDialogMarkup::TYPE_NAMES.to_vec()
    }
}
