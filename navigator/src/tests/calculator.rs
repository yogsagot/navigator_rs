//! Ctrl+F6: DOS Navigator's calculator (`CCALC.PAS`, `PAR.PAS`).  Python's
//! `tests/test_calculator.py`.
//!
//! Python's test of the copy replaces `app.copy_to_clipboard`; here the fake
//! terminal records what the application sends.

use std::path::Path;
use std::sync::{Arc, Mutex};

use navkit::KeyEvent;
use navkit::Tree;
use navkit::testing::{Action, FakeTerminal, run_app};
use navkit::widget::WidgetId;
use navml::widgets::desktop::Desktop;
use tempfile::TempDir;

use crate::calculator::{Number, decimal, evaluate, exponent, radix, shown};
use crate::widgets::Shell;
use crate::widgets::shell::calculator_window::CalculatorWindow;
use crate::widgets::shell::calculator_window::calc_line::CalcLine;

fn value_of(number: Number) -> f64 {
    match number {
        Number::Int(value) => value as f64,
        Number::Float(value) => value,
    }
}

#[test]
fn dns_operators_numbers_and_functions() {
    let cases: &[(&str, f64)] = &[
        ("1+2*3", 7.0),
        ("(1+2)*3", 9.0),
        ("2*3^2", 18.0),
        ("2^3^2", 512.0),
        ("-2^2", -4.0),
        ("2^-1", 0.5),
        ("3-2-1", 0.0),
        ("10/4", 2.5),
        ("10/5", 2.0),
        ("7%3", 1.0),
        ("-7%3", -1.0),
        ("2*-3", -6.0),
        ("$FF", 255.0),
        ("0FFh", 255.0),
        ("0x1f", 31.0),
        ("101b", 5.0),
        ("0b101", 5.0),
        ("17o", 15.0),
        ("017", 15.0),
        ("1E+3", 1000.0),
        ("1.5e-2", 0.015),
        (".5", 0.5),
        ("5&3", 1.0),
        ("5|3", 7.0),
        ("5\\3", 6.0),
        ("~5", -6.0),
        ("1<<4", 16.0),
        ("256>>4", 16.0),
        ("2>1", 1.0),
        ("2<>2", 0.0),
        ("2=<2", 1.0),
        ("1&&0", 0.0),
        ("1||0", 1.0),
        ("1^^1", 0.0),
        ("IF(1,2,3)", 2.0),
        ("if(0,2,3)", 3.0),
        ("IF(0,2)", 0.0),
        ("sqrt(16)", 4.0),
        ("SQR(3)", 9.0),
        ("rad(pi)", 180.0),
        ("sign(-3)", -1.0),
        ("lg(1000)", 3.0),
        ("  1 +  1 ", 2.0),
        ("", 0.0),
    ];
    for &(text, value) in cases {
        let got = value_of(evaluate(text).unwrap_or_else(|error| panic!("{text}: {error}")));
        assert!(
            (got - value).abs() <= 1e-6 * value.abs().max(1e-12),
            "{text}: {got} != {value}"
        );
    }
}

#[test]
fn what_dn_called_error() {
    for text in [
        "1/0",
        "sqrt(-1)",
        "ln(0)",
        "2 +",
        "(1",
        "1)",
        "abc",
        "08",
        "7%0",
        "1.5|1",
        "IF(1)",
        "10^5000.0",
    ] {
        assert!(evaluate(text).is_err(), "{text} should be an error");
    }
}

#[test]
fn the_forms_the_indicator_shows() {
    assert_eq!(decimal(evaluate("1e20").unwrap()), "100000000000000000000");
    assert_eq!(decimal(Number::Float(0.25)), "0.25");
    assert_eq!(decimal(Number::Float(3.0)), "3");
    assert_eq!(decimal(Number::Int(-12)), "-12");
    assert_eq!(radix(Number::Int(255), 16).as_deref(), Some("FF"));
    assert_eq!(radix(Number::Int(5), 2).as_deref(), Some("101"));
    assert_eq!(radix(Number::Int(8), 8).as_deref(), Some("10"));
    assert_eq!(radix(Number::Int(-1), 16), Some("F".repeat(16)));
    assert_eq!(radix(Number::Float(2.9), 16).as_deref(), Some("2"));
    assert_eq!(radix(Number::Int(1 << 70), 16), None);
    assert_eq!(exponent(Number::Int(123)), "1.2300000000E+02");
    assert_eq!(shown(Number::Int(255), "hex").as_deref(), Some("FF"));
    assert_eq!(
        shown(Number::Int(255), "exp").as_deref(),
        Some("2.5500000000E+02")
    );
}

