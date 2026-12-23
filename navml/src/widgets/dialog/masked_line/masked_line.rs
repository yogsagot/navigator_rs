//! A line whose digits have fixed places: a date, a time.
//!
//! Not Turbo Vision's, whose input line took any text and left the checking
//! to a validator on OK.  This is the line a date and a time want instead:
//! the separators are part of it and cannot be typed over or deleted, and
//! the only thing that goes in is a digit, at the place for one.
//!
//! * **`mask` says the shape**: `9` is a place for a digit, anything else is
//!   painted as itself and stepped over -- `99-99-9999` is a date.
//!   [`mask_for`] derives one from a `strftime` format.  **`base` says which
//!   digits** go in: ten by default, eight for a file mode, which then
//!   refuses an `8` or a `9` and steps in eights.  A place may hold
//!   something else the program put there -- a `?` for *not known* -- which
//!   is typed over like a blank.
//! * **A digit overwrites the place under the caret** and the caret goes on
//!   to the next, staying on the last.  **Left and Right** move between the
//!   places, and **Home and End** jump to the first and the last.
//! * **Up and Down step the number under the caret** by the place's value --
//!   one on the units, ten on the tens -- with the caret staying put, and
//!   **PgUp and PgDn by ten times that**.  The line's button decides what
//!   that means when it has a picker (a date steps as a calendar does,
//!   carrying a day past the month's end into the next); without one the run
//!   of digits is a plain number, carrying within itself and wrapping, `99`
//!   to `00`.
//! * **Backspace and Delete blank the place under the caret**: Delete leaves
//!   the caret there, Backspace then steps it back a place, so held down it
//!   clears the line backwards as it would any text.
//! * **Every other key is refused**, letters and pastes included, apart from
//!   those that belong to the dialog (Tab, Shift+Tab, Esc, Enter,
//!   Alt+letter) and Alt+Down, which drops its button's picker.
//! * **An empty line stays empty** until a digit goes in, and shows the
//!   separators meanwhile, so *leave it as it is* is still something the
//!   line can say.  The first digit fills the rest with blanks, which a
//!   reader of `value` then refuses as incomplete; blanking the last digit
//!   there is makes the line empty again.
//! * **A click puts the caret on the place under it**, or the next one;
//!   there is no selection to drag.
//!
//! Rust alone, as Python's is: an [`InputLine`] with two more properties,
//! which markup reaches through its `Deref`.

use navkit::events::{
    CustomEvent, DoubleClickEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent, PasteEvent,
};
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};

use crate::component::Component;
use crate::widgets::dialog::control::ActivateEvent;
use crate::widgets::dialog::history::History;
use crate::widgets::dialog::input_line::{InputLine, InputLineMarkup, TEXT_ORIGIN};

/// A place for a digit, in a mask.
pub const DIGIT: char = '9';

/// What each `strftime` directive a date or a time uses takes in a mask.
fn directive_width(directive: char) -> Option<usize> {
    match directive {
        'd' | 'm' | 'y' | 'H' | 'M' | 'S' => Some(2),
        'Y' => Some(4),
        _ => None,
    }
}

/// Where each directive of a `strftime` `format` sits in its mask.
///
/// `(start, length, directive)` for each, so `%d-%m-%Y` is
/// `[(0, 2, 'd'), (3, 2, 'm'), (6, 4, 'Y')]`.
pub fn spans(format: &str) -> Vec<(usize, usize, char)> {
    let chars: Vec<char> = format.chars().collect();
    let (mut found, mut at, mut index) = (Vec::new(), 0, 0);
    while index < chars.len() {
        if chars[index] == '%' && index + 1 < chars.len() {
            let directive = chars[index + 1];
            let length = directive_width(directive).unwrap_or(0);
            found.push((at, length, directive));
            at += length;
            index += 2;
        } else {
            at += 1;
            index += 1;
        }
    }
    found
}

/// Why a format makes no mask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskError(pub String);

impl std::fmt::Display for MaskError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for MaskError {}

/// The mask a `strftime` `format` of numbers spells: `%d-%m-%Y` is
/// `99-99-9999`.  An error for a directive that is not a fixed run of
/// digits, or a literal `9`.
pub fn mask_for(format: &str) -> Result<String, MaskError> {
    let chars: Vec<char> = format.chars().collect();
    let (mut mask, mut index) = (String::new(), 0);
    while index < chars.len() {
        let char = chars[index];
        if char == '%' && index + 1 < chars.len() {
            let directive = chars[index + 1];
            let Some(width) = directive_width(directive) else {
                return Err(MaskError(format!(
                    "%{directive} is not a fixed run of digits"
                )));
            };
            mask.extend(std::iter::repeat_n(DIGIT, width));
            index += 2;
        } else {
            if char == DIGIT {
                return Err(MaskError(format!(
                    "{format:?} has a literal {DIGIT}, which a mask cannot tell from a digit"
                )));
            }
            mask.push(char);
            index += 1;
        }
    }
    Ok(mask)
}

fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

/// An input line of digits in fixed places, typed over, never inserted into.
pub struct MaskedLine {
    pub line: InputLine,
    /// The shape: `9` a digit's place, anything else a literal.
    pub mask: Reactive<String>,
    /// Which digits a place takes, `0` to `radix - 1`, and what the plain
    /// stepping carries in.  Python's `base`: a markup property cannot be
    /// called that, since generated code keeps the name for the embedded
    /// component.
    pub radix: Reactive<i32>,
}

impl std::ops::Deref for MaskedLine {
    type Target = InputLine;

    fn deref(&self) -> &InputLine {
        &self.line
    }
}

impl MaskedLine {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, MaskedLine::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> MaskedLine {
        MaskedLine {
            line: InputLine::build(tree, id, geometry),
            mask: Reactive::new(String::new()).named("MaskedLine.mask"),
            radix: Reactive::new(10).named("MaskedLine.radix"),
        }
    }

    // -- the places ---------------------------------------------------------

    fn mask_chars(&self) -> Vec<char> {
        chars(&self.mask.get_untracked())
    }

    /// The indices a digit may go at.
    pub fn places(&self) -> Vec<usize> {
        self.mask_chars()
            .iter()
            .enumerate()
            .filter(|(_, char)| **char == DIGIT)
            .map(|(index, _)| index)
            .collect()
    }

    /// The mask with every place empty: what the first digit fills in.
    pub fn blank(&self) -> String {
        self.mask_chars()
            .iter()
            .map(|&char| if char == DIGIT { ' ' } else { char })
            .collect()
    }

    /// The first place at or past `index` going forward, or at or before it
    /// going back; `None` if there is none.
    fn place_from(&self, index: isize, forward: bool) -> Option<usize> {
        let places = self.places();
        if forward {
            places.into_iter().find(|&place| place as isize >= index)
        } else {
            places
                .into_iter()
                .rev()
                .find(|&place| place as isize <= index)
        }
    }

    /// Put the caret on a place: the one it is on, or the next, or the last.
    fn settle(&self) {
        let places = self.places();
        let Some(&last) = places.last() else {
            return;
        };
        let place = self.place_from(self.cursor.get_untracked() as isize, true);
        self.cursor.set(place.unwrap_or(last));
        self.anchor.set(None);
    }

    /// The value, or the blank mask while it is not the mask's length.
    fn full_value(&self) -> Vec<char> {
        let value = chars(&self.value.get_untracked());
        if value.len() == self.mask_chars().len() {
            value
        } else {
            chars(&self.blank())
        }
    }

    // -- input --------------------------------------------------------------

    /// Whether `char` is a digit this line's base has.
    pub fn accepts(&self, char: char) -> bool {
        char.to_digit(10)
            .is_some_and(|digit| (digit as i32) < self.radix.get_untracked())
    }

    /// `digit` over the place under the caret, and the caret on to the next.
    pub fn type_digit(&self, digit: char) {
        if self.places().is_empty() || !self.accepts(digit) {
            return;
        }
        let mut value = self.full_value();
        self.settle();
        let at = self.cursor.get_untracked();
        value[at] = digit;
        self.value.set(value.into_iter().collect());
        let later = self.place_from(at as isize + 1, true);
        self.cursor.set(later.unwrap_or(at));
        self.anchor.set(None);
    }

    /// Blank the place under the caret; the line is empty once every place
    /// is.
    pub fn blank_place(&self) {
        if chars(&self.value.get_untracked()).len() != self.mask_chars().len() {
            return;
        }
        self.settle();
        let at = self.cursor.get_untracked();
        let mut value = chars(&self.value.get_untracked());
        value[at] = ' ';
        let value: String = value.into_iter().collect();
        self.value.set(if value == self.blank() {
            String::new()
        } else {
            value
        });
        self.cursor.set(at);
    }

    /// Step the number under the caret by `delta` times the place's value.
    ///
    /// The button's picker answers when there is one; otherwise the run of
    /// digits around the caret is a number on its own, blanks reading as 0.
    pub fn step_place(&self, tree: &Tree, delta: i32) {
        if self.places().is_empty() {
            return;
        }
        self.settle();
        let at = self.cursor.get_untracked();
        let value = self.value.get_untracked();
        let stepped = self
            .history
            .and_then(|button| History::handle_of(tree, button))
            .and_then(|handle| handle.step(&value, at, delta))
            .unwrap_or_else(|| self.step_run(at, delta));
        self.value.set(stepped);
        self.cursor.set(at);
    }

