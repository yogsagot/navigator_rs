//! The handlers behind `label.nml`.
//!
//! Nothing but the painting.  `label.nml` declares the two properties and this
//! file reads them, which is the division the file layout is for -- and the
//! markup half of this component has no children at all: a document is a good
//! place to say *what a widget has* even when it places nothing.

use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Tree, Widget, WidgetId};

use crate::component::Component;

/// The markup half, generated from `label.nml`, in its own module; see
/// `button.rs`.
mod label_nml {
    include!(concat!(env!("OUT_DIR"), "/widgets/label/label_nml.rs"));
}

pub use label_nml::LabelMarkup;

/// A line of text.
pub struct Label {
    pub markup: LabelMarkup,
}

impl std::ops::Deref for Label {
    type Target = LabelMarkup;

    fn deref(&self) -> &LabelMarkup {
        &self.markup
    }
}

impl Label {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Label::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Label {
        Label {
            markup: LabelMarkup::build(tree, id, geometry),
        }
    }
}

impl Widget for Label {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let text: String = self
            .text
            .get()
            .chars()
            .take(frame.width.max(0) as usize)
            .collect();
        let length = text.chars().count() as i32;
        let x = match self.align.get().as_str() {
            "right" => (frame.width - length).max(0),
            "center" => ((frame.width - length) / 2).max(0),
            _ => 0,
        };
        surface.draw_text(x, 0, &text, frame.style, None);
    }

    fn type_names(&self) -> Vec<&'static str> {
        LabelMarkup::TYPE_NAMES.to_vec()
    }
}
