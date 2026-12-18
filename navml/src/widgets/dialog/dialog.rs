//! The handlers behind `dialog.nml`.
//!
//! The worked example of the other direction from [`crate::widgets::button`]:
//! Button declares an event and *emits* it, and Dialog is what has three of
//! them inside it and has to tell which one spoke.  It never asks.  The
//! generated half wires each id'd child to an `on_<id>_<event>` method of
//! [`DialogEvents`], so the question is answered by the time this file runs.
//!
//! All three mechanisms are in here at once, which is the point of the
//! example:
//!
//! * `ok` overrides its generated stub, and claims the click.
//! * `cancel` does not, so its stub declines and the click carries on up to
//!   this component's own `on_custom_event` -- the general handler, still
//!   reached, still free to catch every button the file did not name.  A stub
//!   nobody overrides costs exactly nothing, which is what makes it safe for
//!   the generator to write one for every child without being told.
//! * `info` is routed by an explicit markup line, because [`Dialog::show_info`]
//!   is named for what the dialog *does* rather than for what happened to it.
//!   That method is deliberately not an `on_*`: the prefix means it answers to
//!   an event's handler name, and this one was found by one line of markup.

use navkit::events::CustomEvent;
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::component::Component;
use crate::widgets::button::ClickEvent;

/// The markup half, generated from `dialog.nml`, in its own module; see
/// `button.rs`.
mod dialog_nml {
    include!(concat!(env!("OUT_DIR"), "/widgets/dialog/dialog_nml.rs"));
}

pub use dialog_nml::{DialogEvents, DialogMarkup};

/// A prompt with an OK, a Cancel and a Help button.
pub struct Dialog {
    pub markup: DialogMarkup,
    /// `Some(true)` once OK was clicked, `Some(false)` once the dialog was
    /// dismissed, `None` while it is still up.  A *state*, so reactive -- the
    /// division the whole event mechanism rests on.
    pub result: Reactive<Option<bool>>,
}

impl std::ops::Deref for Dialog {
    type Target = DialogMarkup;

    fn deref(&self) -> &DialogMarkup {
        &self.markup
    }
}

impl Dialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Dialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Dialog {
        Dialog {
            markup: DialogMarkup::build(tree, id, geometry),
            result: Reactive::new(None).named("Dialog.result"),
        }
    }

    /// Reached from `dialog.nml`'s one `on_click:` line.
    ///
    /// A markup handler is one line and always consumes, so everything the
    /// line cannot say lives here.  It returns nothing: the generated handler
    /// supplies the `true` on its own.
    pub async fn show_info(&mut self, _event: &ClickEvent) {
        self.prompt.set("OK accepts, Cancel dismisses.".to_string());
    }
}

impl DialogEvents for Dialog {
    /// `ok` was clicked.
    ///
    /// Which button that was is not a question this method asks: the name it
    /// is called by is the answer, composed by the generator from the `id:`
    /// line and the handler name navkit derives from the event type.
    async fn on_ok_click(&mut self, _id: WidgetId, _tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.result.set(Some(true));
        true
    }
}

impl Widget for Dialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// Any click inside the dialog that nothing more specific claimed -- its
    /// `on_click`.
    ///
    /// Which is `cancel`, whose generated stub declined, and would be any
    /// button a later revision of the markup adds without a handler.  The
    /// specific hook does not take the general one away; it sits in front of
    /// it, the same order [`navkit::Tree::emit`] already walks in.
    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.downcast_ref::<ClickEvent>().is_none() {
            return handled(false);
        }
        self.result.set(Some(false));
        handled(true)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
        if frame.width >= 2 && frame.height >= 2 {
            let charset = self.geometry.box_charset();
            surface.draw_box(0, 0, frame.width, frame.height, frame.style, charset, None);
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        DialogMarkup::TYPE_NAMES.to_vec()
    }
}
