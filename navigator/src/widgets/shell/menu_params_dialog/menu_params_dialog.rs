//! What OK means in *Menu Parameters*: the line typed, empty or not.
//!
//! Python overrides `accept()` and takes the caption and the line's text as
//! constructor arguments; here `build` hands the dialog a closure
//! ([`Dialog::set_accept`]), [`MenuParamsDialog::insert_with`] sets the two,
//! and every other `Widget` method is the base's.  The caption's link to the
//! field's line is set here, since markup cannot reach a child's child.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::label::Label;

#[allow(dead_code)]
mod menu_params_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/shell/menu_params_dialog/menu_params_dialog_nml.rs"
    ));
}

pub use menu_params_dialog_nml::MenuParamsDialogMarkup;

/// The words a user menu item's `%3` .. `%9` take.
pub struct MenuParamsDialog {
    pub markup: MenuParamsDialogMarkup,
}

impl std::ops::Deref for MenuParamsDialog {
    type Target = MenuParamsDialogMarkup;

    fn deref(&self) -> &MenuParamsDialogMarkup {
        &self.markup
    }
}

impl MenuParamsDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, MenuParamsDialog::build)
    }

    /// The dialog with `caption` over its line (DN's own when empty) and
    /// `default` on it.
    pub fn insert_with(tree: &mut Tree, frame: Frame, caption: &str, default: &str) -> WidgetId {
        let id = MenuParamsDialog::insert(tree, frame);
        let dialog = tree
            .get::<MenuParamsDialog>(id)
            .expect("a MenuParamsDialog");
        if !caption.is_empty() {
            dialog.caption.set(caption.to_string());
        }
        tree.get::<Field>(dialog.entry)
            .expect("a Field")
            .value
            .set(default.to_string());
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> MenuParamsDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = MenuParamsDialogMarkup::build(tree, id, base);
        let field = tree.get::<Field>(markup.entry).expect("a Field");
        let (value, entry) = (field.value, field.entry);
        tree.get::<Label>(markup.caption_label)
            .expect("a Label")
            .link
            .set(Some(entry));
        // The line as typed: an empty one is still an OK, and runs the item.
        markup.base.set_accept(move || Answer::of(value.get()));
        MenuParamsDialog { markup }
    }
}

impl Widget for MenuParamsDialog {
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
        MenuParamsDialogMarkup::TYPE_NAMES.to_vec()
    }
}
