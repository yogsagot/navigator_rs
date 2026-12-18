//! Event values: naming, matching and modifiers.
//!
//! Python's immutability test has no counterpart: events are plain values
//! that handlers receive by shared reference.

use navkit::events::{CustomEvent, MouseAction, handler_name};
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

// -- handler names ------------------------------------------------------------

#[derive(Debug)]
struct ClickEvent;
impl CustomEvent for ClickEvent {}

#[derive(Debug)]
struct DoubleClickEvent;
impl CustomEvent for DoubleClickEvent {}

#[derive(Debug)]
struct SelectionChanged;
impl CustomEvent for SelectionChanged {}

#[derive(Debug)]
struct Renamed;
impl CustomEvent for Renamed {
    fn handler(&self) -> String {
        "on_something_else".to_string()
    }
}

/// The derivation was read off these, not imposed on them: each name is the
/// hook `Hooks` already declares.
#[test]
fn the_events_that_predate_the_rule_obey_it() {
    for (type_name, expected) in [
        ("KeyEvent", "on_key"),
        ("MouseEvent", "on_mouse"),
        ("ResizeEvent", "on_resize"),
        ("PasteEvent", "on_paste"),
        ("WakeEvent", "on_wake"),
    ] {
        assert_eq!(handler_name(type_name), expected);
    }
}

#[test]
fn a_new_event_names_its_own_handler() {
    assert_eq!(ClickEvent.handler(), "on_click");
    assert_eq!(SelectionChanged.handler(), "on_selection_changed");
    assert_eq!(Renamed.handler(), "on_something_else");
}

/// Otherwise a widget wanting only the plain click could not say so.
#[test]
fn a_refining_event_does_not_take_the_handler_it_refines() {
    assert_eq!(DoubleClickEvent.handler(), "on_double_click");
}

/// `Event` alone is not stripped to nothing.
#[test]
fn a_bare_event_keeps_its_name() {
    assert_eq!(handler_name("Event"), "on_event");
}

#[test]
fn a_custom_event_is_told_apart_by_its_type() {
    let event: &dyn CustomEvent = &ClickEvent;
    assert!(event.is::<ClickEvent>());
    assert!(event.downcast_ref::<DoubleClickEvent>().is_none());
}
