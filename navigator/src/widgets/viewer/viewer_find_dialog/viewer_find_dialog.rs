//! What OK means in *Find*: a [`ViewSearch`], or nothing.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::label::Label;
use navml::widgets::dialog::radio_buttons::RadioButtons;

use crate::viewer::ViewSearch;

#[allow(dead_code)]
mod viewer_find_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/viewer/viewer_find_dialog/viewer_find_dialog_nml.rs"
    ));
}

pub use viewer_find_dialog_nml::ViewerFindDialogMarkup;

/// F7 in a viewer: what to look for, and how.
pub struct ViewerFindDialog {
    pub markup: ViewerFindDialogMarkup,
}

impl std::ops::Deref for ViewerFindDialog {
    type Target = ViewerFindDialogMarkup;

    fn deref(&self) -> &ViewerFindDialogMarkup {
        &self.markup
    }
}

impl ViewerFindDialog {
    /// Opened empty.  Every component offers one; the viewer opens the
    /// dialog on the last search.
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        ViewerFindDialog::insert_with(tree, frame, None)
    }

    /// Opened on `last`, text and switches, as DN opened the dialog on the
    /// last search.
    pub fn insert_with(tree: &mut Tree, frame: Frame, last: Option<&ViewSearch>) -> WidgetId {
        let id = tree.insert_building(frame, ViewerFindDialog::build);
        if let Some(last) = last {
            let dialog = tree
                .get::<ViewerFindDialog>(id)
                .expect("a ViewerFindDialog");
            let (what, options, direction) = (dialog.what, dialog.options, dialog.direction);
            tree.get::<Field>(what)
                .expect("a Field")
                .value
                .set(last.what.clone());
            tree.find::<CheckBoxes>(options)
                .expect("CheckBoxes")
                .value
                .set(i64::from(last.case) | i64::from(last.words) << 1);
            tree.find::<RadioButtons>(direction)
                .expect("RadioButtons")
                .value
                .set(i64::from(last.backward));
        }
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> ViewerFindDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = ViewerFindDialogMarkup::build(tree, id, base);
        let field = tree.get::<Field>(markup.what).expect("a Field");
        let (value, entry) = (field.value, field.entry);
        tree.get::<Label>(markup.what_caption)
            .expect("a Label")
            .link
            .set(Some(entry));
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        let direction = tree
            .find::<RadioButtons>(markup.direction)
            .expect("RadioButtons")
            .value;
        // The search, or a cancel for an empty line -- which is what Cancel
        // says.
        markup.base.set_accept(move || {
            let what = value.get();
            if what.is_empty() {
                return Answer::CANCEL;
            }
            let options = options.get();
            Answer::of(ViewSearch {
                what,
                case: options & 1 != 0,
                words: options & 2 != 0,
                backward: direction.get() == 1,
            })
        });
        ViewerFindDialog { markup }
    }
}

impl Widget for ViewerFindDialog {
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
        ViewerFindDialogMarkup::TYPE_NAMES.to_vec()
    }
}
