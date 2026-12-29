//! *ASCII Chart*: DOS Navigator's `TASCIIChart`, `TTable` and `TReport`
//! (`ASCIITAB.PAS`).  Python's `tests/test_ascii_chart.py`.
//!
//! Python's autouse fixture puts the chart back on `p`; the code last taken is
//! the thread's here, so each test starts there.

use std::sync::{Arc, Mutex};

use navkit::events::{Event, MouseAction, MouseButton, MouseClickEvent};
use navkit::testing::{Action, run_app};
use navkit::{Frame, KeyEvent};
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::static_text::StaticText;
use tempfile::TempDir;

use super::copy_dialog::navigator_on;
use crate::widgets::shell::ascii_chart::AsciiChart;
use crate::widgets::shell::char_table::CharTable;
use crate::widgets::shell::char_table::char_table::glyph;

/// What the chart shows after `actions`: its code and its report.
type Look = (i32, String);

/// The chart, then `actions`: what it answered (`None` while it is still up,
/// `Some(None)` for a cancel), and how it looked last.
fn run(actions: Vec<Action>) -> (Option<Option<u8>>, Option<Look>) {
    let directory = TempDir::new().unwrap();
    let mut app = navigator_on(directory.path(), directory.path());
    let answer = Arc::new(Mutex::new(None));
    let look = Arc::new(Mutex::new(None));
    let given = answer.clone();
    let mut all = vec![
        Action::call(move |context| {
            let waker = context.tree.waker().unwrap();
            let given = given.clone();
            let _ = context.tree.spawn(async move {
                let answer =
                    Dialog::execute(&waker, |tree| AsciiChart::insert(tree, Frame::default()))
                        .await
                        .unwrap();
                *given.lock().unwrap() = Some(answer.get::<u8>().copied());
            });
        }),
        Action::call(|_| {}),
    ];
    all.extend(actions);
    let seen = look.clone();
    all.push(Action::call(move |context| {
        let tree = &context.tree;
        if let Some(chart) = tree.modal().and_then(|modal| tree.get::<AsciiChart>(modal)) {
            let code = tree
                .get::<CharTable>(chart.table)
                .unwrap()
                .code
                .get_untracked();
            let report = tree
                .get::<StaticText>(chart.report)
                .unwrap()
                .text
                .get_untracked();
            *seen.lock().unwrap() = Some((code, report));
        }
    }));
    run_app(&mut app, all).unwrap();
    let answer = answer.lock().unwrap().take();
    let look = look.lock().unwrap().take();
    (answer, look)
}

fn key(name: &str) -> Action {
    KeyEvent::new(name).into()
}

#[test]
fn the_chart_shows_every_code_page_437_glyph() {
    let glyphs: Vec<char> = [1, 65, 0x7F, 0xB3, 0xDB].into_iter().map(glyph).collect();
    assert_eq!(glyphs, ['☺', 'A', '⌂', '│', '█']);
}

#[test]
fn it_opens_on_p_and_reports_it() {
    let (answer, look) = run(Vec::new());
    assert_eq!(answer, None);
    assert_eq!(
        look,
        Some((112, "  Char: p Decimal: 112 Hex: 70".to_string()))
    );
}

#[test]
fn the_arrows_move_and_enter_takes_the_character() {
    let (answer, _) = run(vec![key("right"), key("down"), key("enter")]);
    assert_eq!(answer, Some(Some(112 + 1 + 32)));
}

#[test]
fn home_end_and_the_edges() {
    let (answer, _) = run(vec![key("home"), key("left"), key("up"), key("enter")]);
    assert_eq!(answer, Some(Some(0)));
    let (answer, _) = run(vec![key("end"), key("enter")]);
    assert_eq!(answer, Some(Some(255)));
}

#[test]
fn a_character_typed_is_taken_at_once() {
    let typed = KeyEvent {
        char: Some('x'),
        ..KeyEvent::new("x")
    };
    let (answer, _) = run(vec![typed.into()]);
    assert_eq!(answer, Some(Some(b'x')));
}

#[test]
fn escape_takes_nothing() {
    let (answer, _) = run(vec![key("escape")]);
    assert_eq!(answer, Some(None));
}

/// Two left clicks on the table's cell `column`, `row`, through the screen:
/// the second is a double click.
fn double_click(column: i32, row: i32) -> Action {
    Action::call(move |context| {
        let tree = &context.tree;
        let chart = tree.get::<AsciiChart>(tree.modal().unwrap()).unwrap();
        let (ox, oy) = tree.offset(chart.table);
        let geometry = tree.geometry(chart.table);
        let x = ox + geometry.x.get_untracked() + column;
        let y = oy + geometry.y.get_untracked() + row;
        let waker = tree.waker().unwrap();
        for _ in 0..2 {
            for action in [MouseAction::Press, MouseAction::Release] {
                waker.post(Event::MouseClick(MouseClickEvent {
                    x,
                    y,
                    button: MouseButton::Left,
                    action,
                    ctrl: false,
                    alt: false,
                    shift: false,
                }));
            }
        }
    })
}

#[test]
fn a_double_click_takes_the_character_under_it() {
    let (answer, _) = run(vec![double_click(1, 2), Action::call(|_| {})]);
    assert_eq!(answer, Some(Some(2 * 32 + 1)));
}

#[test]
fn the_next_chart_opens_on_the_character_last_taken() {
    run(vec![key("right"), key("enter")]);
    let (_, look) = run(Vec::new());
    assert_eq!(look.unwrap().0, 113);
}

// Beyond Python's: mutations showed these uncaught.

fn ctrl(name: &str) -> Action {
    KeyEvent {
        ctrl: true,
        ..KeyEvent::new(name)
    }
    .into()
}

#[test]
fn ctrl_b_and_ctrl_p_take_the_character_as_enter_does() {
    assert_eq!(run(vec![key("right"), ctrl("b")]).0, Some(Some(113)));
    // The second opens on the 113 the first took.
    assert_eq!(
        run(vec![key("left"), key("left"), ctrl("p")]).0,
        Some(Some(111))
    );
}

#[test]
fn the_dialog_s_message_and_buttons_are_hidden() {
    let mut tree = navkit::Tree::new();
    let id = AsciiChart::insert(&mut tree, Frame::default());
    let chart = tree.get::<AsciiChart>(id).unwrap();
    let (row, message) = (chart.markup.base.row, chart.markup.base.message);
    assert!(!tree.geometry(row).visible.get_untracked());
    assert!(!tree.geometry(message).visible.get_untracked());
}
