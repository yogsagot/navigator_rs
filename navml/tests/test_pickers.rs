//! The calendar and the clock face a date or time line's `▐↓▌` drops, the
//! masked line they fill, and the choices list.
//!
//! Python's `tests/test_pickers.py`.  Where Python calls a widget's
//! `on_key` with no application, a test here mounts the widget alone as the
//! root and hands keys through the application's own routing; where Python
//! runs a dialog on a real loop, [`Picking`] overlays one on a root and
//! delivers events with `handle_now`, as navml's other tests do.  The wall
//! clock is pinned, so `today` is a known day.

use std::cell::RefCell;
use std::rc::Rc;

use navkit::events::{MouseAction, MouseButton, MouseClickEvent, PasteEvent};
use navkit::style::DEFAULT_STYLE;
use navkit::testing::{FakeTerminal, NoHooks, awaited, key, settle};
use navkit::{
    Application, Container, Event, Frame, KeyEvent, ScreenBuffer, Surface, Tree, WidgetId,
};
use navml::datetime::{Date, TimeOfDay, set_clock, today};
use navml::widgets::dialog::date_button::Section;
use navml::widgets::dialog::history::HistoryList;
use navml::widgets::dialog::masked_line::mask_for;
use navml::widgets::{
    Calendar, DateButton, DateField, Dialog, InputLine, MaskedLine, TimeButton, TimeField,
    TimePicker,
};

fn date(year: i32, month: u32, day: u32) -> Date {
    Date::new(year, month, day).unwrap()
}

fn time(hour: u32, minute: u32, second: u32) -> TimeOfDay {
    TimeOfDay::new(hour, minute, second).unwrap()
}

/// The day the clock is pinned to: a Wednesday.
fn pin_clock() {
    set_clock(Some((date(2026, 12, 23), time(16, 54, 0))));
}

fn at(x: i32, y: i32, width: i32, height: i32) -> Frame {
    Frame {
        x,
        y,
        width,
        height,
        ..Frame::default()
    }
}

fn typed(char: char) -> KeyEvent {
    KeyEvent {
        char: Some(char),
        ..key(&char.to_string())
    }
}

fn shifted(name: &str) -> KeyEvent {
    KeyEvent {
        shift: true,
        ..key(name)
    }
}

fn ctrl(name: &str) -> KeyEvent {
    KeyEvent {
        ctrl: true,
        ..key(name)
    }
}

fn alt(name: &str) -> KeyEvent {
    KeyEvent {
        alt: true,
        ..key(name)
    }
}

fn click(x: i32, y: i32, button: MouseButton) -> Event {
    Event::MouseClick(MouseClickEvent {
        x,
        y,
        button,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    })
}

/// One widget, mounted alone as the root of an 80x24 screen.
struct Alone {
    app: Application<NoHooks>,
    id: WidgetId,
}

impl Alone {
    fn new(insert: impl FnOnce(&mut Tree) -> WidgetId, width: i32, height: i32) -> Alone {
        pin_clock();
        let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(80, 24));
        let id = insert(&mut app.context.tree);
        app.set_root(Some(id));
        let geometry = app.context.tree.geometry(id);
        geometry.x.set(0);
        geometry.y.set(0);
        geometry.width.set(width);
        geometry.height.set(height);
        app.context.tree.focus(id);
        settle();
        Alone { app, id }
    }

    fn tree(&self) -> &Tree {
        &self.app.context.tree
    }

    /// Every key is taken: Python's `keys` asserts `on_key` answers true.
    fn keys(&mut self, events: impl IntoIterator<Item = KeyEvent>) {
        for event in events {
            let id = self.id;
            let taken = awaited(async {
                let mut widget = self.app.context.tree.lift_widget(id).unwrap();
                let taken = widget.on_key(id, &mut self.app.context.tree, &event).await;
                self.app.context.tree.restore_widget(id, widget);
                taken
            });
            assert!(taken, "{event:?} was not taken");
            settle();
        }
    }

    fn answer(&mut self, event: KeyEvent) -> bool {
        let id = self.id;
        let taken = awaited(async {
            let mut widget = self.app.context.tree.lift_widget(id).unwrap();
            let taken = widget.on_key(id, &mut self.app.context.tree, &event).await;
            self.app.context.tree.restore_widget(id, widget);
            taken
        });
        settle();
        taken
    }

    fn handle(&mut self, events: impl IntoIterator<Item = Event>) {
        for event in events {
            awaited(self.app.handle_now(event));
            settle();
        }
    }

    fn rows(&self) -> Vec<String> {
        let frame = self.tree().frame(self.id);
        let mut buffer = ScreenBuffer::new(frame.width, frame.height, DEFAULT_STYLE);
        self.tree().render_tree(self.id, &mut buffer);
        (0..frame.height)
            .map(|y| {
                (0..frame.width)
                    .map(|x| {
                        let text = buffer.get(x, y).text.to_string();
                        if text.is_empty() {
                            " ".to_string()
                        } else {
                            text
                        }
                    })
                    .collect()
            })
            .collect()
    }
}

