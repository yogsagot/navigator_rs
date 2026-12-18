//! The handlers behind `manager.nml`.
//!
//! The desktop, and the first screen this repository converted to markup.
//! What the document says is the tree and the geometry; what is left here is
//! the logic -- the keys, which panel is active, and the values markup may not
//! bind.

use std::path::PathBuf;

use navkit::application::Waker;
use navkit::reactive::Computed;
use navkit::stylesheet::Stylesheet;
use navkit::widget::Geometry;
use navkit::{AppContext, Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::component::Component;
use navml::widgets::dialog::Dialog;

use crate::scheme::default_scheme;
use crate::widgets::console::Console;
use crate::widgets::mkdir_dialog::MkdirDialog;
use crate::widgets::panel::Panel;
use crate::widgets::panel::panel::error_text;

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

/// The desktop: the markup's tree, and what the panels need of it.
pub struct Manager {
    pub markup: ManagerMarkup,
    /// Whichever panel currently has the keyboard.
    ///
    /// The right one only when it actually holds the focus, so that a
    /// desktop with the focus somewhere else entirely -- in the console, in a
    /// dialog -- still answers "the left one" rather than guessing.
    pub active_panel: Computed<WidgetId>,
}

impl std::ops::Deref for Manager {
    type Target = ManagerMarkup;

    fn deref(&self) -> &ManagerMarkup {
        &self.markup
    }
}

impl Manager {
    /// The desktop on `left` and `right`, styled by `scheme` (the default
    /// theme when `None`).  The root of its tree, so it is inserted rather
    /// than offering `insert`.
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

    fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry, scheme: Stylesheet) -> Manager {
        let markup = ManagerMarkup::build(tree, id, geometry);
        geometry.set_stylesheet(scheme);
        let (left, right) = (markup.left, markup.right);
        let right_geometry = tree.geometry(right);
        let active_panel = Computed::new(move || {
            if right_geometry.is_focused() {
                right
            } else {
                left
            }
        })
        .named("Manager.active_panel");
        Manager {
            markup,
            active_panel,
        }
    }

    /// Show or hide the console, starting its shell the first time.
    ///
    /// The focus moves with the flag, and **in the same call rather than
    /// from an effect**.  An effect runs at the next flush, which is after the
    /// whole batch of events has been dispatched -- so a Ctrl+O and the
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

    /// Move the keyboard to the other panel.
    pub fn switch_panel(&self, tree: &Tree) {
        let other = if self.active_panel.get() == self.left {
            self.right
        } else {
            self.left
        };
        tree.focus(other);
    }

    /// The desktop's own keys: switching panels, rescanning, F7 and Alt+X.
    ///
    /// The keys that move *within* a panel are no longer here: up, down, the
    /// pages, home, end and Enter belong to the list and are `ListViewer`'s,
    /// reached along the focus path.  What is left is what genuinely needs
    /// the desktop -- which panel, and the ways out.
    ///
    /// Reached only when nothing nearer the keyboard claimed the key, which
    /// while the console is showing means never -- the console holds the
    /// focus and swallows what it does not use.  Alt+X is here rather than
    /// with the other two ways out because it has always been a desktop key:
    /// with the console up it is a keystroke for the child, and the child
    /// gets it by this method never running.
    fn desktop_key(&self, tree: &mut Tree, event: &KeyEvent) -> bool {
        let panel = self.active_panel.get();
        if event.matches(&["alt+x"]) {
            tree.exit();
        } else if event.matches(&["tab"]) {
            self.switch_panel(tree);
        } else if event.matches(&["f7"]) {
            // **Started, not awaited.**  A handler that waits for a dialog
            // holds the event queue's only consumer, so the dialog is never
            // painted and the key that would dismiss it is never dispatched.
            // `spawn` lets this handler return, the batch finish and the
            // frame appear -- see `Dialog::execute`, which refuses the
            // mistake.
            if let Some(waker) = tree.waker() {
                let path = tree.get::<Panel>(panel).expect("a Panel").path.get();
                let _ = tree.spawn(make_directory(waker, panel, path));
            }
        } else if event.matches(&["ctrl+r"]) {
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.reload();
            }
        } else {
            return false;
        }
        true
    }
}

/// F7: ask for a name, and make it in the active panel.
///
/// The shape every file operation will take: start a dialog, wait for its
/// answer in a task, act, and tell the panel to look again.  The rescan is a
/// token rather than a call because the panel's listing follows its path and
/// its token -- which is what makes "the directory changed" and "the user
/// pressed Ctrl+R" the same code path.
///
/// The task holds no tree, so what it needs of one comes with it: the
/// panel, and its path as F7 found it -- which is still its path when the
/// dialog answers, since nothing outside a modal dialog takes input.  The
/// dialogs are built on the loop ([`Dialog::execute`]) and the rescan is
/// asked of it ([`navkit::Waker::call`]).
pub async fn make_directory(waker: Waker, panel: WidgetId, path: PathBuf) {
    let Ok(answer) =
        Dialog::execute(&waker, |tree| MkdirDialog::insert(tree, Frame::default())).await
    else {
        return;
    };
    let Some(name) = answer.get::<String>().filter(|name| !name.is_empty()) else {
        return;
    };
    if let Err(error) = std::fs::create_dir(path.join(name)) {
        let prompt = error_text(&error);
        let _ = Dialog::execute(&waker, move |tree| {
            let id = Dialog::insert(tree, Frame::default());
            let dialog = tree.get::<Dialog>(id).expect("a Dialog");
            dialog
                .window()
                .title
                .set("Cannot make directory".to_string());
            dialog.prompt.set(prompt);
            dialog.buttons.set("ok".to_string());
            id
        })
        .await;
    }
    waker.call(move |context| {
        if let Some(panel) = context.tree.get::<Panel>(panel) {
            panel.reload();
        }
    });
}

impl Widget for Manager {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// Put the keyboard in the left panel.
    ///
    /// Required rather than tidy.  The panels' keys are `ListViewer`'s now
    /// and reach it along the focus path, and `Panel:focused` is what paints
    /// the cursor row -- so a desktop that focused nothing would come up
    /// with two identical panels and arrow keys that did nothing.  It is
    /// also what a closing dialog hands the keyboard back *to*.
    fn mounted(&mut self, _id: WidgetId, tree: &mut Tree) {
        tree.focus(self.left);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
    }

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
