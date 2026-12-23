//! What OK means in *Goto Address*: an offset, or nothing.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;

#[allow(dead_code)]
mod goto_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/viewer/goto_dialog/goto_dialog_nml.rs"
    ));
}

pub use goto_dialog_nml::GotoDialogMarkup;

/// F5 in a hex viewer: the address to go to.
pub struct GotoDialog {
    pub markup: GotoDialogMarkup,
}

impl std::ops::Deref for GotoDialog {
    type Target = GotoDialogMarkup;

    fn deref(&self) -> &GotoDialogMarkup {
        &self.markup
    }
}

impl GotoDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, GotoDialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> GotoDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = GotoDialogMarkup::build(tree, id, base);
        let value = tree.get::<Field>(markup.address).expect("a Field").value;
        markup
            .base
            .set_accept(move || match parse_address(&value.get()) {
                Some(address) => Answer::of(address),
                None => Answer::CANCEL,
            });
        GotoDialog { markup }
    }
}

impl Widget for GotoDialog {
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
        GotoDialogMarkup::TYPE_NAMES.to_vec()
    }
}

/// The address in `text` as an `i64`, or `None` if it is not hex.
///
/// `None` is also what Cancel says, and DN did nothing about either: a `Val`
/// that failed left the viewer where it was.  A `$` or `0x` in front is
/// allowed, as Python's `removeprefix` allows it.
pub fn parse_address(text: &str) -> Option<i64> {
    let text = text.trim().to_lowercase();
    let text = text.strip_prefix('$').unwrap_or(&text);
    let text = text.strip_prefix("0x").unwrap_or(text);
    if text.is_empty() {
        return None;
    }
    i64::from_str_radix(text, 16).ok()
}