/// What a calendar or a face chose, recorded: Python's `Picked`.
#[derive(Clone)]
struct Picked<T>(Rc<RefCell<Vec<T>>>);

impl<T> Default for Picked<T> {
    fn default() -> Self {
        Picked(Rc::new(RefCell::new(Vec::new())))
    }
}

fn calendar(day: Date, picked: Option<Picked<Date>>) -> Alone {
    Alone::new(
        move |tree| {
            let pick = picked.map(|picked| {
                Rc::new(move |_: &mut Tree, day| picked.0.borrow_mut().push(day))
                    as navml::widgets::dialog::date_button::date_button::PickDay
            });
            Calendar::insert(tree, Frame::default(), pick, Some(day))
        },
        Calendar::WIDTH,
        Calendar::HEIGHT,
    )
}

impl Alone {
    fn calendar(&self) -> &Calendar {
        self.tree().get::<Calendar>(self.id).unwrap()
    }

    fn day(&self) -> Date {
        self.calendar().day.get()
    }

    fn face(&self) -> &TimePicker {
        self.tree().get::<TimePicker>(self.id).unwrap()
    }

    fn line(&self) -> &MaskedLine {
        self.tree().get::<MaskedLine>(self.id).unwrap()
    }

    fn state(&self) -> (String, usize) {
        let line = self.line();
        (line.value.get(), line.cursor.get())
    }
}

// -- the calendar ---------------------------------------------------------------

#[test]
fn a_month_on_keeps_the_day_or_the_last_there_is() {
    assert_eq!(date(2026, 1, 31).add_months(1), Some(date(2026, 2, 28)));
    assert_eq!(date(2024, 1, 31).add_months(1), Some(date(2024, 2, 29)));
    assert_eq!(date(2026, 12, 15).add_months(1), Some(date(2027, 1, 15)));
    assert_eq!(date(2026, 1, 15).add_months(-1), Some(date(2025, 12, 15)));
}

#[test]
fn the_calendar_keys_move_by_day_week_month_and_year() {
    let mut on = calendar(date(2026, 10, 1), None);
    on.keys([key("right"), key("down")]);
    assert_eq!(on.day(), date(2026, 10, 9));
    on.keys([key("pagedown")]);
    assert_eq!(on.day(), date(2026, 11, 9));
    on.keys([ctrl("pageup")]);
    assert_eq!(on.day(), date(2025, 11, 9));
    on.keys([key("end")]);
    assert_eq!(on.day(), date(2025, 11, 30));
    on.keys([key("home"), key("left")]);
    assert_eq!(on.day(), date(2025, 10, 31));
    on.keys([typed('t')]);
    assert_eq!(on.day(), today());
}

#[test]
fn weeks_start_on_monday_and_the_month_fills_six_rows() {
    let on = calendar(date(2026, 10, 15), None);
    let weeks = on.calendar().weeks();
    assert_eq!(weeks.len(), 6);
    // 1 October 2026 is a Thursday: the fourth column from Monday.
    assert_eq!(weeks[0][..4], [None, None, None, Some(date(2026, 10, 1))]);
    on.calendar().first_weekday.set(6);
    assert_eq!(on.calendar().weeks()[0][4], Some(date(2026, 10, 1)));
}

#[test]
fn the_calendar_paints_the_month_the_weekdays_and_the_days() {
    let on = calendar(date(2026, 10, 15), None);
    let rows = on.rows();
    assert!(rows[1].contains("October 2026"), "{rows:?}");
    assert_eq!(rows[2].trim_matches(['│', ' ']), "Mo Tu We Th Fr Sa Su");
    assert!(rows[3].trim_end_matches(['│', ' ']).ends_with("1  2  3  4"));
}

#[test]
fn enter_and_a_click_on_a_day_choose_it() {
    let picked = Picked::default();
    let mut on = calendar(date(2026, 10, 15), Some(picked.clone()));
    on.keys([key("enter")]);
    // Row 3 is the first week; Thursday's column holds the 1st.
    on.handle([click(1 + 3 * 3 + 1, 3, MouseButton::Left)]);
    assert_eq!(*picked.0.borrow(), [date(2026, 10, 15), date(2026, 10, 1)]);
}

