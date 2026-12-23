//! The `▐↓▌` beside a time line, and the clock face it drops.
//!
//! Neither DOS Navigator nor Turbo Vision had one; it is the calendar's
//! companion, and built the same way (see
//! [`date_button`](crate::widgets::dialog::date_button)).
//!
//! * **The button reads the line by its `time_format`** (`%H:%M:%S` unless
//!   told) and opens on that time, or on the present one; choosing writes it
//!   back in the same format.  A format without `%S` drops seconds from the
//!   face too.
//! * **Alt+Down in the line drops the face, as a click does.**  **Up and
//!   Down in the line step the time** ([`TimeButton::step`]) by the value of
//!   the place under the caret, carrying as a clock does and wrapping round
//!   the day: `23:59:30` and a minute is `00:00:30`.  A line that does not
//!   read as a time yet starts from now.
//! * **The keys**: Left, Right, Tab and Shift+Tab pick the hours, minutes or
//!   seconds; Up and Down step the one picked by one, PgUp and PgDn by ten,
//!   wrapping round; two digits typed set it and go on to the next; `N` is
//!   now.  Enter chooses; Esc leaves the line as it was.
//! * **The mouse**: a click on a number picks it, a click on the `▲` or `▼`
//!   over and under it steps it, and the wheel over a number steps that one.

use std::rc::Rc;

use navkit::events::{KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};

use crate::datetime::{TimeOfDay, format_time, now, parse};
use crate::widgets::dialog::drop_down::DropDown;
use crate::widgets::dialog::history::{History, HistoryHandle, Picker, close};
use crate::widgets::dialog::masked_line::spans;

/// Over and under the number picked, and what an ASCII terminal gets.
pub const ARROWS: [[char; 2]; 2] = [['▲', '▼'], ['^', 'v']];

/// How far each of hours, minutes and seconds goes before it wraps.
pub const LIMITS: [u32; 3] = [24, 60, 60];

/// What a face does with the time chosen on it: Python's `button.pick`.
pub type PickTime = Rc<dyn Fn(&mut Tree, TimeOfDay)>;

/// Hours, minutes and perhaps seconds, framed and modal, one of them picked.
pub struct TimePicker {
    pub geometry: Geometry,
    /// The hours, minutes and seconds.
    pub values: Reactive<[u32; 3]>,
    /// Which of them the keys step: 0, 1 or 2.
    pub column: Reactive<usize>,
    /// Whether the seconds are shown and stepped.
    pub seconds: Reactive<bool>,
    /// What the chosen time goes to, or `None`.
    pub on_pick: Option<PickTime>,
    /// The first digit typed into the column, waiting for its second.
    typed: Option<u32>,
    /// Modal, its shadow, and closed by a click past it.
    pub base: DropDown,
}

impl TimePicker {
    /// The frame and three rows: the up arrow, the numbers, the down arrow.
    pub const HEIGHT: i32 = 5;

    /// A face on `when`, or on now, handing what is chosen to `on_pick`;
    /// made, not shown.
    pub fn insert(
        tree: &mut Tree,
        frame: Frame,
        on_pick: Option<PickTime>,
        when: Option<TimeOfDay>,
        seconds: bool,
    ) -> WidgetId {
        tree.insert_building(frame, move |tree, id, geometry| {
            let when = when.unwrap_or_else(now);
            TimePicker {
                base: DropDown::build(tree, id, geometry),
                geometry,
                values: Reactive::new([
                    when.hour,
                    when.minute,
                    if seconds { when.second } else { 0 },
                ])
                .named("TimePicker.values"),
                column: Reactive::new(0).named("TimePicker.column"),
                seconds: Reactive::new(seconds).named("TimePicker.seconds"),
                on_pick,
                typed: None,
            }
        })
    }

    /// ` 14 : 25 : 57 ` inside the frame, or without its last third.
    pub fn width_for(seconds: bool) -> i32 {
        if seconds { 16 } else { 11 }
    }

    // -- the model ----------------------------------------------------------

    /// How many numbers the face shows.
    pub fn columns(&self) -> usize {
        if self.seconds.get() { 3 } else { 2 }
    }

    /// The time on the face.
    pub fn time(&self) -> TimeOfDay {
        let [hour, minute, second] = self.values.get_untracked();
        TimeOfDay {
            hour,
            minute,
            second,
        }
    }

