//! The handlers behind `shell.nml`.
//!
//! What the document says is the two bars and the two layers between them;
//! what is left here is opening the file manager on the desktop, and Ctrl+O.

use std::path::PathBuf;

use navml::widgets::dialog::tree_view::ChosenEvent;

use navkit::events::{CustomEvent, EventType, KeyEvent};
use navkit::reactive::Reactive;
use navkit::stylesheet::Stylesheet;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};
use navml::commands::OpenMenu;
use navml::widgets::desktop::{Desktop, EmptiedEvent, OpenedEvent};
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::layout::dock_layout::DockLayout;
use navml::widgets::menu::menu_bar::MenuBar;

use crate::commands::{About, NewManager, OpenTreeWindow};
use crate::scheme::default_scheme;
use crate::widgets::about_dialog::AboutDialog;
use crate::widgets::console::Console;
use crate::widgets::manager::Manager;
use crate::widgets::panel::Panel;
use crate::widgets::tree_window::TreeWindow;

/// The markup half, generated from `shell.nml` into `OUT_DIR`, in its own
/// module so the document's `use` lines cannot collide with this file's.
///
/// `dead_code` is allowed because the generated half declares every id for
/// whoever reads it, and in a binary nothing outside reads the menu bar's or
/// the key bar's -- which is no mistake in either half.
#[allow(dead_code)]
mod shell_nml {
    include!(concat!(env!("OUT_DIR"), "/widgets/shell/shell_nml.rs"));
}

pub use shell_nml::{ShellEvents, ShellMarkup};

/// The Navigator screen: menu bar, console, desktop and key bar.
pub struct Shell {
    pub markup: ShellMarkup,
    /// The file manager window.  Kept after it is closed, for whoever asks
    /// what it was; whether it is still on the desktop is
    /// `tree.parent(manager).is_some()`.
    pub manager: WidgetId,
}

impl std::ops::Deref for Shell {
    type Target = ShellMarkup;

    fn deref(&self) -> &ShellMarkup {
        &self.markup
    }
}