#[test]
fn a_click_on_an_arrow_or_the_wheel_turns_the_month() {
    let mut on = calendar(date(2026, 10, 15), None);
    on.handle([
        click(Calendar::WIDTH - 3, 1, MouseButton::Left),
        click(5, 5, MouseButton::WheelDown),
    ]);
    assert_eq!(on.day(), date(2026, 12, 15));
    on.handle([click(2, 1, MouseButton::Left)]);
    assert_eq!(on.day(), date(2026, 11, 15));
}

// -- the clock face -------------------------------------------------------------

fn face(when: TimeOfDay, seconds: bool) -> Alone {
    Alone::new(
        move |tree| TimePicker::insert(tree, Frame::default(), None, Some(when), seconds),
        16,
        5,
    )
}

#[test]
fn the_face_steps_and_wraps_the_number_picked() {
    let mut on = face(time(23, 59, 30), true);
    on.keys([key("up")]);
    assert_eq!(on.face().values.get(), [0, 59, 30]);
    on.keys([key("right"), key("pageup")]);
    assert_eq!(on.face().values.get(), [0, 9, 30]);
    on.keys([key("tab"), key("down")]);
    assert_eq!(on.face().values.get(), [0, 9, 29]);
    assert_eq!(on.face().column.get(), 2);
}

#[test]
fn two_digits_set_a_number_and_go_on_to_the_next() {
    let mut on = face(time(0, 0, 0), true);
    on.keys("0945".chars().map(typed));
    assert_eq!(on.face().values.get(), [9, 45, 0]);
    assert_eq!(on.face().column.get(), 2);
    // A number past the limit keeps only its second digit.
    on.keys([key("home"), typed('3'), typed('7')]);
    assert_eq!(on.face().values.get()[0], 7);
}

#[test]
fn without_seconds_there_are_two_numbers() {
    let mut on = face(time(10, 20, 30), false);
    assert_eq!(on.face().values.get(), [10, 20, 0]);
    assert_eq!(on.face().columns(), 2);
    on.keys([key("end")]);
    assert_eq!(on.face().column.get(), 1);
    assert!(TimePicker::width_for(false) < TimePicker::width_for(true));
}

#[test]
fn a_click_on_an_arrow_steps_its_number() {
    let mut on = face(time(10, 20, 30), true);
    on.handle([
        click(7, 1, MouseButton::Left),
        click(12, 3, MouseButton::Left),
    ]);
    assert_eq!(on.face().values.get(), [10, 21, 29]);
    assert_eq!(on.face().column.get(), 2);
}

// -- the buttons in a dialog ------------------------------------------------------

/// A dialog holding a date field and a time field, overlaid on an 80x24
/// screen: Python's `run_dialog`.
struct Picking {
    app: Application<NoHooks>,
    date: WidgetId,
    time: WidgetId,
}

impl Picking {
    fn new(modal_height: i32) -> Picking {
        pin_clock();
        let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(80, 24));
        let tree = &mut app.context.tree;
        let root = tree.insert(Container, Frame::default());
        let dialog = Dialog::insert(tree, Frame::default());
        {
            let dialog = tree.get::<Dialog>(dialog).unwrap();
            dialog.modal_width.set(50);
            dialog.modal_height.set(modal_height);
        }
        let date = DateField::insert(tree, at(2, 2, 26, 1));
        let time = TimeField::insert(tree, at(2, 4, 20, 1));
        {
            let field = tree.get::<DateField>(date).unwrap();
            field.label_text.set("~D~ate".to_string());
            field.label_width.set(10);
            let field = tree.get::<TimeField>(time).unwrap();
            field.label_text.set("~T~ime".to_string());
            field.label_width.set(6);
        }
        tree.add(dialog, date);
        tree.add(dialog, time);
        app.set_root(Some(root));
        settle();
        app.context.tree.overlay(dialog);
        settle();
        Picking { app, date, time }
    }

    fn tree(&self) -> &Tree {
        &self.app.context.tree
    }

    fn date_line(&self) -> WidgetId {
        self.tree().get::<DateField>(self.date).unwrap().entry
    }

    fn time_line(&self) -> WidgetId {
        self.tree().get::<TimeField>(self.time).unwrap().entry
    }

    fn line_value(&self, line: WidgetId) -> String {
        self.tree().find::<InputLine>(line).unwrap().value.get()
    }

    fn set_value(&self, line: WidgetId, text: &str) {
        self.tree()
            .find::<InputLine>(line)
            .unwrap()
            .value
            .set(text.to_string());
        settle();
    }

    /// Put the keyboard in `line`, the caret on its first place.
    fn focus(&mut self, line: WidgetId) {
        self.app.context.tree.focus(line);
        self.tree().get::<MaskedLine>(line).unwrap().select_all();
        settle();
    }

    fn handle(&mut self, events: impl IntoIterator<Item = Event>) {
        for event in events {
            awaited(self.app.handle_now(event));
            settle();
        }
    }

    fn press(&mut self, events: impl IntoIterator<Item = KeyEvent>) {
        self.handle(events.into_iter().map(Event::Key));
    }

    fn modal(&self) -> WidgetId {
        self.tree().modal().unwrap()
    }

    fn modal_is<T: navkit::Widget>(&self) -> bool {
        self.tree().get::<T>(self.modal()).is_some()
    }

    fn calendar(&self) -> &Calendar {
        self.tree().get::<Calendar>(self.modal()).unwrap()
    }

    fn list(&self) -> &HistoryList {
        self.tree().get::<HistoryList>(self.modal()).unwrap()
    }
}

