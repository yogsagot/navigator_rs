//! The handlers behind `manager.nml`.
//!
//! The desktop, and the first screen this repository converted to markup.
//! What the document says is the tree and the geometry; what is left here is
//! the logic -- the keys, which panel is active, and the values markup may not
//! bind.

use std::path::PathBuf;

use navkit::reactive::{Computed, Reactive};
use navkit::stylesheet::Stylesheet;
use navkit::widget::Geometry;
use navkit::{AppContext, Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::component::Component;

use crate::scheme::default_scheme;
use crate::widgets::console::Console;
use crate::widgets::panel::Panel;

/// The markup half, generated from `manager.nml` into `OUT_DIR`, in its own
/// module so the document's `use` lines cannot collide with this file's.
///
/// `dead_code` is allowed because the generated half declares every id for
/// whoever reads it, and in a binary nothing outside reads the menu bar's or
/// the key bar's -- which is no mistake in either half.
#[allow(dead_code)]
mod manager_nml {
    include!(concat!(env!("OUT_DIR"), "/widgets/manager/manager_nml.rs"));
}

pub use manager_nml::ManagerMarkup;

/// The Navigator desktop: menu bar, two panels and the key bar.
pub struct Manager {
    pub markup: ManagerMarkup,
    /// The two panels' `active` cells, so switching needs no tree.
    left_active: Reactive<bool>,
    right_active: Reactive<bool>,
    /// Whichever panel currently has the cursor.
    pub active_panel: Computed<WidgetId>,
}

impl std::ops::Deref for Manager {
    type Target = ManagerMarkup;

    fn deref(&self) -> &ManagerMarkup {
        &self.markup
    }
}

impl Manager {
    /// The desktop on `left` and `right`, in `scheme` or the default one.
    ///
    /// The root of the tree, built by the application, so it offers no
    /// `insert(tree, frame)`: nothing places a desktop inside markup.
    ///
    /// **Where the panels open is seeded rather than bound, and that is the
    /// rule the conversion turned up.**  A markup property line compiles to a
    /// binding, and [`Panel::enter`] assigns `path` every time the user
    /// descends a directory -- which a binding would take straight back.  So
    /// a property a widget *navigates* can be given a starting value by its
    /// parent and cannot be bound to one; the document says so where it
    /// declares nothing about these three.
    ///
    /// The scheme is an argument rather than a markup line for a different
    /// reason: a default that depends on whether the caller supplied one is
    /// logic.  The desktop brings its own look either way, so the tree is
    /// styled with or without an application around it.
    pub fn desktop(
        tree: &mut Tree,
        left: PathBuf,
        right: PathBuf,
        scheme: Option<Stylesheet>,
    ) -> WidgetId {
        let scheme = scheme.unwrap_or_else(default_scheme);
        let id = tree.insert_building(Frame::default(), |tree, id, geometry| {
            Manager::build(tree, id, geometry, scheme)
        });
        let manager = tree.get::<Manager>(id).expect("a Manager");
        let (left_panel, right_panel, console) = (manager.left, manager.right, manager.console);
        tree.get::<Panel>(left_panel)
            .expect("a Panel")
            .path
            .set(left.clone());
        tree.get::<Panel>(right_panel)
            .expect("a Panel")
            .path
            .set(right);
        tree.get_mut::<Console>(console).expect("a Console").cwd = left;
        id
    }

    /// The generated half builds the tree, so every id is live from the next
    /// line on.
    fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry, scheme: Stylesheet) -> Manager {
        let markup = ManagerMarkup::build(tree, id, geometry);
        geometry.set_stylesheet(scheme);
        let (left, right) = (markup.left, markup.right);
        let left_active = tree.get::<Panel>(left).expect("a Panel").active;
        let right_active = tree.get::<Panel>(right).expect("a Panel").active;
        let active_panel = Computed::new(move || if left_active.get() { left } else { right })
            .named("Manager.active_panel");
        Manager {
            markup,
            left_active,
            right_active,
            active_panel,
        }
    }

    /// Show or hide the console, starting its shell the first time.
    ///
    /// The focus moves with the flag, and **in the same call rather than
    /// from an effect**.  An effect runs at the next flush, which is after
    /// the whole batch of events has been dispatched -- so a Ctrl+O and the
    /// keystroke behind it, arriving together as a paste or fast typing do,
    /// would be routed by a focus that had not moved yet and the second key
    /// would go to the panels.
    pub fn toggle_console(&self, context: &AppContext) {
        let is_showing = !self.console_visible.get();
        if is_showing && let Some(console) = context.tree.get::<Console>(self.console) {
            console.start(self.console, context, None);
        }
        self.console_visible.set(is_showing);
        if is_showing {
            context.tree.focus(self.console);
        } else if context.tree.focused() == Some(self.console) {
            context.tree.set_focused(None);
        }
    }

    pub fn console<'a>(&self, tree: &'a Tree) -> &'a Console {
        tree.get::<Console>(self.console).expect("a Console")
    }

    pub fn switch_panel(&self) {
        let (left, right) = (self.left_active.get(), self.right_active.get());
        self.left_active.set(right);
        self.right_active.set(left);
    }

    /// [`Manager`]'s `on_key`, which has nothing to await.
    fn desktop_key(&self, tree: &mut Tree, event: &KeyEvent) -> bool {
        if event.matches(&["alt+x"]) {
            tree.exit();
            return true;
        }
        if event.matches(&["tab"]) {
            self.switch_panel();
            return true;
        }
        let Some(panel) = tree.get::<Panel>(self.active_panel.get()) else {
            return false;
        };
        let page = (panel.rows.get() - 1).max(1);
        let count = panel.entries.with(Vec::len) as i32;
        if event.matches(&["up"]) {
            panel.move_cursor(-1);
        } else if event.matches(&["down"]) {
            panel.move_cursor(1);
        } else if event.matches(&["pageup"]) {
            panel.move_cursor(-page);
        } else if event.matches(&["pagedown"]) {
            panel.move_cursor(page);
        } else if event.matches(&["home"]) {
            panel.move_cursor(-count);
        } else if event.matches(&["end"]) {
            panel.move_cursor(count);
        } else if event.matches(&["enter"]) {
            panel.enter();
        } else if event.matches(&["ctrl+r"]) {
            panel.reload();
        } else {
            return false;
        }
        true
    }
}

impl Widget for Manager {
    /// Sizes the desktop alone: markup placed every child, in terms of the
    /// desktop's own size, so a resize propagates without a cascade.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
    }

    /// The desktop's own keys: moving about the panels, and Alt+X.
    ///
    /// Reached only when nothing nearer the keyboard claimed the key, which
    /// while the console is showing means never -- the console holds the
    /// focus and swallows what it does not use, so none of this needs to ask
    /// whether it is visible.
    ///
    /// Alt+X is here rather than with the other two ways out because it has
    /// always been a desktop key: with the console up it is a keystroke for
    /// the child, and the child gets it by this method never running.
    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(self.desktop_key(tree, event))
    }

    fn type_names(&self) -> Vec<&'static str> {
        ManagerMarkup::TYPE_NAMES.to_vec()
    }
}
