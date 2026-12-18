//! The handlers behind `button.nml`.
//!
//! This half owns the component: `Button` embeds the generated
//! [`ButtonMarkup`] and dereferences to it, so `button.text` and
//! `button.caption` read as the component's own, the way Python's rebased
//! class inherits them.

use navkit::events::KeyEvent;
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Tree, Widget, WidgetId};

/// The markup half, generated from `button.nml`.  Its own module, as Python's
/// `button_nml.py` is, so the document's `use` lines -- copied into it verbatim
/// -- cannot collide with this file's.
mod button_nml {
    include!("button_nml.rs");
}

pub use button_nml::ButtonMarkup;

/// A pressable box.
pub struct Button {
    pub markup: ButtonMarkup,
    /// Held down for as long as the key that pressed it is being handled.  A
    /// real one will be a signal, which navkit does not have yet.
    pub pressed: Reactive<bool>,
}

impl std::ops::Deref for Button {
    type Target = ButtonMarkup;

    fn deref(&self) -> &ButtonMarkup {
        &self.markup
    }
}

impl Button {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        Button::with_text(tree, "", frame)
    }

    pub fn with_text(tree: &mut Tree, text: &str, frame: Frame) -> WidgetId {
        tree.insert_building(frame, |tree, id, geometry| {
            Button::build(tree, id, geometry, text)
        })
    }

    /// The component, its tree built under `id` but not yet inserted -- what
    /// a component derived from this one starts from.
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry, text: &str) -> Button {
        // The markup half's tree is built by this call, so every id is live
        // from the next line on.
        let markup = ButtonMarkup::build(tree, id, geometry);
        markup.text.set(text.to_string());
        Button {
            markup,
            pressed: Reactive::new(false).named("Button.pressed"),
        }
    }

    pub fn press(&self) {
        self.pressed.update(|pressed| !pressed);
    }
}

impl Widget for Button {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        self.markup.layout(width, height);
    }

    fn on_key(&mut self, _id: WidgetId, _tree: &mut Tree, event: &KeyEvent) -> bool {
        if event.matches(&["enter", "space"]) {
            self.press();
            return true;
        }
        false
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ButtonMarkup::TYPE_NAMES.to_vec()
    }
}
