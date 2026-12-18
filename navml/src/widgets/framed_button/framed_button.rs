//! The handlers behind `framed_button.nml`.
//!
//! What Python inherits from `Button` -- its key handling, its fill -- is
//! reached through the embedded base and called explicitly, the way Python's
//! `super().render()` is.

use navkit::events::{KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

use crate::component::Component;
use crate::widgets::Button;

/// The markup half, generated from `framed_button.nml`, in its own module;
/// see `button.rs`.
mod framed_button_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/framed_button/framed_button_nml.rs"
    ));
}

pub use framed_button_nml::FramedButtonMarkup;

/// A button that draws a frame around itself.
pub struct FramedButton {
    pub markup: FramedButtonMarkup,
}

impl std::ops::Deref for FramedButton {
    type Target = FramedButtonMarkup;

    fn deref(&self) -> &FramedButtonMarkup {
        &self.markup
    }
}

impl FramedButton {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FramedButton::build)
    }

    /// A framed button with its caption already set.
    pub fn with_text(tree: &mut Tree, text: &str, frame: Frame) -> WidgetId {
        let id = FramedButton::insert(tree, frame);
        if let Some(button) = tree.get::<FramedButton>(id) {
            button.text.set(text.to_string());
        }
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FramedButton {
        let base = Button::build(tree, id, geometry);
        FramedButton {
            markup: FramedButtonMarkup::build(tree, id, base),
        }
    }
}

impl Widget for FramedButton {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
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

    /// The component this one is built on: what Python's MRO holds, and why
    /// [`navkit::events::emitted`] finds the base's
    /// [`crate::widgets::button::ClickEvent`] without this one naming it.
    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
        if frame.width >= 2 && frame.height >= 2 {
            let charset = self.geometry.box_charset();
            surface.draw_box(0, 0, frame.width, frame.height, frame.style, charset, None);
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        FramedButtonMarkup::TYPE_NAMES.to_vec()
    }
}
