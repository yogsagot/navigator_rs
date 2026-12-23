//! The `▐↓▌` beside a date line, and the calendar it drops.
//!
//! Not DOS Navigator's, which had no calendar, but Turbo Vision's: the
//! `TCalendarView` of Borland's TVDEMO -- the month and year on the top row
//! between two arrows that turn the month, the weekday names under it, and
//! the days in a grid of six weeks.  What it adds is a cursor, because the
//! demo's calendar only looked and this one chooses.
//!
//! * **The button is [`History`]'s three cells**, and finds its line the
//!   same way.  It reads the line's text by its `date_format` (`strftime`'s
//!   spelling, `%d-%m-%Y` unless told) and opens on that day, or on today
//!   when the line holds none; choosing writes the day back in the same
//!   format.
//! * **Alt+Down in the line drops the calendar**, as a click does.  **Up and
//!   Down in the line step the date** ([`DateButton::step`]) by the value of
//!   the place under the caret -- a day or ten on the day, a month or ten on
//!   the month, a year to a thousand on the year -- carrying as a calendar
//!   does: `31-10` and a day is `01-11`, `31-01` and a month is `28-02`.  A
//!   line that does not read as a date yet starts from today.
//! * **The keys**: the arrows move a day or a week, PgUp and PgDn a month,
//!   Ctrl+PgUp and Ctrl+PgDn a year, Home and End to the month's first and
//!   last day, `T` to today.  Enter or Space chooses; Esc leaves the line as
//!   it was.
//! * **The mouse**: a click on a day chooses it, a click on an arrow or the
//!   wheel turns the month.
//! * **The month and the year are picked too.**  A click on either in the
//!   top row drops a list of them over it -- the twelve months, or two
//!   hundred years around the one shown -- that typing searches as a choices
//!   list does, so `19` finds the nineteen-hundreds.  From the keys, `M` and
//!   `Y` drop them, and Tab and Shift+Tab move between the days, the month
//!   and the year: on the month or the year, Left and Right step it, Enter or
//!   Down drops its list, and Home and End go to January and December -- on
//!   the year, to its first day and its last.  A pick puts the keys back on
//!   the days, so Enter then chooses.
//! * **Weeks start on Monday**, ISO's order, where TVDEMO's started on
//!   Sunday; `first_weekday` says otherwise.  Today is marked in the `today`
//!   state.
//!
//! Rust alone, as Python's is.  Python's `DateButton` overrides `History`'s
//! `open`, `step` and `record`; here it hands its base a
//! [`crate::widgets::dialog::history::Picker`] that does those, and
//! the calendar gets what to do with a chosen day as a closure (Python's
//! `button.pick`).

use std::rc::Rc;

use navkit::events::{KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};

use crate::datetime::{
    DAY_ABBREVIATIONS, Date, MAX_YEAR, MIN_YEAR, MONTH_NAMES, days_in_month, format_date, parse,
    today,
};
use crate::widgets::dialog::drop_down::DropDown;
use crate::widgets::dialog::history::Chooser;
use crate::widgets::dialog::history::{History, HistoryHandle, HistoryList, Picker, close};
use crate::widgets::dialog::list_viewer::Item;
use crate::widgets::dialog::masked_line::spans;

/// The month arrows, and what an ASCII terminal gets instead.
pub const ARROWS: [[char; 2]; 2] = [['◄', '►'], ['<', '>']];

/// How many years either side of the one shown the year list offers.
pub const YEARS_AROUND: i32 = 100;

/// Where the calendar's keys are: Python's `SECTIONS`, which Tab steps
/// through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Days,
    Month,
    Year,
}

impl Section {
    /// The one Tab (`forward`) or Shift+Tab goes to.
    fn next(self, forward: bool) -> Section {
        let order = [Section::Days, Section::Month, Section::Year];
        let index = order
            .iter()
            .position(|&section| section == self)
            .unwrap_or(0) as i32;
        order[(index + if forward { 1 } else { -1 }).rem_euclid(3) as usize]
    }
}

/// What a calendar does with the day chosen in it: Python's `button.pick`.
pub type PickDay = Rc<dyn Fn(&mut Tree, Date)>;

