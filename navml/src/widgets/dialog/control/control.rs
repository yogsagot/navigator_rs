//! What every widget a dialog can put the keyboard into has in common.
//!
//! Written in Rust alone, and deliberately: a `Control` places nothing and
//! paints nothing, so a markup half would generate an empty tree into every
//! widget built on it.  It is the second example of the Rust-only shape beside
//! `Spacer`, and the first one that earns it by being a base rather than a
//! leaf -- a component derived from it embeds it, as `Label(Control):` does.
//!
//! Three things live here, and each is the same in every control that has it:
//!
//! * **`disabled`**, which is a *state* and so reactive, and which takes the
//!   control out of the tab order without anything else being told.
//! * **the `~A~` shortcut**, parsed once so that ten widgets do not each parse
//!   it, and reachable as the letter a container looks for.
//! * **focus on a mouse press**, which is what a pointing device means by
//!   "this one", and which no widget should have to remember.
//!
//! A component is a directory, so this is a directory holding one file; see
//! `navml::widgets`.
//!
//! **What a shortcut does is asked with an event.**  Python's `activate` is
//! a method every control overrides -- a `Button` presses, an `InputLine`
//! selects what it holds, a `Label` hands the keyboard on -- and a window
//! calls it on whichever control answers to the letter.  Rust cannot call a
//! method a widget's concrete type may or may not have, so the window
//! delivers an [`ActivateEvent`] to each control in turn
//! ([`Tree::deliver`], to one widget, no walk) and each control's
//! `on_custom_event` runs its own `activate`.  A widget that is not a control
//! declines it, which is Python's `isinstance(child, Control)` test.

use std::cell::Cell;