impl Shell {
    /// Build the screen, and open the file manager on its desktop.  The root
    /// of its tree, so it is inserted rather than offering `insert`.
    ///
    /// `scheme` is an argument rather than a markup line because a default
    /// that depends on whether the caller supplied one is logic.  The screen
    /// brings its own look either way, so the tree is styled with or without
    /// an application around it.
    ///
    /// **The console's working directory is seeded, not bound**, for the
    /// reason `Panel::path` is: the shell inside it navigates it.
    pub fn screen(
        tree: &mut Tree,
        left: PathBuf,
        right: PathBuf,
        scheme: Option<Stylesheet>,
    ) -> WidgetId {
        let scheme = scheme.unwrap_or_else(default_scheme);
        let id = tree.insert_building(Frame::default(), |tree, id, geometry: Geometry| {
            let base = DockLayout::build(tree, id, geometry);
            let markup = ShellMarkup::build(tree, id, base);
            geometry.set_stylesheet(scheme);
            Shell {
                markup,
                manager: WidgetId::default(),
            }
        });
        let shell = tree.get::<Shell>(id).expect("a Shell");
        let (console, desktop) = (shell.console, shell.desktop);
        tree.get_mut::<Console>(console).expect("a Console").cwd = left.clone();
        let manager = Manager::on(tree, left, right);
        Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, manager));
        tree.get_mut::<Shell>(id).expect("a Shell").manager = manager;
        id
    }

    /// Put the windows away to show the console, or bring them back.
    ///
    /// The console starts its shell the first time it is shown.  The focus
    /// moves with the flag, and **in the same call rather than from an
    /// effect**.  An effect runs at the next flush, which is after the whole
    /// batch of events has been dispatched -- so a Ctrl+O and the keystroke
    /// behind it, arriving together as a paste or fast typing do, would be
    /// routed by a focus that had not moved yet and the second key would go
    /// to the wrong place.
    ///
    /// Bringing the windows back hands the keyboard to exactly the widget
    /// that had it, because that is what activating a window does.  With no
    /// window left there is nothing to go back to, and the console stays.
    pub fn toggle_console(tree: &mut Tree, id: WidgetId) {
        let shell = tree.get::<Shell>(id).expect("a Shell");
        let (console, desktop, console_visible) =
            (shell.console, shell.desktop, shell.console_visible);
        let Some(active_window) = tree.get::<Desktop>(desktop).map(|on| on.active_window) else {
            return;
        };
        let showing = !console_visible.get();
        let window = active_window.get();
        if !showing && window.is_none() {
            return;
        }
        if showing {
            start_console(tree, console);
            if let (Some(window), Some(focused)) = (window, tree.focused())
                && tree.holds(window, Some(focused))
            {
                Desktop::with(tree, desktop, |on, _| on.save_focus(window, focused));
            }
        }
        console_visible.set(showing);
        if showing {
            tree.focus(console);
        } else if let Some(window) = window {
            Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, window));
        }
    }

    // -- file managers ------------------------------------------------------

    /// The file manager nearest the top of the desktop, or None if none is
    /// open.
    ///
    /// What a command meaning "the file manager" asks for, now that Manager >
    /// New can open several: the one the user last had in front, whatever
    /// other window -- a tree window, say -- is in front of it.  `manager`
    /// stays the first one, kept for whoever asks what it was.
    pub fn active_manager(&self, tree: &Tree) -> Option<WidgetId> {
        Desktop::windows(tree, self.desktop)
            .into_iter()
            .rev()
            .find(|&window| tree.get::<Manager>(window).is_some())
    }

    /// The directory of `manager`'s active panel.
    fn active_path(tree: &Tree, manager: WidgetId) -> PathBuf {
        let panel = tree
            .get::<Manager>(manager)
            .expect("a Manager")
            .active_panel
            .get();
        tree.get::<Panel>(panel).expect("a Panel").path.get()
    }

    fn working_directory() -> PathBuf {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
    }

    /// Ctrl+F3: `OpenWindow`.  Another file manager, filling the desktop.
    ///
    /// DOS Navigator asked for a drive first and opened both panels on that
    /// drive's current directory.  One root has no drive to ask for, so both
    /// panels open where the file manager in front is -- or where Navigator
    /// was started, with none open.
    pub fn new_manager(&self, tree: &mut Tree) {
        let start = match self.active_manager(tree) {
            Some(current) => Shell::active_path(tree, current),
            None => Shell::working_directory(),
        };
        let manager = Manager::on(tree, start.clone(), start);
        let desktop = self.desktop;
        Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, manager));
    }

    // -- the directory tree window ------------------------------------------

    /// Disk > Directory tree: a tree window, opened on the active panel's
    /// directory -- or the working directory, with the file manager closed.
    pub fn open_tree_window(&self, tree: &mut Tree) {
        let start = match self.active_manager(tree) {
            Some(manager) => Shell::active_path(tree, manager),
            None => Shell::working_directory(),
        };
        let window = TreeWindow::insert_at(tree, Frame::default(), &start);
        let desktop = self.desktop;
        Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, window));
    }

    /// Enter in a tree nobody nearer claimed: the file manager's panel goes
    /// there.
    ///
    /// The tree window's, in practice -- the manager's own tree and a
    /// dialog's both answer their tree themselves -- and this screen is the
    /// one thing that knows where the file manager is.  The keyboard stays in
    /// the tree, as `SendLocated` left it.
    fn on_chosen(&self, tree: &mut Tree, event: &ChosenEvent) -> bool {
        let Some(manager) = self.active_manager(tree) else {
            return false;
        };
        let Some(path) = event.node.data::<PathBuf>() else {
            return false;
        };
        let panel = tree
            .get::<Manager>(manager)
            .expect("a Manager")
            .active_panel
            .get();
        tree.get::<Panel>(panel).expect("a Panel").path.set(path);
        true
    }

    /// Put the console away and bring the windows back, if it is showing and
    /// a window is there to show: [`Shell::toggle_console`]'s hiding half,
    /// for a shell that is lifted out of the tree and so cannot be called by
    /// id.
    fn hide_console(&self, tree: &mut Tree) {
        if !self.console_visible.get() {
            return;
        }
        let desktop = self.desktop;
        let Some(window) = tree
            .get::<Desktop>(desktop)
            .and_then(|on| on.active_window.get())
        else {
            return;
        };
        self.console_visible.set(false);
        Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, window));
    }

    /// Show the console if it is not showing already.
    pub fn show_console(&self, tree: &mut Tree) {
        show_console(tree, self.console_visible, self.console);
    }
}

