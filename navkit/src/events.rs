//! Terminal events.
//!
//! Everything the outside world does to the application arrives as one of
//! these: keys, mouse actions, terminal resizes and bracketed pastes.  Events
//! are immutable values -- handlers report that they consumed an event by
//! returning `true`, never by mutating it.

/// Everything the event loop dispatches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Resize(ResizeEvent),
    Paste(PasteEvent),
    /// Internal: wakes the event loop so it can repaint or shut down.
    Wake,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_orders_and_lowercases_modifiers() {
        assert_eq!(normalize("Shift+Ctrl+F10"), "ctrl+shift+f10");
        assert_eq!(normalize(" alt + X "), "alt+x");
        assert_eq!(normalize("ctrl+ctrl+q"), "ctrl+q");
        assert_eq!(normalize(""), "");
    }

    #[test]
    fn matches_any_spec() {
        let event = KeyEvent {
            ctrl: true,
            ..KeyEvent::new("q")
        };
        assert!(event.matches(&["f10", "Ctrl+Q"]));
        assert!(!event.matches(&["q"]));
        assert_eq!(event.name(), "ctrl+q");
    }

    #[test]
    fn printable() {
        let event = KeyEvent {
            char: Some('a'),
            ..KeyEvent::new("a")
        };
        assert!(event.is_printable());
        assert!(!KeyEvent { alt: true, ..event }.is_printable());
        assert!(!KeyEvent::new("f1").is_printable());
    }
}
