//! Turning terminal input into events.
//!
//! In Python, navkit decoded the bytes itself (`InputParser`).  In Rust
//! crossterm decodes them, and navkit maps what crossterm reports with
//! `from_crossterm`.  crossterm's parser is private, so each case below feeds
//! the event that crossterm 0.29 produces for the byte sequence in the
//! comment (see its `event/sys/unix/parse.rs`), and checks it comes out the
//! way the Python parser named it.
//!
//! What only the parser did has no test here: sequences or UTF-8 split
//! across reads, the lone-ESC wait, dropping unknown and malformed
//! sequences, and bracketed paste framing.  The pty check covers them.

use crossterm::event::{
    Event as CtEvent, KeyCode, KeyEvent as CtKey, KeyModifiers, MouseButton as CtButton,
    MouseEvent as CtMouse, MouseEventKind,
};
use navkit::events::{MouseAction, MouseButton};
use navkit::terminal::from_crossterm;
use navkit::{Event, KeyEvent};

const NONE: KeyModifiers = KeyModifiers::NONE;
const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
const CONTROL: KeyModifiers = KeyModifiers::CONTROL;
const ALT: KeyModifiers = KeyModifiers::ALT;

fn key_of(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    match from_crossterm(CtEvent::Key(CtKey::new(code, modifiers))) {
        Some(Event::Key(key)) => key,
        other => panic!("{code:?} {modifiers:?} gave {other:?}"),
    }
}

fn name_of(code: KeyCode, modifiers: KeyModifiers) -> String {
    key_of(code, modifiers).name()
}

#[test]
fn plain_and_control_keys() {
    let cases = [
        (KeyCode::Char('a'), NONE, "a"),             // a
        (KeyCode::Char('Z'), SHIFT, "shift+z"),      // Z
        (KeyCode::Char('q'), CONTROL, "ctrl+q"),     // \x11
        (KeyCode::Char('a'), CONTROL, "ctrl+a"),     // \x01
        (KeyCode::Char('z'), CONTROL, "ctrl+z"),     // \x1a
        (KeyCode::Enter, NONE, "enter"),             // \r
        (KeyCode::Char('j'), CONTROL, "enter"),      // \n in raw mode
        (KeyCode::Tab, NONE, "tab"),                 // \t
        (KeyCode::Backspace, NONE, "backspace"),     // \x7f
        (KeyCode::Char('h'), CONTROL, "backspace"),  // \x08
        (KeyCode::Char(' '), CONTROL, "ctrl+space"), // \x00
        (KeyCode::Char(' '), NONE, " "),             // space
        (KeyCode::Char('4'), CONTROL, "ctrl+\\"),    // \x1c
        (KeyCode::Char('5'), CONTROL, "ctrl+]"),     // \x1d
        (KeyCode::Char('6'), CONTROL, "ctrl+^"),     // \x1e
        (KeyCode::Char('7'), CONTROL, "ctrl+_"),     // \x1f
    ];
    for (code, modifiers, expected) in cases {
        assert_eq!(name_of(code, modifiers), expected, "{code:?} {modifiers:?}");
    }
}

#[test]
fn escape_sequences() {
    let cases = [
        (KeyCode::Up, NONE, "up"),                              // \x1b[A
        (KeyCode::Down, NONE, "down"),                          // \x1b[B
        (KeyCode::Right, NONE, "right"),                        // \x1b[C
        (KeyCode::Left, NONE, "left"),                          // \x1b[D
        (KeyCode::Home, NONE, "home"),                          // \x1b[H
        (KeyCode::End, NONE, "end"),                            // \x1b[F
        (KeyCode::F(1), NONE, "f1"),                            // \x1bOP
        (KeyCode::F(4), NONE, "f4"),                            // \x1bOS
        (KeyCode::F(5), NONE, "f5"),                            // \x1b[15~
        (KeyCode::F(10), NONE, "f10"),                          // \x1b[21~
        (KeyCode::F(12), NONE, "f12"),                          // \x1b[24~
        (KeyCode::Insert, NONE, "insert"),                      // \x1b[2~
        (KeyCode::Delete, NONE, "delete"),                      // \x1b[3~
        (KeyCode::PageUp, NONE, "pageup"),                      // \x1b[5~
        (KeyCode::PageDown, NONE, "pagedown"),                  // \x1b[6~
        (KeyCode::BackTab, SHIFT, "shift+tab"),                 // \x1b[Z
        (KeyCode::Char('x'), ALT, "alt+x"),                     // \x1bx
        (KeyCode::Char('q'), CONTROL.union(ALT), "ctrl+alt+q"), // \x1b\x11
        (KeyCode::Esc, NONE, "escape"),                         // \x1b, once no more input follows
    ];
    for (code, modifiers, expected) in cases {
        assert_eq!(name_of(code, modifiers), expected, "{code:?} {modifiers:?}");
    }
}

