//! Terminal events.
//!
//! Everything the outside world does to the application arrives as one of
//! these: keys, mouse actions, terminal resizes and bracketed pastes.  A
//! widget's own events -- "this button was pressed" -- are [`CustomEvent`]s
//! travelling the other way, through [`crate::Tree::emit`].  This module
//! carries only the events navkit itself raises -- terminal input and the
//! loop's wake; everything a *widget* means belongs to the library that
//! declares the widget, as navml's `ClickEvent` does beside its `Button`.  Events are
//! immutable values -- handlers report that they consumed an event by
//! returning `true`, never by mutating it.

use std::any::{Any, TypeId};
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

/// Everything the event loop dispatches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Key(KeyEvent),
    MouseClick(MouseClickEvent),
    /// Synthesised by the application from two presses and a clock; see
    /// [`DoubleClickEvent`].
    DoubleClick(DoubleClickEvent),
    Resize(ResizeEvent),
    Paste(PasteEvent),
    /// The modifier keys held down changed; see [`ModifiersEvent`].
    Modifiers(ModifiersEvent),
    /// A key let go; see [`KeyReleaseEvent`].
    KeyRelease(KeyReleaseEvent),
    /// Internal: wakes the event loop so it can repaint or shut down.
    Wake,
    /// Anything posted that the variants above do not know.  It has no sender
    /// in the widget tree -- nobody emitted it -- so it stops at the
    /// application's [`crate::Hooks::on_custom_event`].  A widget's own event
    /// goes the other way, through [`crate::Tree::emit`].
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
/// pressed" -- travelling up through [`crate::Tree::emit`], or anything an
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

/// The input events are custom events too, so a single widget can be given
/// its own handler for one with [`crate::Tree::set_handler`] -- what Python
/// does by assigning `widget.on_key`, and what a markup `on_key:` line on a
/// child compiles to.  The names their types derive are the handlers they
/// already had.  Nothing emits them: they arrive from the terminal.
impl CustomEvent for KeyEvent {}
impl CustomEvent for MouseClickEvent {}
impl CustomEvent for DoubleClickEvent {}
impl CustomEvent for ClickOutsideEvent {}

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

/// Keys whose `key` a spec cannot spell, and the name they go by instead.
///
/// A spec may hold no blank, and `+` is what joins a modifier to its key, so
/// `"ctrl++"` would parse as nothing.  The `key` itself is unchanged -- it is
/// what types -- and only [`KeyEvent::name`] reads this.
const KEY_NAMES: [(&str, &str); 2] = [(" ", "space"), ("+", "plus")];

/// `key` as [`KeyEvent::name`] spells it.
fn spelled(key: &str) -> &str {
    KEY_NAMES
        .iter()
        .find(|(raw, _)| *raw == key)
        .map_or(key, |(_, name)| name)
}

/// A single key press.
///
/// `key` is the canonical name of the key: a single character for printable
/// keys (always lower case -- capitals are reported as `shift` plus the
/// letter's `char`), or a name such as `"f10"`, `"pagedown"`, `"enter"` or
/// `"escape"`.  `char` carries the text the key produces, if any.
#[derive(Debug, Clone, Default)]
pub struct KeyEvent {
    pub key: String,
    pub char: Option<char>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Whether a [`KeyReleaseEvent`] will follow this press.  True only for
    /// a key the terminal sent in the kitty keyboard protocol's form, the one
    /// route that reports a release; a widget that acts on the release reads
    /// this to know whether it may wait for one.  Not compared, because it
    /// says how the key travelled rather than which key it was.
    pub releases: bool,
}

impl PartialEq for KeyEvent {
    fn eq(&self, other: &KeyEvent) -> bool {
        (&self.key, self.char, self.ctrl, self.alt, self.shift)
            == (&other.key, other.char, other.ctrl, other.alt, other.shift)
    }
}

impl Eq for KeyEvent {}

