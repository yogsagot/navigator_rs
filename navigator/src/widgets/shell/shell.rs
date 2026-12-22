//! The handlers behind `shell.nml`.
//!
//! What the document says is the two bars and the two layers between them;
//! what is left here is opening the file manager on the desktop, and Ctrl+O.

use std::path::PathBuf;

use navkit::events::{CustomEvent, EventType, KeyEvent};
use navkit::reactive::Reactive;
use navkit::stylesheet::Stylesheet;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};
use navml::commands::OpenMenu;
use navml::widgets::desktop::{Desktop, EmptiedEvent};
use navml::widgets::layout::dock_layout::DockLayout;
use navml::widgets::menu::menu_bar::MenuBar;

use crate::scheme::default_scheme;
use crate::widgets::console::Console;
use crate::widgets::manager::Manager;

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
        vec![EventType::of::<OpenMenu>()]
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
        if event.downcast_ref::<OpenMenu>().is_none() {
            return handled(false);
        }
        MenuBar::open(tree, self.menu, 0, false);
        handled(true)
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
