//! Running a child on a pty this application owns.
//!
//! `FakeTerminal` cannot stand in for the pty: the point of the module is a
//! real child on a real pty, so these tests use one.  They are the only tests
//! in the suite that start processes, and each one waits on the child's own
//! exit rather than on a timer.  The application around them is only there to
//! carry the child's output onto a loop.

use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use navkit::console::ConsoleScreen;
use navkit::process::{MARKER, PtyProcess};
use navkit::screen::Surface;
use navkit::style::RED;
use navkit::terminal::encode_key;
use navkit::testing::{FakeTerminal, key};
use navkit::{Application, Hooks, KeyEvent};

struct Quiet;

impl Hooks for Quiet {}

type Shared<T> = Arc<Mutex<T>>;

/// A pty process feeding a console, and an application whose loop carries
/// its output -- and exits when the child does.
fn harness(
    argv: &[&str],
    columns: u16,
    lines: u16,
) -> (Application<Quiet>, PtyProcess, Shared<ConsoleScreen>) {
    let app = Application::new(Quiet).with_terminal(FakeTerminal::new(80, 24));
    let console = Arc::new(Mutex::new(ConsoleScreen::new(
        i32::from(columns),
        i32::from(lines),
    )));
    let screen = console.clone();
    let process = PtyProcess::new(argv)
        .with_size(columns, lines)
        .on_output(move |_, data| screen.lock().unwrap().feed(&data))
        .on_exit(|context, _| context.exit());
    (app, process, console)
}

/// Run `app` until it exits, alongside `meanwhile`, under a timeout.
fn run_until_exit<F: Future<Output = ()>>(app: &mut Application<Quiet>, meanwhile: F) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let run = async {
            let (result, ()) = tokio::join!(app.run_async(), meanwhile);
            result
        };
        tokio::time::timeout(Duration::from_secs(10), run)
            .await
            .expect("the child did not finish")
            .unwrap();
    });
}

/// Run `argv` to completion and return its console screen and the process.
fn collect(argv: &[&str], columns: u16, lines: u16, feed: &[u8]) -> (ConsoleScreen, PtyProcess) {
    let (mut app, mut process, console) = harness(argv, columns, lines);
    process.start(&app.waker()).unwrap();
    process.write(feed);
    run_until_exit(&mut app, async {});
    // The process's output handler still holds a share of it.
    let console = std::mem::replace(&mut *console.lock().unwrap(), ConsoleScreen::new(1, 1));
    (console, process)
}

fn collect_sh(script: &str) -> (ConsoleScreen, PtyProcess) {
    collect(&["/bin/sh", "-c", script], 40, 6, b"")
}

fn text_of(console: &mut ConsoleScreen, row: i32) -> String {
    let columns = console.columns();
    let surface = console.surface();
    let text: String = (0..columns)
        .map(|x| {
            let text = surface.get(x, row).text;
            if text.is_empty() {
                " ".to_string()
            } else {
                text.to_string()
            }
        })
        .collect();
    text.trim_end().to_string()
}

fn all_text(console: &mut ConsoleScreen) -> String {
    (0..console.lines())
        .map(|y| text_of(console, y))
        .collect::<Vec<_>>()
        .join("\n")
}

fn exit_code(process: &PtyProcess) -> Option<i32> {
    ExitStatus::from_raw(process.status().unwrap()).code()
}

#[test]
fn a_childs_output_arrives_as_cells() {
    let (mut console, process) = collect_sh("printf 'hello\\r\\n'");
    assert_eq!(text_of(&mut console, 0), "hello");
    assert_eq!(process.status(), Some(0));
    assert!(!process.is_running());
}

#[test]
fn a_childs_colours_arrive_too() {
    let (mut console, _) = collect_sh("printf '\\033[31mred\\033[0m\\r\\n'");
    assert_eq!(text_of(&mut console, 0), "red");
    assert_eq!(console.surface().get(0, 0).style.fg, Some(RED));
}

#[test]
fn a_failing_child_reports_its_status() {
    let (_, process) = collect_sh("exit 3");
    assert_eq!(exit_code(&process), Some(3));
}

#[test]
fn a_child_that_cannot_be_executed_exits_rather_than_hanging() {
    let (_, process) = collect(&["/nonexistent/definitely-not-a-program"], 40, 6, b"");
    assert_eq!(exit_code(&process), Some(127));
}

#[test]
fn the_child_is_told_it_is_running_inside_navigator() {
    let (mut console, _) = collect_sh(&format!("printf '%s\\r\\n' \"${MARKER}\""));
    assert_eq!(text_of(&mut console, 0), "1");
}

#[test]
fn the_child_is_told_how_big_its_terminal_is() {
    let (mut console, _) = collect_sh("stty size 2>/dev/null || echo unavailable");
    // `stty size' prints rows then columns, which is the order TIOCSWINSZ
    // takes them in and the easiest pair to transpose.
    assert!(["6 40", "unavailable"].contains(&text_of(&mut console, 0).as_str()));
}

#[test]
fn what_is_written_reaches_the_childs_stdin() {
    let script = "read line; printf 'got %s\\r\\n' \"$line\"";
    let (mut console, _) = collect(&["/bin/sh", "-c", script], 40, 6, b"typed\r");
    assert!(all_text(&mut console).contains("got typed"));
}

#[test]
fn a_key_event_can_be_typed_at_a_child() {
    let script = "read line; printf 'got %s\\r\\n' \"$line\"";
    let typed = [
        encode_key(&KeyEvent {
            char: Some('h'),
            ..key("h")
        }),
        encode_key(&key("enter")),
    ]
    .concat();
    let (mut console, _) = collect(&["/bin/sh", "-c", script], 40, 6, &typed);
    assert!(all_text(&mut console).contains("got h"));
}

#[test]
fn resizing_signals_the_child() {
    // Report the size again whenever the kernel says it changed.
    let script = "trap 'stty size; exit 0' WINCH; sleep 5 & wait";
    let (mut app, mut process, console) = harness(&["/bin/sh", "-c", script], 40, 6);
    process.start(&app.waker()).unwrap();
    let process = Arc::new(Mutex::new(process));
    let resized = process.clone();
    run_until_exit(&mut app, async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        resized.lock().unwrap().set_size(30, 9);
    });
    assert!(all_text(&mut console.lock().unwrap()).contains("9 30"));
}

#[test]
fn a_child_can_be_terminated() {
    let (mut app, mut process, _) = harness(&["/bin/sh", "-c", "sleep 30"], 40, 6);
    process.start(&app.waker()).unwrap();
    let process = Arc::new(Mutex::new(process));
    let target = process.clone();
    run_until_exit(&mut app, async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        target.lock().unwrap().terminate();
    });
    assert!(!process.lock().unwrap().is_running());
}

#[test]
fn starting_twice_is_refused() {
    let (mut app, mut process, _) = harness(&["/bin/sh", "-c", "exit 0"], 40, 6);
    process.start(&app.waker()).unwrap();
    assert!(process.start(&app.waker()).is_err());
    run_until_exit(&mut app, async {});
}