#[test]
fn alt_down_drops_the_picker_on_the_lines_value_and_enter_writes_it_back() {
    let mut on = Picking::new(12);
    let line = on.date_line();
    on.set_value(line, "28-02-2026");
    on.focus(line);
    on.press([alt("down")]);
    assert!(on.modal_is::<Calendar>());
    assert_eq!(on.calendar().day.get(), date(2026, 2, 28));
    on.press([key("right"), key("enter")]);
    assert_eq!(on.line_value(line), "01-03-2026");
    let clock = on.time_line();
    on.set_value(clock, "garbage");
    on.app.context.tree.focus(clock);
    on.press([alt("down")]);
    assert!(on.modal_is::<TimePicker>());
    on.press("081500".chars().map(typed));
    on.press([key("enter")]);
    assert_eq!(on.line_value(clock), "08:15:00");
    assert!(on.modal_is::<Dialog>());
}

#[test]
fn esc_leaves_the_line_as_it_was() {
    let mut on = Picking::new(12);
    let line = on.date_line();
    on.set_value(line, "01-01-2026");
    on.focus(line);
    on.press([alt("down"), key("pagedown"), key("escape")]);
    assert_eq!(on.line_value(line), "01-01-2026");
    assert!(on.modal_is::<Dialog>());
}

#[test]
fn a_click_on_the_button_drops_it_where_it_fits() {
    let mut on = Picking::new(12);
    let button = on.tree().get::<DateField>(on.date).unwrap().picker;
    let (dx, dy) = on.tree().offset(button);
    let frame = on.tree().frame(button);
    on.handle([click(dx + frame.x + 1, dy + frame.y, MouseButton::Left)]);
    assert!(on.modal_is::<Calendar>());
    let popup = on.tree().frame(on.modal());
    let line = on.date_line();
    let (lx, ly) = on.tree().offset(line);
    let line_frame = on.tree().frame(line);
    assert_eq!(
        (popup.x, popup.y),
        (lx + line_frame.x - 1, ly + line_frame.y + 1)
    );
}

// -- the month and the year ------------------------------------------------------

#[test]
fn tab_moves_to_the_month_and_the_year_and_left_and_right_step_them() {
    let mut on = calendar(date(2026, 1, 31), None);
    on.keys([key("tab")]);
    assert_eq!(on.calendar().section.get(), Section::Month);
    on.keys([key("right")]);
    assert_eq!(on.day(), date(2026, 2, 28));
    on.keys([key("tab"), key("left"), key("left")]);
    assert_eq!(on.calendar().section.get(), Section::Year);
    assert_eq!(on.day(), date(2024, 2, 28));
    on.keys([shifted("tab"), shifted("tab")]);
    assert_eq!(on.calendar().section.get(), Section::Days);
}

#[test]
fn the_month_and_the_year_are_painted_where_a_click_finds_them() {
    let on = calendar(date(2026, 10, 15), None);
    let ((month_x, month), (year_x, year)) = on.calendar().title_spans();
    assert_eq!((month.as_str(), year.as_str()), ("October", "2026"));
    assert_eq!(year_x, month_x + month.len() as i32 + 1);
    let row: Vec<char> = on.rows()[1].chars().collect();
    let slice = |from: i32, length: usize| -> String {
        row[from as usize..from as usize + length].iter().collect()
    };
    assert_eq!(slice(month_x, month.len()), "October");
    assert_eq!(slice(year_x, 4), "2026");
}

