//! The handlers behind `label.nml`.
//!
//! A label is the one control that never takes the keyboard and still wants a
//! shortcut: pressing its letter focuses something *else*.  That is what its
//! own `activate` is for, and it is why `accepts_focus` is a fact about the
//! kind of control rather than about one of them -- no label ever changes its
//! mind about it.
//!
//! `selected` is bound rather than a flag anybody sets, so `Label:selected` in
//! a sheet lights the caption whenever its control holds the focus, with
//! nothing keeping the two in step by hand.

use navkit::events::{CustomEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

use crate::component::Component;
use crate::widgets::dialog::control::{ActivateEvent, Control, parse_shortcut};
use crate::widgets::dialog::static_text::draw_caption;

/// The markup half, generated from `label.nml`, in its own module; see
/// `button.rs`.
mod label_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/label/label_nml.rs"
    ));
}

pub use label_nml::LabelMarkup;

/// A caption that belongs to the control beside it.
pub struct Label {
    pub markup: LabelMarkup,
    /// Whether the control this caption names holds the keyboard.  Bound,
    /// and registered as the `selected` state, so `Label:selected` is a
    /// stylesheet state for free -- the same trick `:focused` plays, and for
    /// the same reason.  Python's is a computed; a state is a `Reactive`
    /// here, so this one is bound, and a bound cell is not written.
    pub selected: Reactive<bool>,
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

    /// A caption is never in the tab order: Turbo Vision's `TLabel` is not
    /// selectable either, and a Tab stop on a piece of text that cannot do
    /// anything is a stop the user has to press past.
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Label {
        let base = Control::build_accepting(tree, id, geometry, false);
        let markup = LabelMarkup::build(tree, id, base);
        let text = markup.text;
        markup.base.shortcut_text.bind(move || text.get());
        let (link, focus) = (markup.link, tree.focus_cell());
        let selected = Reactive::new(false).named("Label.selected");
        selected.bind(move || link.get().is_some() && link.get() == focus.get());
        geometry.add_state("selected", selected);
        Label { markup, selected }
    }

    /// Do to the linked control what its own shortcut would.
    ///
    /// Delegating rather than merely focusing, because `~N~ame` beside a
    /// field has to mean the same thing as `~N~` on the field itself --
    /// which for an `InputLine` includes selecting what is already there, so
    /// that typing replaces it.  A link that is not a control (nothing took
    /// the [`ActivateEvent`] up) is simply focused.
    pub async fn activate(&self, tree: &mut Tree, letter: &str) -> bool {
        let Some(link) = self.link.get() else {
            return false;
        };
        let activate = ActivateEvent::new(letter);
        let claimed = tree.deliver(link, &activate).await;
        if activate.was_answered() {
            return claimed;
        }
        tree.focus(link)
    }
}

impl Widget for Label {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// The marked letter.  `[40] Label shortcut` in the original.
    fn parts(&self) -> &'static [&'static str] {
        &["shortcut"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    /// The shortcut, asked by a window: a label answers to its own letter
    /// by handing it on.
    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match event.downcast_ref::<ActivateEvent>() {
                Some(activate)
                    if activate.reaches(self.markup.base.shortcut_match(&activate.letter)) =>
                {
                    self.activate(tree, &activate.letter).await
                }
                _ => false,
            }
        })
    }

    /// A click on a caption means its control, which is what a user means.
    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if event.action == MouseAction::Press
                && event.button == MouseButton::Left
                && !self.geometry.inert.get()
            {
                return self.activate(tree, "").await;
            }
            false
        })
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let text = self.text.get();
        let length = parse_shortcut(&text).0.chars().count() as i32;
        let x = match self.align.get().as_str() {
            "right" => (frame.width - length).max(0),
            "center" => ((frame.width - length) / 2).max(0),
            _ => 0,
        };
        let shortcut = self.markup.base.geometry.part_style("shortcut", &[], &[]);
        draw_caption(
            surface,
            x,
            0,
            &text,
            frame.style,
            shortcut,
            Some(frame.width - x),
        );
    }

    fn type_names(&self) -> Vec<&'static str> {
        LabelMarkup::TYPE_NAMES.to_vec()
    }
}
