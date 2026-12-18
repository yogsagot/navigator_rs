//! Event values: naming, matching and modifiers.
//!
//! Python's immutability test has no counterpart: events are plain values
//! that handlers receive by shared reference.

use navkit::events::MouseAction;
use navkit::{KeyEvent, MouseButton, MouseEvent};

fn key(name: &str, ctrl: bool, alt: bool, shift: bool) -> KeyEvent {
    KeyEvent {
        ctrl,
        alt,
        shift,
        ..KeyEvent::new(name)
    }
}

fn text(name: &str, char: char) -> KeyEvent {
    KeyEvent {
        char: Some(char),
        ..KeyEvent::new(name)
    }
}

fn mouse(button: MouseButton) -> MouseEvent {
    MouseEvent {
        x: 0,
        y: 0,
        button,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

#[test]
fn names_list_modifiers_in_a_fixed_order() {
    let cases = [
        (KeyEvent::new("a"), "a"),
        (KeyEvent::new("f10"), "f10"),
        (key("q", true, false, false), "ctrl+q"),
        (key("x", false, true, false), "alt+x"),
        (key("tab", false, false, true), "shift+tab"),
        (key("up", true, false, true), "ctrl+shift+up"),
        (key("del", true, true, true), "ctrl+alt+shift+del"),
    ];
    for (event, expected) in cases {
        assert_eq!(event.name(), expected);
    }
}

#[test]
fn matches_is_forgiving_about_spelling() {
    for spec in ["ctrl+q", "Ctrl+Q", "CTRL+q", " ctrl + q "] {
        assert!(key("q", true, false, false).matches(&[spec]), "{spec}");
    }
}

#[test]
fn matches_ignores_the_order_modifiers_are_written_in() {
    assert!(key("up", true, false, true).matches(&["shift+ctrl+up"]));
}

#[test]
fn matches_accepts_several_alternatives() {
    let event = KeyEvent::new("f10");
    assert!(event.matches(&["f10", "ctrl+q"]));
    assert!(event.matches(&["ctrl+q", "f10"]));
    assert!(!event.matches(&["f1", "escape"]));
}

#[test]
fn matches_distinguishes_modifiers() {
    assert!(!KeyEvent::new("q").matches(&["ctrl+q"]));
    assert!(!key("q", true, false, false).matches(&["q"]));
    assert!(!key("q", true, false, false).matches(&["ctrl+alt+q"]));
}

#[test]
fn is_printable() {
    let cases = [
        (text("a", 'a'), true),
        (
            KeyEvent {
                shift: true,
                ..text("A", 'A')
            },
            true,
        ),
        (key("q", true, false, false), false),
        (
            KeyEvent {
                alt: true,
                ..text("x", 'x')
            },
            false,
        ),
        (KeyEvent::new("f10"), false),
        (text("enter", '\n'), false),
        (text("tab", '\t'), false),
    ];
    for (event, printable) in cases {
        assert_eq!(event.is_printable(), printable, "{event:?}");
    }
}

#[test]
fn wheel_detection() {
    assert!(mouse(MouseButton::WheelUp).is_wheel());
    assert!(mouse(MouseButton::WheelDown).is_wheel());
    assert!(!mouse(MouseButton::Left).is_wheel());
}