// -- the window ---------------------------------------------------------------

fn place() -> TempDir {
    TempDir::new().unwrap()
}

fn shell_in(tree: &Tree) -> &Shell {
    tree.get::<Shell>(tree.root().unwrap()).unwrap()
}

fn calc(tree: &Tree) -> Option<WidgetId> {
    Desktop::windows(tree, shell_in(tree).desktop)
        .into_iter()
        .find(|&window| tree.get::<CalculatorWindow>(window).is_some())
}

fn window(tree: &Tree) -> &CalculatorWindow {
    tree.get::<CalculatorWindow>(calc(tree).unwrap()).unwrap()
}

fn line(tree: &Tree) -> &CalcLine {
    tree.get::<CalcLine>(window(tree).line).unwrap()
}

fn typed(text: &str) -> Vec<Action> {
    text.chars()
        .map(|char| {
            KeyEvent {
                char: Some(char),
                ..KeyEvent::new(char.to_string())
            }
            .into()
        })
        .collect()
}

fn key(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn ctrl_f6() -> Action {
    KeyEvent {
        ctrl: true,
        ..KeyEvent::new("f6")
    }
    .into()
}

fn alt(name: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(name)
    }
    .into()
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn record<T: Send + 'static>(
    seen: &Arc<Mutex<Vec<T>>>,
    look: impl FnOnce(&Tree) -> T + Send + 'static,
) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let value = look(&context.tree);
        seen.lock().unwrap().push(value);
    })
}

fn run(root: &Path, mut actions: Vec<Action>) -> FakeTerminal {
    let terminal = FakeTerminal::new(80, 24);
    let mut app = super::quiet_navigator(root).with_terminal(terminal.clone());
    actions.push(pause());
    run_app(&mut app, actions).unwrap();
    terminal
}

fn calc_history() -> Vec<String> {
    navml::history::shared().borrow().entries("calc")
}

#[test]
fn ctrl_f6_opens_one_calculator_where_dn_put_it_and_it_works_as_typed() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed("2+3*4"));
    actions.extend([
        pause(),
        record(&seen, |tree| {
            let id = calc(tree).unwrap();
            let geometry = tree.geometry(id);
            format!(
                "{:?} {} {:?}",
                (
                    geometry.x.get_untracked(),
                    geometry.y.get_untracked(),
                    geometry.width.get_untracked(),
                    geometry.height.get_untracked()
                ),
                tree.focused() == Some(window(tree).line),
                window(tree).rows.get_untracked()
            )
        }),
        ctrl_f6(),
        pause(),
        record(&seen, |tree| {
            let windows = Desktop::windows(tree, shell_in(tree).desktop);
            windows
                .iter()
                .filter(|&&window| tree.get::<CalculatorWindow>(window).is_some())
                .count()
                .to_string()
        }),
    ]);
    run(directory.path(), actions);
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "(10, 5, 49, 15) true [\"14\", \"E\", \"1110\", \"16\", \"1.4000000000E+01\"]",
            "1"
        ]
    );
}

#[test]
fn enter_puts_the_value_in_and_then_an_operator_goes_on_from_it_a_digit_starts_again() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed("6*7"));
    actions.extend([
        key("enter"),
        pause(),
        record(&seen, |tree| {
            let line = line(tree);
            format!("{} {}", line.value.get_untracked(), line.selected_text())
        }),
    ]);
    actions.extend(typed("+1"));
    actions.extend([
        pause(),
        record(&seen, |tree| {
            format!(
                "{} {}",
                line(tree).value.get_untracked(),
                window(tree).rows.get_untracked()[0]
            )
        }),
        key("enter"),
    ]);
    actions.extend(typed("5"));
    actions.extend([
        pause(),
        record(&seen, |tree| line(tree).value.get_untracked()),
        record(&seen, |_| calc_history()[..2].join(",")),
    ]);
    run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), ["42 42", "42+1 43", "5", "42+1,6*7"]);
}

#[test]
fn an_error_shows_error_and_esc_closes_keeping_the_line() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed("1/0"));
    actions.extend([
        pause(),
        record(&seen, |tree| window(tree).rows.get_untracked().join("|")),
        key("escape"),
        pause(),
        record(&seen, |tree| calc(tree).is_none().to_string()),
        record(&seen, |_| calc_history()[0].clone()),
    ]);
    run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), ["||Error||", "true", "1/0"]);
}

