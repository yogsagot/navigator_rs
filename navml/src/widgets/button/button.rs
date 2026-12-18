//! The handlers behind `button.nml`.
//!
//! This half owns the component: `Button` embeds the generated
//! [`ButtonMarkup`] and dereferences to it, so `button.text` and
//! `button.caption` read as the component's own, the way Python's rebased
//! class inherits them.

use navkit::events::{CustomEvent, EventType, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

use crate::component::Component;

/// The markup half, generated from `button.nml`.  Its own module, as Python's
/// `button_nml.py` is, so the document's `use` lines -- copied into it verbatim
/// -- cannot collide with this file's.
mod button_nml {
    include!(concat!(env!("OUT_DIR"), "/widgets/button/button_nml.rs"));
}

pub use button_nml::ButtonMarkup;

/// The button was pressed, by whichever route.
///
/// Declared here, beside the widget that emits it, rather than in navkit:
/// navkit knows about terminal input and nothing a widget *means*.  The
/// handler name derives from the type -- `ClickEvent` -> `on_click` -- so
/// nothing is registered anywhere.
///
/// Carrying no fields is what lets two routes raise the same event: a mouse
/// press and a keypress are the same click to whoever is listening, and the
/// button is what knows they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClickEvent;

impl CustomEvent for ClickEvent {}

/// A pressable box.
///
/// The worked example of a component with an event of its own: two input
/// routes, one thing they both mean.  Enter and Space arrive as keys and a
/// left press arrives by position, and neither is what a listener cares
/// about -- so both go through [`Button::press`], which emits one
/// [`ClickEvent`].  A document using a Button writes `on_click:` and never
/// learns which route fired.
pub struct Button {
    pub markup: ButtonMarkup,
    /// Whether the button responds at all.  A *state*, so it is reactive
    /// rather than an event -- the division the whole event mechanism rests
    /// on: reactive values carry what a thing *is*, an event carries what
    /// just *happened*.  Declared in this half rather than the markup's
    /// because nothing in `button.nml` reads it.
    pub enabled: Reactive<bool>,
}

impl std::ops::Deref for Button {
    type Target = ButtonMarkup;

    fn deref(&self) -> &ButtonMarkup {
        &self.markup
    }
}

impl Button {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Button::build)
    }

    /// A button with its caption already set.
    pub fn with_text(tree: &mut Tree, text: &str, frame: Frame) -> WidgetId {
        let id = Button::insert(tree, frame);
        if let Some(button) = tree.get::<Button>(id) {
            button.text.set(text.to_string());
        }
        id
    }

    /// The component, its tree built under `id` but not yet inserted -- what
    /// a component derived from this one starts from.  Every component
    /// offers this shape, which is what a markup-only one derived from it
    /// calls.
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Button {
        // The markup half's tree is built by this call, so every id is live
        // from the next line on.
        let markup = ButtonMarkup::build(tree, id, geometry);
        Button {
            markup,
            enabled: Reactive::new(true).named("Button.enabled"),
        }
    }

    /// Emit the click.  False if disabled, or if nothing claimed it.
    pub async fn press(&mut self, id: WidgetId, tree: &mut Tree) -> bool {
        if !self.enabled.get() {
            return false;
        }
        self.emit(id, tree, ClickEvent).await
    }
}

impl Widget for Button {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if event.matches(&["enter", "space"]) {
                return self.press(id, tree).await;
            }
            false
        })
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if event.action == MouseAction::Press && event.button == MouseButton::Left {
                return self.press(id, tree).await;
            }
            false
        })
    }

    /// What this widget emits, read through [`navkit::events::emitted`]: the
    /// public surface navml's generator checks an `on_click:` line against,
    /// and what a reader sees without reading [`Button::press`].
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ClickEvent>()]
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ButtonMarkup::TYPE_NAMES.to_vec()
    }
}
