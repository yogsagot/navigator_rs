//! Python's `test_clipboard.py`, navkit's half: OSC 52 both ways, the
//! desktop's tools, and the application.  The input line's keys are navml's
//! (`navml/tests/test_clipboard.rs`).

use std::path::PathBuf;

use crossterm::event::{Event as CtEvent, KeyCode, KeyEvent as CtKeyEvent, KeyModifiers};

use navkit::capabilities::TerminalInfo;
use navkit::clipboard;
use navkit::events::PasteEvent;
use navkit::terminal::{KeyboardState, clipboard_osc, clipboard_query};
use navkit::testing::{Action, FakeTerminal, NoHooks, RecordingWidget, run_app};
use navkit::{Application, Event, Frame, Handled, Tree, Widget, WidgetId};

// -- OSC 52 ------------------------------------------------------------------

#[test]
fn a_copy_is_osc_52_with_the_text_in_base64() {
    assert_eq!(clipboard_osc("héllo", false), "\x1b]52;c;aMOpbGxv\x07");
    assert!(clipboard_osc("x", true).starts_with("\x1b]52;p;"));
    assert_eq!(clipboard_query(false), "\x1b]52;c;?\x07");
}

/// What crossterm makes of `bytes`, which reach here one event per byte as
/// legacy input: `ESC` and a character is that character with Alt, a control
/// byte is Ctrl and a letter, a capital carries Shift.
fn crossterm_reads(bytes: &[u8]) -> Vec<CtEvent> {
    let mut events = Vec::new();
    let mut alt = false;
    for &byte in bytes {
        if byte == 0x1b {
            alt = true;
            continue;
        }
        let (code, mut modifiers) = match byte {
            0x01..=0x1a => (
                KeyCode::Char((b'a' + byte - 1) as char),
                KeyModifiers::CONTROL,
            ),
            _ => {
                let char = byte as char;
                let shift = if char.is_uppercase() {
                    KeyModifiers::SHIFT
                } else {
                    KeyModifiers::NONE
                };
                (KeyCode::Char(char), shift)
            }
        };
        if alt {
            modifiers |= KeyModifiers::ALT;
            alt = false;
        }
        events.push(CtEvent::Key(CtKeyEvent::new(code, modifiers)));
    }
    events
}

fn feed(state: &mut KeyboardState, bytes: &[u8]) -> Vec<Event> {
    crossterm_reads(bytes)
        .into_iter()
        .flat_map(|event| state.translate(event))
        .collect()
}

fn paste(text: &str) -> Event {
    Event::Paste(PasteEvent {
        text: text.to_string(),
    })
}

#[test]
fn the_terminal_s_answer_is_a_paste_even_split_across_reads() {
    let reply = clipboard_osc("two\nlines", false);
    let mut state = KeyboardState::default();
    assert_eq!(feed(&mut state, &reply.as_bytes()[..6]), []);
    assert!(state.pending_since().is_none()); // a slow answer is not a lone ESC
    assert_eq!(
        feed(&mut state, &reply.as_bytes()[6..]),
        [paste("two\nlines")]
    );
}

#[test]
fn an_answer_ended_by_st_is_read_too_and_what_follows_is_typed() {
    let events = feed(&mut KeyboardState::default(), b"\x1b]52;c;aGk=\x1b\\x");
    assert_eq!(events[0], paste("hi"));
    let Event::Key(key) = &events[1] else {
        panic!("{events:?}")
    };
    assert_eq!(key.key, "x");
}

#[test]
fn an_empty_answer_is_no_paste() {
    assert_eq!(feed(&mut KeyboardState::default(), b"\x1b]52;c;\x07"), []);
}

#[test]
fn alt_bracket_still_types_when_no_answer_follows() {
    let mut state = KeyboardState::default();
    assert_eq!(feed(&mut state, b"\x1b]"), []);
    assert!(state.pending_since().is_some());
    let events = state.flush();
    let [Event::Key(key)] = events.as_slice() else {
        panic!("{events:?}")
    };
    assert_eq!((key.key.as_str(), key.alt), ("]", true));
}

