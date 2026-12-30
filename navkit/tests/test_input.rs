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
        (KeyCode::Char(' '), NONE, "space"),         // the key is " "; its name is bindable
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

/// Python's `test_a_doubled_escape_is_one_escape_key`: one press some
/// terminals send as two bytes, or a double tap inside the timeout -- either
/// way one key, or Esc on a drop-down closes its dialog too.  crossterm reads
/// `\x1b\x1b` in one read as one Esc already; what reaches `KeyboardState`
/// is the pair split across reads, two Escs, which it joins inside
/// `ESCAPE_TIMEOUT`.
#[test]
fn a_doubled_escape_is_one_escape_key() {
    use navkit::terminal::{ESCAPE_TIMEOUT, KeyboardState};
    use std::time::{Duration, Instant};
    let escape = || CtEvent::Key(CtKey::new(KeyCode::Esc, NONE));
    let names = |events: Vec<Event>| -> Vec<String> {
        events
            .into_iter()
            .map(|event| match event {
                Event::Key(key) => key.name(),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut state = KeyboardState::default();
    // \x1b, then \x1b in the next read: one key.
    assert_eq!(names(state.translate_at(escape(), at(0))), ["escape"]);
    assert_eq!(
        names(state.translate_at(escape(), at(10))),
        Vec::<String>::new()
    );
    // \x1b\x1ba: one Escape and the a.
    assert_eq!(names(state.translate_at(escape(), at(200))), ["escape"]);
    assert_eq!(
        names(state.translate_at(escape(), at(201))),
        Vec::<String>::new()
    );
    let a = CtEvent::Key(CtKey::new(KeyCode::Char('a'), NONE));
    assert_eq!(names(state.translate_at(a, at(202))), ["a"]);
    // Beyond Python's: a pair joined, the next Esc is a key of its own; and
    // one past the timeout, or after anything else, is a second key.
    assert_eq!(names(state.translate_at(escape(), at(300))), ["escape"]);
    assert_eq!(
        names(state.translate_at(escape(), at(301))),
        Vec::<String>::new()
    );
    assert_eq!(names(state.translate_at(escape(), at(302))), ["escape"]);
    let later = 400 + ESCAPE_TIMEOUT.as_millis() as u64 + 1;
    assert_eq!(names(state.translate_at(escape(), at(400))), ["escape"]);
    assert_eq!(names(state.translate_at(escape(), at(later))), ["escape"]);
    let b = CtEvent::Key(CtKey::new(KeyCode::Char('b'), NONE));
    assert_eq!(names(state.translate_at(b, at(1000))), ["b"]);
    assert_eq!(names(state.translate_at(escape(), at(1001))), ["escape"]);
    // Under the kitty protocol every Esc is its own `CSI 27u`: none joins.
    let mut kitty = KeyboardState::default();
    let release = CtEvent::Key(CtKey::new_with_kind(
        KeyCode::Esc,
        NONE,
        crossterm::event::KeyEventKind::Release,
    ));
    kitty.translate_at(release, at(0));
    let pressed = |events: Vec<Event>| {
        events
            .iter()
            .filter(|event| matches!(event, Event::Key(_)))
            .count()
    };
    assert_eq!(pressed(kitty.translate_at(escape(), at(1))), 1);
    assert_eq!(pressed(kitty.translate_at(escape(), at(2))), 1);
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

/// A kitty report says Shift on a Ctrl key (`CSI 91;6u`, `CSI 97;6u`), and
/// the key keeps it, as Python's `_kitty_key` does; a legacy C0 byte has none.
#[test]
fn ctrl_shift_on_a_character_keeps_its_shift() {
    assert_eq!(
        name_of(KeyCode::Char('['), CONTROL.union(SHIFT)),
        "ctrl+shift+["
    );
    assert_eq!(
        name_of(KeyCode::Char('a'), CONTROL.union(SHIFT)),
        "ctrl+shift+a"
    );
    assert_eq!(name_of(KeyCode::Char('a'), CONTROL), "ctrl+a");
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

// -- the kitty keyboard protocol ---------------------------------------------
//
// crossterm decodes `CSI u` itself: a key, its event type (press, repeat,
// release), a bare modifier as `KeyCode::Modifier` with its own bit already
// set, and focus in and out.  What is navkit's is `KeyboardState`, the held
// set Python's `InputParser.modifiers` keeps.
//
// Not ported: Python's SS3 with a modifier (`ESC O 5 R`, Ctrl+F3 from a
// terminal that sends the F1-F4 keys that way), split or whole.  crossterm
// 0.29 reads `ESC O` followed only by the final byte, and drops the rest as
// a malformed sequence; its parser is private.  Under the kitty protocol
// every key is a `CSI` sequence, so it matters only to a legacy terminal.

use crossterm::event::{KeyEventKind, KeyEventState, ModifierKeyCode};
use navkit::events::{KeyReleaseEvent, Modifiers, ModifiersEvent};
use navkit::terminal::KeyboardState;

fn kitty(code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> CtEvent {
    CtEvent::Key(CtKey::new_with_kind(code, modifiers, kind))
}

fn held(names: &[&str]) -> Event {
    Event::Modifiers(ModifiersEvent {
        modifiers: Modifiers::of(names),
    })
}

const PRESS: KeyEventKind = KeyEventKind::Press;
const REPEAT: KeyEventKind = KeyEventKind::Repeat;
const RELEASE: KeyEventKind = KeyEventKind::Release;

#[test]
fn a_bare_modifier_moves_the_held_set_and_nothing_else() {
    let mut state = KeyboardState::default();
    let alt = KeyCode::Modifier(ModifierKeyCode::LeftAlt);
    // CSI 57443;3u
    assert_eq!(state.translate(kitty(alt, ALT, PRESS)), [held(&["alt"])]);
    // CSI 57443;3:2u -- a repeat of a held key changes nothing, so says nothing.
    assert_eq!(state.translate(kitty(alt, ALT, REPEAT)), []);
    // CSI 57442;7u
    let ctrl = KeyCode::Modifier(ModifierKeyCode::LeftControl);
    assert_eq!(
        state.translate(kitty(ctrl, ALT | CONTROL, PRESS)),
        [held(&["alt", "ctrl"])]
    );
    // CSI 57443;5:3u -- crossterm sets the released key's own bit again.
    assert_eq!(
        state.translate(kitty(alt, CONTROL | ALT, RELEASE)),
        [held(&["ctrl"])]
    );
    // CSI 57448;1:3u
    let right_ctrl = KeyCode::Modifier(ModifierKeyCode::RightControl);
    assert_eq!(
        state.translate(kitty(right_ctrl, CONTROL, RELEASE)),
        [held(&[])]
    );
    // CSI 57444;9u -- Super is reported and ignored.
    let super_key = KeyCode::Modifier(ModifierKeyCode::LeftSuper);
    assert_eq!(
        state.translate(kitty(super_key, KeyModifiers::SUPER, PRESS)),
        []
    );
}

#[test]
fn a_kitty_key_corrects_a_release_that_went_missing() {
    let mut state = KeyboardState::default();
    let shift = KeyCode::Modifier(ModifierKeyCode::LeftShift);
    state.translate(kitty(shift, SHIFT, PRESS));
    assert_eq!(state.modifiers, Modifiers::of(["shift"]));
    // CSI 97u
    assert_eq!(
        state.translate(kitty(KeyCode::Char('a'), NONE, PRESS)),
        [held(&[]), Event::Key(key_of(KeyCode::Char('a'), NONE))]
    );
}

/// crossterm folds Shift into the shifted character (`CSI 97:65;2u` is `A`
/// with no Shift), which must not read as Shift let go.
#[test]
fn a_shifted_character_keeps_shift_held() {
    let mut state = KeyboardState::default();
    let shift = KeyCode::Modifier(ModifierKeyCode::LeftShift);
    state.translate(kitty(shift, SHIFT, PRESS));
    for char in ['A', '!'] {
        let events = state.translate(kitty(KeyCode::Char(char), NONE, PRESS));
        assert_eq!(events.len(), 1, "{char}: {events:?}");
        assert_eq!(state.modifiers, Modifiers::of(["shift"]), "{char}");
    }
}

#[test]
fn a_released_key_is_not_a_key() {
    let mut state = KeyboardState::default();
    // CSI 97;1:3u, CSI 15;1:3~
    let mut events = state.translate(kitty(KeyCode::Char('a'), NONE, RELEASE));
    events.extend(state.translate(kitty(KeyCode::F(5), NONE, RELEASE)));
    assert!(!events.iter().any(|event| matches!(event, Event::Key(_))));
    assert_eq!(
        events,
        [
            Event::KeyRelease(KeyReleaseEvent {
                key: "a".into(),
                char: Some('a'),
                ..KeyReleaseEvent::default()
            }),
            Event::KeyRelease(KeyReleaseEvent {
                key: "f5".into(),
                ..KeyReleaseEvent::default()
            }),
        ]
    );
}

#[test]
fn a_kitty_press_says_its_release_will_follow() {
    let mut state = KeyboardState::default();
    let space = KeyReleaseEvent {
        key: " ".into(),
        char: Some(' '),
        ..KeyReleaseEvent::default()
    };
    // CSI 32u.  A kitty press is told apart by what came before it, so the
    // state has seen one release already -- Python reads it off the bytes.
    state.translate(kitty(KeyCode::Char('a'), NONE, RELEASE));
    let [Event::Key(press)] = &state.translate(kitty(KeyCode::Char(' '), NONE, PRESS))[..] else {
        panic!("not one key");
    };
    assert_eq!(*press, key_of(KeyCode::Char(' '), NONE));
    assert!(press.releases);
    // CSI 32;1:3u
    assert_eq!(
        state.translate(kitty(KeyCode::Char(' '), NONE, RELEASE)),
        [Event::KeyRelease(space)]
    );
}

#[test]
fn a_legacy_press_promises_no_release() {
    let mut state = KeyboardState::default();
    let [Event::Key(press)] =
        &state.translate(CtEvent::Key(CtKey::new(KeyCode::Char(' '), NONE)))[..]
    else {
        panic!("not one key");
    };
    assert!(!press.releases);
}

#[test]
fn a_repeated_key_is_a_key() {
    let mut state = KeyboardState::default();
    assert_eq!(
        state.translate(kitty(KeyCode::Down, NONE, REPEAT)),
        [Event::Key(key_of(KeyCode::Down, NONE))]
    );
}

#[test]
fn losing_the_focus_forgets_what_was_held() {
    let mut state = KeyboardState::default();
    let alt = KeyCode::Modifier(ModifierKeyCode::LeftAlt);
    state.translate(kitty(alt, ALT, PRESS));
    assert_eq!(state.translate(CtEvent::FocusGained), []);
    assert_eq!(state.translate(CtEvent::FocusLost), [held(&[])]);
    assert_eq!(state.translate(CtEvent::FocusLost), []);
}

#[test]
fn legacy_input_never_holds_a_modifier() {
    // A legacy Ctrl+F5 is followed by no release, so believing it would
    // leave Ctrl held for good.  ESC [15;5~, ESC [1;3P, ESC x
    let mut state = KeyboardState::default();
    let mut names = Vec::new();
    for (code, modifiers) in [
        (KeyCode::F(5), CONTROL),
        (KeyCode::F(1), ALT),
        (KeyCode::Char('x'), ALT),
    ] {
        for event in state.translate(CtEvent::Key(CtKey::new(code, modifiers))) {
            match event {
                Event::Key(key) => names.push(key.name()),
                other => panic!("{other:?}"),
            }
        }
    }
    assert_eq!(names, ["ctrl+f5", "alt+f1", "alt+x"]);
    assert_eq!(state.modifiers, Modifiers::NONE);
}

/// What crossterm makes of a kitty report and of the legacy bytes for the
/// same key reach a key table under the same name.
#[test]
fn a_kitty_key_is_the_same_event_as_its_legacy_form() {
    let keypad = |c: char| {
        CtEvent::Key(CtKey::new_with_kind_and_state(
            KeyCode::Char(c),
            NONE,
            PRESS,
            KeyEventState::KEYPAD,
        ))
    };
    let cases = [
        // CSI 97:65;2;65u / A
        (
            kitty(KeyCode::Char('A'), NONE, PRESS),
            (KeyCode::Char('A'), SHIFT),
        ),
        // CSI 49:33;2;33u / !
        (
            kitty(KeyCode::Char('!'), NONE, PRESS),
            (KeyCode::Char('!'), NONE),
        ),
        // CSI 32;5u / NUL
        (
            kitty(KeyCode::Char(' '), CONTROL, PRESS),
            (KeyCode::Char(' '), CONTROL),
        ),
        // CSI 57399u / 0
        (keypad('0'), (KeyCode::Char('0'), NONE)),
        // CSI 9;2u / CSI Z
        (
            kitty(KeyCode::BackTab, SHIFT, PRESS),
            (KeyCode::BackTab, SHIFT),
        ),
        // CSI 27u / a lone ESC -- the kitty form needs no timeout to be told
        // from the start of a sequence, which is crossterm's to know.
        (kitty(KeyCode::Esc, NONE, PRESS), (KeyCode::Esc, NONE)),
    ];
    for (reported, (code, modifiers)) in cases {
        let got = from_crossterm(reported.clone());
        assert_eq!(
            got,
            Some(Event::Key(key_of(code, modifiers))),
            "{reported:?}"
        );
    }
}

// -- the other way: keys and the mouse back into bytes for a child -------------

use navkit::events::MouseClickEvent;
use navkit::terminal::{encode_key, encode_key_with, encode_mouse};

fn named_key(key: &str) -> KeyEvent {
    KeyEvent {
        releases: false,
        key: key.to_string(),
        char: None,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

#[test]
fn application_cursor_mode_sends_ss3() {
    for (key, normal, application) in [
        ("up", b"\x1b[A".as_slice(), b"\x1bOA".as_slice()),
        ("left", b"\x1b[D", b"\x1bOD"),
        ("home", b"\x1b[H", b"\x1bOH"),
        ("pageup", b"\x1b[5~", b"\x1b[5~"), // not a cursor key: DECCKM leaves it
    ] {
        assert_eq!(encode_key(&named_key(key)), normal, "{key}");
        assert_eq!(encode_key_with(&named_key(key), true), application, "{key}");
    }
}

#[test]
fn a_modified_special_key_keeps_its_modifier() {
    let with = |key: &str, change: fn(&mut KeyEvent)| {
        let mut event = named_key(key);
        change(&mut event);
        event
    };
    let cases = [
        (with("up", |e| e.ctrl = true), b"\x1b[1;5A".as_slice()),
        (with("right", |e| e.shift = true), b"\x1b[1;2C"),
        (with("f5", |e| e.ctrl = true), b"\x1b[15;5~"),
        (with("f1", |e| e.shift = true), b"\x1b[1;2P"),
        (with("up", |e| e.alt = true), b"\x1b[1;3A"),
        (with("tab", |e| e.shift = true), b"\x1b[Z"),
        (
            with("x", |e| {
                e.char = Some('x');
                e.alt = true;
            }),
            b"\x1bx",
        ),
        (with("c", |e| e.ctrl = true), b"\x03"),
    ];
    for (event, expected) in cases {
        assert_eq!(encode_key_with(&event, true), expected, "{event:?}");
    }
}

fn click(action: MouseAction, button: MouseButton) -> MouseClickEvent {
    MouseClickEvent {
        x: 4,
        y: 2,
        button,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

#[test]
fn the_mouse_is_encoded_as_the_program_asked() {
    use MouseAction::{Press, Release};
    let left = MouseButton::Left;
    assert_eq!(
        encode_mouse(&click(Press, left), 1000, true),
        b"\x1b[<0;5;3M"
    );
    assert_eq!(
        encode_mouse(&click(Release, left), 1000, true),
        b"\x1b[<0;5;3m"
    );
    assert_eq!(encode_mouse(&click(Press, left), 1000, false), b"\x1b[M %#");
    assert_eq!(
        encode_mouse(&click(Release, left), 1000, false),
        b"\x1b[M#%#"
    );
    assert_eq!(
        encode_mouse(&click(Press, MouseButton::WheelDown), 1000, true),
        b"\x1b[<65;5;3M"
    );
    let ctrl = MouseClickEvent {
        ctrl: true,
        ..click(Press, left)
    };
    assert_eq!(encode_mouse(&ctrl, 1000, true), b"\x1b[<16;5;3M");
}

#[test]
fn the_mouse_mode_decides_what_is_reported() {
    use MouseAction::{Move, Press, Release};
    let (left, none) = (MouseButton::Left, MouseButton::None);
    assert!(encode_mouse(&click(Press, left), 0, false).is_empty());
    assert!(encode_mouse(&click(Release, left), 9, false).is_empty());
    assert!(encode_mouse(&click(Move, left), 1000, true).is_empty());
    assert_eq!(
        encode_mouse(&click(Move, left), 1002, true),
        b"\x1b[<32;5;3M"
    );
    assert!(encode_mouse(&click(Move, none), 1002, true).is_empty());
    assert_eq!(
        encode_mouse(&click(Move, none), 1003, true),
        b"\x1b[<35;5;3M"
    );
}

/// A key crossterm decoded from a kitty report of the keypad: `KEYPAD` set.
fn keypad_key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    let event =
        CtKey::new_with_kind_and_state(code, modifiers, KeyEventKind::Press, KeyEventState::KEYPAD);
    match from_crossterm(CtEvent::Key(event)) {
        Some(Event::Key(key)) => key,
        other => panic!("{code:?} {modifiers:?} gave {other:?}"),
    }
}

/// Gray + is not the + above the letters -- but it still types one.
///
/// Python's cases for the kitty codes; crossterm folds each into the
/// character and marks it `KEYPAD`.  Its `SS3` cases (application keypad
/// mode) have no counterpart: crossterm drops an `SS3` it does not know, so
/// navkit never asks for that mode (`TerminalInfo::keypad`).
#[test]
fn the_keypad_operators_are_keys_of_their_own() {
    let cases = [
        (KeyCode::Char('+'), NONE, "kp_plus", '+'),  // \x1b[57413u
        (KeyCode::Char('-'), NONE, "kp_minus", '-'), // \x1b[57412u
        (KeyCode::Char('*'), NONE, "kp_multiply", '*'), // \x1b[57411u
        (KeyCode::Char('/'), NONE, "kp_divide", '/'), // \x1b[57410u
        (KeyCode::Char('+'), SHIFT, "shift+kp_plus", '+'), // \x1b[57413;2u
        (KeyCode::Char('*'), CONTROL, "ctrl+kp_multiply", '*'), // \x1b[57411;5u
    ];
    for (code, modifiers, name, char) in cases {
        let event = keypad_key(code, modifiers);
        assert_eq!((event.name().as_str(), event.char), (name, Some(char)));
        if !event.ctrl {
            assert!(
                event.is_printable(),
                "{name}: unbound, it types into a line"
            );
        }
    }
    // The rest of the keypad is folded into the keys it duplicates.
    for (code, name) in [
        (KeyCode::Enter, "enter"), // \x1b[57414u
        (KeyCode::Char('0'), "0"), // \x1b[57399u
        (KeyCode::Char('9'), "9"), // \x1b[57408u
        (KeyCode::Char('.'), "."), // \x1b[57409u
    ] {
        assert_eq!(keypad_key(code, NONE).name(), name);
    }
}

#[test]
fn a_bare_space_is_named_space_so_a_key_table_can_bind_it() {
    let event = key_of(KeyCode::Char(' '), NONE);
    assert_eq!((event.key.as_str(), event.char), (" ", Some(' '))); // it still types a blank
    assert_eq!(event.name(), "space");
    assert!(event.matches(&["space"]));
}

#[test]
fn a_keypad_operator_reaches_a_child_as_its_character() {
    use navkit::terminal::encode_key;

    let plus = KeyEvent {
        char: Some('+'),
        ..KeyEvent::new("kp_plus")
    };
    assert_eq!(encode_key(&plus), b"+");
    let minus = KeyEvent {
        char: Some('-'),
        shift: true,
        ..KeyEvent::new("kp_minus")
    };
    assert_eq!(encode_key(&minus), b"-");
}

#[test]
fn a_bare_plus_is_named_plus_because_a_spec_cannot_spell_it() {
    let event = key_of(KeyCode::Char('+'), NONE);
    assert_eq!((event.key.as_str(), event.char), ("+", Some('+')));
    assert_eq!(event.name(), "plus");
    assert!(event.matches(&["plus"]));
}

/// Where Backspace is 0x7F, crossterm's Ctrl+H -- the byte 0x08 -- is Ctrl+H.
#[test]
fn x08_is_ctrl_h_once_backspace_is_known_to_be_x7f() {
    let mut state = KeyboardState::default();
    state.ctrl_h = true;
    let names: Vec<String> = [
        CtKey::new(KeyCode::Char('h'), CONTROL),       // \x08
        CtKey::new(KeyCode::Backspace, NONE),          // \x7f
        CtKey::new(KeyCode::Char('h'), CONTROL | ALT), // \x1b\x08
    ]
    .into_iter()
    .flat_map(|key| state.translate(CtEvent::Key(key)))
    .map(|event| match event {
        Event::Key(key) => key.name(),
        other => panic!("{other:?}"),
    })
    .collect();
    assert_eq!(names, ["ctrl+h", "backspace", "ctrl+alt+h"]);
    // Unknown, it stays Backspace, as it always was.
    state.ctrl_h = false;
    assert_eq!(
        state.translate(CtEvent::Key(CtKey::new(KeyCode::Char('h'), CONTROL))),
        [Event::Key(KeyEvent::new("backspace"))]
    );
}

#[test]
fn the_application_asks_the_terminal_what_backspace_is() {
    use navkit::Application;
    use navkit::testing::{FakeTerminal, NoHooks, run_app};

    for (erase, expected) in [(Some(0x7F), true), (Some(0x08), false), (None, false)] {
        let terminal = FakeTerminal::new(40, 10);
        terminal.state().erase = erase;
        let mut app = Application::new(NoHooks).with_terminal(terminal);
        run_app(&mut app, Vec::new()).unwrap();
        assert_eq!(app.ctrl_h(), expected, "{erase:?}");
    }
}

/// Under the kitty protocol Backspace is its own key, so a Ctrl+H is one
/// whatever the tty said.
#[test]
fn a_kitty_ctrl_h_is_ctrl_h_whatever_the_erase_byte() {
    let mut state = KeyboardState::default();
    let ctrl = KeyCode::Modifier(ModifierKeyCode::LeftControl);
    // CSI 57442;5u, then CSI 104;5u
    state.translate(kitty(ctrl, CONTROL, PRESS));
    let keys: Vec<String> = state
        .translate(kitty(KeyCode::Char('h'), CONTROL, PRESS))
        .into_iter()
        .filter_map(|event| match event {
            Event::Key(key) => Some(key.name()),
            _ => None,
        })
        .collect();
    assert_eq!(keys, ["ctrl+h"]);
    // CSI 127u
    let keys: Vec<String> = state
        .translate(kitty(KeyCode::Backspace, CONTROL, PRESS))
        .into_iter()
        .filter_map(|event| match event {
            Event::Key(key) => Some(key.name()),
            _ => None,
        })
        .collect();
    assert_eq!(keys, ["ctrl+backspace"]);
}
