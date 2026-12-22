//! The handlers behind `button.nml`.
//!
//! This half owns the component: `Button` embeds the generated
//! [`ButtonMarkup`] and dereferences to it, so `button.text` and
//! `button.caption` read as the component's own, the way Python's rebased
//! class inherits them.  The markup half embeds the base, [`Control`], which
//! holds the tab order and the shortcut.

use navkit::events::{CustomEvent, EventType, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::screen::{Cell, Surface};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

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
/// The worked example of a component with an event of its own: three input
/// routes, one thing they all mean.  Space and Enter arrive as keys, a left
/// press arrives by position, and `Alt+O` arrives from a dialog that went
/// looking for the letter -- and none of those is what a listener cares
/// about, so all three go through [`Button::press`], which emits one
/// [`ClickEvent`].  A document using a Button writes `on_click:` and never
/// learns which route fired.
///
/// **It is two rows tall and one column wider than its face.**  Turbo Vision
/// draws a button's shadow one cell right and one cell down, and putting
/// those cells inside the button's own rectangle rather than over whatever is
/// behind it is what lets one be placed anywhere without its owner knowing.
pub struct Button {
    pub markup: ButtonMarkup,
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
        // `Button:default` in a sheet: Python's `:state` matches any truthy
        // attribute, Rust's a registered one.
        geometry.add_state("default", markup.default);
        Button { markup }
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

    /// Darken the cells one right and one below the face.
    ///
    /// Read-modify-write rather than a fill, because a shadow is *the thing
    /// behind it, darker* -- Turbo Vision darkens the attribute of whatever is
    /// there and keeps the character.  `Surface::get` reads through a view
    /// like everything else.
    fn render_shadow(&self, surface: &mut dyn Surface, width: i32, height: i32) {
        let shadow = self.control().geometry.part_style("shadow", &[], &[]);
        let darken = |surface: &mut dyn Surface, x: i32, y: i32| {
            let mut cell = surface.get(x, y);
            if cell.text.is_empty() {
                cell = Cell::new(' ', shadow);
            }
            cell.style = shadow;
            surface.put(x, y, cell);
        };
        for y in 0..height {
            darken(surface, width, y);
        }
        for x in 1..=width {
            darken(surface, x, height);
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
            if event.matches(&["enter", "space"]) {
                return self.press(id, tree).await;
            }
            false
        })
    }

    /// Up to `Control` first, which takes the keyboard and claims nothing; a
    /// press on a button means both things and this is the order they happen
    /// in.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            self.control().press_focus(id, tree, event);
            if event.action == MouseAction::Press && event.button == MouseButton::Left {
                return self.press(id, tree).await;
            }
            false
        })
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
        surface.fill(0, 0, width, height, ' ', style);
        if width >= 2 {
            surface.draw_text(0, 0, "[", style, None);
            surface.draw_text(width - 1, 0, "]", style, None);
        }
        self.render_shadow(surface, width, height);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ButtonMarkup::TYPE_NAMES.to_vec()
    }
}
