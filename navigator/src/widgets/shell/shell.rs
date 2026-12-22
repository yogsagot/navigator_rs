//! The handlers behind `shell.nml`.
//!
//! What the document says is the two bars, the command line and the two
//! layers between them; what is left here is opening the file manager on the
//! desktop, Ctrl+O, and running what is typed on the command line.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navml::widgets::dialog::tree_view::ChosenEvent;

use navkit::commands::Command;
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

use crate::commands::{
    About, CommandLineEnd, CommandLineHome, ExecuteCommandLine, NewManager, OpenTreeWindow,
};
use crate::scheme::default_scheme;
use crate::subshell::CommandFinished;
use crate::widgets::about_dialog::AboutDialog;
use crate::widgets::command_line::CommandLine;
use crate::widgets::command_line::command_line::HISTORY_ID;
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
    /// Whether the console was put up by a command rather than by Ctrl+O,
    /// and so is to be taken down again when the command is done.
    shown_for_command: bool,
    /// The command line's caret, as it last painted it.
    caret: Rc<Cell<Option<(i32, i32)>>>,
    /// The command line's and the console's geometry, for the caret: asked
    /// without a tree.
    line: Geometry,
    console_geometry: Geometry,
    /// The console's `busy`, for the caret and the commands.
    busy: Reactive<bool>,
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
            let (line, console) = (markup.command_line, markup.console);
            let line_widget = tree.get_mut::<CommandLine>(line).expect("a CommandLine");
            // Where the idle shell was last sent, so it is sent once per move.
            let followed = std::cell::RefCell::new(None);
            line_widget.set_prompt_source(move |tree| {
                let Some(shell) = tree.get::<Shell>(id) else {
                    return Default::default();
                };
                shell.follow_panel(tree, &followed);
                (shell.command_prompt(tree), shell.command_prompt_cells(tree))
            });
            let caret = line_widget.caret();
            let busy = tree.get::<Console>(console).expect("a Console").busy;
            Shell {
                line: tree.geometry(line),
                console_geometry: tree.geometry(console),
                markup,
                manager: WidgetId::default(),
                shown_for_command: false,
                caret,
                busy,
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
        toggle(tree, shell.console, shell.desktop, shell.console_visible);
    }

    // -- the command line ---------------------------------------------------

    /// A command is running on the console and the console holds the keyboard.
    ///
    /// DOS Navigator was not running at all while a command was: the program
    /// had every key.  So every command this screen handles steps aside --
    /// F10 is `htop`'s and `mc`'s way out, Enter, Home and End are the
    /// program's -- and a disabled command's key falls through to the
    /// console, which sends it on.  The application asks the same question,
    /// so Ctrl+O -- `mc`'s panel toggle, `nano`'s Write Out -- goes to the
    /// program as well, and the way back to the panels is to leave it.
    pub fn program_has_keys(&self) -> bool {
        self.busy.get() && self.console_geometry.is_focused()
    }

    /// `<directory>>`: where the file manager in front is, as `GetDir` said.
    ///
    /// DOS Navigator's prompt was the process's current directory, which a
    /// focused panel kept equal to its own.  A command runs in the active
    /// panel's directory here, so the prompt says that one.  With no file
    /// manager open it is where the shell last was.
    pub fn command_prompt(&self, tree: &Tree) -> String {
        match self
            .front_directory(tree)
            .or_else(|| self.shell_directory(tree))
        {
            Some(where_) => format!("{}>", where_.display()),
            None => ">".to_string(),
        }
    }

    /// The shell's own prompt, if it was printed where the command would run.
    ///
    /// A prompt printed somewhere else names the wrong directory, so it is
    /// never shown: `<dir>>` stands in while the shell catches up with a
    /// panel that moved.  With no file manager open, the shell is where the
    /// command would run, and its prompt is always right.
    pub fn command_prompt_cells(&self, tree: &Tree) -> Vec<navkit::screen::Cell> {
        let Some(console) = tree.get::<Console>(self.console) else {
            return Vec::new();
        };
        if let Some(where_) = self.front_directory(tree)
            && console.prompt_cwd.get().as_ref() != Some(&where_)
        {
            return Vec::new();
        }
        console.prompt.get()
    }

    /// The active panel's directory in the file manager in front, if one is
    /// open.
    fn front_directory(&self, tree: &Tree) -> Option<PathBuf> {
        let window = tree
            .get::<Desktop>(self.desktop)
            .and_then(|desktop| desktop.active_window.get());
        let manager = window
            .filter(|&window| tree.get::<Manager>(window).is_some())
            .or_else(|| self.active_manager(tree))?;
        Some(Shell::active_path(tree, manager))
    }

    /// Keep the idle shell where the panel is, so its prompt names that
    /// directory.
    ///
    /// Python's is an effect registered in `mounted`; finding the panel in
    /// front takes the tree, which an effect cannot hold, so this is asked
    /// where the prompt is -- each time the command line paints, which every
    /// move of a panel causes -- and `followed` keeps it to once per move, as
    /// an effect re-runs only when what it read changed.
    fn follow_panel(&self, tree: &Tree, followed: &std::cell::RefCell<Option<PathBuf>>) {
        let Some(where_) = self.front_directory(tree) else {
            return;
        };
        if followed.borrow().as_ref() == Some(&where_) {
            return;
        }
        if let Some(console) = tree.get::<Console>(self.console) {
            console.sync(&where_);
        }
        *followed.borrow_mut() = Some(where_);
    }

    /// Where the shell last said it was, else where the console started it.
    fn shell_directory(&self, tree: &Tree) -> Option<PathBuf> {
        let console = tree.get::<Console>(self.console)?;
        let reported = console.subshell.borrow().cwd.clone();
        Some(reported.unwrap_or_else(|| console.cwd.clone()))
    }

    fn command_directory(&self, tree: &Tree) -> Option<PathBuf> {
        match self.active_manager(tree) {
            Some(manager) => Some(Shell::active_path(tree, manager)),
            None => self.shell_directory(tree),
        }
    }

    fn command_line<'a>(&self, tree: &'a Tree) -> &'a CommandLine {
        tree.get::<CommandLine>(self.command_line)
            .expect("a CommandLine")
    }

    /// Enter: run the line in the shell, with the console up while it runs.
    ///
    /// The console takes the keyboard for the length of the command, so a
    /// program that reads the terminal -- an editor, a pager, a password
    /// prompt -- gets what is typed.  The windows come back when the shell
    /// reports its prompt, in [`Shell::command_finished`].
    pub fn run_command(&mut self, tree: &mut Tree, command: &str) {
        if command.trim().is_empty() {
            return;
        }
        navml::history::shared()
            .borrow_mut()
            .add(HISTORY_ID, command);
        self.command_line(tree).clear();
        let cwd = self.command_directory(tree);
        let showing = self.console_visible.get();
        self.shown_for_command = !showing;
        if !showing {
            toggle(tree, self.console, self.desktop, self.console_visible);
        }
        tree.focus(self.console);
        let console = self.console;
        let finished = tree
            .get::<Console>(console)
            .and_then(|on| on.run(console, tree, command, cwd.as_deref()));
        if let Some(finished) = finished {
            // Nothing was started to say so later: finish in a batch of its
            // own, as Python posts it, or now with no loop to post to.
            if tree.waker().is_some() {
                tree.emit_soon(console, finished);
            } else {
                self.command_finished(tree, finished.status, finished.cwd.as_deref());
            }
        }
    }

    /// Bring the windows back, and send the panel wherever the shell went.
    ///
    /// DOS Navigator restarted into its panels the moment the command
    /// returned and re-read them, and the directory it came back to was the
    /// one DOS had kept -- so a `cd` on the command line moved the panel.
    pub fn command_finished(&mut self, tree: &mut Tree, _status: i32, cwd: Option<&Path>) {
        if self.shown_for_command && self.console_visible.get() {
            self.shown_for_command = false;
            toggle(tree, self.console, self.desktop, self.console_visible);
        } else if self.console_visible.get() {
            // Still up by Ctrl+O: the keys go back to the command line.
            tree.focus(self.console);
        }
        let Some(manager) = self.active_manager(tree) else {
            return;
        };
        let on = tree.get::<Manager>(manager).expect("a Manager");
        let (panel, left, right) = (on.active_panel.get(), on.left, on.right);
        let panel = tree.get::<Panel>(panel).expect("a Panel");
        if let Some(cwd) = cwd
            && cwd != panel.path.get()
            && cwd.is_dir()
        {
            panel.path.set(cwd.to_path_buf());
        }
        for each in [left, right] {
            if let Some(panel) = tree.get::<Panel>(each) {
                panel.reload();
            }
        }
    }

    /// Offer `event` to the command line: what a key everything nearer the
    /// keyboard declined is typed on.
    async fn type_on_line(&self, tree: &mut Tree, event: &KeyEvent) -> bool {
        let line = self.command_line;
        let Some(mut widget) = tree.take_widget::<CommandLine>(line) else {
            return false;
        };
        let taken = widget.on_key(line, tree, event).await;
        tree.restore_widget(line, widget);
        taken
    }
}

