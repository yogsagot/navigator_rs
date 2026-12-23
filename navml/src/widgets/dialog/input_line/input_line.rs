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
//! a branch.  A mouse drag sets both the same way, holding the mouse while it
//! lasts, and a double click selects the word under it.
//!
//! **The clipboard is Turbo Vision's keys and the terminal's.**  Ctrl+Ins
//! copies the selection -- or the whole line, which is what DOS Navigator's
//! command line copied, having no selection -- Shift+Del cuts and Shift+Ins
//! pastes; Ctrl+C copies while something is selected, and Ctrl+V pastes.  A
//! paste the line asks for arrives later as a [`PasteEvent`], as one the
//! terminal makes itself does, and both land in `on_paste`.  A finished drag
//! is also the primary selection, and a middle click pastes it, as in a
//! terminal.
//!
//! Positions count characters, as Python's string indices do.

use crate::widgets::dialog::history::History;
use navkit::events::{
    CustomEvent, DoubleClickEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent, PasteEvent,
};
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
    /// A left button is down and dragging out a selection.
    is_dragging: bool,
}

/// The column `value[first]` is painted in on a plain line: past the left
/// arrow.  A line that paints something before its text -- nav's command
/// line, its prompt -- passes its own to [`InputLine::pointer`].
pub const TEXT_ORIGIN: i32 = 1;

impl std::ops::Deref for InputLine {
    type Target = InputLineMarkup;

    fn deref(&self) -> &InputLineMarkup {
        &self.markup
    }
}

/// `text`'s lines, as Python's `str.splitlines` cuts them: at `\n`, `\r`,
/// `\r\n` and the other line boundaries, with no empty last line for a
/// trailing break.
pub fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.find([
            '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
        ]) {
            Some(at) => {
                lines.push(&rest[..at]);
                let size = if rest[at..].starts_with("\r\n") {
                    2
                } else {
                    rest[at..].chars().next().map_or(1, char::len_utf8)
                };
                rest = &rest[at + size..];
            }
            None => {
                lines.push(rest);
                rest = "";
            }
        }
    }
    lines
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
            is_dragging: false,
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

    /// The text the selection holds.
    pub fn selected_text(&self) -> String {
        let (start, stop) = self.selection();
        self.value
            .with(|value| value.chars().skip(start).take(stop - start).collect())
    }

    /// The index in `value` a click at column `x` lands on, the text starting
    /// in column `origin`.
    pub fn index_at(&self, x: i32, origin: i32) -> usize {
        let index = self.first.get_untracked() as i32 + x - origin;
        (index.max(0) as usize).min(self.value.get_untracked().chars().count())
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

    fn take_key(&self, tree: &Tree, event: &KeyEvent) -> bool {
        if self.control().geometry.inert.get() {
            return false;
        }
        let (shift, cursor) = (event.shift, self.cursor.get() as isize);
        if event.matches(&["ctrl+insert"]) {
            let selected = self.selected_text();
            let text = if selected.is_empty() {
                self.value.get()
            } else {
                selected
            };
            tree.copy_to_clipboard(&text, false);
        } else if event.matches(&["ctrl+c"]) {
            let selected = self.selected_text();
            if selected.is_empty() {
                return false;
            }
            tree.copy_to_clipboard(&selected, false);
        } else if event.matches(&["shift+delete"]) {
            let selected = self.selected_text();
            if selected.is_empty() {
                return false;
            }
            tree.copy_to_clipboard(&selected, false);
            self.replace_selection("");
        } else if event.matches(&["shift+insert", "ctrl+v"]) {
            tree.request_clipboard(false);
        } else if event.is_printable()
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

    /// A press, a drag or a release on the text: the caret and the selection.
    ///
    /// Public so that a line which paints something before its text -- the
    /// command line's prompt -- and handles its own presses can hand the
    /// rest here, saying in `origin` where its text starts ([`TEXT_ORIGIN`]
    /// for a plain one) and in `id` which node holds the mouse.
    pub fn pointer(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        event: &MouseClickEvent,
        origin: i32,
    ) -> bool {
        if self.control().geometry.inert.get_untracked() {
            return false;
        }
        if event.button == MouseButton::Middle && event.action == MouseAction::Press {
            tree.request_clipboard(true);
            return true;
        }
        if event.button != MouseButton::Left {
            return false;
        }
        match event.action {
            MouseAction::Press => {
                self.move_to(self.index_at(event.x, origin) as isize, event.shift);
                if self.anchor.get_untracked().is_none() {
                    self.anchor.set(Some(self.cursor.get_untracked()));
                }
                self.is_dragging = true;
                tree.capture_mouse(id);
            }
            MouseAction::Move if self.is_dragging => {
                self.cursor.set(self.index_at(event.x, origin));
            }
            MouseAction::Release if self.is_dragging => {
                self.is_dragging = false;
                tree.copy_to_clipboard(&self.selected_text(), true);
            }
            _ => return false,
        }
        true
    }

    /// The word under a double click, selected -- and so the primary
    /// selection.  `origin` as for [`InputLine::pointer`].
    pub fn select_word(&mut self, tree: &Tree, event: &DoubleClickEvent, origin: i32) -> bool {
        if self.control().geometry.inert.get_untracked() || event.button != MouseButton::Left {
            return false;
        }
        let index = self.index_at(event.x, origin);
        let value = chars(&self.value.get_untracked());
        if index < value.len() && value[index].is_whitespace() {
            return true;
        }
        let mut start = index;
        while start > 0 && !value[start - 1].is_whitespace() {
            start -= 1;
        }
        let mut stop = index;
        while stop < value.len() && !value[stop].is_whitespace() {
            stop += 1;
        }
        self.anchor.set(Some(start));
        self.cursor.set(stop);
        self.is_dragging = false;
        tree.copy_to_clipboard(&self.selected_text(), true);
        true
    }

    /// Pasted text, typed at the caret: one line, so line breaks become
    /// spaces (Python's `" ".join(text.splitlines())`).
    pub fn paste(&self, text: &str) -> bool {
        if self.control().geometry.inert.get_untracked() {
            return false;
        }
        let text = split_lines(text).join(" ");
        if !text.is_empty() {
            self.replace_selection(&text);
        }
        true
    }

    /// Down or Alt+Down: the button's list, dropped.  Whether it was.
    ///
    /// Turbo Vision's THistory took Down from its focused line -- when it
    /// had a list to drop.  A `Field` with no `history_id` still links its
    /// (hidden) button, and Down there is the dialog's.  Alt+Down too, the
    /// drop-down key most toolkits since have used.  The line is out of the
    /// tree while this runs, so it hands over its own text.
    pub fn drop_history(&self, tree: &mut Tree, event: &KeyEvent) -> bool {
        let Some(history) = self.history else {
            return false;
        };
        if !event.matches(&["down", "alt+down"]) || self.control().geometry.inert.get() {
            return false;
        }
        History::handle_of(tree, history)
            .and_then(|handle| handle.open(tree, Some(self.value.get_untracked())))
            .is_some()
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
        if self.drop_history(tree, event) {
            return navkit::handled(true);
        }
        navkit::handled(self.take_key(tree, event))
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.control().press_focus(id, tree, event);
        navkit::handled(self.pointer(id, tree, event, TEXT_ORIGIN))
    }

    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        navkit::handled(self.select_word(tree, event, TEXT_ORIGIN))
    }

    fn on_paste<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a PasteEvent,
    ) -> Handled<'a> {
        navkit::handled(self.paste(&event.text))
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
        Some((
            TEXT_ORIGIN + self.cursor.get() as i32 - self.first.get() as i32,
            0,
        ))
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
