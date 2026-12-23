//! A column of independent on/off boxes.
//!
//! Rust alone, as in Python, and that is the rule rather than a preference:
//! **markup declares and places**, and this component does neither.  Every
//! property it has -- `items`, `value`, `sel` -- is `Cluster`'s, every item
//! it shows is painted rather than placed, and a document holding nothing but
//! a head would be a file that says only what its type already says.
//! `CheckBoxes` and `RadioButtons` are therefore the two components that
//! *lost* their markup half by being finished.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

use navkit::reactive::Reactive;

use crate::widgets::dialog::cluster::{Cluster, ClusterKind, TriState};
use crate::widgets::dialog::control::parse_shortcut;

/// A column of independent on/off boxes.
///
/// `value` is a bit per item -- Turbo Vision keeps a Word in `TCheckBoxes`
/// and this is the same thing, which is what makes a value saved by the
/// original readable here.
pub struct CheckBoxes {
    pub base: Cluster,
    /// The bits shown `[?]`: neither on nor off, *leave it as it is*.
    /// Turbo Vision's `TMultiCheckBoxes` idea, for one dialog over several
    /// things that disagree -- File Attributes over files whose modes differ.
    /// A bit in here is off in `value` as well, so a caller that knows
    /// nothing of the third state reads it as off and is no worse for it.
    pub mixed: Reactive<i64>,
    /// The bits that may come back to `[?]` once moved off it.  A press
    /// cycles such a bit `?` -> `X` -> blank -> `?`; every other bit stays
    /// two-state, which is what a box with no `mixed` start wants.
    pub tristate: Reactive<i64>,
}

impl std::ops::Deref for CheckBoxes {
    type Target = Cluster;

    fn deref(&self) -> &Cluster {
        &self.base
    }
}

/// What a bit per item means.
pub const CHECK_BOXES: ClusterKind = ClusterKind {
    mark_offset: 0,
    brackets: ['[', ']'],
    chosen: |value, index| index < 63 && value & (1 << index) != 0,
    toggle: |value, index| {
        if index < 63 {
            value ^ (1 << index)
        } else {
            value
        }
    },
};

impl CheckBoxes {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, CheckBoxes::build)
    }

    /// The third mark.  ASCII, as the brackets are, so every glyph tier has
    /// it.
    pub const MIXED_MARK: char = '?';

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> CheckBoxes {
        let mut base = Cluster::build_kind(tree, id, geometry, CHECK_BOXES);
        let mixed = Reactive::new(0).named("CheckBoxes.mixed");
        let tristate = Reactive::new(0).named("CheckBoxes.tristate");
        base.tri_state = Some(TriState {
            mixed,
            tristate,
            mark: CheckBoxes::MIXED_MARK,
        });
        CheckBoxes {
            base,
            mixed,
            tristate,
        }
    }

    /// The captions that are ticked, without their `~A~` marks.
    ///
    /// A caller asking which boxes are on wants the words, not the markup:
    /// the tilde is a rendering instruction and stops being one the moment
    /// it leaves the widget.
    pub fn checked(&self) -> Vec<String> {
        self.items
            .get()
            .iter()
            .enumerate()
            .filter(|(index, _)| self.chosen(*index))
            .map(|(_, item)| parse_shortcut(item).0)
            .collect()
    }
}

impl Widget for CheckBoxes {
    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.base.on_key(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.base.on_mouse_click(id, tree, event)
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.base.render(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["CheckBoxes", "Cluster", "Control"]
    }
}
