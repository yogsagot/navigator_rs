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
//! * **the tab order following `inert`**, so that setting
//!   [`Geometry::disabled`] on the control or on anything holding it takes
//!   the control out of the order without anything else being told.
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

/// `text` as runs of plain and marked characters, in order.
///
/// What Turbo Vision's `MoveCStr` drew: every `~` toggles the highlight, so a
/// caption may mark more than one run -- DOS Navigator's Copy prompt marks
/// the file name as well as its letter.  `~~` is one literal tilde, inside a
/// marked run as well as outside one, which is what lets a file name be put
/// in a caption; a `~` left over with nothing to pair with is drawn as one
/// too -- a caption is text first and a declaration second.
pub fn caption_runs(text: &str) -> Vec<(String, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let mut toggles: Vec<usize> = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '~' {
            if chars.get(index + 1) == Some(&'~') {
                index += 2;
                continue;
            }
            toggles.push(index);
        }
        index += 1;
    }
    if toggles.len() % 2 == 1 {
        toggles.pop(); // unpaired: drawn, not obeyed
    }
    let mut runs: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut marked = false;
    let mut index = 0;
    while index < chars.len() {
        if toggles.binary_search(&index).is_ok() {
            if !current.is_empty() {
                runs.push((std::mem::take(&mut current), marked));
            }
            marked = !marked;
            index += 1;
            continue;
        }
        if chars[index] == '~' && chars.get(index + 1) == Some(&'~') {
            current.push('~'); // `~~` is one literal tilde
            index += 2;
            continue;
        }
        current.push(chars[index]);
        index += 1;
    }
    if !current.is_empty() {
        runs.push((current, marked));
    }
    runs
}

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
/// Only the first marked run is the shortcut; [`caption_runs`] has the rules
/// for the rest, `~~` and an unpaired `~` among them.
pub fn parse_shortcut(text: &str) -> (String, Option<usize>, String) {
    let mut out = String::new();
    let (mut start, mut letter) = (None, String::new());
    for (run, marked) in caption_runs(text) {
        if marked && start.is_none() {
            start = Some(out.chars().count());
            letter = run.chars().take(1).collect::<String>().to_lowercase();
        }
        out.push_str(&run);
    }
    (out, start, letter)
}

/// `text` with every `~` doubled, so a file name is drawn as it is.
pub fn escape_caption(text: &str) -> String {
    text.replace('~', "~~")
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
        let shortcut_text = Reactive::new(String::new()).named("Control.shortcut_text");
        let shortcut =
            Computed::new(move || parse_shortcut(&shortcut_text.get()).2).named("Control.shortcut");
        // Bound rather than assigned, so that `disabled` is the only thing
        // anybody sets and the tab order follows it -- through `inert`, so a
        // disabled container takes its controls out of the order as well.
        // That makes `can_focus` read-only on a control -- the same shape as
        // *a property a widget navigates cannot be bound*, arrived at from
        // the other end.
        let inert = geometry.inert;
        geometry
            .can_focus
            .bind(move || accepts_focus && !inert.get());
        Control {
            geometry,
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
            && !self.geometry.inert.get()
    }

    /// What the shortcut does: focusing, unless a control built on this one
    /// says more.  Reached through an [`ActivateEvent`]; a derived control
    /// answers that event with its own `activate`.
    pub async fn activate(&self, id: WidgetId, tree: &mut Tree, _letter: &str) -> bool {
        tree.focus(id)
    }

    /// Take the keyboard on a left press, unless inert, and claim
    /// nothing: what every control's `on_mouse_click` starts with, Python's
    /// `await super().on_mouse_click(event)`.
    pub fn press_focus(&self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) {
        if self.focuses_on(event) {
            tree.focus(id);
        }
    }

    /// A left press, unless inert: take the keyboard.
    fn focuses_on(&self, event: &MouseClickEvent) -> bool {
        event.action == MouseAction::Press
            && event.button == MouseButton::Left
            && !self.geometry.inert.get()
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
