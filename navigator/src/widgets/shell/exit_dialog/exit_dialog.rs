//! What *Yes* means in the exit question: quit, and perhaps never ask again.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::{Answer, Dialog};

#[allow(dead_code)]
mod exit_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/shell/exit_dialog/exit_dialog_nml.rs"
    ));
}

pub use exit_dialog_nml::ExitDialogMarkup;

/// The *Don't ask again* box's bit.
pub const DONT_ASK: i64 = 0x01;

/// What *Yes* answers: Python's `{"ask_again": bool}`.  *No* answers
/// `false`, Esc nothing, as `Dialog`'s `yes-no` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitAnswer {
    pub ask_again: bool,
}

/// Alt+X's question.
pub struct ExitDialog {
    pub markup: ExitDialogMarkup,
}

impl std::ops::Deref for ExitDialog {
    type Target = ExitDialogMarkup;

    fn deref(&self) -> &ExitDialogMarkup {
        &self.markup
    }
}

impl ExitDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, ExitDialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> ExitDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = ExitDialogMarkup::build(tree, id, base);
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        markup.base.set_accept(move || {
            Answer::of(ExitAnswer {
                ask_again: options.get() & DONT_ASK == 0,
            })
        });
        ExitDialog { markup }
    }
}

impl Widget for ExitDialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    /// *Yes* first, as the message box's focus was, and the box after the
    /// buttons.
    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        let mut order: Vec<WidgetId> = self
            .markup
            .base
            .focus_order(order)
            .into_iter()
            .filter(|&id| id != self.options)
            .collect();
        order.push(self.options);
        order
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
        ExitDialogMarkup::TYPE_NAMES.to_vec()
    }
}