/// Ctrl+O's flip, on the cells it needs rather than on the shell, which may
/// be lifted out of the tree while its own handler calls it.
fn toggle(tree: &mut Tree, console: WidgetId, desktop: WidgetId, console_visible: Reactive<bool>) {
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

impl Shell {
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
    if let Some(on) = tree.get::<Console>(console) {
        on.start(console, tree);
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
            EventType::of::<ExecuteCommandLine>(),
            EventType::of::<CommandLineHome>(),
            EventType::of::<CommandLineEnd>(),
        ]
    }

    /// Enter, Home and End are the command line's only while it has text.
    ///
    /// And Enter only while no command is running: the program has the keys
    /// then, and a second command would be typed at it.  Nothing here runs
    /// while a program holds the keyboard ([`Shell::program_has_keys`]).
    fn enables(&self, _id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        if self.program_has_keys() {
            return false;
        }
        let command = command as &dyn std::any::Any;
        if command.is::<ExecuteCommandLine>()
            || command.is::<CommandLineHome>()
            || command.is::<CommandLineEnd>()
        {
            if self.command_line(tree).value.get().trim().is_empty() {
                return false;
            }
            if command.is::<ExecuteCommandLine>() {
                return !self.busy.get();
            }
        }
        true
    }

    /// The command line's caret, when the keys that fell this far go there.
    ///
    /// Asked because the widget holding the keyboard -- a panel, the idle
    /// console -- has no caret of its own, and what it declines is what
    /// reaches [`Widget::on_key`] here and so the command line.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        if !self.line.visible.get() {
            return None;
        }
        if self.busy.get() && self.console_geometry.is_focused() {
            // A program has the keys, and has hidden its cursor or been
            // scrolled away from: nothing typed now reaches the line.
            return None;
        }
        let (x, y) = self.caret.get()?;
        Some((self.line.x.get() + x, self.line.y.get() + y))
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
        if event.downcast_ref::<CommandLineHome>().is_some() {
            self.command_line(tree).home();
            return handled(true);
        }
        if event.downcast_ref::<CommandLineEnd>().is_some() {
            self.command_line(tree).end();
            return handled(true);
        }
        if event.downcast_ref::<ExecuteCommandLine>().is_some() {
            let command = self.command_line(tree).value();
            self.run_command(tree, &command);
            return handled(true);
        }
        if let Some(finished) = event.downcast_ref::<CommandFinished>() {
            // The command line's command is done: raised by the console from
            // the pty's reader, as Python's application hears it posted.
            self.command_finished(tree, finished.status, finished.cwd.as_deref());
            return handled(true);
        }
        handled(false)
    }

    /// Alt+letter drops a menu; anything else is typed on the command line.
    ///
    /// Reached only by a key that everything nearer the keyboard declined,
    /// so a dialog's Alt+letter walk and a running program both come first:
    /// the console sends Meta+F to its program, as DOS Navigator's user
    /// screen would have.  What is left once the menu has passed is what
    /// `TCommandLine` got by being `ofPostProcess` -- the printable
    /// characters and the editing keys a panel has no use for.
    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if MenuBar::open_hotkey(tree, self.menu, event) {
            return handled(true);
        }
        Box::pin(async move { self.type_on_line(tree, event).await })
    }
}
