//! The handlers behind `button.nml`.
//!
//! This half owns the component: `Button` embeds the generated
//! [`ButtonMarkup`] and dereferences to it, so `button.text` and
//! `button.caption` read as the component's own, the way Python's rebased
//! class inherits them.  The markup half embeds the base, [`Control`], which
//! holds the tab order and the shortcut.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use navkit::events::{
    CustomEvent, EventType, KeyEvent, KeyReleaseEvent, MouseAction, MouseButton, MouseClickEvent,
};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::reactive::{Computed, Reactive};
use navkit::screen::Surface;
use navkit::style::{DEFAULT_STYLE, Style};
use navkit::timers::Repeat;
use navkit::widget::{Geometry, find_mut};
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::component::Component;
use crate::widgets::dialog::control::{ActivateEvent, Control};

/// The markup half, generated from `button.nml`.  Its own module, as Python's
/// `button_nml.py` is, so the document's `use` lines -- copied into it verbatim
/// -- cannot collide with this file's.
mod button_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/button/button_nml.rs"
    ));
}

pub use button_nml::ButtonMarkup;

/// The two markers on the button Enter would press, CP437 16 and 17 in the
/// original, and what stands in for them where only ASCII can be shown.  Not
/// `►◄`, CP437's own shapes: fonts draw those pointers squat, and `▶◀` is the
/// full-size triangle.  Its width is East Asian *ambiguous*, which costs
/// nothing the box-drawing characters have not already spent.
pub const MARKERS: [(char, char); 2] = [('▶', '◀'), ('>', '<')];

/// How long a Space shows the button pressed on a terminal that will not say
/// when the key was let go.  Long enough to be seen, short enough that the
/// click does not feel late.
pub const FLASH: Duration = Duration::from_millis(100);

/// The button was pressed, by whichever route.
///
/// Declared here, beside the widget that emits it, rather than in navkit:
/// navkit knows about terminal input and nothing a widget *means*.  The
/// handler name derives from the type -- `ClickEvent` -> `on_click` -- so
/// nothing is registered anywhere.
///
/// Carrying no fields is what lets two routes raise the same event: a mouse
/// press and a keypress are the same click to whoever is listening, and the
/// button is what knows they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClickEvent;

impl CustomEvent for ClickEvent {}

/// A pressable box.
///
/// The worked example of a component with an event of its own: several input
/// routes, one thing they all mean.  Space and Enter arrive as keys, a left
/// press arrives by position, and `Alt+O` arrives from a dialog that went
/// looking for the letter -- and none of those is what a listener cares
/// about, so all of them go through [`Button::press`], which emits one
/// [`ClickEvent`].  A document using a Button writes `on_click:` and never
/// learns which route fired.
///
/// **It is drawn as DOS Navigator's `TButton.DrawState` draws it.**  The face
/// is plain colour, with no brackets.  The button Enter would press -- the
/// focused one, or else the dialog's default ([`Button::am_default`]) --
/// carries `▶` in its first column and `◀` in its last.  The shadow is two
/// rows of half blocks in the shadow colour: `▄` then `█` down the column to
/// the right, and `▀` under the face, one cell in.  So the widget is two rows
/// tall and one column wider than its face, and putting those cells inside
/// its own rectangle is what lets one be placed anywhere without its owner
/// knowing.
///
/// **And the click comes on the release.**  A mouse press puts the button
/// `down` -- the face moves one cell right into its shadow's column, and the
/// shadow goes -- and while the button is held it pops up and goes down again
/// as the pointer leaves and comes back.  Only letting go over it clicks.
/// Space does the same where the terminal reports a release
/// ([`KeyEvent::releases`]) and flashes for [`FLASH`] where it does not.
/// Enter and the `Alt` shortcut press at once, as they did in the original,
/// which drew the pressed state for the mouse alone.
///
/// **The arrows walk the buttons beside it** -- Left and Up to the previous
/// one, Right and Down to the next, stopping at either end.  A departure:
/// `TButton` left the arrows alone.  "Beside" is the unbroken run of buttons
/// around this one in the dialog's tab order ([`Button::row`]).
pub struct Button {
    pub markup: ButtonMarkup,
    /// Whether this is the button Enter presses, DOS Navigator's `AmDefault`:
    /// the `default` button, unless another button in the same dialog holds
    /// the keyboard -- that one takes the role while it has it, which is what
    /// `TButton` did with `cmGrabDefault` and `cmReleaseDefault`, and what the
    /// stylesheet's `:am_default` reads.  Python's `@computed`; a bound
    /// `Reactive` here, since a state must be one.
    pub am_default: Reactive<bool>,
    /// Whether `▶` and `◀` are drawn: the button Enter would press.
    pub marked: Computed<bool>,
    /// The repeat ending a Space's flash, while one is running.  Shared with
    /// the effect that pops the button up when the keyboard leaves it.
    flash: Rc<RefCell<Option<Repeat>>>,
    /// The mouse holds this button down.  Python asks the application whether
    /// the button holds the capture; an effect cannot ask the tree, so the
    /// button keeps it.
    is_mouse_held: Reactive<bool>,
}

