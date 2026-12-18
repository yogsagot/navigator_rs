//! The handlers behind `framed_button.nml`.
//!
//! What Python inherits from `Button` -- its key handling, its fill -- is
//! reached through the embedded base and called explicitly, the way Python's
//! `super().render()` is.

use navkit::events::KeyEvent;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Tree, Widget, WidgetId};

use crate::widgets::Button;

/// The markup half, generated from `framed_button.nml`, in its own module;
/// see `button.rs`.
mod framed_button_nml {
    include!("framed_button_nml.rs");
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
        FramedButton::with_text(tree, "", frame)
    }

    pub fn with_text(tree: &mut Tree, text: &str, frame: Frame) -> WidgetId {
        tree.insert_building(frame, |tree, id, geometry| {
            FramedButton::build(tree, id, geometry, text)
        })
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry, text: &str) -> FramedButton {
        let base = Button::build(tree, id, geometry, text);
        FramedButton {
            markup: FramedButtonMarkup::build(tree, id, base),
        }
    }
}

impl Widget for FramedButton {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        self.markup.layout(width, height);
    }

    fn on_key(&mut self, id: WidgetId, tree: &mut Tree, event: &KeyEvent) -> bool {
        self.markup.base.on_key(id, tree, event)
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