    /// Step number `column` (the picked one if `None`) by `delta`, wrapping
    /// round its limit.
    pub fn step(&mut self, delta: i32, column: Option<usize>) {
        let column = column.unwrap_or_else(|| self.column.get_untracked());
        let mut values = self.values.get_untracked();
        let limit = LIMITS[column] as i32;
        values[column] = (values[column] as i32 + delta).rem_euclid(limit) as u32;
        self.values.set(values);
        self.typed = None;
    }

    /// Pick number `column`, kept within those shown.
    pub fn pick(&mut self, column: isize) {
        let last = self.columns() as isize - 1;
        self.column.set(column.clamp(0, last) as usize);
        self.typed = None;
    }

    /// A digit typed: the first sets the number, the second finishes it.
    pub fn type_digit(&mut self, digit: u32) {
        let column = self.column.get_untracked();
        let mut values = self.values.get_untracked();
        if let Some(first) = self.typed {
            let number = first * 10 + digit;
            values[column] = if number < LIMITS[column] {
                number
            } else {
                digit
            };
            self.values.set(values);
            let next = if column + 1 < self.columns() {
                column + 1
            } else {
                column
            };
            self.pick(next as isize);
        } else {
            values[column] = digit;
            self.values.set(values);
            self.typed = Some(digit);
        }
    }

    /// The time goes into the line, and the face comes down.
    pub fn choose(&self, id: WidgetId, tree: &mut Tree) {
        close(id, tree);
        if let Some(pick) = &self.on_pick {
            pick(tree, self.time());
        }
    }

    /// The number painted at column `x`, if any.
    pub fn column_at(&self, x: i32) -> Option<usize> {
        (0..self.columns()).find(|&column| {
            let start = 2 + 5 * column as i32;
            (start..=start + 1).contains(&x)
        })
    }

    fn take_key(&mut self, id: WidgetId, tree: &mut Tree, event: &KeyEvent) {
        let column = self.column.get_untracked() as isize;
        if event.matches(&["escape"]) {
            close(id, tree);
        } else if event.matches(&["enter"]) {
            self.choose(id, tree);
        } else if event.matches(&["up"]) {
            self.step(1, None);
        } else if event.matches(&["down"]) {
            self.step(-1, None);
        } else if event.matches(&["pageup"]) {
            self.step(10, None);
        } else if event.matches(&["pagedown"]) {
            self.step(-10, None);
        } else if event.matches(&["left", "shift+tab"]) {
            self.pick(column - 1);
        } else if event.matches(&["right", "tab"]) {
            self.pick(column + 1);
        } else if event.matches(&["home"]) {
            self.pick(0);
        } else if event.matches(&["end"]) {
            self.pick(self.columns() as isize - 1);
        } else if let Some(digit) = event
            .char
            .filter(|_| event.is_printable())
            .and_then(|char| char.to_digit(10))
        {
            self.type_digit(digit);
        } else if matches!(event.char, Some('n' | 'N')) {
            let now = now();
            let seconds = if self.seconds.get_untracked() {
                now.second
            } else {
                0
            };
            self.values.set([now.hour, now.minute, seconds]);
            self.typed = None;
        }
    }

    fn take_press(&mut self, event: &MouseClickEvent) {
        let column = self.column_at(event.x);
        if event.is_wheel() {
            if let Some(column) = column {
                let delta = if event.button == MouseButton::WheelUp {
                    1
                } else {
                    -1
                };
                self.step(delta, Some(column));
            }
            return;
        }
        let Some(column) = column else {
            return;
        };
        if event.action != MouseAction::Press || event.button != MouseButton::Left {
            return;
        }
        self.pick(column as isize);
        if event.y == 1 {
            self.step(1, None);
        } else if event.y == 3 {
            self.step(-1, None);
        }
    }
}