impl std::ops::Deref for Button {
    type Target = ButtonMarkup;

    fn deref(&self) -> &ButtonMarkup {
        &self.markup
    }
}

impl Button {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Button::build)
    }

    /// A button with its caption already set.
    pub fn with_text(tree: &mut Tree, text: &str, frame: Frame) -> WidgetId {
        let id = Button::insert(tree, frame);
        if let Some(button) = tree.get::<Button>(id) {
            button.text.set(text.to_string());
        }
        id
    }

    /// The component, its tree built under `id` but not yet inserted -- what
    /// a component derived from this one starts from.  Every component
    /// offers this shape, which is what a markup-only one derived from it
    /// calls.
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Button {
        let base = Control::build(tree, id, geometry);
        // The markup half's tree is built by this call, so every id is live
        // from the next line on.
        let markup = ButtonMarkup::build(tree, id, base);
        let text = markup.text;
        markup.base.shortcut_text.bind(move || text.get());
        let default = markup.default;
        let am_default = Reactive::new(false).named("Button.am_default");
        am_default.bind(move || {
            if !default.get() {
                return false;
            }
            match geometry.tree_focus() {
                None => true,
                Some(focused) if focused == geometry => true,
                Some(focused) if !focused.type_names().contains(&"Button") => true,
                Some(focused) => dialog_of(focused) != dialog_of(geometry),
            }
        });
        let marked = Computed::new(move || {
            !geometry.inert.get() && (geometry.is_focused() || am_default.get())
        })
        .named("Button.marked");
        // `Button:default` and `Button:am_default` in a sheet: Python's
        // `:state` matches any truthy attribute, Rust's a registered one.
        geometry.add_state("default", markup.default);
        geometry.add_state("am_default", am_default);
        Button {
            markup,
            am_default,
            marked,
            flash: Rc::new(RefCell::new(None)),
            is_mouse_held: Reactive::new(false).named("Button.is_mouse_held"),
        }
    }

    /// The base every control shares: the tab order, the shortcut.
    pub fn control(&self) -> &Control {
        &self.markup.base
    }

    /// Emit the click.  False if inert, or if nothing claimed it.
    pub async fn press(&mut self, id: WidgetId, tree: &mut Tree) -> bool {
        if self.control().geometry.inert.get() {
            return false;
        }
        self.emit(id, tree, ClickEvent).await
    }

    /// What `Alt+O` does: take the keyboard, then press.
    ///
    /// Both, and in that order, because the original does both -- a shortcut
    /// is a faster route to the same button rather than a way of pressing one
    /// without visiting it.
    pub async fn activate(&mut self, id: WidgetId, tree: &mut Tree, _letter: &str) -> bool {
        tree.focus(id);
        self.press(id, tree).await
    }

    /// The width and height of the button itself, shadow excluded.
    pub fn face(frame: &Frame) -> (i32, i32) {
        ((frame.width - 1).max(0), (frame.height - 1).max(0))
    }

    /// Whether the button is drawn pressed.
    pub fn is_down(&self) -> bool {
        self.down.get_untracked()
    }

    fn stop_flash(flash: &RefCell<Option<Repeat>>) {
        if let Some(repeat) = flash.borrow_mut().take() {
            repeat.cancel();
        }
    }

    /// Come back up, and click -- the end of every route that went down.
    async fn release(&mut self, id: WidgetId, tree: &mut Tree) -> bool {
        self.down.set(false);
        self.press(id, tree).await
    }

    /// The flash's repeat ticked: the Space's click is due.
    async fn end_flash(id: WidgetId, tree: &mut Tree) {
        let Some(mut widget) = tree.lift_widget(id) else {
            return;
        };
        if let Some(button) = find_mut::<Button>(widget.as_mut()) {
            Button::stop_flash(&button.flash);
            button.release(id, tree).await;
        }
        tree.restore_widget(id, widget);
    }

    /// A Space pressed on the button.
    async fn space(&mut self, id: WidgetId, tree: &mut Tree, event: &KeyEvent) -> bool {
        if self.is_down() || self.control().geometry.inert.get_untracked() {
            // A key repeat while the first press is still held.
            return true;
        }
        if event.releases {
            self.down.set(true);
            return true;
        }
        if tree.waker().is_none() {
            // No clock to flash by, so nothing to see either: press at once.
            self.press(id, tree).await;
            return true;
        }
        self.down.set(true);
        let repeat = tree.call_every(FLASH, move |tree| {
            Box::pin(async move { Button::end_flash(id, tree).await })
        });
        *self.flash.borrow_mut() = Some(repeat);
        true
    }
}

