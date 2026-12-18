//! Event values: naming, matching and modifiers.
//!
//! Python's immutability test has no counterpart: events are plain values
//! that handlers receive by shared reference.

use navkit::events::{CustomEvent, EventType, MouseAction, emitted, handler_name};
use navkit::{DoubleClickEvent, Event, KeyEvent, MouseButton, MouseClickEvent, Widget};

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

fn mouse(button: MouseButton) -> MouseClickEvent {
    MouseClickEvent {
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
        ("MouseClickEvent", "on_mouse_click"),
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

/// Otherwise a widget wanting only the plain press could not say so.  Asked
/// of navkit's own refinement rather than a fixture: this is the case the
/// rule was written for.  Rust's dispatch does not go by name -- each kind
/// is offered to its own `Widget` method -- so the names are what Python's
/// lookup would find.
#[test]
fn a_refining_event_does_not_take_the_handler_it_refines() {
    assert_eq!(handler_name("DoubleClickEvent"), "on_double_click");
    assert_eq!(handler_name("MouseClickEvent"), "on_mouse_click");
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
    assert!(event.downcast_ref::<SelectionChanged>().is_none());
}

// -- what a widget declares it emits ------------------------------------------

/// Declares nothing.
struct Sender;

impl Widget for Sender {}

/// Emits clicks.
struct Base;

impl Widget for Base {
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ClickEvent>()]
    }
}

/// Built on `Base`, adding a selection change.
struct Derived(Base);

impl Widget for Derived {
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<SelectionChanged>()]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.0)
    }
}

/// Built on `Base`, adding nothing.
struct Plain(Base);

impl Widget for Plain {
    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.0)
    }
}

fn names(widget: &dyn Widget) -> Vec<&'static str> {
    emitted(widget)
        .into_iter()
        .map(|event| event.name)
        .collect()
}

#[test]
fn a_widget_declaring_nothing_emits_nothing() {
    assert!(emitted(&Sender).is_empty());
}

/// Where it parts company with a declaration that shadows: a derived
/// component that emits something new is *adding*, so it keeps its base's
/// events without naming them.  Python walks the MRO; a Rust component names
/// the one it is built on.
#[test]
fn emitted_unions_down_the_bases_rather_than_shadowing() {
    assert_eq!(names(&Base), ["ClickEvent"]);
    assert_eq!(names(&Derived(Base)), ["ClickEvent", "SelectionChanged"]);
}

#[test]
fn a_component_that_adds_nothing_keeps_what_it_is_built_on() {
    assert_eq!(names(&Plain(Base)), ["ClickEvent"]);
}

/// What navml's generator asks: an `on_click:` line on this widget is legal
/// because the widget says it emits something that lands there.
#[test]
fn the_declaration_names_the_handler_each_event_reaches() {
    let handlers: Vec<String> = emitted(&Derived(Base))
        .into_iter()
        .map(|event| event.handler)
        .collect();
    assert_eq!(handlers, ["on_click", "on_selection_changed"]);
    assert_eq!(
        EventType::with_handler::<Renamed>("on_something_else").handler,
        "on_something_else"
    );
}

// -- the double-click navkit synthesises -----------------------------------

fn press(x: i32, y: i32, button: MouseButton) -> MouseClickEvent {
    MouseClickEvent {
        x,
        y,
        button,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

/// Both halves matter: it reads as the press it completed, so routing and
/// handlers see a mouse action; and it is not *equal* to one, so a test --
/// or a handler -- can tell them apart.
#[test]
fn a_double_click_is_a_mouse_event_and_is_not_equal_to_one() {
    let press = press(3, 4, MouseButton::Left);
    let double = DoubleClickEvent::of(&press);
    assert_eq!(*double, press);
    assert_ne!(Event::DoubleClick(double), Event::MouseClick(press));
    assert_eq!(
        (double.x, double.y, double.button, double.action),
        (3, 4, MouseButton::Left, MouseAction::Press)
    );
}

/// Which is the whole of why modal routing needed no changes.
#[test]
fn translating_a_double_click_keeps_it_one() {
    let double = DoubleClickEvent::of(&press(3, 4, MouseButton::Left));
    let moved: DoubleClickEvent = double.translated(-1, -2);
    assert_eq!((moved.x, moved.y), (2, 2));
}

#[test]
fn it_carries_the_modifiers_of_the_press_it_completed() {
    let press = MouseClickEvent {
        ctrl: true,
        shift: true,
        ..press(1, 1, MouseButton::Right)
    };
    let double = DoubleClickEvent::of(&press);
    assert_eq!(
        (double.button, double.ctrl, double.alt, double.shift),
        (MouseButton::Right, true, false, true)
    );
}