/// A date field at 15 October 2026 with its calendar dropped: Python's
/// `run_calendar`.
fn dropped_calendar() -> Picking {
    let mut on = Picking::new(14);
    let line = on.date_line();
    on.set_value(line, "15-10-2026");
    on.focus(line);
    on.press([alt("down")]);
    assert!(on.modal_is::<Calendar>());
    on
}

#[test]
fn y_drops_the_years_typing_finds_one_and_a_pick_returns_to_the_days() {
    let mut on = dropped_calendar();
    let calendar = on.modal();
    on.press([typed('y')]);
    assert!(on.modal_is::<HistoryList>());
    assert_eq!(on.list().selected().as_deref(), Some("2026"));
    assert_eq!(
        on.tree().get::<Calendar>(calendar).unwrap().section.get(),
        Section::Year
    );
    on.press("1985".chars().map(typed));
    on.press([key("enter")]);
    assert_eq!(on.modal(), calendar);
    assert_eq!(on.calendar().day.get(), date(1985, 10, 15));
    assert_eq!(on.calendar().section.get(), Section::Days);
    on.press([key("enter")]);
    let line = on.date_line();
    assert_eq!(on.line_value(line), "15-10-1985");
}

#[test]
fn a_click_on_the_month_drops_the_months_on_the_one_shown() {
    let mut on = dropped_calendar();
    let calendar = on.modal();
    let ((month_x, _), _) = on.calendar().title_spans();
    let (cx, cy) = on.tree().offset(calendar);
    let frame = on.tree().frame(calendar);
    on.handle([click(
        cx + frame.x + month_x + 1,
        cy + frame.y + 1,
        MouseButton::Left,
    )]);
    assert!(on.modal_is::<HistoryList>());
    assert_eq!(on.list().list.items.get().len(), 12);
    assert_eq!(on.list().selected().as_deref(), Some("October"));
    on.press("mar".chars().map(typed));
    on.press([key("enter")]);
    assert_eq!(
        on.tree().get::<Calendar>(calendar).unwrap().day.get(),
        date(2026, 3, 15)
    );
}

#[test]
fn esc_on_a_list_leaves_the_calendar_as_it_was() {
    let mut on = dropped_calendar();
    let calendar = on.modal();
    on.press([typed('m'), key("down"), key("escape")]);
    assert_eq!(on.modal(), calendar);
    assert_eq!(on.calendar().day.get(), date(2026, 10, 15));
}

// -- the masked line --------------------------------------------------------------

#[test]
fn a_mask_comes_from_a_strftime_format() {
    assert_eq!(mask_for("%d-%m-%Y").unwrap(), "99-99-9999");
    assert_eq!(mask_for("%H:%M:%S").unwrap(), "99:99:99");
    assert_eq!(mask_for("%y.%m.%d").unwrap(), "99.99.99");
    assert!(mask_for("%d %B").is_err());
}

fn masked(value: &str, mask: &str) -> Alone {
    let (value, mask) = (value.to_string(), mask.to_string());
    Alone::new(
        move |tree| {
            let id = MaskedLine::insert(tree, Frame::default());
            let line = tree.get::<MaskedLine>(id).unwrap();
            line.mask.set(mask);
            line.value.set(value);
            id
        },
        13,
        1,
    )
}

fn date_line(value: &str) -> Alone {
    masked(value, "99-99-9999")
}

#[test]
fn digits_overwrite_their_places_and_step_over_the_separators() {
    let mut line = date_line("01-10-2026");
    line.keys("3112".chars().map(typed));
    assert_eq!(line.state(), ("31-12-2026".to_string(), 6));
    line.keys("20271".chars().map(typed));
    // The last place keeps the caret, so a further digit overwrites it.
    assert_eq!(line.state(), ("31-12-2021".to_string(), 9));
}

#[test]
fn left_and_right_move_between_places_and_everything_else_is_refused() {
    let mut line = date_line("01-10-2026");
    line.keys([key("right"), key("right")]);
    assert_eq!(line.state().1, 3);
    line.keys([key("left")]);
    assert_eq!(line.state().1, 1);
    line.keys([typed('a'), typed('-'), typed(' '), ctrl("v")]);
    assert_eq!(line.state(), ("01-10-2026".to_string(), 1));
    line.keys([key("left"), key("left")]);
    assert_eq!(line.state().1, 0);
}

#[test]
fn the_dialogs_keys_pass_through() {
    let mut line = date_line("01-10-2026");
    for event in [
        key("tab"),
        shifted("tab"),
        key("escape"),
        key("enter"),
        KeyEvent {
            char: Some('d'),
            ..alt("d")
        },
    ] {
        assert!(!line.answer(event));
    }
}