/// A key let go, named exactly as its [`KeyEvent`] was.
///
/// A type of its own rather than a flag on [`KeyEvent`], so no key table,
/// `on_key` or child program ever sees a release it was not written for.
/// Only a terminal speaking the kitty keyboard protocol sends one --
/// [`KeyEvent::releases`] says whether to expect it -- and it is offered to
/// the focused widget alone ([`crate::Widget::on_key_release`]), because a
/// release means something only to whoever took the press.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyReleaseEvent {
    pub key: String,
    pub char: Option<char>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyReleaseEvent {
    /// The release of the key `press` was.
    pub fn of(press: &KeyEvent) -> KeyReleaseEvent {
        KeyReleaseEvent {
            key: press.key.clone(),
            char: press.char,
            ctrl: press.ctrl,
            alt: press.alt,
            shift: press.shift,
        }
    }

    /// The press this is the release of, for its name.
    fn as_press(&self) -> KeyEvent {
        KeyEvent {
            key: self.key.clone(),
            char: self.char,
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
            releases: true,
        }
    }

    /// The full key name including modifiers, as [`KeyEvent::name`].
    pub fn name(&self) -> String {
        self.as_press().name()
    }

    /// True if this release is of any of `specs`, as [`KeyEvent::matches`].
    pub fn matches(&self, specs: &[&str]) -> bool {
        self.as_press().matches(specs)
    }
}

impl CustomEvent for KeyReleaseEvent {}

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
        name.push_str(spelled(&self.key));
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
///
/// **The name is narrower than the type, and deliberately so.**  This is
/// every mouse action the terminal reports, a drag and a wheel notch
/// included -- not only a click.  It is named for the handler rather than the
/// other way round: `on_mouse_click` is what [`handler_name`] derives from
/// this name, and pinning a handler by hand would have put the first hole in
/// a table whose value is that a reader can predict one from the other.  So
/// **check `action` and `button`**; a handler that assumes a click will also
/// run on every move of a held button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseClickEvent {
    pub x: i32,
    pub y: i32,
    pub button: MouseButton,
    pub action: MouseAction,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl MouseClickEvent {
    /// The same action, moved into another widget's coordinates.
    pub fn translated(&self, dx: i32, dy: i32) -> MouseClickEvent {
        MouseClickEvent {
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

/// One button pressed twice at one cell, inside the double-click window.
///
/// A statement about *input*, not about meaning.  navkit says the two presses
/// happened close together in one place and never that the thing under them
/// should open -- that is the application's, exactly as navkit says F10 was
/// pressed and never that F10 quits.  The terminal reports no such thing
/// itself: SGR gives press, release and move, so this is synthesised from two
/// presses and a clock ([`crate::application::ClickTracker`]), the way a lone
/// `ESC` becomes an escape key.
///
/// It carries the press it completed -- same cell, same button, same
/// modifiers, `action` still [`MouseAction::Press`] -- and dereferences to
/// it, so a handler filters by button the way one reading a plain press
/// already does.
///
/// Delivered to [`crate::Widget::on_double_click`] and never to `on_mouse_click`.
/// A widget that does not override it declines, so the event falls outward
/// to an ancestor exactly as an unhandled press does.  Python makes it a
/// subclass of `MouseClickEvent` so that routing costs nothing; here the
/// positional walk is generic over [`crate::widget::PointerEvent`], which
/// both implement, and [`DoubleClickEvent::translated`] keeps the type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoubleClickEvent(pub MouseClickEvent);

impl DoubleClickEvent {
    /// The same press, re-raised as the double-click it completed.
    pub fn of(press: &MouseClickEvent) -> DoubleClickEvent {
        DoubleClickEvent(*press)
    }

    /// The same double-click, moved: it stays one.
    pub fn translated(&self, dx: i32, dy: i32) -> DoubleClickEvent {
        DoubleClickEvent(self.0.translated(dx, dy))
    }
}

impl std::ops::Deref for DoubleClickEvent {
    type Target = MouseClickEvent;

    fn deref(&self) -> &MouseClickEvent {
        &self.0
    }
}

/// A press that landed outside the modal holding the input.
///
/// Such a press reaches nothing in the tree -- the widgets under it are out
/// of reach -- so navkit offers it to the modal itself, in the modal's own
/// coordinates (which put it beyond its edges), under `on_click_outside`:
/// [`crate::Tree::deliver`], its instance handler, else its
/// [`crate::Widget::on_custom_event`].  Delivered for a button press only,
/// never a wheel, a move, a release or a double-click.  What it *means* is
/// the modal's: navkit dismisses nothing, and a modal that does not answer
/// it ignores it as it always did.  Python subclasses `MouseClickEvent`;
/// here it is a newtype that derefs to the press, as [`DoubleClickEvent`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClickOutsideEvent(pub MouseClickEvent);

impl ClickOutsideEvent {
    /// The same press, re-raised as one that missed the modal.
    pub fn of(press: &MouseClickEvent) -> ClickOutsideEvent {
        ClickOutsideEvent(*press)
    }

    /// The same press, moved: it stays one that missed.
    pub fn translated(&self, dx: i32, dy: i32) -> ClickOutsideEvent {
        ClickOutsideEvent(self.0.translated(dx, dy))
    }
}

impl std::ops::Deref for ClickOutsideEvent {
    type Target = MouseClickEvent;

    fn deref(&self) -> &MouseClickEvent {
        &self.0
    }
}

/// The terminal window changed size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeEvent {
    pub width: i32,
    pub height: i32,
}

/// The modifier keys held down: some of Ctrl, Alt and Shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Modifiers {
    /// Nothing held.
    pub const NONE: Modifiers = Modifiers {
        ctrl: false,
        alt: false,
        shift: false,
    };

    /// The set named by `names`, some of `ctrl`, `alt` and `shift`; any
    /// other name is not a modifier navkit knows, and panics.
    pub fn of<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Modifiers {
        let mut held = Modifiers::NONE;
        for name in names {
            match name.as_ref() {
                "ctrl" => held.ctrl = true,
                "alt" => held.alt = true,
                "shift" => held.shift = true,
                other => panic!("'{other}' is not a modifier navkit knows"),
            }
        }
        held
    }

    pub fn is_empty(&self) -> bool {
        *self == Modifiers::NONE
    }

    /// The names held, in the order a canonical key spec writes them.
    pub fn names(&self) -> Vec<&'static str> {
        [
            ("ctrl", self.ctrl),
            ("alt", self.alt),
            ("shift", self.shift),
        ]
        .into_iter()
        .filter_map(|(name, on)| on.then_some(name))
        .collect()
    }
}

