//! The editing and the painting behind `input_line.nml`.
//!
//! Three things here are worth knowing before changing any of them.
//!
//! **The caret is the terminal's own.**  `cursor_position()` answers in the
//! widget's own coordinates and navkit places the real cursor there at the
//! end of each frame, for whichever widget the keys are going to -- so a
//! caret is never shown on a line that cannot receive what is typed, and no
//! reversed cell has to stand in for one.
//!
//! **The scroll follows the cursor from an effect, and the effect lives in
//! `mounted()`.**  Unmounting disposes a widget's effects, so a widget that
//! can be taken out and put back -- which every widget in a dialog can --
//! declares them where they will be declared again.  The effect reads
//! `first` untracked because it is the thing that assigns it.
//!
//! **Selection is an anchor and a cursor**, not a pair of ordered bounds.
//! The anchor is where the selection started and may be to the right of the
//! cursor, which is what makes shift-left and shift-right symmetrical without
//! a branch.
//!
//! Positions count characters, as Python's string indices do.

use crate::widgets::dialog::history::History;
use navkit::events::{CustomEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::{DEFAULT_SCROLLBAR, scrollbar};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::stylesheet::{StyleProperty, Value};
use navkit::widget::{CARET, Geometry};
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

use crate::component::Component;
use crate::widgets::dialog::control::{ActivateEvent, Control};
use crate::widgets::dialog::scroll_bar;

mod input_line_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/input_line/input_line_nml.rs"
    ));
}

pub use input_line_nml::InputLineMarkup;

/// One line of editable text, with a caret.
pub struct InputLine {
    pub markup: InputLineMarkup,
    /// Where the caret is, as an index into `value`.
    pub cursor: Reactive<usize>,
    /// The first character shown, which is how a long value scrolls.
    pub first: Reactive<usize>,
    /// Where the selection started, or `None`.  May be either side of
    /// `cursor`: an anchor is a place, not a bound.
    pub anchor: Reactive<Option<usize>>,
    /// The [`History`] button beside this line, or `None`.  Set by the
    /// button, which names the line it serves; the line only needs it for
    /// Down, which arrives here because the line holds the keyboard and the
    /// button is not on the way up from it.
    pub history: Option<WidgetId>,
}

impl std::ops::Deref for InputLine {
    type Target = InputLineMarkup;

    fn deref(&self) -> &InputLineMarkup {
        &self.markup
    }
}

fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

impl InputLine {
    /// A bar, because this is a text field and that is what a text field's
    /// caret looks like.  Re-declared with the vocabulary navkit already
    /// registered and a different default.  Declared and not read, as in
    /// Python: the application asks for `caret` with `"default"` as the
    /// fallback, so the bar shows only when a sheet asks for one.
    pub const CARET: StyleProperty = CARET.with_default("bar");

    /// Which characters the scroll arrows are drawn from -- the scroll bar's
    /// own property.
    pub const CHARS: StyleProperty = scroll_bar::CHARS;

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, InputLine::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> InputLine {
        InputLine::build_accepting(tree, id, geometry, true)
    }

    /// An input line saying whether it ever takes the keyboard -- what a
    /// derived widget whose keys reach it some other way builds (nav's
    /// command line, Python's `accepts_focus = False`).
    pub fn build_accepting(
        tree: &mut Tree,
        id: WidgetId,
        geometry: Geometry,
        accepts_focus: bool,
    ) -> InputLine {
        let base = Control::build_accepting(tree, id, geometry, accepts_focus);
        InputLine {
            markup: InputLineMarkup::build(tree, id, base),
            cursor: Reactive::new(0).named("InputLine.cursor"),
            first: Reactive::new(0).named("InputLine.first"),
            anchor: Reactive::new(None).named("InputLine.anchor"),
            history: None,
        }
    }

    /// The base every control shares: the tab order, the shortcut.
    pub fn control(&self) -> &Control {
        &self.markup.base
    }

    // -- the model ----------------------------------------------------------

    /// Columns available for text: the width, less one either side.
    pub fn room(&self) -> usize {
        (self.control().geometry.width.get() - 2).max(0) as usize
    }

