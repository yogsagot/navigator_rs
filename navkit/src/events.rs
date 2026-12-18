//! Terminal events.
//!
//! Everything the outside world does to the application arrives as one of
//! these: keys, mouse actions, terminal resizes and bracketed pastes.  A
//! widget's own events -- "this button was pressed" -- are [`CustomEvent`]s
//! travelling the other way, through [`crate::Tree::announce`].  Events are
//! immutable values -- handlers report that they consumed an event by
//! returning `true`, never by mutating it.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

/// Everything the event loop dispatches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Resize(ResizeEvent),
    Paste(PasteEvent),
    /// Internal: wakes the event loop so it can repaint or shut down.
    Wake,
    /// Anything posted that the variants above do not know.  It has no sender
    /// in the widget tree -- nobody announced it -- so it stops at the
    /// application's [`crate::Hooks::on_custom_event`].  A widget's own event
    /// goes the other way, through [`crate::Tree::announce`].
    Custom(Posted),
}

/// A posted [`CustomEvent`]: shared, because an [`Event`] is cloned, and
/// `Send`, because it may be posted from another thread.  Equal only to
/// itself.
#[derive(Clone)]
pub struct Posted(pub Arc<dyn CustomEvent + Send + Sync>);

impl Posted {
    pub fn new(event: impl CustomEvent + Send + Sync) -> Posted {
        Posted(Arc::new(event))
    }
}

impl PartialEq for Posted {
    fn eq(&self, other: &Posted) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Posted {}

impl fmt::Debug for Posted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// An event the loop has no variant for: a widget's own -- "this button was
/// pressed" -- travelling up through [`crate::Tree::announce`], or anything an
/// application posts as [`Event::Custom`].
///
/// Every one knows the name of the handler a markup document gives for it,
/// derived from the type's name rather than registered anywhere: strip a
/// trailing `Event`, snake-case the rest, prefix `on_` -- so a `ClickEvent`
/// reaches `on_click` and a `SelectionChanged` reaches
/// `on_selection_changed`.  Override [`CustomEvent::handler`] to name another.
/// The built-in events already obeyed the rule before it was written down:
/// `KeyEvent` and `on_key`.
///
/// Python finds the handler by that name on each widget; Rust cannot look a
/// method up by name, so a widget receives every custom event in
/// [`crate::Widget::on_custom_event`] and the application in
/// [`crate::Hooks::on_custom_event`], each telling them apart with
/// [`downcast_ref`](trait.CustomEvent.html#method.downcast_ref).
pub trait CustomEvent: Any + fmt::Debug {
    /// The handler this event is delivered to.  A type gets its own rather
    /// than one it refines: a `DoubleClickEvent` reaches `on_double_click`.
    fn handler(&self) -> String {
        handler_name(short_type_name(std::any::type_name::<Self>()))
    }
}

impl dyn CustomEvent {
    /// This event as a `T`, if it is one.
    pub fn downcast_ref<T: CustomEvent>(&self) -> Option<&T> {
        (self as &dyn Any).downcast_ref::<T>()
    }

    /// True if this event is a `T`.
    pub fn is<T: CustomEvent>(&self) -> bool {
        (self as &dyn Any).is::<T>()
    }
}

/// The handler `type_name` is delivered to: `KeyEvent` -> `on_key`.
pub fn handler_name(type_name: &str) -> String {
    let stem = match type_name.strip_suffix("Event") {
        Some(stem) if !stem.is_empty() => stem,
        _ => type_name,
    };
    let mut name = String::from("on_");
    for (index, char) in stem.chars().enumerate() {
        if index > 0 && char.is_ascii_uppercase() {
            name.push('_');
        }
        name.extend(char.to_lowercase());
    }
    name
}

/// The last segment of a type's path, generics dropped.
fn short_type_name(full: &'static str) -> &'static str {
    let plain = full.split('<').next().unwrap_or(full);
    plain.rsplit("::").next().unwrap_or(plain)
}

/// Canonicalise a key spec such as `"Ctrl+F10"` into `"ctrl+f10"`.
pub fn normalize(spec: &str) -> String {
    let mut parts: Vec<String> = spec
        .split('+')
        .map(|part| part.trim().to_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    let Some(key) = parts.pop() else {
        return String::new();
    };
    let order = |modifier: &str| match modifier {
        "ctrl" => 0,
        "alt" => 1,
        "shift" => 2,
        _ => 99,
    };
    parts.sort_by(|a, b| order(a).cmp(&order(b)).then_with(|| a.cmp(b)));
    parts.dedup();
    parts.push(key);
    parts.join("+")
}

/// A single key press.
///
/// `key` is the canonical name of the key: a single character for printable
/// keys (always lower case -- capitals are reported as `shift` plus the
/// letter's `char`), or a name such as `"f10"`, `"pagedown"`, `"enter"` or
/// `"escape"`.  `char` carries the text the key produces, if any.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyEvent {
    pub key: String,
    pub char: Option<char>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyEvent {
    /// A key press without text or modifiers.
    pub fn new(key: impl Into<String>) -> KeyEvent {
        KeyEvent {
            key: key.into(),
            ..KeyEvent::default()
        }
    }

    /// The full key name including modifiers, e.g. `"ctrl+alt+f5"`.
    pub fn name(&self) -> String {
        let mut name = String::new();
        for (flag, modifier) in [
            (self.ctrl, "ctrl+"),
            (self.alt, "alt+"),
            (self.shift, "shift+"),
        ] {
            if flag {
                name.push_str(modifier);
            }
        }
        name.push_str(&self.key);
        name
    }

    /// True if this key press is any of `specs` (`"ctrl+q"`, `"f10"`).
    pub fn matches(&self, specs: &[&str]) -> bool {
        let name = self.name();
        specs.iter().any(|spec| name == normalize(spec))
    }

    /// True if this key produced text that a text widget should insert.
    pub fn is_printable(&self) -> bool {
        matches!(self.char, Some(c) if c >= ' ') && !self.ctrl && !self.alt
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Move,
}

/// A mouse action at zero-based cell coordinates `x`, `y`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub x: i32,
    pub y: i32,
    pub button: MouseButton,
    pub action: MouseAction,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl MouseEvent {
    /// The same action, moved into another widget's coordinates.
    pub fn translated(&self, dx: i32, dy: i32) -> MouseEvent {
        MouseEvent {
            x: self.x + dx,
            y: self.y + dy,
            ..*self
        }
    }

    pub fn is_wheel(&self) -> bool {
        matches!(
            self.button,
            MouseButton::WheelUp
                | MouseButton::WheelDown
                | MouseButton::WheelLeft
                | MouseButton::WheelRight
        )
    }
}

/// The terminal window changed size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeEvent {
    pub width: i32,
    pub height: i32,
}

/// Text pasted while bracketed paste mode was active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteEvent {
    pub text: String,
}

/// A widget joined a live tree: it and its ancestors are under the root of a
/// tree an application displays.  Delivered to [`crate::Widget::on_mount`],
/// or to a handler assigned with [`crate::Tree::set_handler`].
///
/// Carries nothing.  It exists as a value rather than as a bare `on_mount()`
/// call because every handler markup can write takes exactly one argument --
/// so a lifecycle hook that took none would be the one shape a `.nml`
/// document could not spell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MountEvent;

impl CustomEvent for MountEvent {}

/// A widget is leaving a live tree, delivered while it still has its place:
/// before it is unlinked and before its effects are disposed, so a handler
/// can still read its parent, its geometry and whatever state it kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UnmountEvent;

impl CustomEvent for UnmountEvent {}