impl Button {
    /// Give the keyboard to the button `by` places along [`Button::row`].
    ///
    /// False at either end, so the key goes on outward as it did before
    /// buttons took the arrows -- and while a Space holds this one down,
    /// which leaving would pop up unclicked.
    fn step(&self, id: WidgetId, tree: &mut Tree, by: isize) -> bool {
        if self.is_down() {
            return false;
        }
        let row = Button::row(id, tree);
        let Some(at) = row.iter().position(|&button| button == id) else {
            return false;
        };
        match at.checked_add_signed(by).and_then(|index| row.get(index)) {
            Some(&next) => tree.focus(next),
            None => false,
        }
    }

    /// The unbroken run of buttons around `id` in its dialog's tab order.
    ///
    /// "Beside" is the tab order, not a container: most dialogs place their
    /// buttons by `x` and `y` with no group to hold them, and the tab order
    /// already has them together, hidden and disabled ones left out, and
    /// stops at the first control that is not a button.  The button asking
    /// is out of the tree while its key runs, so it is found by `id`.
    pub fn row(id: WidgetId, tree: &Tree) -> Vec<WidgetId> {
        let mut scope = id;
        while !tree.geometry(scope).modal.get_untracked() {
            match tree.parent(scope) {
                Some(parent) => scope = parent,
                None => break,
            }
        }
        let order = tree.focusable(scope);
        let Some(at) = order.iter().position(|&widget| widget == id) else {
            return vec![id];
        };
        // The walk never looks at `at` itself, the one place `find` could not
        // answer for.
        let is_button = |widget: WidgetId| tree.find::<Button>(widget).is_some();
        let mut start = at;
        while start > 0 && is_button(order[start - 1]) {
            start -= 1;
        }
        let mut end = at + 1;
        while end < order.len() && is_button(order[end]) {
            end += 1;
        }
        order[start..end].to_vec()
    }
}

/// A bare Space.  The key is `" "`; `"space"` is how Ctrl+Space comes.
fn is_space(key: &str, ctrl: bool, alt: bool, shift: bool) -> bool {
    (key == " " || key == "space") && !(ctrl || alt || shift)
}

/// The nearest modal ancestor of the widget `geometry` belongs to -- the
/// group `cmGrabDefault` was broadcast to -- else its topmost one, told apart
/// by its `x` cell, the handle navkit tells geometries apart by.
fn dialog_of(geometry: Geometry) -> Reactive<i32> {
    let mut node = geometry;
    loop {
        if node.modal.get() {
            return node.x;
        }
        match node.parent.get() {
            Some(parent) => node = parent,
            None => return node.x,
        }
    }
}