#[test]
fn an_empty_line_stays_empty_shows_its_separators_and_fills_on_a_digit() {
    let mut line = date_line("");
    assert_eq!(line.rows()[0], "   -  -      ");
    line.keys([key("right"), typed('5')]);
    assert_eq!(line.state(), (" 5-  -    ".to_string(), 3));
}

#[test]
fn a_paste_is_refused() {
    let mut line = date_line("01-10-2026");
    let id = line.id;
    let taken = awaited(async {
        let mut widget = line.app.context.tree.lift_widget(id).unwrap();
        let event = PasteEvent {
            text: "99-99-9999".to_string(),
        };
        let taken = widget
            .on_paste(id, &mut line.app.context.tree, &event)
            .await;
        line.app.context.tree.restore_widget(id, widget);
        taken
    });
    assert!(taken);
    assert_eq!(line.state().0, "01-10-2026");
}

#[test]
fn typing_in_the_date_field_and_then_the_calendar_agree() {
    let mut on = Picking::new(12);
    let line = on.date_line();
    on.set_value(line, "01-10-2026");
    on.focus(line);
    on.press([typed('1'), typed('5'), alt("down")]);
    assert_eq!(on.calendar().day.get(), date(2026, 10, 15));
    on.press([key("right"), key("enter"), typed('0')]);
    // The pick put the caret back on the first place, so a digit overwrites it.
    assert_eq!(on.line_value(line), "06-10-2026");
}

#[test]
fn backspace_and_delete_blank_the_place_under_the_caret_and_all_blank_is_empty() {
    let mut line = date_line("01-10-2026");
    line.keys([key("right"), key("delete")]);
    assert_eq!(line.state(), ("0 -10-2026".to_string(), 1));
    line.keys([key("left"), key("backspace")]);
    assert_eq!(line.state(), ("  -10-2026".to_string(), 0));
    // Backspace steps back a place after blanking, so from the end it clears
    // the line backwards, over the separators, and stops on the first place.
    line.keys([key("right"), key("right"), key("right"), key("right")]);
    assert_eq!(line.state().1, 6);
    line.keys([key("backspace")]);
    assert_eq!(line.state(), ("  -10- 026".to_string(), 4));
    line.keys([key("backspace"), key("backspace"), key("backspace")]);
    assert_eq!(line.state(), ("  -  - 026".to_string(), 0));
    line.keys(std::iter::repeat_n(key("right"), 7));
    line.keys([key("backspace"), key("backspace"), key("backspace")]);
    assert_eq!(line.state().0, "");
    line.keys([key("delete")]);
    assert_eq!(line.state().0, "");
}

#[test]
fn without_a_stepping_button_up_and_down_step_the_run_as_a_number() {
    let mut line = date_line("09-10-2026");
    line.keys([key("right"), key("up")]);
    assert_eq!(line.state(), ("10-10-2026".to_string(), 1));
    line.keys([key("left"), key("up"), key("up"), key("up")]);
    // The tens: ten at a time, wrapping within the two digits, never into the month.
    assert_eq!(line.state().0, "40-10-2026");
    line.keys(std::iter::repeat_n(key("up"), 6));
    assert_eq!(line.state().0, "00-10-2026");
    let mut empty = date_line("");
    empty.keys([key("down")]);
    assert_eq!(empty.state().0, "90-  -    ");
}

#[test]
fn a_date_steps_as_a_calendar_does() {
    pin_clock();
    let mut tree = Tree::new();
    let id = DateButton::insert(&mut tree, Frame::default());
    let button = tree.get::<DateButton>(id).unwrap();
    let step = |text: &str, index: usize, delta: i32| button.step(text, index, delta);
    assert_eq!(step("31-10-2026", 1, 1).as_deref(), Some("01-11-2026")); // a day
    assert_eq!(step("01-10-2026", 0, -1).as_deref(), Some("21-09-2026")); // ten days back
    assert_eq!(step("15-12-2026", 4, 1).as_deref(), Some("15-01-2027")); // a month
    assert_eq!(step("31-01-2026", 4, 1).as_deref(), Some("28-02-2026")); // clamped
    assert_eq!(step("15-03-2026", 3, 1).as_deref(), Some("15-01-2027")); // ten months
    assert_eq!(step("29-02-2024", 9, 1).as_deref(), Some("28-02-2025")); // a year, clamped
    assert_eq!(step("15-03-2026", 7, 1).as_deref(), Some("15-03-2126")); // a hundred years
    assert_eq!(step("15-03-9999", 9, 1).as_deref(), Some("15-03-9999")); // past the last year: kept
    assert_eq!(step("  -  -    ", 0, 1).as_deref(), Some("23-12-2026"));
    assert_eq!(step("15-03-2026", 2, 1), None); // a separator
}