#[test]
fn copy_as_hex_puts_the_hex_form_on_the_clipboard() {
    let directory = place();
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed("255"));
    actions.extend([alt("h"), alt("c"), pause()]);
    let terminal = run(directory.path(), actions);
    assert_eq!(terminal.state().clipboard, [("FF".to_string(), false)]);
}

#[test]
fn tab_stays_in_the_window() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![ctrl_f6(), pause()];
    for _ in 0..8 {
        actions.push(key("tab"));
        actions.push(record(&seen, |tree| {
            tree.holds(calc(tree).unwrap(), tree.focused())
        }));
    }
    run(directory.path(), actions);
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|held| *held) && seen.len() == 8);
}

// -- beyond Python's ----------------------------------------------------------

#[test]
fn the_number_forms_dn_wrote() {
    let int = |text: &str| evaluate(text).unwrap();
    assert_eq!(int("1e5"), Number::Float(100000.0));
    assert_eq!(int("12."), Number::Float(12.0));
    assert_eq!(int("1.E2"), Number::Float(100.0));
    assert_eq!(int(".5e1"), Number::Float(5.0));
    assert_eq!(int("00"), Number::Int(0));
    assert_eq!(int("0h"), Number::Int(0));
    assert_eq!(int("1101B"), Number::Int(13));
    assert_eq!(int("$ff"), Number::Int(255));
    for text in [
        "$", "0x", "0b12", "12b", "0e5", "1e", "1e+", "1A.5", "1E+3x", "@", "1 2",
    ] {
        assert!(evaluate(text).is_err(), "{text} should be an error");
    }
}

#[test]
fn the_operators_edges() {
    let value = |text: &str| evaluate(text).unwrap();
    assert_eq!(value("1<<100"), Number::Int(1 << 64));
    assert_eq!(value("-1>>1000"), Number::Int(-1));
    assert_eq!(value("5>>1000"), Number::Int(0));
    assert!(evaluate("1<<-1").is_err() && evaluate("1>>-1").is_err());
    assert_eq!(value("7/2"), Number::Float(3.5));
    assert_eq!(value("-6/3"), Number::Int(-2));
    assert_eq!(value("2^0.5^2"), Number::Float(2f64.powf(0.25)));
    assert_eq!(value("0^0"), Number::Int(1));
    assert!(evaluate("0^-1").is_err() && evaluate("(-8)^0.5").is_err());
    assert!(evaluate("2^4097").is_err() && evaluate("exp(1000)").is_err());
    assert_eq!(value("--2"), Number::Int(2));
    assert_eq!(value("+3"), Number::Int(3));
    assert_eq!(value("2=2.0"), Number::Int(1));
    assert_eq!(value("3>=4"), Number::Int(0));
    assert_eq!(value("3=>3"), Number::Int(1));
    assert_eq!(value("3><4"), Number::Int(1));
    assert_eq!(value("1||0&&0"), Number::Int(1));
    assert_eq!(value("1+2=3"), Number::Int(1));
    assert_eq!(value("2^^0"), Number::Int(1));
    assert_eq!(value("6&3|8"), Number::Int(10));
    assert_eq!(value("SQR(2^100)"), Number::Float(2f64.powi(200)));
}

#[test]
fn if_asks_only_the_side_it_takes_and_names_are_checked_when_read() {
    assert_eq!(evaluate("IF(1,2,1/0)").unwrap(), Number::Int(2));
    assert_eq!(evaluate("IF(0,nofunc(1),5)").unwrap(), Number::Int(5));
    assert!(evaluate("IF(1,2,08)").is_err());
    assert!(evaluate("IF(1,2,x)").is_err());
    assert!(evaluate("IF(1,2,3,4)").is_err() && evaluate("sin(1,2)").is_err());
    assert!(evaluate("nofunc(1)").is_err() && evaluate("sin()").is_err());
}