impl Widget for Button {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// The drop shadow, `[46]` in the original.  A part rather than a colour
    /// on the widget because it is painted *with* the button and is not the
    /// button: it takes whatever is behind it and darkens it.
    fn parts(&self) -> &'static [&'static str] {
        &["shadow"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if event.name() == "enter" {
                return self.press(id, tree).await;
            }
            if event.matches(&["left", "up", "right", "down"]) {
                return self.step(
                    id,
                    tree,
                    if event.matches(&["left", "up"]) {
                        -1
                    } else {
                        1
                    },
                );
            }
            if !is_space(&event.key, event.ctrl, event.alt, event.shift) {
                return false;
            }
            self.space(id, tree, event).await
        })
    }

    fn on_key_release<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyReleaseEvent,
    ) -> Handled<'a> {
        let space = is_space(&event.key, event.ctrl, event.alt, event.shift);
        if !(space && self.is_down()) || self.flash.borrow().is_some() {
            return handled(false);
        }
        Box::pin(async move { self.release(id, tree).await })
    }

    /// Up to `Control` first, which takes the keyboard and claims nothing; a
    /// press on a button means both things and this is the order they happen
    /// in.  The press only puts the button down and takes the mouse; the
    /// click comes on the release, over the button.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            let frame = self.control().geometry.frame();
            if tree.mouse_capture() == Some(id) {
                // Tracking a held button.  Over the face or the column it
                // moves into, it is down; anywhere else it pops up and waits.
                let over = 0 <= event.x
                    && event.x < frame.width
                    && 0 <= event.y
                    && event.y < frame.height - 1;
                if event.action == MouseAction::Release {
                    self.is_mouse_held.set(false);
                    if self.is_down() && over {
                        return self.release(id, tree).await;
                    }
                    self.down.set(false);
                    return true;
                }
                self.down.set(over);
                return true;
            }
            self.control().press_focus(id, tree, event);
            let (width, height) = Button::face(&frame);
            if event.action == MouseAction::Press
                && event.button == MouseButton::Left
                && !self.control().geometry.inert.get_untracked()
                && event.x < width
                && event.y < height
            {
                Button::stop_flash(&self.flash);
                self.down.set(true);
                self.is_mouse_held.set(true);
                tree.capture_mouse(id);
                return true;
            }
            false
        })
    }

    /// A Space held down, and the keyboard gone elsewhere: up, no click.
    ///
    /// The release would reach whatever has the focus now, so this button
    /// would otherwise stay pressed for good.  A mouse press is left alone --
    /// it holds the capture, and its own release ends it.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        let (down, geometry, held, flash) = (
            self.down,
            self.control().geometry,
            self.is_mouse_held,
            self.flash.clone(),
        );
        tree.effect(id, move || {
            if down.get() && !geometry.is_focused() && !held.get_untracked() {
                Button::stop_flash(&flash);
                down.set(false);
            }
        });
    }

    /// Gone mid-press: no click, and no timer left to deliver one.
    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        Button::stop_flash(&self.flash);
        self.down.set(false);
        self.is_mouse_held.set(false);
        self.markup.base.unmounting(id, tree);
    }

    /// The shortcut, asked by a window: focus, then press.
    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match event.downcast_ref::<ActivateEvent>() {
                Some(activate)
                    if activate.reaches(self.control().shortcut_match(&activate.letter)) =>
                {
                    self.activate(id, tree, &activate.letter).await
                }
                _ => false,
            }
        })
    }

    /// What this widget emits, read through [`navkit::events::emitted`]: the
    /// public surface navml's generator checks an `on_click:` line against,
    /// and what a reader sees without reading [`Button::press`].
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ClickEvent>()]
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let (width, height) = Button::face(frame);
        if width < 1 || height < 1 {
            return;
        }
        let style = frame.style;
        let geometry = self.control().geometry;
        let shadow = geometry.part_style("shadow", &[], &[]);
        let unicode = geometry.glyphs() >= GLYPHS_UNICODE;
        let down = self.down.get();
        let left = i32::from(down);
        surface.fill(left, 0, width, height, ' ', style);
        if self.marked.get() && width >= 2 {
            let (first, last) = MARKERS[usize::from(!unicode)];
            surface.draw_text(left, 0, &first.to_string(), style, None);
            surface.draw_text(left + width - 1, 0, &last.to_string(), style, None);
        }
        if down {
            // The face has moved into its shadow: what it left is blank.
            surface.fill(0, 0, 1, height, ' ', shadow);
            surface.fill(0, height, width + 1, 1, ' ', shadow);
            return;
        }
        if !unicode {
            // No half blocks to draw with, so whole cells in the shadow's
            // own colour, one step coarser than the original.
            let solid = Style {
                bg: shadow.fg,
                ..DEFAULT_STYLE
            };
            surface.fill(width, 0, 1, height, ' ', solid);
            surface.fill(0, height, 1, 1, ' ', shadow);
            surface.fill(1, height, width, 1, ' ', solid);
            return;
        }
        surface.draw_text(width, 0, "▄", shadow, None);
        surface.fill(width, 1, 1, height - 1, '█', shadow);
        surface.draw_text(0, height, " ", shadow, None);
        surface.fill(1, height, width, 1, '▀', shadow);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ButtonMarkup::TYPE_NAMES.to_vec()
    }
}
