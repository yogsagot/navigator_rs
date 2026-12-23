//! A column of choices, of which exactly one is taken.
//!
//! Rust alone for the reason `check_boxes.rs` gives: it declares nothing and
//! places nothing.  The same `[47-49]` palette as `CheckBoxes`, because DOS
//! Navigator gives the two one set of colours between them -- Turbo Vision
//! gives them one `TCluster` between them, and so does this.
//!
//! What differs is the mark, the arithmetic, and one behaviour.
//!
//! Moving the cursor *chooses* here, which it does not in a check box column:
//! Turbo Vision's `TRadioButtons` moves the value with `Sel`, because a set of
//! radio buttons always has exactly one answer and an arrow key that changed
//! nothing would be a key that did nothing.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

use crate::widgets::dialog::cluster::{Cluster, ClusterKind};
use crate::widgets::dialog::control::parse_shortcut;

/// A column of choices, of which exactly one is taken.
///
/// `value` is an index rather than a bit set.
pub struct RadioButtons {
    pub base: Cluster,
}

impl std::ops::Deref for RadioButtons {
    type Target = Cluster;

    fn deref(&self) -> &Cluster {
        &self.base
    }
}

/// What an index means.  Radio marks are the second pair in the glyph table.
pub const RADIO_BUTTONS: ClusterKind = ClusterKind {
    mark_offset: 2,
    brackets: ['(', ')'],
    chosen: |value, index| index as i64 == value,
    toggle: |_, index| index as i64,
};

impl RadioButtons {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, RadioButtons::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> RadioButtons {
        RadioButtons {
            base: Cluster::build_kind(tree, id, geometry, RADIO_BUTTONS),
        }
    }

    /// The caption that is taken, without its `~A~` mark, or `""`.
    pub fn choice(&self) -> String {
        let value = self.value.get();
        self.items.with(|items| {
            usize::try_from(value)
                .ok()
                .and_then(|index| items.get(index))
                .map(|item| parse_shortcut(item).0)
                .unwrap_or_default()
        })
    }
}

impl Widget for RadioButtons {
    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    /// The cluster's keys, and an arrow that moved also chooses.
    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        let taken = self.base.take_key(event);
        if taken
            && matches!(
                event.key.as_str(),
                "up" | "down" | "left" | "right" | "home" | "end"
            )
        {
            self.value.set(self.sel.get() as i64);
        }
        navkit::handled(taken)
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
        vec!["RadioButtons", "Cluster", "Control"]
    }
}