/// The month shown around `day`, as six weeks of seven, `None` outside it:
/// `calendar.Calendar(first_weekday).monthdatescalendar`, padded.
pub fn weeks(day: Date, first_weekday: u32) -> Vec<[Option<Date>; 7]> {
    let first = Date { day: 1, ..day };
    let lead = (first.weekday() + 7 - first_weekday % 7) % 7;
    let length = days_in_month(day.year, day.month);
    let mut found = Vec::new();
    let mut week = [None; 7];
    let mut column = lead as usize;
    for number in 1..=length {
        week[column] = Date::new(day.year, day.month, number);
        column += 1;
        if column == 7 {
            found.push(week);
            week = [None; 7];
            column = 0;
        }
    }
    if column > 0 {
        found.push(week);
    }
    while found.len() < 6 {
        found.push([None; 7]);
    }
    found
}

/// A month of days, framed and modal, with a cursor on one of them.
pub struct Calendar {
    pub geometry: Geometry,
    /// The day the cursor is on; the month shown is its month.
    pub day: Reactive<Date>,
    /// The first column's weekday: 0 is Monday, 6 is Sunday.
    pub first_weekday: Reactive<u32>,
    /// Where the keys are: the days, or the top row's month or year.
    pub section: Reactive<Section>,
    /// What the chosen day goes to, or `None` (Python's button stand-in).
    pub on_pick: Option<PickDay>,
    /// Modal, its shadow, and closed by a click past it.
    pub base: DropDown,
}

impl Calendar {
    /// Three columns a day, seven days, a blank either side and the frame.
    pub const WIDTH: i32 = 24;
    /// The frame, the month row, the weekday row and six weeks.
    pub const HEIGHT: i32 = 10;

    /// A calendar on `day`, or on today, handing what is chosen to
    /// `on_pick`; made, not shown.
    pub fn insert(
        tree: &mut Tree,
        frame: Frame,
        on_pick: Option<PickDay>,
        day: Option<Date>,
    ) -> WidgetId {
        tree.insert_building(frame, move |tree, id, geometry| Calendar {
            base: DropDown::build(tree, id, geometry),
            geometry,
            day: Reactive::new(day.unwrap_or_else(today)).named("Calendar.day"),
            first_weekday: Reactive::new(0).named("Calendar.first_weekday"),
            section: Reactive::new(Section::Days).named("Calendar.section"),
            on_pick,
        })
    }

    // -- the model ----------------------------------------------------------

    /// The month shown, as six weeks of seven, `None` outside it.
    pub fn weeks(&self) -> Vec<[Option<Date>; 7]> {
        weeks(self.day.get(), self.first_weekday.get())
    }

    /// The cursor `days` on, unless that leaves the years a date holds.
    pub fn move_days(&self, days: i64) {
        if let Some(day) = self.day.get_untracked().add_days(days) {
            self.day.set(day);
        }
    }

    /// The month shown `months` on, unless that leaves the years.
    pub fn turn(&self, months: i64) {
        turn(self.day, months);
    }

    // -- the top row --------------------------------------------------------

    /// Where the month's name and the year are painted, and what they say.
    pub fn title_spans(&self) -> ((i32, String), (i32, String)) {
        let day = self.day.get();
        let month = MONTH_NAMES[day.month as usize - 1].to_string();
        let year = day.year.to_string();
        let (month_length, year_length) = (month.len() as i32, year.len() as i32);
        let start = ((self.geometry.width.get() - month_length - 1 - year_length) / 2).max(1);
        ((start, month), (start + month_length + 1, year))
    }

