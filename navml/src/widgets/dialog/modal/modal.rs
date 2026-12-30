//! The painting and the key routing behind `modal.nml`.
//!
//! Three things live here that a dialog would otherwise each have to repeat.
//!
//! **The input**, which is one flag: `Geometry::modal`, set in
//! [`Modal::build`], is read by navkit's mount walk, and navkit does the rest
//! -- keys go nowhere else, a mouse action outside the box reaches nothing,
//! the focus is kept inside and handed back when it closes.
//!
//! **The frame**, which is a `draw_box` and a centred title, and which takes
//! a double border by default because that is what DOS Navigator draws and
//! what `[33]` is a colour for.  A modal re-declares `border` with the
//! *same* vocabulary and a different default ([`Modal::BORDER`]), which
//! navkit permits explicitly -- the registry holds the type and the words,
//! not the default.
//!
//! **The shortcut walk.**  `dispatch_key` walks the focus path *upward*, from
//! whatever holds the keyboard to the widget the walk was started on -- so a
//! modal is offered every key its own controls did not claim, and it is the
//! right place to go looking for whichever control a `~A~` names.  That is
//! the downward half of the same question, and it needs no broadcast: Turbo
//! Vision broadcasts because it has no focus path to walk, and navkit has
//! one.
//!
//! **The walk is an instance handler, not `on_key`.**  A shortcut presses a
//! button, and the button's click comes back up to the component that holds
//! it -- this modal, or the dialog built on it.  A widget is out of the
//! tree while its own method runs, so a click raised from inside the
//! modal's `on_key` would find no modal to come back to.  A handler
//! [`Tree::set_handler`] gave the modal for `KeyEvent` runs with the modal
//! still in place; Python's method has no such problem, having no arena.

use navkit::events::{KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::screen::Surface;
use navkit::stylesheet::StyleProperty;
use navkit::widget::{BORDER, Geometry};
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::component::Component;
use crate::widgets::dialog::control::ActivateEvent;

mod modal_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/modal/modal_nml.rs"
    ));
}

pub use modal_nml::ModalMarkup;

/// What the corner icon is drawn as.  One cell of content between brackets,
/// the way Turbo Vision draws it, so it survives an ASCII terminal unchanged.
pub const CLOSE_ICON: &str = "[■]";
pub const ASCII_CLOSE_ICON: &str = "[x]";

/// A fixed, centred box that holds all input until it closes.
pub struct Modal {
    pub markup: ModalMarkup,
    /// Controls the Alt+letter walk asks after every other, in tree order;
    /// none unless a derived modal says so.  `Dialog` puts its own buttons
    /// here (Python's overridden `activate_shortcut`): Turbo Vision gave the
    /// key to the control inserted first, and a resource inserted its
    /// buttons last, so a caption sharing a letter with *Cancel* won it.
    pub shortcuts_last: Vec<WidgetId>,
}

impl std::ops::Deref for Modal {
    type Target = ModalMarkup;

    fn deref(&self) -> &ModalMarkup {
        &self.markup
    }
}

impl Modal {
    /// A modal's frame is double in the original; everything else navkit
    /// draws is single.  Re-declared rather than set in a sheet so that the
    /// default travels with the widget, which is what a sheet then overrides.
    pub const BORDER: StyleProperty = BORDER.with_default("double");

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Modal::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Modal {
        let markup = ModalMarkup::build(tree, id, geometry);
        // All input while it is mounted.  Read by the mount walk, which
        // pushes the modal onto the modal stack before `mounted` runs -- so
        // Tab containment, the focus claim and the focus restore are all
        // navkit's and none of them is repeated here.
        geometry.modal.set(true);
        // Centred in whatever it is added to: `modal.nml`'s `x` and `y`,
        // which a document cannot write about its own root.
        let centred = move |parent: fn(&Geometry) -> i32, own: fn(&Geometry) -> i32| {
            move || {
                geometry.parent.get().map_or(0, |container| {
                    (parent(&container) - own(&geometry)).div_euclid(2).max(0)
                })
            }
        };
        geometry
            .x
            .bind(centred(|g| g.width.get(), |g| g.width.get()));
        geometry
            .y
            .bind(centred(|g| g.height.get(), |g| g.height.get()));
        tree.set_handler::<KeyEvent, _>(id, move |tree, event| {
            Box::pin(Modal::shortcut_key(tree, id, event))
        });
        Modal {
            markup,
            shortcuts_last: Vec::new(),
        }
    }

    /// The modal's own key: Alt and one letter, and nothing else.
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
            return Modal::activate_shortcut(tree, id, &letter.to_string()).await;
        }
        false
    }

    /// Every widget under modal `id` a shortcut may reach, in tree order:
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

    /// Give `letter` to the first control under modal `id` that answers to
    /// it.  Each is asked with an [`ActivateEvent`]; a widget that is not a
    /// control declines it, which is Python's `isinstance(child, Control)`.
    ///
    /// [`Modal::shortcuts_last`] are asked last.
    pub async fn activate_shortcut(tree: &mut Tree, id: WidgetId, letter: &str) -> bool {
        let last = tree
            .find::<Modal>(id)
            .map(|modal| modal.shortcuts_last.clone())
            .unwrap_or_default();
        let controls = Modal::controls(tree, id);
        let mut ordered: Vec<WidgetId> = controls
            .iter()
            .copied()
            .filter(|control| !last.contains(control))
            .collect();
        ordered.extend(
            controls
                .into_iter()
                .filter(|control| last.contains(control)),
        );
        for control in ordered {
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

    /// Take modal `id` out of the tree.  A dialog closes with an answer.
    pub fn close(id: WidgetId, tree: &mut Tree) {
        if let Some(parent) = tree.parent(id) {
            tree.remove(parent, id);
        }
    }

    /// The frame, the title and the icon -- what a dialog built on this one
    /// paints too.
    pub fn paint(&self, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 2 || frame.height < 2 {
            return;
        }
        let geometry = self.geometry;
        let charset = geometry.box_charset_of(&Modal::BORDER);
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

impl Widget for Modal {
    /// Turbo Vision's shadow, laid after the dim so it is at full strength.
    fn has_shadow(&self) -> bool {
        true
    }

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
            Modal::close(id, tree);
            return handled(true);
        }
        handled(false)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.paint(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ModalMarkup::TYPE_NAMES.to_vec()
    }
}