/// Not in Python, whose parser sees the bytes: here a head that stops
/// matching gives back every key it held, in order.
#[test]
fn alt_bracket_and_what_was_typed_after_it_are_keys() {
    let events = feed(&mut KeyboardState::default(), b"\x1b]5x");
    let keys: Vec<_> = events
        .iter()
        .map(|event| match event {
            Event::Key(key) => (key.key.clone(), key.alt),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        keys,
        [
            ("]".to_string(), true),
            ("5".to_string(), false),
            ("x".to_string(), false)
        ]
    );
}

fn info(environment: &[(&str, &str)]) -> TerminalInfo {
    TerminalInfo::detect_from(
        |name| {
            environment
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        },
        true,
        None,
        None,
    )
}

#[test]
fn navkit_clipboard_switches_osc_52() {
    for (value, expected) in [("", true), ("off", false), ("on", true)] {
        let detected = info(&[("TERM", "xterm-256color"), ("NAVKIT_CLIPBOARD", value)]);
        assert_eq!(detected.clipboard, expected, "{value:?}");
    }
}

#[test]
fn the_linux_console_gets_no_osc_52() {
    assert!(!info(&[("TERM", "linux")]).clipboard);
}

// -- the desktop's tools -------------------------------------------------------

fn environment(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |name| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_string())
    }
}

#[test]
fn wayland_is_asked_before_x() {
    let which = |name: &str| Some(PathBuf::from(format!("/usr/bin/{name}")));
    let env = environment(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")]);
    assert_eq!(
        clipboard::copy_command_with(false, &env, &which).unwrap(),
        ["wl-copy"]
    );
    assert_eq!(
        clipboard::paste_command_with(true, &env, &which).unwrap(),
        ["wl-paste", "--no-newline", "--primary"]
    );
}

#[test]
fn x_takes_whichever_tool_is_installed() {
    let env = environment(&[("DISPLAY", ":0")]);
    let only_xsel = |name: &str| (name == "xsel").then(|| PathBuf::from("/usr/bin/xsel"));
    assert_eq!(
        clipboard::copy_command_with(false, &env, &only_xsel).unwrap(),
        ["xsel", "--clipboard", "--input"]
    );
    assert_eq!(
        clipboard::paste_command_with(false, &env, &only_xsel).unwrap(),
        ["xsel", "--clipboard", "--output"]
    );
}

#[test]
fn no_display_means_no_tool() {
    let env = environment(&[]);
    let anything = |_: &str| Some(PathBuf::from("/bin/true"));
    assert_eq!(clipboard::copy_command_with(false, &env, &anything), None);
}

// -- the application -------------------------------------------------------------

fn application(terminal: &FakeTerminal) -> Application<NoHooks> {
    let mut app = Application::new(NoHooks).with_terminal(terminal.clone());
    let root = app
        .context
        .tree
        .insert(RecordingWidget::default(), Frame::default());
    app.set_root(Some(root));
    app
}

#[test]
fn a_copy_goes_to_the_terminal() {
    let terminal = FakeTerminal::default();
    let mut app = application(&terminal);
    app.copy_to_clipboard("text", false);
    app.copy_to_clipboard("", false); // nothing to copy is not a copy
    assert_eq!(terminal.state().clipboard, [("text".to_string(), false)]);
}

#[test]
fn a_paste_asked_for_without_a_tool_asks_the_terminal() {
    // FakeTerminal is not a tty, so no desktop tool is tried.
    let terminal = FakeTerminal::default();
    let mut app = application(&terminal);
    run_app(
        &mut app,
        vec![Action::call(|context| context.tree.request_clipboard(true))],
    )
    .unwrap();
    assert_eq!(terminal.state().clipboard_queries, [true]);
}

#[test]
fn a_copy_a_widget_asks_for_is_made_after_the_dispatch() {
    let terminal = FakeTerminal::default();
    let mut app = application(&terminal);
    run_app(
        &mut app,
        vec![Action::call(|context| {
            context.tree.copy_to_clipboard("from a widget", true)
        })],
    )
    .unwrap();
    assert_eq!(
        terminal.state().clipboard,
        [("from a widget".to_string(), true)]
    );
}

/// A widget that keeps what is pasted to it.
#[derive(Default)]
struct Taker {
    pasted: Vec<String>,
}

impl Widget for Taker {
    fn on_paste<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a PasteEvent,
    ) -> Handled<'a> {
        self.pasted.push(event.text.clone());
        navkit::handled(true)
    }
}