#[test]
fn modifiers() {
    let cases = [
        (KeyCode::Up, SHIFT, "shift+up"),                     // \x1b[1;2A
        (KeyCode::Up, ALT, "alt+up"),                         // \x1b[1;3A
        (KeyCode::Up, CONTROL, "ctrl+up"),                    // \x1b[1;5A
        (KeyCode::Up, CONTROL.union(SHIFT), "ctrl+shift+up"), // \x1b[1;6A
        (
            KeyCode::Up,
            CONTROL.union(ALT).union(SHIFT),
            "ctrl+alt+shift+up",
        ), // \x1b[1;8A
        (KeyCode::Delete, CONTROL, "ctrl+delete"),            // \x1b[3;5~
    ];
    for (code, modifiers, expected) in cases {
        assert_eq!(name_of(code, modifiers), expected, "{code:?} {modifiers:?}");
    }
}

#[test]
fn unicode() {
    let chars: Vec<_> = ['ā', 'β', '☺']
        .into_iter()
        .map(|c| key_of(KeyCode::Char(c), NONE).char)
        .collect();
    assert_eq!(chars, [Some('ā'), Some('β'), Some('☺')]);
}

#[test]
fn key_events_carry_their_text() {
    let event = key_of(KeyCode::Char('A'), SHIFT);
    assert_eq!(
        (event.key.as_str(), event.char, event.shift),
        ("a", Some('A'), true)
    );
    assert!(event.is_printable());
}

#[test]
fn shift_tab_carries_a_tab() {
    let event = key_of(KeyCode::BackTab, SHIFT);
    assert_eq!(event.char, Some('\t'));
}

#[test]
fn key_releases_are_dropped() {
    let mut release = CtKey::new(KeyCode::Char('a'), NONE);
    release.kind = crossterm::event::KeyEventKind::Release;
    assert_eq!(from_crossterm(CtEvent::Key(release)), None);
}

fn mouse(
    kind: MouseEventKind,
    column: u16,
    row: u16,
    modifiers: KeyModifiers,
) -> navkit::MouseClickEvent {
    let event = CtMouse {
        kind,
        column,
        row,
        modifiers,
    };
    match from_crossterm(CtEvent::Mouse(event)) {
        Some(Event::MouseClick(mouse)) => mouse,
        other => panic!("{kind:?} gave {other:?}"),
    }
}

#[test]
fn mouse_reports() {
    use MouseEventKind::*;
    let cases = [
        (
            Down(CtButton::Left),
            9,
            4,
            MouseButton::Left,
            MouseAction::Press,
        ), // \x1b[<0;10;5M
        (
            Up(CtButton::Left),
            9,
            4,
            MouseButton::Left,
            MouseAction::Release,
        ), // \x1b[<0;10;5m
        (
            Down(CtButton::Middle),
            0,
            0,
            MouseButton::Middle,
            MouseAction::Press,
        ), // \x1b[<1;1;1M
        (
            Down(CtButton::Right),
            2,
            3,
            MouseButton::Right,
            MouseAction::Press,
        ), // \x1b[<2;3;4M
        (
            Drag(CtButton::Left),
            6,
            7,
            MouseButton::Left,
            MouseAction::Move,
        ), // \x1b[<32;7;8M
        // Mode 1003: the pointer moving with no button held.
        (Moved, 6, 7, MouseButton::None, MouseAction::Move), // \x1b[<35;7;8M
        (ScrollUp, 2, 2, MouseButton::WheelUp, MouseAction::Press), // \x1b[<64;3;3M
        (ScrollDown, 2, 2, MouseButton::WheelDown, MouseAction::Press), // \x1b[<65;3;3M
    ];
    for (kind, x, y, button, action) in cases {
        let event = mouse(kind, x, y, NONE);
        assert_eq!(
            (event.x, event.y, event.button, event.action),
            (i32::from(x), i32::from(y), button, action),
            "{kind:?}"
        );
    }
}

#[test]
fn mouse_modifiers() {
    // \x1b[<28;1;1M: 16 ctrl + 8 alt + 4 shift
    let event = mouse(
        MouseEventKind::Down(CtButton::Left),
        0,
        0,
        CONTROL.union(ALT).union(SHIFT),
    );
    assert_eq!((event.ctrl, event.alt, event.shift), (true, true, true));
}

#[test]
fn bracketed_paste_keeps_control_bytes_verbatim() {
    // \x1b[200~one\rtwo\x1b[201~
    let event = from_crossterm(CtEvent::Paste("one\rtwo".to_string()));
    assert_eq!(
        event,
        Some(Event::Paste(navkit::PasteEvent {
            text: "one\rtwo".to_string()
        }))
    );
}

#[test]
fn resize_and_focus() {
    assert_eq!(
        from_crossterm(CtEvent::Resize(100, 40)),
        Some(Event::Resize(navkit::ResizeEvent {
            width: 100,
            height: 40
        }))
    );
    assert_eq!(from_crossterm(CtEvent::FocusGained), None);
}