#[test]
fn a_time_steps_as_a_clock_does_and_wraps_round_the_day() {
    pin_clock();
    let mut tree = Tree::new();
    let id = TimeButton::insert(&mut tree, Frame::default());
    let button = tree.get::<TimeButton>(id).unwrap();
    let step = |text: &str, index: usize, delta: i32| button.step(text, index, delta);
    assert_eq!(step("23:59:30", 4, 1).as_deref(), Some("00:00:30"));
    assert_eq!(step("10:00:00", 6, -1).as_deref(), Some("09:59:50"));
    assert_eq!(step("00:05:00", 0, -1).as_deref(), Some("14:05:00"));
    assert_eq!(step("10:20:59", 7, 1).as_deref(), Some("10:21:00"));
    assert_eq!(step("garbage!", 0, 1).map(|text| text.len()), Some(8));
}

#[test]
fn plain_down_in_a_date_field_steps_rather_than_dropping_the_calendar() {
    let mut on = Picking::new(12);
    let line = on.date_line();
    on.set_value(line, "01-10-2026");
    on.focus(line);
    on.press([key("down")]);
    // The caret is on the day's tens: ten days back, across into September.
    assert!(on.modal_is::<Dialog>());
    assert_eq!(on.line_value(line), "21-09-2026");
}

#[test]
fn pgup_and_pgdn_step_by_ten_times_the_place() {
    let mut line = date_line("09-10-2026");
    line.keys([key("pageup")]);
    // The day's tens: a hundred, wrapping within the two digits.
    assert_eq!(line.state(), ("09-10-2026".to_string(), 0));
    line.keys([key("right"), key("pageup")]);
    assert_eq!(line.state().0, "19-10-2026");
    line.keys([key("pagedown"), key("pagedown")]);
    assert_eq!(line.state().0, "99-10-2026");

    let mut on = Picking::new(12);
    let (day, clock) = (on.date_line(), on.time_line());
    on.set_value(day, "01-10-2026");
    on.focus(day);
    on.press([key("right"), key("pageup")]);
    assert_eq!(on.line_value(day), "11-10-2026");
    on.set_value(clock, "10:00:00");
    on.focus(clock);
    on.press([key("right"), key("right"), key("right"), key("pagedown")]);
    assert_eq!(on.line_value(clock), "09:50:00");
}

#[test]
fn home_and_end_jump_to_the_first_and_the_last_place() {
    let mut line = date_line("01-10-2026");
    line.keys([key("end")]);
    assert_eq!(line.state().1, 9);
    line.keys([key("home")]);
    assert_eq!(line.state().1, 0);
    let mut clock = masked("10:20:30", "99:99:99");
    clock.keys([key("end"), key("up")]);
    assert_eq!(clock.state(), ("10:20:31".to_string(), 7));
}

#[test]
fn home_and_end_on_the_month_and_the_year() {
    let mut on = calendar(date(2026, 3, 31), None);
    on.keys([key("end")]);
    assert_eq!(on.day(), date(2026, 3, 31));
    on.keys([key("home")]);
    assert_eq!(on.day(), date(2026, 3, 1));
    on.keys([key("tab"), key("end")]);
    assert_eq!(on.day(), date(2026, 12, 1));
    on.keys([key("home")]);
    assert_eq!(on.day(), date(2026, 1, 1));
    on.calendar().day.set(date(2026, 6, 15));
    on.keys([key("tab"), key("end")]);
    assert_eq!(on.day(), date(2026, 12, 31));
    on.keys([key("home")]);
    assert_eq!(on.day(), date(2026, 1, 1));
}

#[test]
fn home_and_end_in_the_year_list_go_to_its_ends() {
    let mut on = dropped_calendar();
    let calendar = on.modal();
    on.press([typed('y'), key("end")]);
    let last = on.list().selected();
    on.press([key("home")]);
    let first = on.list().selected();
    on.press([key("enter")]);
    assert_eq!(
        (first.as_deref(), last.as_deref()),
        (Some("1926"), Some("2126"))
    );
    assert_eq!(
        on.tree().get::<Calendar>(calendar).unwrap().day.get(),
        date(1926, 10, 15)
    );
}

#[test]
fn home_and_end_in_the_month_list_go_to_january_and_december() {
    let mut on = dropped_calendar();
    let calendar = on.modal();
    on.press([typed('m'), key("end")]);
    let last = on.list().selected();
    on.press([key("home")]);
    let first = on.list().selected();
    on.press([key("enter")]);
    assert_eq!(
        (first.as_deref(), last.as_deref()),
        (Some("January"), Some("December"))
    );
    assert_eq!(
        on.tree().get::<Calendar>(calendar).unwrap().day.get(),
        date(2026, 1, 15)
    );
}