#[test]
fn the_functions_each() {
    let value = |text: &str| value_of(evaluate(text).unwrap());
    let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
    assert!(near(value("grad(180)"), std::f64::consts::PI));
    assert!(near(value("sin(pi/2)"), 1.0) && near(value("cos(0)"), 1.0));
    assert!(near(value("tan(pi/4)"), 1.0) && near(value("tg(pi/4)"), 1.0));
    assert!(near(value("ctg(pi/4)"), 1.0) && near(value("cotan(pi/4)"), 1.0));
    assert!(near(value("ctan(pi/4)"), 1.0));
    assert!(evaluate("ctan(0)").is_err());
    assert!(near(value("arctan(1)"), std::f64::consts::FRAC_PI_4));
    assert!(near(value("ln(exp(2))"), 2.0));
    assert_eq!(evaluate("sign(0)").unwrap(), Number::Int(0));
    assert_eq!(evaluate("sign(2.5)").unwrap(), Number::Int(1));
    assert!(evaluate("lg(-1)").is_err());
}

#[test]
fn the_forms_edges() {
    assert_eq!(decimal(Number::Float(-0.0)), "0");
    assert_eq!(decimal(Number::Float(1e-7)), "0.0000001");
    assert_eq!(decimal(Number::Float(1e21)), "1000000000000000000000");
    assert_eq!(decimal(Number::Float(-2.5)), "-2.5");
    assert_eq!(
        radix(Number::Int(-(1 << 63)), 16).as_deref(),
        Some("8000000000000000")
    );
    assert_eq!(radix(Number::Int(-(1 << 63) - 1), 16), None);
    assert_eq!(radix(Number::Int((1 << 64) - 1), 2), Some("1".repeat(64)));
    assert_eq!(radix(Number::Int(1 << 64), 8), None);
    assert_eq!(radix(Number::Float(-1.5), 16), Some("F".repeat(16)));
    assert_eq!(radix(Number::Float(1e300), 16), None);
    assert_eq!(exponent(Number::Float(0.00123)), "1.2300000000E-03");
    assert_eq!(exponent(Number::Int(0)), "0.0000000000E+00");
    assert_eq!(exponent(Number::Float(-1e100)), "-1.0000000000E+100");
    assert_eq!(shown(Number::Int(5), "bin").as_deref(), Some("101"));
    assert_eq!(shown(Number::Int(8), "oct").as_deref(), Some("10"));
    assert_eq!(shown(Number::Float(0.5), "dec").as_deref(), Some("0.5"));
    assert_eq!(
        CalculatorWindow::indicator("1<<64"),
        [
            "18446744073709551616",
            "Overflow",
            "Overflow",
            "Overflow",
            "1.8446744074E+19"
        ]
    );
}

#[test]
fn a_digit_after_the_result_replaces_it_and_a_space_goes_on_from_it() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed("2*3"));
    actions.push(key("enter"));
    actions.extend(typed(" "));
    actions.push(record(&seen, |tree| line(tree).value.get_untracked()));
    actions.push(key("enter"));
    // Not printable: the line's own key, the result still selected after it.
    actions.extend([key("home"), key("right")]);
    actions.extend(typed("1"));
    actions.push(record(&seen, |tree| line(tree).value.get_untracked()));
    run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), ["6 ", "61"]);
}

#[test]
fn the_buttons_evaluate_copy_and_close_and_an_error_changes_nothing() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let button = |pick: fn(&CalculatorWindow) -> WidgetId| {
        Action::call(move |context| {
            let tree = &mut context.tree;
            let id = pick(window(tree));
            tree.emit_soon(id, navml::widgets::dialog::button::ClickEvent);
        })
    };
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed("1/0"));
    actions.extend([
        key("enter"),
        button(|on| on.copy_button),
        pause(),
        record(&seen, |tree| line(tree).value.get_untracked()),
        key("backspace"),
        key("backspace"),
        key("backspace"),
    ]);
    actions.extend(typed("2+2"));
    actions.extend([
        button(|on| on.evaluate_button),
        pause(),
        record(&seen, |tree| line(tree).value.get_untracked()),
        button(|on| on.copy_button),
        pause(),
        button(|on| on.close_button),
        pause(),
        record(&seen, |tree| calc(tree).is_none().to_string()),
        record(&seen, |_| calc_history()[..2].join(",")),
    ]);
    let terminal = run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), ["1/0", "4", "true", "4,2+2"]);
    assert_eq!(terminal.state().clipboard, [("4".to_string(), false)]);
}

#[test]
fn copy_puts_nothing_for_an_overflowing_form() {
    let directory = place();
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed("1<<64"));
    actions.extend([alt("b"), alt("c"), pause(), alt("e"), alt("c"), pause()]);
    let terminal = run(directory.path(), actions);
    assert_eq!(
        terminal.state().clipboard,
        [("1.8446744074E+19".to_string(), false)]
    );
}

