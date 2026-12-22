//! The handlers behind `manager.nml`.
//!
//! The file manager window.  What the document says is the two panels, their
//! geometry and the keys; what is left here is the logic -- what the commands
//! do, which panel is active, and where the panels open.

use std::path::PathBuf;

use navkit::application::Waker;
use navkit::commands::Binding;
use navkit::events::{CustomEvent, DoubleClickEvent, EventType, MouseClickEvent};
use navkit::reactive::Computed;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::window::Window;

use crate::commands::{MakeDirectory, Rescan, SwitchPanel};
use crate::widgets::mkdir_dialog::MkdirDialog;
use crate::widgets::panel::Panel;
use crate::widgets::panel::panel::error_text;

/// The markup half, generated from `manager.nml` into `OUT_DIR`, in its own
/// module so the document's `use` lines cannot collide with this file's.
///
/// `dead_code` is allowed because the generated half declares every id for
/// whoever reads it, which in a binary may be nobody -- no mistake in either
/// half.
#[allow(dead_code)]
mod manager_nml {
    include!(concat!(env!("OUT_DIR"), "/widgets/manager/manager_nml.rs"));
}

pub use manager_nml::ManagerMarkup;

/// The file manager: two panels, in a window on the desktop.
pub struct Manager {
    pub markup: ManagerMarkup,
    /// Whichever panel currently has the keyboard.
    ///
    /// The right one only when it actually holds the focus, so that a
    /// window with the focus somewhere else entirely -- in the console, in a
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
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Manager::build)
    }

    /// The file manager on `left` and `right`, not yet on a desktop.
    ///
    /// **Where the panels open is seeded rather than bound.**  A markup
    /// property line compiles to a binding, and [`Panel::enter`] assigns
    /// `path` every time the user descends a directory.  So a property a
    /// widget *navigates* can be given a starting value by its parent and
    /// cannot be bound to one.
    pub fn on(tree: &mut Tree, left: PathBuf, right: PathBuf) -> WidgetId {
        let id = Manager::insert(tree, Frame::default());
        let manager = tree.get::<Manager>(id).expect("a Manager");
        let (left_panel, right_panel) = (manager.left, manager.right);
        tree.get::<Panel>(left_panel)
            .expect("a Panel")
            .path
            .set(left);
        tree.get::<Panel>(right_panel)
            .expect("a Panel")
            .path
            .set(right);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Manager {
        let mut base = Window::build(tree, id, geometry);
        // The panels' frames are this window's frame.
        base.framed = false;
        let markup = ManagerMarkup::build(tree, id, base);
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

    /// Move the keyboard to the other panel.
    pub fn switch_panel(&self, tree: &Tree) {
        let other = if self.active_panel.get() == self.left {
            self.right
        } else {
            self.left
        };
        tree.focus(other);
    }

    // -- commands -----------------------------------------------------------
    //
    // The keys are the markup's `keys:` block.  Alt+X is not among them: a
    // way out of Navigator cannot live on a window the user can close, so it
    // is the application's.

    /// Run one of the panel commands; false for anything else.
    fn command(&self, tree: &mut Tree, event: &dyn CustomEvent) -> bool {
        let panel = self.active_panel.get();
        if event.downcast_ref::<SwitchPanel>().is_some() {
            self.switch_panel(tree);
        } else if event.downcast_ref::<Rescan>().is_some() {
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.reload();
            }
        } else if event.downcast_ref::<MakeDirectory>().is_some() {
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
                .modal()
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
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.markup.base.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.unmounting(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn render_after(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render_after(frame, surface);
    }

    fn intercept_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.intercept_mouse_click(id, tree, event)
    }

    fn intercept_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.intercept_double_click(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_mouse_click(id, tree, event)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_double_click(id, tree, event)
    }

    /// Window's: the keyboard move mode Ctrl+F5 starts.
    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
    }

    fn keys(&self) -> Vec<(&'static str, Binding)> {
        ManagerMarkup::keys()
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<SwitchPanel>(),
            EventType::of::<Rescan>(),
            EventType::of::<MakeDirectory>(),
        ]
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if self.command(tree, event) {
            return handled(true);
        }
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn type_names(&self) -> Vec<&'static str> {
        ManagerMarkup::TYPE_NAMES.to_vec()
    }
}