    /// Drop the month list or the year list over its name, on the one shown.
    pub fn drop_list(&self, id: WidgetId, tree: &mut Tree, section: Section) -> Option<WidgetId> {
        let root = tree.root()?;
        self.section.set(section);
        let (day_cell, section_cell) = (self.day, self.section);
        let day = self.day.get_untracked();
        let (items, current, chooser): (Vec<String>, i32, Chooser) = if section == Section::Month {
            let items: Vec<String> = MONTH_NAMES.iter().map(|name| name.to_string()).collect();
            let names = items.clone();
            let chooser = Rc::new(move |_: &mut Tree, text: String| {
                let month = names.iter().position(|name| *name == text).unwrap_or(0) as i64 + 1;
                turn(day_cell, month - i64::from(day_cell.get_untracked().month));
                section_cell.set(Section::Days);
            });
            (items, day.month as i32 - 1, chooser)
        } else {
            let first = (day.year - YEARS_AROUND).max(MIN_YEAR);
            let last = (day.year + YEARS_AROUND).min(MAX_YEAR);
            let items = (first..=last).map(|year| year.to_string()).collect();
            let chooser = Rc::new(move |_: &mut Tree, text: String| {
                let year: i64 = text.parse().unwrap_or(0);
                turn(
                    day_cell,
                    12 * (year - i64::from(day_cell.get_untracked().year)),
                );
                section_cell.set(Section::Days);
            });
            (items, day.year - first, chooser)
        };
        // Over its own name, from the top row down, one column out each side
        // and room for the scroll bar; pushed in from the screen's edges.
        let ((month_x, _), (year_x, _)) = self.title_spans();
        let (ox, oy) = tree.offset(id);
        let widest = items
            .iter()
            .map(|item| item.chars().count())
            .max()
            .unwrap_or(0) as i32;
        // Wide enough for ` Search: 1985 ` on its bottom edge as well.
        let (width, height) = ((widest + 3).max(16), (items.len() as i32 + 2).min(14));
        let screen = tree.geometry(root);
        let (screen_width, screen_height) =
            (screen.width.get_untracked(), screen.height.get_untracked());
        let x = ox
            + self.geometry.x.get_untracked()
            + if section == Section::Month {
                month_x
            } else {
                year_x
            }
            - 1;
        let y = oy + self.geometry.y.get_untracked();
        let x = x.min(screen_width - width).max(0);
        let y = y.min(screen_height - height).max(0);
        let window = HistoryList::insert_choosing(tree, Frame::default(), chooser);
        let list = tree.get::<HistoryList>(window).expect("a HistoryList");
        list.list
            .items
            .set(items.into_iter().map(Item::new).collect());
        list.list.cursor.set(current);
        list.type_to_search.set(true);
        let geometry = tree.geometry(window);
        geometry.x.bind(move || x);
        geometry.y.bind(move || y);
        geometry.width.bind(move || width);
        geometry.height.bind(move || height);
        tree.overlay(window);
        Some(window)
    }

    /// The day goes into the line, and the calendar comes down.
    pub fn choose(&self, id: WidgetId, tree: &mut Tree) {
        close(id, tree);
        if let Some(pick) = &self.on_pick {
            pick(tree, self.day.get_untracked());
        }
    }

    /// The day painted at `x`, `y`, if any.
    pub fn day_at(&self, x: i32, y: i32) -> Option<Date> {
        let (row, column) = (y - 3, (x - 1).div_euclid(3));
        if !((0..6).contains(&row) && (0..7).contains(&column) && (1..1 + 3 * 7).contains(&x)) {
            return None;
        }
        self.weeks()[row as usize][column as usize]
    }