#[test]
fn a_paste_reaches_the_focused_widget_when_the_application_declines_it() {
    let terminal = FakeTerminal::default();
    let mut app = application(&terminal);
    let tree = &mut app.context.tree;
    let root = tree.root().unwrap();
    let field = tree.insert(Taker::default(), Frame::default());
    tree.geometry(field).can_focus.set(true);
    tree.add(root, field);
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                context.tree.focus(field);
            }),
            paste("pasted").into(),
        ],
    )
    .unwrap();
    let taker = app.context.tree.get::<Taker>(field).unwrap();
    assert_eq!(taker.pasted, ["pasted"]);
}

// -- the private clipboard -------------------------------------------------------

/// An application whose focused `Taker` hears the pastes; its id.
fn taking(terminal: &FakeTerminal) -> (Application<NoHooks>, WidgetId) {
    let mut app = application(terminal);
    let tree = &mut app.context.tree;
    let root = tree.root().unwrap();
    let field = tree.insert(Taker::default(), Frame::default());
    tree.geometry(field).can_focus.set(true);
    tree.add(root, field);
    tree.focus(field);
    (app, field)
}

fn pasted(app: &Application<NoHooks>, field: WidgetId) -> Vec<String> {
    app.context.tree.get::<Taker>(field).unwrap().pasted.clone()
}

#[test]
fn a_private_clipboard_keeps_a_copy_from_the_terminal_and_pastes_it_back() {
    let terminal = FakeTerminal::default();
    let (mut app, field) = taking(&terminal);
    app.context.tree.system_clipboard().set(false);
    run_app(
        &mut app,
        vec![
            Action::call(|context| context.tree.copy_to_clipboard("kept", false)),
            Action::call(|context| context.tree.request_clipboard(false)),
        ],
    )
    .unwrap();
    assert!(terminal.state().clipboard.is_empty());
    assert!(terminal.state().clipboard_queries.is_empty());
    assert_eq!(pasted(&app, field), ["kept"]);
}

#[test]
fn the_private_primary_selection_is_its_own() {
    let terminal = FakeTerminal::default();
    let (mut app, field) = taking(&terminal);
    app.context.tree.system_clipboard().set(false);
    run_app(
        &mut app,
        vec![
            Action::call(|context| context.tree.copy_to_clipboard("clip", false)),
            Action::call(|context| context.tree.copy_to_clipboard("sel", true)),
            Action::call(|context| context.tree.request_clipboard(true)),
        ],
    )
    .unwrap();
    assert_eq!(pasted(&app, field), ["sel"]);
}

#[test]
fn a_copy_made_with_the_system_clipboard_is_there_once_it_is_off() {
    let terminal = FakeTerminal::default();
    let (mut app, field) = taking(&terminal);
    run_app(
        &mut app,
        vec![
            Action::call(|context| context.tree.copy_to_clipboard("before", false)),
            Action::call(|context| context.tree.system_clipboard().set(false)),
            Action::call(|context| context.tree.request_clipboard(false)),
        ],
    )
    .unwrap();
    assert_eq!(terminal.state().clipboard, [("before".to_string(), false)]);
    assert_eq!(pasted(&app, field), ["before"]);
}

// Beyond Python's: an empty private clipboard pastes nothing.
#[test]
fn an_empty_private_clipboard_pastes_nothing() {
    let terminal = FakeTerminal::default();
    let (mut app, field) = taking(&terminal);
    app.context.tree.system_clipboard().set(false);
    run_app(
        &mut app,
        vec![Action::call(|context| {
            context.tree.request_clipboard(false)
        })],
    )
    .unwrap();
    assert!(pasted(&app, field).is_empty());
    assert!(terminal.state().clipboard_queries.is_empty());
}