#[test]
fn shift_tab_walks_back_and_wraps() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let shift_tab = || -> Action {
        KeyEvent {
            shift: true,
            ..KeyEvent::new("tab")
        }
        .into()
    };
    run(
        directory.path(),
        vec![
            ctrl_f6(),
            pause(),
            key("tab"),
            record(&seen, |tree| tree.focused() == Some(window(tree).copy_as)),
            shift_tab(),
            record(&seen, |tree| tree.focused() == Some(window(tree).line)),
            shift_tab(),
            record(&seen, |tree| {
                tree.focused() == Some(window(tree).close_button)
            }),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), [true, true, true]);
}

#[test]
fn ctrl_f6_brings_an_open_calculator_in_front_of_another_window() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let front = |tree: &Tree| {
        tree.get::<Desktop>(shell_in(tree).desktop)
            .unwrap()
            .active_window
            .get_untracked()
    };
    run(
        directory.path(),
        vec![
            ctrl_f6(),
            pause(),
            // Back to the file manager, then Ctrl+F6 from it.
            KeyEvent::new("f9").into(),
            pause(),
            record(&seen, move |tree| front(tree) == calc(tree)),
            ctrl_f6(),
            pause(),
            record(&seen, move |tree| front(tree) == calc(tree)),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), [false, true]);
}

#[test]
fn a_small_desktop_puts_the_calculator_where_it_fits() {
    let directory = place();
    let terminal = FakeTerminal::new(40, 12);
    let mut app = super::quiet_navigator(directory.path()).with_terminal(terminal);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            ctrl_f6(),
            pause(),
            record(&seen, |tree| {
                let geometry = tree.geometry(calc(tree).unwrap());
                let desktop = tree.geometry(shell_in(tree).desktop);
                (
                    geometry.x.get_untracked(),
                    geometry.y.get_untracked(),
                    geometry.width.get_untracked(),
                    geometry.height.get_untracked(),
                    desktop.width.get_untracked(),
                    desktop.height.get_untracked(),
                )
            }),
        ],
    )
    .unwrap();
    let (x, y, width, height, desktop_width, desktop_height) = seen.lock().unwrap()[0];
    assert_eq!((x, width), (0, desktop_width));
    assert_eq!((y, height), (0, desktop_height));
}

#[test]
fn the_history_button_drops_the_line_s_history() {
    let directory = place();
    navml::history::shared().borrow().add("calc", "40+2");
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        directory.path(),
        vec![
            ctrl_f6(),
            pause(),
            key("down"),
            pause(),
            key("enter"),
            pause(),
            record(&seen, |tree| line(tree).value.get_untracked()),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), ["40+2"]);
}

#[test]
fn precedence_level_by_level_and_errors_a_later_step_would_hide() {
    let value = |text: &str| evaluate(text).unwrap();
    assert_eq!(value("1<<2+1"), Number::Int(8));
    assert_eq!(value("6|1&4"), Number::Int(6));
    assert_eq!(value("3=1+2"), Number::Int(1));
    assert!(evaluate("0^5000").is_err() && evaluate("1^5000").is_err());
    // Python's `math` raises where a float would go on and be lost.
    assert!(evaluate("1/exp(1000)").is_err());
    assert!(evaluate("sin(1e308*10)=0").is_err());
    assert!(evaluate("1/ctan(0)").is_err());
    // A large float shows its shortest digits, as `Decimal(repr(..))` does.
    assert_eq!(
        decimal(Number::Float(2f64.powi(80))),
        "1208925819614629200000000"
    );
}

#[test]
fn enter_from_another_control_puts_the_keyboard_back_on_the_line_and_the_history_is_trimmed() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed(" 2+2 "));
    actions.extend([
        key("tab"),
        key("enter"),
        pause(),
        record(&seen, |tree| {
            format!(
                "{} {}",
                tree.focused() == Some(window(tree).line),
                calc_history()[0]
            )
        }),
    ]);
    run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), ["true 2+2"]);
}

#[test]
fn only_the_first_key_after_a_result_is_special() {
    let directory = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![ctrl_f6(), pause()];
    actions.extend(typed("2*3"));
    actions.push(key("enter"));
    actions.extend(typed("5"));
    actions.push(key("home"));
    actions.extend(typed("+"));
    actions.push(record(&seen, |tree| line(tree).value.get_untracked()));
    run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), ["+5"]);
}