/// The set of modifier keys held down changed.
///
/// `modifiers` is what is held now, not what changed.  Only a terminal
/// speaking the kitty keyboard protocol reports a bare modifier or a release,
/// so on any other this never arrives and [`crate::Tree::modifiers`] stays
/// empty.  [`crate::terminal::KeyboardState`] owns the state and raises this
/// only when it moves; the application turns it into that reactive value and
/// dispatches it no further.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModifiersEvent {
    pub modifiers: Modifiers,
}

/// Text pasted while bracketed paste mode was active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteEvent {
    pub text: String,
}

/// An event type, as a widget declares it in [`crate::Widget::emits`]: its
/// identity, its name, and the handler it reaches.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EventType {
    /// The type's own name, `ClickEvent`.
    pub name: &'static str,
    /// The handler a markup document writes for it, `on_click`.
    pub handler: String,
    pub type_id: TypeId,
}

impl EventType {
    /// The declaration for `E`, reaching the handler its name derives.  An
    /// event that overrides [`CustomEvent::handler`] is declared with
    /// [`EventType::with_handler`]: the name is read off a value, and a
    /// declaration has only the type.
    pub fn of<E: CustomEvent>() -> EventType {
        let name = short_type_name(std::any::type_name::<E>());
        EventType {
            name,
            handler: handler_name(name),
            type_id: TypeId::of::<E>(),
        }
    }

    /// The declaration for `E`, reaching `handler`.
    pub fn with_handler<E: CustomEvent>(handler: &str) -> EventType {
        EventType {
            handler: handler.to_string(),
            ..EventType::of::<E>()
        }
    }
}

/// Every event `widget` and the components it is built on declare they emit.
///
/// The one place a widget's emitted surface is answered for -- a reader, a
/// test and navml's code generator ask this rather than looking for `emit`
/// calls.  **It unions down the bases rather than shadowing**: a derived
/// component that emits something new is *adding* to what its base emits, so
/// it need not name its base's events to keep them.  Python walks the class's
/// MRO; a Rust component embeds its base and says so in
/// [`crate::Widget::base`], which is the chain walked here.
pub fn emitted(widget: &dyn crate::Widget) -> BTreeSet<EventType> {
    let mut found = BTreeSet::new();
    let mut current = Some(widget);
    while let Some(widget) = current {
        found.extend(widget.emits());
        current = widget.base();
    }
    found
}