    /// The value with the digit run around `at` stepped, carrying and
    /// wrapping within it.
    fn step_run(&self, at: usize, delta: i32) -> String {
        let value = self.full_value();
        let mask = self.mask_chars();
        let mut start = at;
        while start > 0 && mask[start - 1] == DIGIT {
            start -= 1;
        }
        let mut stop = at + 1;
        while stop < mask.len() && mask[stop] == DIGIT {
            stop += 1;
        }
        let radix = i64::from(self.radix.get_untracked());
        let width = (stop - start) as u32;
        let mut number: i64 = 0;
        for &char in &value[start..stop] {
            let digit = if self.accepts(char) {
                i64::from(char.to_digit(10).unwrap_or(0))
            } else {
                0
            };
            number = number * radix + digit;
        }
        let modulus = radix.pow(width);
        number =
            (number + i64::from(delta) * radix.pow((stop - 1 - at) as u32)).rem_euclid(modulus);
        let mut digits = Vec::new();
        for _ in 0..width {
            digits.push(char::from_digit((number % radix) as u32, 10).unwrap_or('0'));
            number /= radix;
        }
        digits.reverse();
        value[..start]
            .iter()
            .chain(digits.iter())
            .chain(value[stop..].iter())
            .collect()
    }

    fn take_key(&self, tree: &Tree, event: &KeyEvent) -> bool {
        let steps = [("up", 1), ("down", -1), ("pageup", 10), ("pagedown", -10)];
        let name = event.name();
        if let Some(&(_, delta)) = steps.iter().find(|(key, _)| *key == name) {
            self.step_place(tree, delta);
            return true;
        }
        if event.is_printable()
            && let Some(char) = event.char
            && self.accepts(char)
        {
            self.type_digit(char);
        } else if event.matches(&["delete"]) {
            self.blank_place();
        } else if event.matches(&["backspace"]) {
            self.blank_place();
            self.step_back();
        } else if event.matches(&["left"]) {
            self.step_back();
        } else if event.matches(&["home", "end"]) {
            let places = self.places();
            let place = if event.matches(&["home"]) {
                places.first()
            } else {
                places.last()
            };
            if let Some(&place) = place {
                self.cursor.set(place);
            }
            self.anchor.set(None);
        } else if event.matches(&["right"]) {
            self.settle();
            if let Some(later) = self.place_from(self.cursor.get_untracked() as isize + 1, true) {
                self.cursor.set(later);
            }
        }
        // Anything else is refused, and taken so nothing behind acts on it.
        true
    }

    /// The caret a place back, if there is one.
    fn step_back(&self) {
        self.settle();
        if let Some(earlier) = self.place_from(self.cursor.get_untracked() as isize - 1, false) {
            self.cursor.set(earlier);
        }
    }

    /// Nothing is selected in a masked line: the caret goes to the first
    /// place.
    pub fn select_all(&self) {
        self.cursor.set(0);
        self.settle();
    }

    fn is_inert(&self) -> bool {
        self.line.control().geometry.inert.get_untracked()
    }
}

impl Widget for MaskedLine {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.line.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.line)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.line)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["MaskedLine"];
        names.extend(InputLineMarkup::TYPE_NAMES);
        names
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.line.mounted(id, tree);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if self.is_inert() {
            return handled(false);
        }
        if event.matches(&["alt+down"]) {
            return self.line.on_key(id, tree, event);
        }
        if event.alt || event.matches(&["tab", "shift+tab", "escape", "enter"]) {
            return handled(false);
        }
        handled(self.take_key(tree, event))
    }

    fn on_paste<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a PasteEvent,
    ) -> Handled<'a> {
        handled(!self.is_inert())
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if self.is_inert() || event.button != MouseButton::Left {
            return handled(false);
        }
        if event.action == MouseAction::Press {
            tree.focus(id);
            let last = self.mask_chars().len().saturating_sub(1);
            self.cursor
                .set(self.line.index_at(event.x, TEXT_ORIGIN).min(last));
            self.settle();
        }
        handled(true)
    }

    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        handled(!self.is_inert())
    }

    /// A shortcut aimed at the line puts the keyboard in it, on the first
    /// place: the line's own `select_all`.
    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if let Some(activate) = event.downcast_ref::<ActivateEvent>()
            && activate.reaches(self.line.control().shortcut_match(&activate.letter))
        {
            let taken = tree.focus(id);
            if taken {
                self.select_all();
            }
            return handled(taken);
        }
        self.line.on_custom_event(id, tree, event)
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.line.cursor_position()
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.line.render(frame, surface);
        let room = self.room();
        if self.value.get().is_empty() && room > 0 {
            surface.draw_text(1, 0, &self.blank(), frame.style, Some(room as i32));
        }
    }
}