use navkit::events::{CustomEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::reactive::{Computed, Reactive};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

/// Split `"~O~K"` into the caption, where the marked letter is, and it.
///
/// Returns `("OK", Some(0), "o")`: the text with its tildes removed, the
/// index in *that* string -- in characters -- at which the marked run begins,
/// and the letter folded to lower case, because `KeyEvent`'s key is lower
/// case and the comparison has to happen somewhere.  No marked run is `None`
/// and an empty letter (Python's `-1`).
///
/// Turbo Vision's own spelling, and worth keeping rather than inventing a
/// property: the mark travels with the caption, so a translated caption
/// carries its own accelerator and nothing has to be kept in step with it.
/// `~~` is a literal tilde, and an unpaired `~` is drawn as one -- a caption
/// is text first and a declaration second.
pub fn parse_shortcut(text: &str) -> (String, Option<usize>, String) {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::new();
    let (mut start, mut letter) = (None, String::new());
    let mut index = 0;
    while index < chars.len() {
        let char = chars[index];
        if char != '~' {
            out.push(char);
            index += 1;
            continue;
        }
        if chars.get(index + 1) == Some(&'~') {
            out.push('~'); // `~~` is one literal tilde
            index += 2;
            continue;
        }
        let Some(closing) = chars[index + 1..]
            .iter()
            .position(|char| *char == '~')
            .map(|offset| index + 1 + offset)
        else {
            out.push('~'); // unpaired: drawn, not obeyed
            index += 1;
            continue;
        };
        let marked = &chars[index + 1..closing];
        if start.is_none() {
            start = Some(out.len());
            letter = marked.iter().take(1).collect::<String>().to_lowercase();
        }
        out.extend_from_slice(marked);
        index = closing + 1;
    }
    (out.into_iter().collect(), start, letter)
}

/// "Do what your shortcut does": Python's `control.activate(letter)`.
///
/// Delivered to one control at a time.  [`ActivateEvent::shortcut`] asks
/// only if `letter` is the control's own -- the window's walk, Python's
/// `shortcut_match` then `activate`; [`ActivateEvent::new`] asks
/// unconditionally -- a label handing on its own shortcut.  The control
/// answers through [`ActivateEvent::reaches`], which records that a control
/// took it up, so the asker can tell "no control here" from "a control that
/// said no".
#[derive(Debug)]
pub struct ActivateEvent {
    pub letter: String,
    /// Only if `letter` is the receiver's shortcut.
    pub is_shortcut: bool,
    answered: Cell<bool>,
}

impl CustomEvent for ActivateEvent {}

impl ActivateEvent {
    /// Activate, whatever the letter.
    pub fn new(letter: &str) -> ActivateEvent {
        ActivateEvent {
            letter: letter.to_string(),
            is_shortcut: false,
            answered: Cell::new(false),
        }
    }

    /// Activate only if `letter` reaches the control.
    pub fn shortcut(letter: &str) -> ActivateEvent {
        ActivateEvent {
            is_shortcut: true,
            ..ActivateEvent::new(letter)
        }
    }

    /// What a control asks before activating: whether this event is for it,
    /// given whether `letter` matches its shortcut.  Answering yes records
    /// that a control took the event up.
    pub fn reaches(&self, shortcut_match: bool) -> bool {
        let reaches = !self.is_shortcut || shortcut_match;
        if reaches {
            self.answered.set(true);
        }
        reaches
    }

    /// Whether a control took the event up, whatever its activation said.
    pub fn was_answered(&self) -> bool {
        self.answered.get()
    }
}

/// A widget a dialog can put the keyboard into.
pub struct Control {
    pub geometry: Geometry,
    /// Refused input, painted greyed, and out of the tab order.  Spelled
    /// positively rather than as `enabled` because that is the only spelling
    /// a sheet can use: `:state` matches a true value and the selector grammar
    /// has no `:not()`, so `Button:disabled { }` is one line while `enabled`
    /// could never reach the case DOS Navigator gives a colour slot of its
    /// own.  Registered as the `disabled` state.
    pub disabled: Reactive<bool>,
    /// Whether this control would take the keyboard if it were enabled.  A
    /// fact about the kind of control rather than about one of them, so plain
    /// and given at construction: a `Label` is never focusable and a `Button`
    /// always is, and neither changes its mind.
    pub accepts_focus: bool,
    /// The text this control's `~A~` is read from.  Python reads `text` off
    /// the widget with a `getattr`, and a control with no `text` has no
    /// shortcut; Rust cannot ask a type for an attribute it may not have, so
    /// a control derived from this one binds this to its `text` -- `Label`
    /// and `Button` do.  Not called `caption`: that is `Button`'s caption
    /// child, and Python dropped its `caption` property when the two
    /// collided.  A control whose caption is not `text` at all, like a
    /// cluster's items, parses its own.
    pub shortcut_text: Reactive<String>,
    /// The letter that reaches this control, lower case, or `""`.
    pub shortcut: Computed<String>,
}

impl Control {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Control::build)
    }

    /// A control that takes the keyboard.
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Control {
        Control::build_accepting(tree, id, geometry, true)
    }

    /// A control saying whether it ever takes the keyboard -- what a derived
    /// component's own `build` calls when the answer is no.
    pub fn build_accepting(
        _tree: &mut Tree,
        _id: WidgetId,
        geometry: Geometry,
        accepts_focus: bool,
    ) -> Control {
        let disabled = Reactive::new(false).named("Control.disabled");
        let shortcut_text = Reactive::new(String::new()).named("Control.shortcut_text");
        let shortcut =
            Computed::new(move || parse_shortcut(&shortcut_text.get()).2).named("Control.shortcut");
        geometry.add_state("disabled", disabled);
        // Bound rather than assigned, so that `disabled` is the only thing
        // anybody sets and the tab order follows it.  That makes `can_focus`
        // read-only on a control -- the same shape as *a property a widget
        // navigates cannot be bound*, arrived at from the other end.
        geometry
            .can_focus
            .bind(move || accepts_focus && !disabled.get());
        Control {
            geometry,
            disabled,
            accepts_focus,
            shortcut_text,
            shortcut,
        }
    }

    /// Whether `letter` reaches this control right now.
    pub fn shortcut_match(&self, letter: &str) -> bool {
        let shortcut = self.shortcut.get();
        !shortcut.is_empty()
            && shortcut == letter.to_lowercase()
            && self.geometry.visible.get()
            && !self.disabled.get()
    }

    /// What the shortcut does: focusing, unless a control built on this one
    /// says more.  Reached through an [`ActivateEvent`]; a derived control
    /// answers that event with its own `activate`.
    pub async fn activate(&self, id: WidgetId, tree: &mut Tree, _letter: &str) -> bool {
        tree.focus(id)
    }

    /// Take the keyboard on a left press, unless disabled, and claim
    /// nothing: what every control's `on_mouse_click` starts with, Python's
    /// `await super().on_mouse_click(event)`.
    pub fn press_focus(&self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) {
        if self.focuses_on(event) {
            tree.focus(id);
        }
    }

    /// A left press, unless disabled: take the keyboard.
    fn focuses_on(&self, event: &MouseClickEvent) -> bool {
        event.action == MouseAction::Press
            && event.button == MouseButton::Left
            && !self.disabled.get()
    }
}

impl Widget for Control {
    /// Take the keyboard on a press, and claim nothing.
    ///
    /// Declining is the point: focusing is not answering.  A control built on
    /// this one calls it and *then* decides whether the press also means
    /// something, which is what lets a control be focusable without becoming
    /// a target for every press that lands on it.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.press_focus(id, tree, event);
        handled(false)
    }

    /// The shortcut, asked by a window; see [`ActivateEvent`].
    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match event.downcast_ref::<ActivateEvent>() {
                Some(activate) if activate.reaches(self.shortcut_match(&activate.letter)) => {
                    self.activate(id, tree, &activate.letter).await
                }
                _ => false,
            }
        })
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["Control"]
    }
}