    fn take_key(&self, id: WidgetId, tree: &mut Tree, event: &KeyEvent) {
        let day = self.day.get_untracked();
        let section = self.section.get_untracked();
        let letter = event.char.map(|char| char.to_ascii_lowercase());
        if event.matches(&["escape"]) {
            close(id, tree);
        } else if event.matches(&["tab", "shift+tab"]) {
            self.section.set(section.next(!event.shift));
        } else if letter == Some('m') {
            self.drop_list(id, tree, Section::Month);
        } else if letter == Some('y') {
            self.drop_list(id, tree, Section::Year);
        } else if section != Section::Days {
            // The month or the year: stepped, or its list dropped.
            let months = if section == Section::Month { 1 } else { 12 };
            if event.matches(&["enter", "space", "down"]) {
                self.drop_list(id, tree, section);
            } else if event.matches(&["left"]) {
                self.turn(-months);
            } else if event.matches(&["right"]) {
                self.turn(months);
            } else if event.matches(&["home", "end"]) {
                // The year's first or last month; on the year, its first or
                // last day.
                let last = event.matches(&["end"]);
                if section == Section::Month {
                    self.turn(if last { 12 } else { 1 } - i64::from(day.month));
                } else if let Some(end) = Date::new(
                    day.year,
                    if last { 12 } else { 1 },
                    if last { 31 } else { 1 },
                ) {
                    self.day.set(end);
                }
            }
        } else if event.matches(&["enter", "space"]) {
            self.choose(id, tree);
        } else if event.matches(&["left"]) {
            self.move_days(-1);
        } else if event.matches(&["right"]) {
            self.move_days(1);
        } else if event.matches(&["up"]) {
            self.move_days(-7);
        } else if event.matches(&["down"]) {
            self.move_days(7);
        } else if event.matches(&["pageup"]) {
            self.turn(-1);
        } else if event.matches(&["pagedown"]) {
            self.turn(1);
        } else if event.matches(&["ctrl+pageup"]) {
            self.turn(-12);
        } else if event.matches(&["ctrl+pagedown"]) {
            self.turn(12);
        } else if event.matches(&["home"]) {
            self.day.set(Date { day: 1, ..day });
        } else if event.matches(&["end"]) {
            self.day.set(Date {
                day: days_in_month(day.year, day.month),
                ..day
            });
        } else if letter == Some('t') {
            self.day.set(today());
        }
    }

    fn take_press(&self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) {
        if event.is_wheel() {
            self.turn(if event.button == MouseButton::WheelUp {
                -1
            } else {
                1
            });
            return;
        }
        if event.action != MouseAction::Press || event.button != MouseButton::Left {
            return;
        }
        let ((month_x, month), (year_x, year)) = self.title_spans();
        let width = self.geometry.width.get_untracked();
        let (x, y) = (event.x, event.y);
        let within =
            |start: i32, text: &str| (start..start + text.chars().count() as i32).contains(&x);
        if y == 1 && (1..=3).contains(&x) {
            self.turn(-1);
        } else if y == 1 && (width - 4..=width - 2).contains(&x) {
            self.turn(1);
        } else if y == 1 && within(month_x, &month) {
            self.drop_list(id, tree, Section::Month);
        } else if y == 1 && within(year_x, &year) {
            self.drop_list(id, tree, Section::Year);
        } else if let Some(day) = self.day_at(x, y) {
            self.day.set(day);
            self.choose(id, tree);
        }
    }
}

/// `day`'s month `months` on, unless that leaves the years a date holds.
fn turn(day: Reactive<Date>, months: i64) {
    if let Some(turned) = day.get_untracked().add_months(months) {
        day.set(turned);
    }
}

impl Widget for Calendar {
    fn parts(&self) -> &'static [&'static str] {
        &["title", "arrow", "weekday", "day"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    /// Keep the rectangle the button worked out; a cascade must not refit it.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn type_names(&self) -> Vec<&'static str> {
        vec!["Calendar", "DropDown"]
    }

    /// A modal calendar keeps every key: nothing behind it may act.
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
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.take_press(id, tree, event);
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
        let day = self.day.get();
        let section = self.section.get();
        let arrows = ARROWS[usize::from(geometry.glyphs() < GLYPHS_UNICODE)];
        let arrow = geometry.part_style("arrow", &[], &[]);
        surface.set_cell(2, 1, arrows[0], arrow);
        surface.set_cell(frame.width - 3, 1, arrows[1], arrow);
        let ((month_x, month), (year_x, year)) = self.title_spans();
        let title = |selected| geometry.part_style("title", &[], &[("selected", selected)]);
        surface.draw_text(month_x, 1, &month, title(section == Section::Month), None);
        surface.draw_text(year_x, 1, &year, title(section == Section::Year), None);
        let first_weekday = self.first_weekday.get();
        let weekday = geometry.part_style("weekday", &[], &[]);
        for column in 0..7 {
            let name = &DAY_ABBREVIATIONS[((first_weekday + column) % 7) as usize][..2];
            surface.draw_text(2 + 3 * column as i32, 2, name, weekday, None);
        }
        let today = today();
        for (row, week) in self.weeks().iter().enumerate() {
            for (column, cell) in week.iter().enumerate() {
                let Some(cell) = cell else {
                    continue;
                };
                let style = geometry.part_style(
                    "day",
                    &[],
                    &[
                        ("selected", *cell == day && section == Section::Days),
                        ("today", *cell == today),
                    ],
                );
                surface.draw_text(
                    1 + 3 * column as i32,
                    3 + row as i32,
                    &format!("{:>3}", cell.day),
                    style,
                    None,
                );
            }
        }
    }
}