    /// The selected run as `(start, stop)`, empty when there is none.
    pub fn selection(&self) -> (usize, usize) {
        let cursor = self.cursor.get();
        match self.anchor.get() {
            Some(anchor) if anchor != cursor => (anchor.min(cursor), anchor.max(cursor)),
            _ => (cursor, cursor),
        }
    }

    pub fn select_all(&self) {
        self.anchor.set(Some(0));
        self.cursor
            .set(self.value.with(|value| value.chars().count()));
    }

    /// Put `text` where the selection is, or at the caret, as typing does.
    pub fn replace_selection(&self, text: &str) {
        let (start, stop) = self.selection();
        let value = chars(&self.value.get());
        let mut replaced: String = value[..start].iter().collect();
        replaced.push_str(text);
        replaced.extend(&value[stop..]);
        let limit = self.max_length.get();
        if limit > 0 && replaced.chars().count() > limit as usize {
            return;
        }
        self.value.set(replaced);
        self.cursor.set(start + text.chars().count());
        self.anchor.set(None);
    }

    /// Put the caret at `place`, clamped to the text; `extend` grows the
    /// selection from where the caret was.
    pub fn move_to(&self, place: isize, extend: bool) {
        let length = self.value.with(|value| value.chars().count());
        let place = place.clamp(0, length as isize) as usize;
        if extend && self.anchor.get().is_none() {
            self.anchor.set(Some(self.cursor.get()));
        } else if !extend {
            self.anchor.set(None);
        }
        self.cursor.set(place);
    }

    fn word_left(&self) -> usize {
        let value = chars(&self.value.get());
        let mut index = self.cursor.get();
        while index > 0 && value[index - 1].is_whitespace() {
            index -= 1;
        }
        while index > 0 && !value[index - 1].is_whitespace() {
            index -= 1;
        }
        index
    }

    fn word_right(&self) -> usize {
        let value = chars(&self.value.get());
        let (mut index, end) = (self.cursor.get(), value.len());
        while index < end && !value[index].is_whitespace() {
            index += 1;
        }
        while index < end && value[index].is_whitespace() {
            index += 1;
        }
        index
    }

    /// A shortcut aimed at a field means "type here", and selects it all.
    pub async fn activate(&self, id: WidgetId, tree: &mut Tree, _letter: &str) -> bool {
        let taken = tree.focus(id);
        if taken {
            self.select_all();
        }
        taken
    }

    // -- input --------------------------------------------------------------

    fn take_key(&self, event: &KeyEvent) -> bool {
        if self.control().geometry.inert.get() {
            return false;
        }
        let (shift, cursor) = (event.shift, self.cursor.get() as isize);
        if event.is_printable()
            && let Some(char) = event.char
        {
            self.replace_selection(&char.to_string());
        } else if event.matches(&["backspace"]) {
            let (start, stop) = self.selection();
            if start != stop {
                self.replace_selection("");
            } else if cursor > 0 {
                let mut value = chars(&self.value.get());
                value.remove(cursor as usize - 1);
                self.value.set(value.into_iter().collect());
                self.cursor.set(cursor as usize - 1);
            }
        } else if event.matches(&["delete"]) {
            let (start, stop) = self.selection();
            let mut value = chars(&self.value.get());
            if start != stop {
                self.replace_selection("");
            } else if (cursor as usize) < value.len() {
                value.remove(cursor as usize);
                self.value.set(value.into_iter().collect());
            }
        } else if event.key == "left" {
            let place = if event.ctrl {
                self.word_left() as isize
            } else {
                cursor - 1
            };
            self.move_to(place, shift);
        } else if event.key == "right" {
            let place = if event.ctrl {
                self.word_right() as isize
            } else {
                cursor + 1
            };
            self.move_to(place, shift);
        } else if event.key == "home" {
            self.move_to(0, shift);
        } else if event.key == "end" {
            self.move_to(
                self.value.with(|value| value.chars().count()) as isize,
                shift,
            );
        } else {
            // Enter and Escape are *not* claimed: they belong to the dialog,
            // and a field that swallowed them would make every dialog holding
            // one impossible to accept or dismiss from the keyboard.
            return false;
        }
        true
    }