impl Widget for TimePicker {
    fn parts(&self) -> &'static [&'static str] {
        &["value", "separator", "arrow"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    /// Keep the rectangle the button worked out.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn type_names(&self) -> Vec<&'static str> {
        vec!["TimePicker", "DropDown"]
    }

    /// A modal face keeps every key: nothing behind it may act.
    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.take_key(id, tree, event);
        handled(true)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.take_press(event);
        handled(true)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 2 || frame.height < 2 {
            return;
        }
        let geometry = self.geometry;
        surface.draw_box(
            0,
            0,
            frame.width,
            frame.height,
            frame.style,
            geometry.box_charset(),
            Some(' '),
        );
        let arrows = ARROWS[usize::from(geometry.glyphs() < GLYPHS_UNICODE)];
        let arrow = geometry.part_style("arrow", &[], &[]);
        let picked = self.column.get();
        let x = 2 + 5 * picked as i32;
        surface.draw_text(x, 1, &arrows[0].to_string().repeat(2), arrow, None);
        surface.draw_text(x, 3, &arrows[1].to_string().repeat(2), arrow, None);
        let separator = geometry.part_style("separator", &[], &[]);
        let values = self.values.get();
        for (column, value) in values.iter().enumerate().take(self.columns()) {
            if column > 0 {
                surface.draw_text(5 * column as i32, 2, ":", separator, None);
            }
            surface.draw_text(
                2 + 5 * column as i32,
                2,
                &format!("{value:02}"),
                geometry.part_style("value", &[], &[("selected", column == picked)]),
                None,
            );
        }
    }
}

/// Three cells beside a time line, and the face they drop.
pub struct TimeButton {
    pub base: History,
    /// How the line spells a time: `strftime`'s directives.
    pub time_format: Reactive<String>,
}

impl std::ops::Deref for TimeButton {
    type Target = History;

    fn deref(&self) -> &History {
        &self.base
    }
}

impl TimeButton {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, TimeButton::new)
    }

    /// A button on `geometry`, its picker the clock face.
    pub fn new(geometry: Geometry) -> TimeButton {
        let time_format = Reactive::new("%H:%M:%S".to_string()).named("TimeButton.time_format");
        let mut base = History::new(geometry);
        base.picker = Some(Picker {
            open: Rc::new(move |handle, tree, text| open_face(handle, tree, text, time_format)),
            step: Rc::new(move |text, index, delta| {
                TimeButton::step_with(&time_format.get_untracked(), text, index, delta)
            }),
        });
        TimeButton { base, time_format }
    }

    /// The time `text` names in `time_format`, or `None`.
    pub fn parse(&self, text: &str) -> Option<TimeOfDay> {
        parse_time(&self.time_format.get_untracked(), text)
    }

    /// `text` with its time stepped by `delta` at the place `index`.
    ///
    /// Now, if `text` is not a time yet.  `None` for a place no directive
    /// covers, which leaves the line to step it as a number.
    pub fn step(&self, text: &str, index: usize, delta: i32) -> Option<String> {
        TimeButton::step_with(&self.time_format.get_untracked(), text, index, delta)
    }

    fn step_with(format: &str, text: &str, index: usize, delta: i32) -> Option<String> {
        let Some(when) = parse_time(format, text) else {
            return Some(format_time(format, now()));
        };
        for (start, length, directive) in spans(format) {
            let unit = match directive {
                'H' => 3600,
                'M' => 60,
                'S' => 1,
                _ => continue,
            };
            if (start..start + length).contains(&index) {
                let amount =
                    i64::from(delta) * 10_i64.pow((start + length - 1 - index) as u32) * unit;
                let stepped = TimeOfDay::from_seconds(i64::from(when.seconds()) + amount);
                return Some(format_time(format, stepped));
            }
        }
        None
    }
}

/// The time `text`, stripped, names in `format`.
fn parse_time(format: &str, text: &str) -> Option<TimeOfDay> {
    parse(text.trim(), format).map(|(_, time)| time)
}

/// Drop the face on the line's time, or on now.  `None` if it cannot.
fn open_face(
    handle: &HistoryHandle,
    tree: &mut Tree,
    text: &str,
    time_format: Reactive<String>,
) -> Option<WidgetId> {
    let format = time_format.get_untracked();
    let seconds = format.contains("%S");
    let chooser = handle.clone();
    let pick: PickTime = Rc::new(move |tree, when| {
        chooser.choose(tree, format_time(&time_format.get_untracked(), when));
    });
    let popup = TimePicker::insert(
        tree,
        Frame::default(),
        Some(pick),
        parse_time(&format, text),
        seconds,
    );
    let width = TimePicker::width_for(seconds);
    let (x, y) = handle.popup_origin(tree, width, TimePicker::HEIGHT);
    let geometry = tree.geometry(popup);
    geometry.x.bind(move || x);
    geometry.y.bind(move || y);
    geometry.width.bind(move || width);
    geometry.height.bind(|| TimePicker::HEIGHT);
    tree.overlay(popup);
    Some(popup)
}

impl Widget for TimeButton {
    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.base.mounted(id, tree);
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.base.unmounting(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.base.render(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["TimeButton", "History"]
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.base.on_mouse_click(id, tree, event)
    }
}