/// Three cells beside a date line, and the calendar they drop.
pub struct DateButton {
    pub base: History,
    /// How the line spells a date: `strftime`'s directives.
    pub date_format: Reactive<String>,
}

impl std::ops::Deref for DateButton {
    type Target = History;

    fn deref(&self) -> &History {
        &self.base
    }
}

impl DateButton {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, DateButton::new)
    }

    /// A button on `geometry`, its picker the calendar.
    pub fn new(geometry: Geometry) -> DateButton {
        let date_format = Reactive::new("%d-%m-%Y".to_string()).named("DateButton.date_format");
        let mut base = History::new(geometry);
        base.picker = Some(Picker {
            open: Rc::new(move |handle, tree, text| open_calendar(handle, tree, text, date_format)),
            step: Rc::new(move |text, index, delta| {
                DateButton::step_with(&date_format.get_untracked(), text, index, delta)
            }),
        });
        DateButton { base, date_format }
    }

    /// The day `text` names in `date_format`, or `None`.
    pub fn parse(&self, text: &str) -> Option<Date> {
        parse_date(&self.date_format.get_untracked(), text)
    }

    /// `text` with its date stepped by `delta` at the place `index`.
    ///
    /// Today, if `text` is not a date yet; `text` unchanged if the step
    /// would leave the years a date can hold.  `None` for a place no
    /// directive covers, which leaves the line to step it as a number.
    pub fn step(&self, text: &str, index: usize, delta: i32) -> Option<String> {
        DateButton::step_with(&self.date_format.get_untracked(), text, index, delta)
    }

    fn step_with(format: &str, text: &str, index: usize, delta: i32) -> Option<String> {
        let Some(day) = parse_date(format, text) else {
            return Some(format_date(format, today()));
        };
        for (start, length, directive) in spans(format) {
            if (start..start + length).contains(&index) {
                let amount = i64::from(delta) * 10_i64.pow((start + length - 1 - index) as u32);
                let stepped = match directive {
                    'd' => day.add_days(amount),
                    'm' => day.add_months(amount),
                    'Y' | 'y' => day.add_months(12 * amount),
                    _ => return None,
                };
                return Some(match stepped {
                    Some(stepped) => format_date(format, stepped),
                    None => text.to_string(),
                });
            }
        }
        None
    }
}

/// The day `text`, stripped, names in `format`.
fn parse_date(format: &str, text: &str) -> Option<Date> {
    parse(text.trim(), format).map(|(day, _)| day)
}

/// Drop the calendar on the line's day, or on today.  `None` if it cannot.
fn open_calendar(
    handle: &HistoryHandle,
    tree: &mut Tree,
    text: &str,
    date_format: Reactive<String>,
) -> Option<WidgetId> {
    let format = date_format.get_untracked();
    let chooser = handle.clone();
    let pick: PickDay = Rc::new(move |tree, day| {
        chooser.choose(tree, format_date(&date_format.get_untracked(), day));
    });
    let popup = Calendar::insert(
        tree,
        Frame::default(),
        Some(pick),
        parse_date(&format, text),
    );
    let (x, y) = handle.popup_origin(tree, Calendar::WIDTH, Calendar::HEIGHT);
    let geometry = tree.geometry(popup);
    geometry.x.bind(move || x);
    geometry.y.bind(move || y);
    geometry.width.bind(|| Calendar::WIDTH);
    geometry.height.bind(|| Calendar::HEIGHT);
    tree.overlay(popup);
    Some(popup)
}

impl Widget for DateButton {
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
        vec!["DateButton", "History"]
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