    /// Scroll just far enough to keep the caret visible.
    fn follow_cursor(&self) -> impl Fn() + 'static {
        let (cursor, first, geometry) = (self.cursor, self.first, self.control().geometry);
        move || {
            let (cursor, room) = (cursor.get(), (geometry.width.get() - 2).max(0) as usize);
            let shown = first.get_untracked();
            if cursor < shown {
                first.set(cursor);
            } else if room > 0 && cursor >= shown + room {
                first.set(cursor - room + 1);
            } else if shown > 0 && cursor <= shown {
                first.set(cursor);
            }
        }
    }

    /// `◄` and `►` where the value runs off either edge.
    fn render_arrows(&self, frame: &Frame, surface: &mut dyn Surface, room: usize) {
        let geometry = self.control().geometry;
        let name = match geometry.property(&InputLine::CHARS) {
            Value::Keyword(name) => name,
            _ => DEFAULT_SCROLLBAR.to_string(),
        };
        let glyphs = scrollbar(&name, geometry.glyphs());
        let arrow = geometry.part_style("arrow", &[], &[]);
        let first = self.first.get();
        if first > 0 {
            surface.set_cell(0, 0, glyphs[2], arrow);
        }
        if first + room < self.value.with(|value| value.chars().count()) {
            surface.set_cell(frame.width - 1, 0, glyphs[3], arrow);
        }
    }
}

impl Widget for InputLine {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// `[52] Input arrow` and the selected run.
    fn parts(&self) -> &'static [&'static str] {
        &["arrow", "selection"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        tree.effect(id, self.follow_cursor());
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if let Some(history) = self.history
            && event.matches(&["down"])
            && !self.control().geometry.inert.get()
        {
            // Turbo Vision's THistory took Down from its focused line.  The
            // line is out of the tree while this runs, so it hands over its
            // own text.
            if let Some(handle) = History::handle_of(tree, history) {
                handle.open(tree, Some(self.value.get_untracked()));
            }
            return navkit::handled(true);
        }
        navkit::handled(self.take_key(event))
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.control().press_focus(id, tree, event);
        if event.action != MouseAction::Press
            || event.button != MouseButton::Left
            || self.control().geometry.inert.get()
        {
            return navkit::handled(false);
        }
        let place = self.first.get() as isize + (event.x - 1).max(0) as isize;
        self.move_to(place, event.shift);
        navkit::handled(true)
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match event.downcast_ref::<ActivateEvent>() {
                Some(activate)
                    if activate.reaches(self.control().shortcut_match(&activate.letter)) =>
                {
                    self.activate(id, tree, &activate.letter).await
                }
                _ => false,
            }
        })
    }

    /// Where the terminal's own cursor belongs, in this widget.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        Some((1 + self.cursor.get() as i32 - self.first.get() as i32, 0))
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 1 || frame.height < 1 {
            return;
        }
        let style = frame.style;
        surface.fill(0, 0, frame.width, frame.height, ' ', style);
        let room = self.room();
        if room < 1 {
            return;
        }
        let value = chars(&self.value.get());
        let first = self.first.get();
        let shown: String = value.iter().skip(first).take(room).collect();
        surface.draw_text(1, 0, &shown, style, Some(room as i32));

        let (start, stop) = self.selection();
        if start != stop {
            let (from, to) = (start.max(first), stop.min(first + room).min(value.len()));
            if from < to {
                let run: String = value[from..to].iter().collect();
                let selection = self.control().geometry.part_style("selection", &[], &[]);
                surface.draw_text(
                    1 + start.saturating_sub(first) as i32,
                    0,
                    &run,
                    selection,
                    Some(room as i32),
                );
            }
        }
        self.render_arrows(frame, surface, room);
    }

    fn type_names(&self) -> Vec<&'static str> {
        InputLineMarkup::TYPE_NAMES.to_vec()
    }
}
