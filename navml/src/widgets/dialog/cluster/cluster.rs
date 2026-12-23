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

/// `CheckBoxes`' third state, which the cluster's toggle and painting
/// consult: Python's overridden `toggle`, `mark_char` and `mark_states`.  The
/// cells are the check boxes' own `mixed` and `tristate`, handed down because
/// a Rust base cannot call a method its embedder defines.
#[derive(Clone, Copy)]
pub struct TriState {
    /// The bits shown with `mark`: neither on nor off.
    pub mixed: Reactive<i64>,
    /// The bits that may come back to `mixed` once moved off it.
    pub tristate: Reactive<i64>,
    /// The third mark.
    pub mark: char,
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
    /// The third state, for a kind that has one (`CheckBoxes`).
    pub tri_state: Option<TriState>,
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
            tri_state: None,
        }
    }

    /// Whether item `index` is on.
    pub fn chosen(&self, index: usize) -> bool {
        (self.kind.chosen)(self.value.get(), index)
    }

    /// Whether item `index` shows the third mark.
    pub fn is_mixed(&self, index: usize) -> bool {
        self.tri_state
            .is_some_and(|tri| index < 63 && tri.mixed.get() & (1 << index) != 0)
    }

    /// Turn item `index` on, or over.
    ///
    /// With a third state a press cycles a mixed bit to on, an on bit to
    /// off, and an off bit back to mixed where `tristate` lets it, else on.
    pub fn toggle(&self, index: usize) {
        if let Some(tri) = self.tri_state
            && index < 63
        {
            let bit = 1_i64 << index;
            let (mixed, value) = (tri.mixed.get(), self.value.get());
            if mixed & bit != 0 {
                tri.mixed.set(mixed & !bit);
                self.value.set(value | bit);
            } else if value & bit != 0 {
                self.value.set(value & !bit);
            } else if tri.tristate.get() & bit != 0 {
                tri.mixed.set(mixed | bit);
            } else {
                self.value.set(value | bit);
            }
            return;
        }
        self.value.set((self.kind.toggle)(self.value.get(), index));
    }

    /// The character between item `index`'s brackets: `off` or `on` by
    /// [`Cluster::chosen`], or the third state's own mark.
    pub fn mark_char(&self, index: usize, off: char, on: char) -> char {
        if let Some(tri) = self.tri_state
            && self.is_mixed(index)
        {
            return tri.mark;
        }
        if self.chosen(index) { on } else { off }
    }

    /// The states the `mark` part is styled by, beyond `selected`: `checked`,
    /// and `mixed` where there is a third state.
    pub fn mark_states(&self, index: usize) -> Vec<(&'static str, bool)> {
        let mut states = vec![("checked", self.chosen(index))];
        if self.tri_state.is_some() {
            states.push(("mixed", self.is_mixed(index)));
        }
        states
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

    // -- columns ------------------------------------------------------------
    //
    // Turbo Vision's `TCluster.Column`/`Row`: items run down a column as tall
    // as the cluster and on into the next, so four items in two rows are two
    // columns -- which is how DOS Navigator's Copy dialog put its check
    // boxes.  A column is as wide as its longest caption, and the next one
    // starts two cells after it: `Column` stepped by the width plus six,
    // which is the four of `[x]` and its blank and the two between.  A
    // cluster at least as tall as its items is one column and paints exactly
    // as it did before columns existed.

    fn rows(&self) -> usize {
        self.geometry.height.get().max(1) as usize
    }

    fn column_x(&self, column: usize) -> i32 {
        let rows = self.rows();
        let items = self.items.get();
        (0..column)
            .map(|step| {
                let first = step * rows;
                let widest = items
                    .iter()
                    .skip(first)
                    .take(rows)
                    .map(|item| parse_shortcut(item).0.chars().count() as i32)
                    .max()
                    .unwrap_or(0);
                widest + 6
            })
            .sum()
    }

    /// The item painted at `x`, `y`, if any.
    pub fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let rows = self.rows();
        if y < 0 || y as usize >= rows || x < 0 {
            return None;
        }
        let count = self.items.with(|items| items.len());
        let mut column = 0;
        while (column + 1) * rows < count && x >= self.column_x(column + 1) {
            column += 1;
        }
        let index = column * rows + y as usize;
        (index < count).then_some(index)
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
        } else if (event.key == "left" || event.key == "right")
            && self.items.with(|items| items.len()) > self.rows()
        {
            // A column along, as `TCluster.HandleEvent` stepped by `Size.Y`;
            // nowhere to go is a key taken all the same.
            let rows = self.rows() as i32;
            let step = if event.key == "right" { rows } else { -rows };
            let target = self.sel.get() + step;
            if (0..self.items.with(|items| items.len()) as i32).contains(&target) {
                self.sel.set(target);
            }
        } else if event.key == "home" || event.key == "end" {
            // The first item and the last, wherever the columns put them.
            let last = self.items.with(|items| items.len()) as i32 - 1;
            self.sel.set(if event.key == "home" { 0 } else { last });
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
        let Some(index) = self.item_at(event.x, event.y) else {
            return false;
        };
        self.sel.set(index as i32);
        self.toggle(index);
        true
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
        let rows = self.rows();
        let items = self.items.get();
        for (index, item) in items.iter().enumerate() {
            let (column, row) = (index / rows, (index % rows) as i32);
            let x = self.column_x(column);
            if x >= frame.width {
                break;
            }
            let is_sel = index as i32 == sel;
            let style = geometry.part_style("item", &[], &[("selected", is_sel && focused)]);
            let mut states = self.mark_states(index);
            states.push(("selected", is_sel));
            let mark = geometry.part_style("mark", &[], &states);
            if items.len() <= rows {
                surface.fill(0, row, frame.width, 1, ' ', style);
            }
            surface.set_cell(x, row, opening, mark);
            surface.set_cell(x + 1, row, self.mark_char(index, off, on), mark);
            surface.set_cell(x + 2, row, closing, mark);
            draw_caption(
                surface,
                x + 4,
                row,
                item,
                style,
                shortcut,
                Some((frame.width - x - 4).max(0)),
            );
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["Cluster", "Control"]
    }
}
