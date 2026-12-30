//! What OK means in *Compare directories*: a [`CompareRequest`].

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::radio_buttons::RadioButtons;

use crate::dircompare::CompareRequest;

#[allow(dead_code)]
mod compare_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/compare_dialog/compare_dialog_nml.rs"
    ));
}

pub use compare_dialog_nml::CompareDialogMarkup;

/// Panel > Compare directories: what to compare, and what to do with what
/// differs.
pub struct CompareDialog {
    pub markup: CompareDialogMarkup,
}

impl std::ops::Deref for CompareDialog {
    type Target = CompareDialogMarkup;

    fn deref(&self) -> &CompareDialogMarkup {
        &self.markup
    }
}

impl CompareDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, CompareDialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> CompareDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = CompareDialogMarkup::build(tree, id, base);
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        let mode = tree
            .find::<RadioButtons>(markup.mode)
            .expect("RadioButtons")
            .value;
        markup
            .base
            .set_accept(move || Answer::of(CompareDialog::request(options.get(), mode.get())));
        CompareDialog { markup }
    }

    /// What the boxes say: the options' bits in their order, *Select* first.
    pub fn request(options: i64, mode: i64) -> CompareRequest {
        CompareRequest {
            size: options & 1 != 0,
            time: options & 2 != 0,
            attributes: options & 4 != 0,
            contents: options & 8 != 0,
            select: mode == 0,
        }
    }
}

impl Widget for CompareDialog {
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
        CompareDialogMarkup::TYPE_NAMES.to_vec()
    }
}
