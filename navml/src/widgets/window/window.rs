//! The painting and the key routing behind `window.nml`.
//!
//! Two things live here that a dialog would otherwise each have to repeat.
//!
//! **The frame**, which is a `draw_box` and a centred title, and which takes
//! a double border by default because that is what DOS Navigator draws and
//! what `[33]` is a colour for.  A window re-declares `border` with the
//! *same* vocabulary and a different default ([`Window::BORDER`]), which
//! navkit permits explicitly -- the registry holds the type and the words,
//! not the default.
//!
//! **The shortcut walk.**  `dispatch_key` walks the focus path *upward*, from
//! whatever holds the keyboard to the widget the walk was started on -- so a
//! window is offered every key its own controls did not claim, and it is the
//! right place to go looking for whichever control a `~A~` names.  That is
//! the downward half of the same question, and it needs no broadcast: Turbo
//! Vision broadcasts because it has no focus path to walk, and navkit has
//! one.
//!
//! **The walk is an instance handler, not `on_key`.**  A shortcut presses a
//! button, and the button's click comes back up to the component that holds
//! it -- this window, or the dialog built on it.  A widget is out of the
//! tree while its own method runs, so a click raised from inside the
//! window's `on_key` would find no window to come back to.  A handler
//! [`Tree::set_handler`] gave the window for `KeyEvent` runs with the window
//! still in place; Python's method has no such problem, having no arena.

use navkit::events::{KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::screen::Surface;
use navkit::stylesheet::StyleProperty;
use navkit::widget::{BORDER, Geometry};
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::component::Component;
use crate::widgets::control::ActivateEvent;

mod window_nml {
    include!(concat!(env!("OUT_DIR"), "/widgets/window/window_nml.rs"));
}

pub use window_nml::WindowMarkup;

/// What the corner icon is drawn as.  One cell of content between brackets,
/// the way Turbo Vision draws it, so it survives an ASCII terminal unchanged.
pub const CLOSE_ICON: &str = "[■]";
pub const ASCII_CLOSE_ICON: &str = "[x]";

/// A framed box with a title.
pub struct Window {
    pub markup: WindowMarkup,
}

impl std::ops::Deref for Window {
    type Target = WindowMarkup;

    fn deref(&self) -> &WindowMarkup {
        &self.markup
    }
}

impl Window {
    /// A window's frame is double in the original; everything else navkit
    /// draws is single.  Re-declared rather than set in a sheet so that the
    /// default travels with the widget, which is what a sheet then overrides.
    pub const BORDER: StyleProperty = BORDER.with_default("double");

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Window::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Window {
        let markup = WindowMarkup::build(tree, id, geometry);
        tree.set_handler::<KeyEvent, _>(id, move |tree, event| {
            Box::pin(Window::shortcut_key(tree, id, event))
        });
        Window { markup }
    }

    /// The window's own key: Alt and one letter, and nothing else.
    ///
    /// Turbo Vision also accepts a bare letter when no input line holds the
    /// focus, and reproducing that would mean asking the focused control
    /// whether it eats printable keys -- an implicit coupling between every
    /// control and every container.  `KeyEvent::is_printable` is already
    /// false when alt is set, so an `InputLine` never has to think about
    /// this.
    pub async fn shortcut_key(tree: &mut Tree, id: WidgetId, event: &KeyEvent) -> bool {
        let mut chars = event.key.chars();
        let letter = match (chars.next(), chars.next()) {
            (Some(letter), None) if letter.is_alphabetic() => letter,
            _ => return false,
        };
        if event.alt && !event.ctrl {
            return Window::activate_shortcut(tree, id, &letter.to_string()).await;
        }
        false
    }

    /// Every widget under window `id` a shortcut may reach, in tree order:
    /// the visible ones, an invisible container hiding everything under it.
    pub fn controls(tree: &Tree, id: WidgetId) -> Vec<WidgetId> {
        fn walk(tree: &Tree, id: WidgetId, found: &mut Vec<WidgetId>) {
            for &child in tree.children(id) {
                if !tree.geometry(child).visible.get() {
                    continue;
                }
                found.push(child);
                walk(tree, child, found);
            }
        }
        let mut found = Vec::new();
        walk(tree, id, &mut found);
        found
    }

    /// Give `letter` to the first control under window `id` that answers to
    /// it.  Each is asked with an [`ActivateEvent`]; a widget that is not a
    /// control declines it, which is Python's `isinstance(child, Control)`.
    pub async fn activate_shortcut(tree: &mut Tree, id: WidgetId, letter: &str) -> bool {
        for control in Window::controls(tree, id) {
            let activate = ActivateEvent::shortcut(letter);
            let claimed = tree.deliver(control, &activate).await;
            if activate.was_answered() {
                return claimed;
            }
        }
        false
    }

    /// Whether a press lands on the close icon.
    pub fn hits_close(&self, frame: &Frame, event: &MouseClickEvent) -> bool {
        self.closable.get()
            && event.action == MouseAction::Press
            && event.button == MouseButton::Left
            && event.y == 0
            && (frame.width - 5..frame.width - 2).contains(&event.x)
    }

    /// Take window `id` out of the tree.  A dialog closes with an answer.
    pub fn close(id: WidgetId, tree: &mut Tree) {
        if let Some(parent) = tree.parent(id) {
            tree.remove(parent, id);
        }
    }

    /// The frame, the title and the icon -- what a window built on this one
    /// paints too.
    pub fn paint(&self, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 2 || frame.height < 2 {
            return;
        }
        let geometry = self.geometry;
        let charset = geometry.box_charset_of(&Window::BORDER);
        surface.draw_box(
            0,
            0,
            frame.width,
            frame.height,
            frame.style,
            charset,
            Some(' '),
        );
        let title = self.title.get();
        if !title.is_empty() {
            let label: String = format!(" {title} ")
                .chars()
                .take((frame.width - 2).max(0) as usize)
                .collect();
            let length = label.chars().count() as i32;
            surface.draw_text(
                ((frame.width - length).div_euclid(2)).max(1),
                0,
                &label,
                geometry.part_style("title", &[], &[]),
                None,
            );
        }
        if self.closable.get() && frame.width >= 8 {
            let icon = if geometry.glyphs() >= GLYPHS_UNICODE {
                CLOSE_ICON
            } else {
                ASCII_CLOSE_ICON
            };
            surface.draw_text(
                frame.width - 5,
                0,
                icon,
                geometry.part_style("icon", &[], &[]),
                None,
            );
        }
    }
}

impl Widget for Window {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// The title across the top edge, and the close icon beside it.
    fn parts(&self) -> &'static [&'static str] {
        &["title", "icon"]
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        let frame = tree.frame(id);
        if self.hits_close(&frame, event) {
            Window::close(id, tree);
            return handled(true);
        }
        handled(false)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.paint(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        WindowMarkup::TYPE_NAMES.to_vec()
    }
}