// -- a click outside --------------------------------------------------------------

/// The dialog the date field's line is in.
fn dialog_of(on: &Picking) -> WidgetId {
    let mut id = on.date_line();
    while on.tree().get::<Dialog>(id).is_none() {
        id = on.tree().parent(id).unwrap();
    }
    id
}

/// Where `id`'s own `x`, `y` are on the screen.
fn on_screen(tree: &Tree, id: WidgetId, x: i32, y: i32) -> (i32, i32) {
    let (offset_x, offset_y) = tree.offset(id);
    let frame = tree.frame(id);
    (offset_x + frame.x + x, offset_y + frame.y + y)
}

#[test]
fn a_click_outside_the_calendar_closes_it_and_leaves_the_dialog() {
    let mut on = dropped_calendar();
    let line = on.date_line();
    let dialog = dialog_of(&on);
    on.press([key("pagedown")]);
    // Inside the dialog, past the calendar.
    let width = on.tree().frame(dialog).width;
    let (x, y) = on_screen(on.tree(), dialog, width - 3, 1);
    on.handle([click(x, y, MouseButton::Left)]);
    assert_eq!(on.modal(), dialog);
    assert_eq!(on.line_value(line), "15-10-2026");
    // Outside everything: the dialog is the outermost and stays.
    on.handle([click(0, 0, MouseButton::Left)]);
    assert_eq!(on.modal(), dialog);
}

#[test]
fn a_click_outside_a_list_over_the_calendar_closes_only_the_list() {
    let mut on = dropped_calendar();
    let calendar = on.modal();
    on.press([typed('m')]);
    assert!(on.modal_is::<HistoryList>());
    on.handle([click(0, 0, MouseButton::Left)]);
    assert_eq!(on.modal(), calendar);
}

#[test]
fn the_wheel_and_a_release_outside_dismiss_nothing() {
    let mut on = dropped_calendar();
    let calendar = on.modal();
    on.handle([
        click(0, 0, MouseButton::WheelUp),
        Event::MouseClick(MouseClickEvent {
            x: 0,
            y: 0,
            button: MouseButton::Left,
            action: MouseAction::Release,
            ctrl: false,
            alt: false,
            shift: false,
        }),
    ]);
    assert_eq!(on.modal(), calendar);
}

/// Beyond Python's: the face is a drop-down too.
#[test]
fn a_click_outside_the_time_face_closes_it() {
    let mut on = Picking::new(12);
    let clock = on.time_line();
    on.app.context.tree.focus(clock);
    on.press([alt("down")]);
    assert!(on.modal_is::<TimePicker>());
    on.handle([click(0, 0, MouseButton::Left)]);
    assert!(on.modal_is::<Dialog>());
}

#[test]
fn a_dialog_cancels_on_a_click_outside_only_where_it_says_so() {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(80, 24));
    let tree = &mut app.context.tree;
    let root = tree.insert(Container, Frame::default());
    let outer = Dialog::insert(tree, Frame::default());
    let inner = Dialog::insert(tree, Frame::default());
    {
        let dialog = tree.get::<Dialog>(outer).unwrap();
        dialog.modal_width.set(50);
        dialog.modal_height.set(14);
        let dialog = tree.get::<Dialog>(inner).unwrap();
        dialog.modal_width.set(20);
        dialog.modal_height.set(6);
        dialog.close_on_outside_click.set(true);
    }
    app.set_root(Some(root));
    settle();
    app.context.tree.overlay(outer);
    app.context.tree.overlay(inner);
    settle();
    awaited(app.handle_now(click(0, 0, MouseButton::Left)));
    settle();
    let tree = &app.context.tree;
    assert_eq!(tree.modal(), Some(outer));
    assert!(tree.get::<Dialog>(inner).unwrap().result.get().is_cancel());
    assert!(!tree.is_mounted(inner));
    awaited(app.handle_now(click(0, 0, MouseButton::Left)));
    settle();
    assert_eq!(app.context.tree.modal(), Some(outer));
}

#[test]
fn a_dialog_does_not_close_on_a_click_outside_by_default() {
    let mut tree = Tree::new();
    let dialog = Dialog::insert(&mut tree, Frame::default());
    assert!(
        !tree
            .get::<Dialog>(dialog)
            .unwrap()
            .close_on_outside_click
            .get()
    );
}
