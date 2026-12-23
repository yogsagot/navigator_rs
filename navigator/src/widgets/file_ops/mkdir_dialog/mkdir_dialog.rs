//! What OK means here, which is the whole of this file.
//!
//! What OK means is the one thing a derived dialog usually has to say:
//! everything else -- the frame, the modality, Tab, Enter, Escape, the
//! `Alt+letter` walk, the answer coming back out of [`Dialog::execute`] -- is
//! `Dialog`'s already.  Python overrides `accept()`; a Rust base cannot call
//! a method its embedder defines, so `build` hands the dialog a closure
//! ([`Dialog::set_accept`]) and every other `Widget` method is the base's.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;

#[allow(dead_code)]
mod mkdir_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/mkdir_dialog/mkdir_dialog_nml.rs"
    ));
}

pub use mkdir_dialog_nml::MkdirDialogMarkup;

/// F7: make a directory in the active panel.
pub struct MkdirDialog {
    pub markup: MkdirDialogMarkup,
}

impl std::ops::Deref for MkdirDialog {
    type Target = MkdirDialogMarkup;

    fn deref(&self) -> &MkdirDialogMarkup {
        &self.markup
    }
}

impl MkdirDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, MkdirDialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> MkdirDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = MkdirDialogMarkup::build(tree, id, base);
        // The name to create, or a cancel if the field is empty -- because
        // that is what Cancel answers, and a caller should not have to tell
        // an empty OK from a cancel in order to do nothing about either.
        let value = tree.get::<Field>(markup.entry).expect("a Field").value;
        markup.base.set_accept(move || {
            let name = value.get().trim().to_string();
            if name.is_empty() {
                Answer::CANCEL
            } else {
                Answer::of(name)
            }
        });
        MkdirDialog { markup }
    }
}

impl Widget for MkdirDialog {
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
        MkdirDialogMarkup::TYPE_NAMES.to_vec()
    }
}