fn show_console(tree: &mut Tree, console_visible: Reactive<bool>, console: WidgetId) {
    if !console_visible.get() {
        start_console(tree, console);
        console_visible.set(true);
    }
    tree.focus(console);
}

/// Start the console's shell, if an application is running to hear it.
fn start_console(tree: &Tree, console: WidgetId) {
    if let (Some(waker), Some(on)) = (tree.waker(), tree.get::<Console>(console)) {
        on.start(console, &waker, None);
    }
}

impl ShellEvents for Shell {
    /// A window was opened on `desktop`: if Ctrl+O had put the windows away,
    /// bring them back.
    ///
    /// Here rather than in each command that opens one, which is what used
    /// to let Disk > Directory tree open a window nobody could see: opening
    /// *is* the request to show it, whatever the window and whoever opened
    /// it.
    async fn on_desktop_opened(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        _event: &OpenedEvent,
    ) -> bool {
        self.hide_console(tree);
        true
    }

    /// The last window on `desktop` closed: the console is all there is.
    ///
    /// Named by the generator's `on_<id>_<event>` convention, so the stub it
    /// writes is what this overrides.
    async fn on_desktop_emptied(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        _event: &EmptiedEvent,
    ) -> bool {
        self.show_console(tree);
        true
    }
}

impl Widget for Shell {
    /// `DockLayout`'s: Python's `Shell(DockLayout)` inherits it.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.markup.base.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
    }

    fn children_changed(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.children_changed(id, tree);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ShellMarkup::TYPE_NAMES.to_vec()
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<OpenMenu>(),
            EventType::of::<OpenTreeWindow>(),
            EventType::of::<NewManager>(),
            EventType::of::<About>(),
        ]
    }

    /// F10: the menu bar is this screen's, so the command stops here.
    ///
    /// The bar is nowhere near the focus -- it is a sibling of the desktop --
    /// so the command, which starts from the focus and walks up, reaches it
    /// only through the screen that holds both.
    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.downcast_ref::<OpenMenu>().is_some() {
            MenuBar::open(tree, self.menu, 0, false);
            return handled(true);
        }
        if event.downcast_ref::<NewManager>().is_some() {
            self.new_manager(tree);
            return handled(true);
        }
        if event.downcast_ref::<OpenTreeWindow>().is_some() {
            self.open_tree_window(tree);
            return handled(true);
        }
        if event.downcast_ref::<About>().is_some() {
            // Started, not awaited: a handler never waits on a dialog.
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(async move {
                    let _ =
                        Dialog::execute(&waker, |tree| AboutDialog::insert(tree, Frame::default()))
                            .await;
                });
            }
            return handled(true);
        }
        if let Some(chosen) = event.downcast_ref::<ChosenEvent>() {
            return handled(self.on_chosen(tree, chosen));
        }
        handled(false)
    }

    /// Alt+letter drops the menu whose caption carries that letter.
    ///
    /// Reached only by a key that everything nearer the keyboard declined,
    /// so a dialog's Alt+letter walk and the console's child both come
    /// first: the console sends Meta+F to its program, as DOS Navigator's
    /// user screen would have.
    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(MenuBar::open_hotkey(tree, self.menu, event))
    }
}
