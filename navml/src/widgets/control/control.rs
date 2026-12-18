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

use navkit::events::{MouseAction, MouseButton, MouseClickEvent};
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
    /// The text this control's `~A~` is marked in.  A control derived from
    /// this one binds it to whatever it shows -- `Label` to its `text` --
    /// which is how one whose caption is not called `text` answers
    /// differently without a second attribute (Python's overridable
    /// `caption` property).
    pub caption: Reactive<String>,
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
        let caption = Reactive::new(String::new()).named("Control.caption");
        let shortcut =
            Computed::new(move || parse_shortcut(&caption.get()).2).named("Control.shortcut");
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
            caption,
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
    /// says more -- as `Label` does, handing the keyboard to its link.
    /// Python's overridable `activate`; with no container calling it yet, the
    /// override is the derived component's own method of the same name.
    pub async fn activate(&self, id: WidgetId, tree: &mut Tree, _letter: &str) -> bool {
        tree.focus(id)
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
        if self.focuses_on(event) {
            tree.focus(id);
        }
        handled(false)
    }
}
