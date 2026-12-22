//! What a row of check boxes and a row of radio buttons have in common.
//!
//! Turbo Vision's `TCluster`, and written in Rust alone for the reason
//! `Control` is: it declares and paints for its two derived widgets and is
//! never placed in a document itself.
//!
//! **A cluster paints its own items.**  There are no child widgets in here,
//! and that is the rule navkit's *Parts: listing rows do not become widgets*
//! settles rather than an economy -- `TListViewer` draws its own items and
//! picks a palette entry per item according to its state.  A cluster is the
//! same shape with a mark in front of each row, and it is why markup needs no
//! repeater to express one: the items are a *value*, and a value is something
//! a document can already say.
//!
//! **What differs between the two is data, not code.**  Python's subclasses
//! override `chosen` and `toggle` and set `mark_offset` and `brackets`; a
//! Rust base cannot call a method its embedder defines, so those four travel
//! as a [`ClusterKind`] the derived widget hands to [`Cluster::build_kind`].

use navkit::events::{CustomEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::{DEFAULT_MARKS, MARK_NAMES, marks};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::stylesheet::{StyleProperty, Value};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

use crate::widgets::dialog::control::{ActivateEvent, Control, parse_shortcut};
use crate::widgets::dialog::static_text::draw_caption;

/// Which characters the marks are drawn from.
pub const LOOK: StyleProperty = StyleProperty::keyword("look", DEFAULT_MARKS, &MARK_NAMES);

/// What `value` means, which is a derived cluster's whole difference.
#[derive(Clone, Copy)]
pub struct ClusterKind {
    /// Where in [`navkit::glyphs::marks`] this cluster's pair begins: 0 for
    /// a check box, 2 for a radio button.
    pub mark_offset: usize,
    /// What goes around the mark.  ASCII in the original too, and fixed here
    /// rather than in the glyph table for that reason.
    pub brackets: [char; 2],
    /// Whether item `index` is on, given `value`.
    pub chosen: fn(value: i64, index: usize) -> bool,
    /// `value` once item `index` is turned on, or over.
    pub toggle: fn(value: i64, index: usize) -> i64,
}

impl ClusterKind {
    /// A bare `Cluster`: nothing is on, and toggling does nothing.  The base
    /// answers rather than panicking, so that a bare cluster paints -- an
    /// abstract base that cannot be rendered is one the library's own smoke
    /// test cannot cover.
    pub const NONE: ClusterKind = ClusterKind {
        mark_offset: 0,
        brackets: ['[', ']'],
        chosen: |_, _| false,
        toggle: |value, _| value,
    };
}

/// A column of captions, each with a mark in front of it.
pub struct Cluster {
    pub base: Control,
    /// The captions, each with one optional `~A~` run.  Declared here rather
    /// than on each derived widget because it means the same thing in both,
    /// and because a base that paints them has to be able to paint none -- a
    /// `Cluster` with no items is an empty column, not an error.
    pub items: Reactive<Vec<String>>,
    /// Which item the keyboard is on, within the cluster.  Turbo Vision
    /// calls it `Sel`; it is not the *value*, and moving it is not choosing.
    pub sel: Reactive<i32>,
    /// What is chosen: a bit per item in a check box column, an index in a
    /// radio button column.  The meaning is the [`ClusterKind`]'s.
    pub value: Reactive<i64>,
    pub kind: ClusterKind,
}

impl std::ops::Deref for Cluster {
    type Target = Control;

    fn deref(&self) -> &Control {
        &self.base
    }
}

impl Cluster {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Cluster::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Cluster {
        Cluster::build_kind(tree, id, geometry, ClusterKind::NONE)
    }

    /// A cluster whose `value` means what `kind` says -- what a derived
    /// widget's own `build` calls.
    pub fn build_kind(
        tree: &mut Tree,
        id: WidgetId,
        geometry: Geometry,
        kind: ClusterKind,
    ) -> Cluster {
        Cluster {
            base: Control::build(tree, id, geometry),
            items: Reactive::new(Vec::new()).named("Cluster.items"),
            sel: Reactive::new(0).named("Cluster.sel"),
            value: Reactive::new(0).named("Cluster.value"),
            kind,
        }
    }

    /// Whether item `index` is on.
    pub fn chosen(&self, index: usize) -> bool {
        (self.kind.chosen)(self.value.get(), index)
    }

    /// Turn item `index` on, or over.
    pub fn toggle(&self, index: usize) {
        self.value.set((self.kind.toggle)(self.value.get(), index));
    }

    fn move_sel(&self, delta: i32) {
        let count = self.items.with(|items| items.len()) as i32;
        if count > 0 {
            self.sel.set((self.sel.get() + delta).clamp(0, count - 1));
        }
    }

    /// The marked letter of each item, lower case.
    fn letters(&self) -> Vec<String> {
        self.items
            .get()
            .iter()
            .map(|item| parse_shortcut(item).2)
            .collect()
    }

    /// A cluster answers to every letter any of its items marks.
    pub fn shortcut_match(&self, letter: &str) -> bool {
        if self.geometry.inert.get() || !self.geometry.visible.get() {
            return false;
        }
        let letter = letter.to_lowercase();
        self.letters().contains(&letter)
    }

    /// Move to the item that marks `letter`, and turn it on.
    pub async fn activate(&self, id: WidgetId, tree: &mut Tree, letter: &str) -> bool {
        let letter = letter.to_lowercase();
        let Some(index) = self.letters().iter().position(|marked| *marked == letter) else {
            return false;
        };
        tree.focus(id);
        self.sel.set(index as i32);
        self.toggle(index);
        true
    }

    /// Up and down move, Space toggles.  What a derived widget's own `on_key`
    /// builds on.
    pub fn take_key(&self, event: &KeyEvent) -> bool {
        if self.geometry.inert.get() || self.items.with(|items| items.is_empty()) {
            return false;
        }
        if event.key == "up" {
            self.move_sel(-1);
        } else if event.key == "down" {
            self.move_sel(1);
        } else if event.matches(&["space"]) {
            self.toggle(self.sel.get().max(0) as usize);
        } else {
            return false;
        }
        true
    }

    fn take_press(&self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) -> bool {
        self.base.press_focus(id, tree, event);
        if event.action != MouseAction::Press
            || event.button != MouseButton::Left
            || self.geometry.inert.get()
        {
            return false;
        }
        let count = self.items.with(|items| items.len()) as i32;
        if (0..count).contains(&event.y) {
            self.sel.set(event.y);
            self.toggle(event.y as usize);
            return true;
        }
        false
    }

    async fn answer(&self, id: WidgetId, tree: &mut Tree, event: &dyn CustomEvent) -> bool {
        match event.downcast_ref::<ActivateEvent>() {
            Some(activate) if activate.reaches(self.shortcut_match(&activate.letter)) => {
                self.activate(id, tree, &activate.letter).await
            }
            _ => false,
        }
    }
}

impl Widget for Cluster {
    /// One row, its mark, and the `~A~` letter in its caption.
    fn parts(&self) -> &'static [&'static str] {
        &["item", "mark", "shortcut"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        navkit::handled(self.take_key(event))
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        navkit::handled(self.take_press(id, tree, event))
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        Box::pin(async move { self.answer(id, tree, event).await })
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 1 || frame.height < 1 {
            return;
        }
        let geometry = self.geometry;
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
        let look = match geometry.property(&LOOK) {
            Value::Keyword(look) => look,
            _ => DEFAULT_MARKS.to_string(),
        };
        let glyphs = marks(&look, geometry.glyphs());
        let offset = self.kind.mark_offset;
        let (off, on) = (glyphs[offset], glyphs[offset + 1]);
        let [opening, closing] = self.kind.brackets;
        let (sel, focused) = (self.sel.get(), geometry.is_focused());
        let shortcut = geometry.part_style("shortcut", &[], &[]);
        for (index, item) in self
            .items
            .get()
            .iter()
            .take(frame.height.max(0) as usize)
            .enumerate()
        {
            let row = index as i32;
            let chosen = self.chosen(index);
            let style = geometry.part_style("item", &[], &[("selected", row == sel && focused)]);
            let mark = geometry.part_style(
                "mark",
                &[],
                &[("checked", chosen), ("selected", row == sel)],
            );
            surface.fill(0, row, frame.width, 1, ' ', style);
            surface.set_cell(0, row, opening, mark);
            surface.set_cell(1, row, if chosen { on } else { off }, mark);
            surface.set_cell(2, row, closing, mark);
            draw_caption(
                surface,
                4,
                row,
                item,
                style,
                shortcut,
                Some((frame.width - 4).max(0)),
            );
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["Cluster", "Control"]
    }
}
