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
use navkit::stylesheet::{Declarations, Stylesheet};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::desktop::{Desktop, EmptiedEvent, OpenedEvent};
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::layout::dock_layout::DockLayout;
use navml::widgets::menu::commands::OpenMenu;
use navml::widgets::menu::menu_bar::MenuBar;

use navml::widgets::dialog::history::history::close;
use navml::widgets::dialog::list_viewer::Item;

use crate::commands::{AsciiTable, OpenSmartpad};
use crate::file_history::{open_editor, open_viewer};
use crate::models::file_record::history_limit;
use crate::scheme::default_scheme;
use crate::settings::Changes;
use crate::subshell::{CommandFinished, CompletionsReady, HistoryChosen, HistoryReady};
use crate::widgets::about_dialog::AboutDialog;
use crate::widgets::editor::edit_window::FileSaved;
use crate::widgets::manager::commands::{Calculator, HideLeft, HideRight};
use crate::widgets::manager::commands::{ToggleMark, UserMenu};
use crate::widgets::manager::manager::Manager;
use crate::widgets::manager::manager::manager::{RunExternal, Side};
use crate::widgets::manager::panel::panel::error_text;
use crate::widgets::manager::panel::{DirEntry, ExecuteFile, Panel};
use crate::widgets::setup::confirmations_dialog::ConfirmationsDialog;
use crate::widgets::setup::editor_defaults_dialog::EditorDefaultsDialog;
use crate::widgets::setup::fm_defaults_dialog::FMDefaultsDialog;
use crate::widgets::setup::fm_setup_dialog::FMSetupDialog;
use crate::widgets::setup::interface_dialog::InterfaceDialog;
use crate::widgets::setup::startup_dialog::StartupDialog;
use crate::widgets::setup::system_setup_dialog::SystemSetupDialog;
use crate::widgets::shell::ascii_chart::AsciiChart;
use crate::widgets::shell::char_table::char_table::glyph;
use crate::widgets::shell::command_line::CommandLine;
use crate::widgets::shell::command_line::command_line::HISTORY_ID;
use crate::widgets::shell::commands::{
    About, CommandLineEnd, CommandLineHome, CompleteCommandLine, DriveInfoSetup, EditHistory,
    EditorDefaults, ExecuteCommandLine, FileManagerDefaults, FileManagerSetup, InsertName,
    InsertPath, InterfaceSetup, LocalMenuFileEdit, MenuFileEdit, NewManager, OpenTreeWindow,
    SetupConfirmation, StartupSetup, SystemSetup, ToggleMarkBySpace, ViewHistory,
};
use crate::widgets::shell::completion_list::{CompletionChosen, CompletionList, CompletionTyped};
use crate::widgets::shell::console::Console;
use crate::widgets::shell::console::console::{Asked, ShellExited};
use crate::widgets::shell::file_history_dialog::FileHistoryDialog;
use crate::widgets::shell::file_record_list::HistoryKind;
use crate::widgets::tree::directory_tree::directory_tree::path_of;
use crate::widgets::tree::tree_window::TreeWindow;

/// The markup half, generated from `shell.nml` into `OUT_DIR`, in its own
/// module so the document's `use` lines cannot collide with this file's.
///
/// `dead_code` is allowed because the generated half declares every id for
/// whoever reads it, and in a binary nothing outside reads the menu bar's or
/// the key bar's -- which is no mistake in either half.
#[allow(dead_code)]
mod shell_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/shell/shell/shell_nml.rs"
    ));
}

pub use shell_nml::{ShellEvents, ShellMarkup};

/// The most candidates a Tab puts in its list; `compgen -c` on one letter
/// can be thousands.
pub const MAX_COMPLETIONS: usize = 500;

/// What a file name has to have escaped to reach a command as one word.
const SHELL_SPECIAL: &str = " \t'\"\\$&;|<>()*?[]!#{}`";

/// Up and Down through the shell's history: the entries, where the walk is
/// (-1 before the newest), what was typed before it began, and what it last
/// put on the line.
#[derive(Debug, Clone)]
struct Walk {
    entries: Vec<String>,
    index: isize,
    typed: String,
    last: String,
}

/// The completions drop-down's cells, kept so the list can be refilled and
/// moved while it is out of the tree running its own key.
#[derive(Clone, Copy)]
struct CompletionView {
    id: WidgetId,
    items: Reactive<Vec<Item>>,
    cursor: Reactive<i32>,
    geometry: Geometry,
}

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
    /// Whether the real terminal was handed to the shell for a command
    /// rather than by Ctrl+O, and so is to be taken back when it is done.
    relayed_for_command: bool,
    /// The command line's caret, as it last painted it.
    caret: Rc<Cell<Option<(i32, i32)>>>,
    /// The command line's and the console's geometry, for the caret: asked
    /// without a tree.
    line: Geometry,
    console_geometry: Geometry,
    /// The console's `busy`, for the caret and the commands.
    busy: Reactive<bool>,
    /// The history walk Up began, until the line is edited.
    walk: Option<Walk>,
    /// The completions drop-down, the answer it is showing, and the
    /// candidates that answer held before typing narrowed them.
    completion_view: Option<CompletionView>,
    completing: Option<CompletionsReady>,
    candidates: Vec<String>,
}

impl std::ops::Deref for Shell {
    type Target = ShellMarkup;

    fn deref(&self) -> &ShellMarkup {
        &self.markup
    }
}

/// Whether Navigator runs as root: the effective user, as Python's
/// `os.geteuid() == 0`.  A test pretends through [`hooks::EFFECTIVE_UID`],
/// where Python monkeypatches `os.geteuid`.
pub fn running_as_root() -> bool {
    let uid = hooks::EFFECTIVE_UID.with(Cell::get).unwrap_or_else(|| {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    });
    uid == 0
}

/// Stand-ins for what a test cannot change in the process.
pub(crate) mod hooks {
    use std::cell::Cell;

    thread_local! {
        /// The effective user id [`super::running_as_root`] asks, if set.
        pub static EFFECTIVE_UID: Cell<Option<u32>> = const { Cell::new(None) };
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
            // `.root` on the whole screen while Navigator runs as root, so a
            // sheet can mark every window and dialog under it.
            if running_as_root() {
                geometry.add_class(&["root"]);
            }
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
            // Options > Configuration > Interface: `ouiClock`, `ouiHideStatus`,
            // `ouiHideMenu` and `ouiHideCmdline`.  Bound here rather than in
            // the markup, as Python's are: the lines read only the settings.
            let interface = crate::settings::shared().interface;
            tree.geometry(markup.clock)
                .visible
                .bind(move || interface.clock.get());
            tree.geometry(markup.keybar)
                .visible
                .bind(move || !interface.hide_status_line.get());
            // *Auto hide Command Line*: DN 1.51 declared the box and never
            // read it, so this is the behaviour its `CheckSize` and
            // `ToggleCmdLine` gave a hidden line -- shown once it holds text,
            // its row back to the desktop once it is empty again.
            let typed = tree.get::<CommandLine>(line).expect("a CommandLine").value;
            tree.geometry(line).visible.bind(move || {
                !interface.hide_command_line.get()
                    && (!interface.auto_hide_command_line.get() || !typed.get().is_empty())
            });
            // A hidden bar gives the desktop its row and floats over it while
            // a menu is open -- `current` is -1 only while none is.
            let docked = Declarations::parse("dock: top; basis: 1").expect("a dock");
            let floating = Declarations::parse("dock: none").expect("a dock");
            let menu = tree.geometry(markup.menu);
            menu.inline_style.bind(move || {
                if interface.hide_menu_bar.get() {
                    floating.clone()
                } else {
                    docked.clone()
                }
            });
            let current = tree
                .find::<MenuBar>(markup.menu)
                .expect("a MenuBar")
                .current;
            menu.visible
                .bind(move || !interface.hide_menu_bar.get() || current.get() >= 0);
            // The `:block_insert` state: Interface's *Block Insert Cursor*.
            // `ouiBlockInsertCursor` swapped `TCommandLine`'s two cursors, so
            // inserting showed DN's block.  The line only inserts, so the
            // state is the setting.  It is this screen's rather than the
            // line's because the caret is answered from here
            // (`cursor_position`), and the application takes its shape from
            // whoever answers.
            let block_insert = Reactive::new(false).named("Shell.block_insert");
            block_insert.bind(move || interface.block_insert_cursor.get());
            geometry.add_state("block_insert", block_insert);
            // A relayed shell's pty is the whole terminal's size: this
            // screen's.
            let full_size = tree.get::<Console>(console).expect("a Console").full_size;
            full_size.bind(move || (geometry.width.get(), geometry.height.get()));
            let busy = tree.get::<Console>(console).expect("a Console").busy;
            Shell {
                line: tree.geometry(line),
                console_geometry: tree.geometry(console),
                markup,
                manager: WidgetId::default(),
                shown_for_command: false,
                relayed_for_command: false,
                caret,
                busy,
                walk: None,
                completion_view: None,
                completing: None,
                candidates: Vec::new(),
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

    /// `<directory>$`: where the file manager in front is, as `GetDir` said.
    ///
    /// DOS Navigator's prompt was the process's current directory, which a
    /// focused panel kept equal to its own.  A command runs in the active
    /// panel's directory here, so the prompt says that one.  With no file
    /// manager open it is where the shell last was.  It ends in a POSIX
    /// shell's `$`, not DOS's `PROMPT $P$G` `>`.
    pub fn command_prompt(&self, tree: &Tree) -> String {
        match self
            .front_directory(tree)
            .or_else(|| self.shell_directory(tree))
        {
            Some(where_) => format!("{}$", where_.display()),
            None => "$".to_string(),
        }
    }

    /// The shell's own prompt, if it was printed where the command would run.
    ///
    /// A prompt printed somewhere else names the wrong directory, so it is
    /// never shown for long: while the silent `cd` that follows a panel is
    /// on its way the last prompt stays, as a terminal's would, rather than
    /// `<dir>$` flashing up for the frame before the new one arrives.  If
    /// the shell cannot get there, `<dir>$` stands in.  With no file manager
    /// open, the shell is where the command would run, and its prompt is
    /// always right.
    pub fn command_prompt_cells(&self, tree: &Tree) -> Vec<navkit::screen::Cell> {
        let Some(console) = tree.get::<Console>(self.console) else {
            return Vec::new();
        };
        if let Some(where_) = self.front_directory(tree)
            && console.prompt_cwd.get().as_ref() != Some(&where_)
        {
            // Read so the next prompt re-decides, whatever it says.
            console.prompts.get();
            if console.catching_up() {
                return console.prompt.get();
            }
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

    pub fn command_directory(&self, tree: &Tree) -> Option<PathBuf> {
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
        self.run_command_typed(tree, command, true);
    }

    /// [`Shell::run_command`], where `typed` off is for a command the line
    /// did not hold -- a user menu item's -- which leaves the line and its
    /// history alone.  Python's `typed=` keyword.
    pub fn run_command_typed(&mut self, tree: &mut Tree, command: &str, typed: bool) {
        if command.trim().is_empty() {
            return;
        }
        if typed {
            navml::history::shared()
                .borrow_mut()
                .add(HISTORY_ID, command);
            self.command_line(tree).clear();
            self.walk = None;
        }
        let cwd = self.command_directory(tree);
        let console = self.console;
        if !self.console_visible.get()
            && !crate::settings::shared()
                .system
                .internal_terminal
                .get_untracked()
        {
            // mc's way: the command runs on the real terminal, and Navigator
            // comes back when it is done.
            self.relayed_for_command = relay_terminal(tree, console);
            if self.relayed_for_command {
                let finished = tree
                    .get::<Console>(console)
                    .and_then(|on| on.run(console, tree, command, cwd.as_deref()));
                if let Some(finished) = finished {
                    tree.emit_soon(console, finished);
                }
                return;
            }
        }
        let showing = self.console_visible.get();
        self.shown_for_command = !showing;
        if !showing {
            toggle(tree, self.console, self.desktop, self.console_visible);
        }
        tree.focus(self.console);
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
        if self.relayed_for_command {
            self.relayed_for_command = false;
            end_relay(tree, self.console, self.desktop, false);
        } else if self.shown_for_command && self.console_visible.get() {
            self.shown_for_command = false;
            toggle(tree, self.console, self.desktop, self.console_visible);
        } else if self.console_visible.get() {
            // Still up by Ctrl+O: the keys go back to the command line.
            tree.focus(self.console);
        }
        follow_shell(tree, self.desktop, cwd);
    }
}

/// Send the active panel wherever the shell went, and re-read both.
fn follow_shell(tree: &mut Tree, desktop: WidgetId, cwd: Option<&Path>) {
    let Some(manager) = Desktop::windows(tree, desktop)
        .into_iter()
        .rev()
        .find(|&window| tree.get::<Manager>(window).is_some())
    else {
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

// -- the real terminal, Midnight Commander's way ----------------------------------

/// Hand the real terminal to the shell: System Setup's *Use internal
/// terminal* off.
///
/// Midnight Commander's Ctrl+O, a departure from DN's for whoever wants it.
/// Navigator leaves full-screen mode, so the terminal shows what it showed
/// before Navigator started and everything the shell printed on it since;
/// the shell's output goes straight there and every key straight to the
/// shell, until Ctrl+O comes back ([`relayed_input`]).  False, and nothing
/// done, without a real terminal to hand over.  The application carries the
/// loan out after the dispatch ([`Tree::release_terminal`]).
fn relay_terminal(tree: &mut Tree, console: WidgetId) -> bool {
    if tree.is_terminal_released() || !tree.is_tty() {
        return false;
    }
    let Some(on) = tree.get::<Console>(console) else {
        return false;
    };
    on.relayed.set(true);
    on.follow_size_now();
    on.start(console, tree);
    tree.release_terminal(Box::new(relayed_input));
    on.subshell.borrow_mut().start_relay();
    on.drain_relay(tree);
    true
}

/// What is typed while the shell has the real terminal.
///
/// Ctrl+O takes it back -- as the plain control byte, or as the kitty
/// protocol spells it if a program turned that on -- unless a command the
/// command line sent is running: that has every key, Ctrl+O included, as it
/// does on the console.  What follows Ctrl+O is Navigator's again.  Called by
/// the application with the screen in the tree, so the `Shell` is its root.
pub fn relayed_input(tree: &mut Tree, data: &[u8]) -> Vec<u8> {
    let Some(shell) = tree.root().and_then(|root| tree.get::<Shell>(root)) else {
        return Vec::new();
    };
    let (console, desktop) = (shell.console, shell.desktop);
    let Some(on) = tree.get::<Console>(console) else {
        return Vec::new();
    };
    if !on.busy.get_untracked() {
        for key in [b"\x0f".as_slice(), b"\x1b[111;5u"] {
            if let Some(cut) = data.windows(key.len()).position(|window| window == key) {
                if cut > 0 {
                    on.subshell.borrow_mut().relay_input(&data[..cut]);
                }
                end_relay(tree, console, desktop, true);
                return data[cut + key.len()..].to_vec();
            }
        }
    }
    on.subshell.borrow_mut().relay_input(data);
    Vec::new()
}

/// Take the real terminal back, and repaint; `follow` moves the panel after
/// the shell.
///
/// A `cd` typed at the shell moves the active panel, and both re-read
/// whatever the shell did to them -- what a finished command does.
fn end_relay(tree: &mut Tree, console: WidgetId, desktop: WidgetId, follow: bool) {
    if !tree.is_terminal_released() {
        return;
    }
    let Some(on) = tree.get::<Console>(console) else {
        return;
    };
    on.subshell.borrow_mut().stop_relay();
    on.relayed.set(false);
    on.follow_size_now();
    tree.reclaim_terminal();
    if follow {
        let cwd = on.subshell.borrow().cwd.clone();
        follow_shell(tree, desktop, cwd.as_deref());
    }
}

impl Shell {
    // -- the console's history keys --------------------------------------------

    /// The console is up, idle and holding the keyboard: it stands for the
    /// terminal.
    ///
    /// Then Up, Down and Ctrl+R mean what they mean at a shell prompt.  With
    /// the panels up Up is the panel's, and Ctrl+R re-reads it, as in DOS
    /// Navigator.
    fn console_is_the_terminal(&self, tree: &Tree) -> bool {
        self.console_visible.get_untracked()
            && tree.focused() == Some(self.console)
            && !self.busy.get_untracked()
    }

    fn terminal_key(&mut self, tree: &mut Tree, event: &KeyEvent) -> bool {
        let (up, search) = match tree.get::<Console>(self.console) {
            Some(console) => console.bindings(),
            None => return false,
        };
        if event.matches(&["up"]) {
            if up.as_deref() == Some("atuin") {
                return self
                    .search_history(tree, &["--shell-up-key-binding", "--keymap-mode=emacs"]);
            }
            self.walk_history(tree, 1);
            return true;
        }
        if event.matches(&["down"]) {
            self.walk_history(tree, -1);
            return true;
        }
        if event.matches(&["ctrl+r"]) && search.as_deref() == Some("atuin") {
            return self.search_history(tree, &["--keymap-mode=emacs"]);
        }
        false
    }

    /// Run atuin on the console, as the user's own Up or Ctrl+R would.
    fn search_history(&mut self, tree: &Tree, arguments: &[&str]) -> bool {
        self.walk = None;
        let line = self.command_line(tree).value();
        tree.get::<Console>(self.console)
            .is_some_and(|console| console.search_history(&line, arguments))
    }

    /// atuin's answer: onto the line, or run at once if it said so (Tab vs
    /// Enter).
    pub fn history_chosen(&mut self, tree: &mut Tree, text: &str) {
        const ACCEPT: &str = "__atuin_accept__:";
        if let Some(command) = text.strip_prefix(ACCEPT) {
            self.run_command(tree, command);
        } else if !text.is_empty() {
            self.command_line(tree).set_text(text);
        }
    }

    /// Up and Down through the shell's history, as readline walks it.
    ///
    /// The history is the shell's, so it holds what was typed in the user's
    /// other terminals as well; it is asked for afresh at the first Up of a
    /// walk, and a walk ends when the line is edited.  A shell that cannot be
    /// asked -- `sh`, or none running -- walks the command line's own.
    fn walk_history(&mut self, tree: &mut Tree, step: isize) {
        let value = self.command_line(tree).value();
        if self.walk.as_ref().is_some_and(|walk| walk.last != value) {
            self.walk = None;
        }
        if self.walk.is_some() {
            self.step_history(tree, step);
            return;
        }
        if step < 0 {
            return;
        }
        let console = self.console;
        let asked = tree.get::<Console>(console).map(|on| on.history());
        match asked {
            Some(Asked::Answered(ready)) => {
                if tree.waker().is_some() {
                    tree.emit_soon(console, ready);
                } else {
                    self.history_ready(tree, ready.entries);
                }
            }
            Some(Asked::Pending) => {}
            _ => {
                let entries = navml::history::shared().borrow().entries(HISTORY_ID);
                self.history_ready(tree, entries);
            }
        }
    }

    /// The history arrived: the walk starts, one step back.
    pub fn history_ready(&mut self, tree: &mut Tree, entries: Vec<String>) {
        let value = self.command_line(tree).value();
        self.walk = Some(Walk {
            entries,
            index: -1,
            typed: value.clone(),
            last: value,
        });
        self.step_history(tree, 1);
    }

    fn step_history(&mut self, tree: &Tree, step: isize) {
        let Some(walk) = self.walk.as_mut() else {
            return;
        };
        walk.index = (walk.index + step).clamp(-1, walk.entries.len() as isize - 1);
        let value = if walk.index >= 0 {
            walk.entries[walk.index as usize].clone()
        } else {
            walk.typed.clone()
        };
        walk.last = value.clone();
        tree.get::<CommandLine>(self.command_line)
            .expect("a CommandLine")
            .set_text(&value);
    }

    // -- completion ------------------------------------------------------------

    /// Ask the shell about the word at the caret; the answer is raised back.
    ///
    /// Applied by [`Shell::completions_ready`] -- only if the line is still
    /// what it was asked about.
    fn ask_completions(&mut self, tree: &mut Tree) {
        let line = self.command_line(tree);
        let (value, point) = (line.value(), line.cursor.get_untracked());
        let cwd = self.command_directory(tree);
        let console = self.console;
        let asked = tree
            .get::<Console>(console)
            .map(|on| on.complete(&value, point, cwd.as_deref()));
        if let Some(Asked::Answered(ready)) = asked {
            if tree.waker().is_some() {
                tree.emit_soon(console, ready);
            } else {
                self.completions_ready(tree, &ready);
            }
        }
    }

    /// The completions drop-down, while it is open.
    fn completion_list(&self, tree: &Tree) -> Option<CompletionView> {
        self.completion_view
            .filter(|view| tree.contains(view.id) && tree.parent(view.id).is_some())
    }

    /// Apply the shell's answer as readline would: complete, extend, or list.
    ///
    /// One candidate replaces the word and ends it -- with `/` for a
    /// directory and a space for anything else.  Several that agree on more
    /// than the word already says extend it that far.  Otherwise the choice
    /// is the user's, in a drop-down over the line.
    ///
    /// **While that drop-down is open the answer only refills it**: it is an
    /// answer to typing, and completing or extending the word under the
    /// user's fingers would fight them.  An empty one closes it.
    pub fn completions_ready(&mut self, tree: &mut Tree, event: &CompletionsReady) {
        let line = self.command_line(tree);
        if line.value() != event.line || line.cursor.get_untracked() != event.point {
            return;
        }
        let word = char_slice(&event.line, event.start, event.point);
        let mut candidates: Vec<String> = Vec::new();
        for candidate in &event.candidates {
            if !candidates.contains(candidate) {
                candidates.push(candidate.clone());
            }
        }
        candidates.truncate(MAX_COMPLETIONS);
        if self.completion_list(tree).is_some() {
            if candidates.is_empty() {
                self.close_completions(tree);
            } else {
                self.completing = Some(event.clone());
                self.show_completions(tree, event.start, &candidates);
                self.candidates = candidates;
            }
            return;
        }
        if candidates.is_empty() {
            return;
        }
        if candidates.len() == 1 {
            self.complete_word(tree, event, &candidates[0], true);
            return;
        }
        let prefix = common_prefix(&candidates);
        if prefix.chars().count() > word.chars().count() {
            self.complete_word(tree, event, &prefix, false);
            return;
        }
        self.open_completions(tree, event, candidates);
    }

    fn complete_word(&self, tree: &Tree, event: &CompletionsReady, text: &str, is_final: bool) {
        let mut suffix = "";
        if is_final && !text.ends_with(['/', ' ', '=']) {
            suffix = if self.is_directory(tree, text) {
                "/"
            } else {
                " "
            };
        }
        let text = if text.ends_with(' ') {
            text.to_string()
        } else {
            escape(text)
        };
        let length = event.line.chars().count();
        let value = format!(
            "{}{text}{suffix}{}",
            char_slice(&event.line, 0, event.start),
            char_slice(&event.line, event.point, length),
        );
        let line = self.command_line(tree);
        line.value.set(value);
        line.anchor.set(None);
        line.cursor
            .set(event.start + text.chars().count() + suffix.chars().count());
    }

    fn is_directory(&self, tree: &Tree, text: &str) -> bool {
        let mut path = PathBuf::from(text);
        if let Some(rest) = text.strip_prefix('~')
            && (rest.is_empty() || rest.starts_with('/'))
            && let Some(home) = std::env::var_os("HOME")
        {
            path = Path::new(&home).join(rest.trim_start_matches('/'));
        }
        if !path.is_absolute() {
            match self.command_directory(tree) {
                Some(base) => path = base.join(path),
                None => return false,
            }
        }
        path.is_dir()
    }

    /// The list over the command line, its left edge under the word.
    fn open_completions(
        &mut self,
        tree: &mut Tree,
        event: &CompletionsReady,
        candidates: Vec<String>,
    ) {
        if tree.waker().is_none() {
            // Python's: no application, nothing to overlay.
            return;
        }
        let id = CompletionList::insert(tree, Frame::default());
        let view = {
            let list = &tree
                .get::<CompletionList>(id)
                .expect("a CompletionList")
                .base
                .list;
            CompletionView {
                id,
                items: list.items,
                cursor: list.cursor,
                geometry: tree.geometry(id),
            }
        };
        self.completion_view = Some(view);
        self.completing = Some(event.clone());
        self.show_completions(tree, event.start, &candidates);
        self.candidates = candidates;
        tree.overlay(id);
    }

    /// Fill the list with `candidates` and fit it to them, above the line.
    fn show_completions(&self, tree: &Tree, start: usize, candidates: &[String]) {
        let Some(view) = self.completion_view else {
            return;
        };
        let width = self.markup.geometry.width.get_untracked();
        let line = tree.frame(self.command_line);
        let longest = candidates
            .iter()
            .map(|candidate| candidate.chars().count() as i32)
            .max()
            .unwrap_or(0);
        let shown = candidates.len().max(1) as i32;
        let list_width = width.min(longest + 4);
        let height = (shown + 2).min(3.max(line.y - 1));
        let origin = self.command_line(tree).text_origin();
        let column = line.x + origin + start as i32 - 1;
        view.items
            .set(candidates.iter().cloned().map(Item::new).collect());
        view.cursor.set(0);
        view.geometry.x.set(column.min(width - list_width).max(0));
        view.geometry.y.set((line.y - height).max(0));
        view.geometry.width.set(list_width);
        view.geometry.height.set(height);
    }

    fn close_completions(&self, tree: &mut Tree) {
        if let Some(view) = self.completion_list(tree) {
            close(view.id, tree);
        }
    }

    /// A key typed with the list open: onto the line, and the list follows.
    ///
    /// Narrowed at once to what still starts with the word, so the list
    /// keeps up with the keyboard, and then refilled by the shell's own
    /// answer -- which is what makes a `/` descend into the directory.  A
    /// blank ends the word and Backspace past its start leaves it; either
    /// closes the list.
    async fn type_in_completions(&mut self, tree: &mut Tree, event: &KeyEvent) {
        self.type_on_line(tree, event).await;
        let line = self.command_line(tree);
        let (value, cursor) = (line.value(), line.cursor.get_untracked());
        let is_blank = event.char.is_some_and(char::is_whitespace);
        let Some(state) = self.completing.clone() else {
            self.close_completions(tree);
            return;
        };
        if cursor < state.start || is_blank {
            self.close_completions(tree);
            return;
        }
        let word = char_slice(&value, state.start, cursor);
        let narrowed: Vec<String> = self
            .candidates
            .iter()
            .filter(|candidate| candidate.starts_with(&word))
            .cloned()
            .collect();
        self.show_completions(tree, state.start, &narrowed);
        self.completing = Some(CompletionsReady {
            line: value,
            point: cursor,
            start: state.start,
            candidates: narrowed,
        });
        self.ask_completions(tree);
    }

    // -- the panel and the command line ----------------------------------------

    /// The active panel's directory and the entry under its cursor, if any.
    ///
    /// Asked of the manager, which keeps the panels' cells: a Ctrl+double
    /// click raises the command from the panel while it is out of the tree.
    fn panel_entry(&self, tree: &Tree) -> Option<(PathBuf, DirEntry)> {
        tree.get::<Manager>(self.active_manager(tree)?)?
            .active_entry()
    }

    /// `_CtrlEnter`: the entry's name -- or path -- onto the command line.
    ///
    /// On `..` it is the directory the panel shows, whole and ending in `/`,
    /// as DOS Navigator's ended in a backslash.
    fn insert_entry(&self, tree: &Tree, whole: bool) {
        let Some((directory, entry)) = self.panel_entry(tree) else {
            return;
        };
        let text = if entry.name == ".." {
            let directory = directory.to_string_lossy();
            format!("{}/", escape(directory.trim_end_matches('/')))
        } else if whole {
            escape(&entry.path_in(&directory).to_string_lossy())
        } else {
            escape(&entry.name)
        };
        self.command_line(tree).insert_name(&text);
    }

    /// Enter on an executable in a panel: run it, as though typed.
    ///
    /// `./name` in the panel's directory, which is where a command runs -- so
    /// the console log shows `prompt$ ./name`, what a user would have typed,
    /// and the history gets it too.  Not while a program is running: the
    /// panels are not showing then, and nothing typed would reach them.
    /// Whether the keyboard is with a widget that edits text of its own.
    ///
    /// An editor wants Enter, Home, End and Tab for itself, and would lose
    /// them to a command line with text on it -- the application's table is
    /// asked before the tree.  DN's command line lived in the file panel's
    /// window and never met the editor's keys.  Read off the nodes
    /// ([`Tree::edits_text`]), so it answers whoever is out of the tree.
    pub fn editor_has_keys(tree: &Tree) -> bool {
        let mut widget = tree.focused();
        while let Some(id) = widget {
            if tree.edits_text(id) {
                return true;
            }
            widget = tree.parent(id);
        }
        false
    }

    /// `FileChanged`: every panel showing the saved file's directory
    /// re-reads.
    fn file_saved(&self, tree: &mut Tree, event: &FileSaved) {
        let Some(directory) = event.path.parent() else {
            return;
        };
        for window in Desktop::windows(tree, self.desktop) {
            let Some(manager) = tree.get::<Manager>(window) else {
                continue;
            };
            for panel in [manager.left, manager.right] {
                if let Some(panel) = tree.get::<Panel>(panel)
                    && panel.path.get_untracked() == directory
                {
                    panel.reload();
                }
            }
        }
    }

    fn execute_file(&mut self, tree: &mut Tree, event: &ExecuteFile) {
        if self.busy.get_untracked() {
            return;
        }
        let name = event
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.run_command(tree, &format!("./{}", escape(&name)));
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

// -- F2: the user menu (crate::usermenu) -------------------------------------------

impl Shell {
    /// Where a local menu is looked for from: the active panel's directory.
    pub fn menu_directory(&self, tree: &Tree) -> PathBuf {
        self.command_directory(tree)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// The active panel and the passive one if it is showing, as
    /// `cmGetUserParams`.
    pub fn menu_panels(&self, tree: &Tree) -> (Option<WidgetId>, Option<WidgetId>) {
        let Some(manager) = self.active_manager(tree) else {
            return (None, None);
        };
        let manager = tree.get::<Manager>(manager).expect("a Manager");
        let passive = manager.passive_panel.get_untracked();
        let showing = tree.geometry(passive).visible.get_untracked();
        (
            Some(manager.active_panel.get_untracked()),
            showing.then_some(passive),
        )
    }
}

/// `panel` as the macros see it, its list file `list_file`.
fn menu_side(tree: &Tree, panel: Option<WidgetId>, list_file: &str) -> crate::usermenu::Side {
    let Some(panel) = panel.and_then(|panel| tree.get::<Panel>(panel)) else {
        return crate::usermenu::Side::default();
    };
    let entry = panel.selected_entry();
    crate::usermenu::Side::of(
        &panel.path.get_untracked(),
        entry.as_ref().map(|entry| entry.name.as_str()),
        list_file,
    )
}

/// The names `%1` or `%2` list: `panel`'s tagged ones, else the one at its
/// cursor (`GetUserParams`); None without the panel.
fn menu_names(tree: &Tree, panel: Option<WidgetId>) -> Option<Vec<String>> {
    let panel = tree.get::<Panel>(panel?)?;
    let marked = panel.marked_entries();
    Some(if marked.is_empty() {
        panel
            .selected_entry()
            .map(|entry| entry.name)
            .into_iter()
            .collect()
    } else {
        marked.into_iter().map(|entry| entry.name).collect()
    })
}

/// `work` on a thread of its own, awaited: Python's `asyncio.to_thread`.
async fn off_loop<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (answer, answered) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = answer.send(work());
    });
    answered.await.ok()
}

/// The shell, out of the tree while `call` runs on it, as a handler would.
fn with_shell<T>(tree: &mut Tree, call: impl FnOnce(&mut Shell, &mut Tree) -> T) -> Option<T> {
    let root = tree.root()?;
    let mut shell = tree.take_widget::<Shell>(root)?;
    let answer = call(&mut shell, tree);
    tree.restore_widget(root, shell);
    Some(answer)
}

/// A `dn.mnu` in an editor, made by saving if it is not there yet.
async fn edit_menu_file(waker: navkit::application::Waker, path: PathBuf) {
    let desktop = waker
        .ask(|context| {
            with_shell(&mut context.tree, |shell, tree| {
                hide_console_in(tree, shell.desktop, shell.console_visible);
                shell.desktop
            })
        })
        .await
        .flatten();
    let Some(desktop) = desktop else {
        return;
    };
    if let Err(error) = open_editor(&waker, desktop, &path, true).await {
        let prompt = format!("Cannot edit {}: {}", path.display(), error_text(&error));
        tell(&waker, "Error", prompt).await;
    }
}

/// What the user menu's box was built from, for reading its answer.
struct MenuBoxBuilt {
    popup_menu: WidgetId,
    at: (i32, i32),
    items: Vec<(WidgetId, crate::usermenu::Entry)>,
    fkeys: Vec<(String, crate::usermenu::Entry)>,
}

/// `ExecUserMenu`: the menu in a box in the middle of the screen, and the
/// item chosen run in the console.
///
/// The local `dn.mnu` -- the active panel's directory's, or the nearest above
/// it -- else the global one; F2 in the box changes between them, F4 edits
/// the one shown, and a caption's own F-key, which outranks both, chooses its
/// item.  Neither file: `dlMNUNotFound`.
async fn user_menu(waker: navkit::application::Waker, mut want_global: bool) {
    use crate::usermenu::{MENU_NAME, caption, find_menu, parse};
    use navml::widgets::menu::popup_menu::PopupMenu;
    use navml::widgets::menu::sub_menu::{self, Place, SubMenu};

    loop {
        let places = waker
            .ask(|context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root()?)?;
                Some((shell.menu_directory(tree), crate::usermenu::global_menu()))
            })
            .await
            .flatten();
        let Some((start, global)) = places else {
            return;
        };
        let found = off_loop(move || {
            find_menu(&start, &global, want_global)
                .map(|(path, is_global)| (std::fs::read(&path), path, is_global))
        })
        .await
        .flatten();
        let Some((read, path, is_global)) = found else {
            tell(&waker, "Error", format!("File {MENU_NAME} not found")).await;
            return;
        };
        let text = match read {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => {
                let prompt = format!("Cannot read {}: {}", path.display(), error_text(&error));
                tell(&waker, "Error", prompt).await;
                return;
            }
        };
        let menu = parse(&text, &path, is_global);
        let entries = menu.items.clone();
        let built = waker
            .ask(move |context| {
                let tree = &mut context.tree;
                let root = tree.root()?;
                let shell = tree.get::<Shell>(root)?;
                let (active_panel, passive_panel) = shell.menu_panels(tree);
                let active = menu_side(tree, active_panel, "-");
                let passive = menu_side(tree, passive_panel, "-");
                let box_menu = SubMenu::insert(tree, Frame::default());
                let mut items = Vec::new();
                let mut fkeys: Vec<(String, crate::usermenu::Entry)> = Vec::new();
                fn fill(
                    tree: &mut Tree,
                    into: WidgetId,
                    entries: &[crate::usermenu::Entry],
                    sides: (&crate::usermenu::Side, &crate::usermenu::Side),
                    items: &mut Vec<(WidgetId, crate::usermenu::Entry)>,
                    fkeys: &mut Vec<(String, crate::usermenu::Entry)>,
                ) {
                    for entry in entries {
                        let text = caption(entry, sides.0, sides.1);
                        if !entry.children.is_empty() {
                            let inner = sub_menu::add_submenu(tree, into, &text, Place::End)
                                .expect("the end is always there");
                            fill(tree, inner, &entry.children, sides, items, fkeys);
                        } else if entry.is_line() {
                            let _ = sub_menu::add_line(tree, into, Place::End);
                        } else {
                            let item = sub_menu::add_item(
                                tree,
                                into,
                                &text,
                                navml::widgets::menu::menu_item::MenuCommand::default(),
                                "",
                                Place::End,
                            )
                            .expect("the end is always there");
                            items.push((item, entry.clone()));
                            if let Some(key) = entry.fkey()
                                && !fkeys.iter().any(|(known, _)| *known == key)
                            {
                                fkeys.push((key, entry.clone()));
                            }
                        }
                    }
                }
                fill(
                    tree,
                    box_menu,
                    &entries,
                    (&active, &passive),
                    &mut items,
                    &mut fkeys,
                );
                if items.is_empty() {
                    tree.discard(box_menu);
                    return None;
                }
                let (width, height) = PopupMenu::measure(tree, box_menu, Some(root));
                let screen = tree.frame(root);
                Some(MenuBoxBuilt {
                    popup_menu: box_menu,
                    at: ((screen.width - width) / 2, (screen.height - height) / 2),
                    items,
                    fkeys,
                })
            })
            .await
            .flatten();
        let Some(built) = built else {
            return;
        };
        let mut keys: Vec<String> = built.fkeys.iter().map(|(key, _)| key.clone()).collect();
        for key in ["f2", "f4"] {
            if !keys.iter().any(|known| known == key) {
                keys.push(key.to_string());
            }
        }
        let (box_menu, at) = (built.popup_menu, built.at);
        let answer = PopupMenu::execute(&waker, move |tree| {
            let behind = tree.root();
            let id = PopupMenu::with(tree, box_menu, at, -1, behind);
            tree.get_mut::<PopupMenu>(id).expect("a PopupMenu").keys = keys;
            id
        })
        .await;
        let Ok(answer) = answer else {
            return;
        };
        let pressed = answer.pressed.as_deref();
        let entry = if let Some((_, entry)) = built
            .fkeys
            .iter()
            .find(|(key, _)| Some(key.as_str()) == pressed)
        {
            entry.clone()
        } else if pressed == Some("f2") {
            want_global = !is_global;
            continue;
        } else if pressed == Some("f4") {
            edit_menu_file(waker, path).await;
            return;
        } else {
            let Some(chosen) = answer.chosen else {
                return;
            };
            match built.items.iter().find(|(item, _)| *item == chosen) {
                Some((_, entry)) => entry.clone(),
                None => return,
            }
        };
        run_menu_item(&waker, &menu, &entry).await;
        return;
    }
}

/// An item's lines, its parameters asked first if it wants them, run in the
/// console as a script the shell sources.
///
/// `%1` and `%2` are files listing each panel's tagged names, or the one at
/// its cursor (`GetUserParams`); they, and the script, are kept under fixed
/// names in Navigator's own temporary directory
/// ([`crate::tempdir::private_dir`]), as DN's `$DN$.BAT` and `$$$DN$$.LST`
/// were in its swap directory.
async fn run_menu_item(
    waker: &navkit::application::Waker,
    menu: &crate::usermenu::Menu,
    entry: &crate::usermenu::Entry,
) {
    use crate::widgets::shell::menu_params_dialog::MenuParamsDialog;

    let commands = menu.commands(entry);
    let mut params = String::new();
    if commands.asks {
        let (title, default) = (commands.title.clone(), commands.default.clone());
        let answer = Dialog::execute(waker, move |tree| {
            MenuParamsDialog::insert_with(tree, Frame::default(), &title, &default)
        })
        .await;
        match answer
            .ok()
            .and_then(|answer| answer.get::<String>().cloned())
        {
            Some(answer) => params = answer,
            None => return,
        }
    }
    if commands.lines.is_empty() {
        return;
    }
    let gathered = waker
        .ask(|context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root()?)?;
            let (active, passive) = shell.menu_panels(tree);
            Some((
                [menu_names(tree, active), menu_names(tree, passive)],
                [menu_side(tree, active, "-"), menu_side(tree, passive, "-")],
                crate::tempdir::temp_root(),
            ))
        })
        .await
        .flatten();
    let Some((lists, sides, root)) = gathered else {
        return;
    };
    let write = move || -> std::io::Result<PathBuf> {
        let directory = crate::tempdir::private_dir_in(&root)?;
        let mut files = Vec::new();
        for (name, listed) in ["active.lst", "passive.lst"].into_iter().zip(lists) {
            let Some(listed) = listed else {
                files.push("-".to_string());
                continue;
            };
            let target = directory.join(name);
            let text: String = listed.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(&target, text)?;
            files.push(target.to_string_lossy().into_owned());
        }
        let script = directory.join("usermenu.sh");
        let [active, passive] = sides;
        let active = crate::usermenu::Side {
            list_file: files[0].clone(),
            ..active
        };
        let passive = crate::usermenu::Side {
            list_file: files[1].clone(),
            ..passive
        };
        let text = crate::usermenu::script_text(
            &commands,
            &active,
            &passive,
            &script.to_string_lossy(),
            &params,
        );
        std::fs::write(&script, text)?;
        Ok(script)
    };
    let script = match off_loop(write).await {
        Some(Ok(script)) => script,
        Some(Err(error)) => {
            let prompt = format!("Cannot write the menu's script: {}", error_text(&error));
            tell(waker, "Error", prompt).await;
            return;
        }
        None => return,
    };
    let command = format!(
        ". {}",
        crate::subshell::shell_quote(&script.to_string_lossy())
    );
    waker.call(move |context| {
        with_shell(&mut context.tree, |shell, tree| {
            shell.run_command_typed(tree, &command, false)
        });
    });
}

/// Ctrl+O's flip, on the cells it needs rather than on the shell, which may
/// be lifted out of the tree while its own handler calls it.
/// Run a setup dialog, then apply what it accepted and save it.
///
/// DN's `ExecResource` and `cmUpdateConfig` in one: the values are assigned
/// to [`crate::settings::shared`], whose bindings repaint whatever shows
/// them, and each section is written back to `navigator.ini` -- that section
/// alone, over whatever the file holds now.  A file that cannot be written is
/// said so, and the values stay applied for this session.
/// A message box over everything: `title`, `prompt` and OK.
async fn tell(waker: &navkit::application::Waker, title: &'static str, prompt: String) {
    let _ = Dialog::execute(waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set(title.to_string());
        dialog.prompt.set(prompt);
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
}

/// `ViewHistoryMenu`/`EditHistoryMenu`: pick a file, open it as it was left,
/// on `desktop`.
///
/// With the Interface option off the list is not shown, and DN's
/// `dlSetViewHistory`/`dlSetEditHistory` says why; an empty history shows
/// nothing at all, as `Count = 0` did.
async fn file_history(waker: navkit::application::Waker, kind: HistoryKind, desktop: WidgetId) {
    let viewing = kind == HistoryKind::View;
    let interface = &crate::settings::shared().interface;
    let tracking = if viewing {
        interface.track_viewing.get_untracked()
    } else {
        interface.track_editing.get_untracked()
    };
    if !tracking {
        let option = if viewing {
            "Track viewing history"
        } else {
            "Track editing history"
        };
        let prompt = format!("Set the interface option\n\"{option}\" ON first");
        tell(&waker, "Error", prompt).await;
        return;
    }
    if kind.count() == 0 {
        return;
    }
    let title = if viewing {
        "File View History"
    } else {
        "File Edit History"
    };
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        FileHistoryDialog::insert_for(tree, Frame::default(), kind, title)
    })
    .await
    else {
        return;
    };
    let Some(path) = answer.get::<String>().cloned() else {
        return;
    };
    let opened = PathBuf::from(&path);
    let result = if viewing {
        open_viewer(&waker, desktop, &opened, None).await
    } else {
        open_editor(&waker, desktop, &opened, false).await
    };
    if let Err(error) = result {
        let reason = error_text(&error);
        let title = if viewing {
            "Cannot view file"
        } else {
            "Cannot edit file"
        };
        tell(&waker, title, format!("{path}: {reason}")).await;
    }
}

async fn setup_dialog(waker: navkit::application::Waker, make: fn(&mut Tree, Frame) -> WidgetId) {
    let Ok(answer) = Dialog::execute(&waker, move |tree| make(tree, Frame::default())).await else {
        return;
    };
    let Some(changes) = answer.get::<Changes>().cloned() else {
        return;
    };
    let names: Vec<&'static str> = changes.iter().map(|(name, _)| *name).collect();
    let applied = waker
        .ask(move |_| {
            let settings = crate::settings::shared();
            for (name, values) in &changes {
                settings.section(name).update(values);
            }
        })
        .await;
    if applied.is_none() {
        return;
    }
    let settings = crate::settings::shared();
    let saved = names
        .iter()
        .try_for_each(|name| settings.save(None, Some(name)).map(|_| ()));
    if let Err(error) = saved {
        let prompt = format!("Cannot save the settings: {}", error_text(&error));
        let _ = Dialog::execute(&waker, move |tree| {
            let id = Dialog::insert(tree, Frame::default());
            let dialog = tree.get::<Dialog>(id).expect("a Dialog");
            dialog.modal().title.set("Error".to_string());
            dialog.prompt.set(prompt);
            dialog.buttons.set("ok".to_string());
            id
        })
        .await;
    }
}

fn toggle(tree: &mut Tree, console: WidgetId, desktop: WidgetId, console_visible: Reactive<bool>) {
    let Some(active_window) = tree.get::<Desktop>(desktop).map(|on| on.active_window) else {
        return;
    };
    let showing = !console_visible.get();
    if showing
        && !crate::settings::shared()
            .system
            .internal_terminal
            .get_untracked()
        && relay_terminal(tree, console)
    {
        return;
    }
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
        tree.get::<Manager>(manager)
            .expect("a Manager")
            .active_path()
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

    /// Ctrl+F1 / Ctrl+F2 from the console: the file manager back, `side`
    /// alone.
    ///
    /// DOS Navigator's user screen turned `cmHideLeft` into `cmPostHideLeft`
    /// and closed: the double window then showed the left side and hid the
    /// right.  So Ctrl+F1 from a left-only file manager shows the console,
    /// and Ctrl+F1 again brings the left side back as it was.  Inline rather
    /// than through [`Shell::toggle_console`], since the shell is out of the
    /// tree while it runs this.
    pub fn show_manager_side(&self, tree: &mut Tree, side: Side) {
        let Some(manager) = self.active_manager(tree) else {
            return;
        };
        if let Some(found) = tree.get::<Manager>(manager) {
            found.show_only(tree, side);
        }
        if self.console_visible.get_untracked() {
            toggle(tree, self.console, self.desktop, self.console_visible);
        }
        let desktop = self.desktop;
        Desktop::with(tree, desktop, |on, tree| {
            on.activate(desktop, tree, manager)
        });
    }

    // -- the directory tree window ------------------------------------------

    /// Disk > Directory tree: a tree window, opened on the active panel's
    /// directory -- or the working directory, with the file manager closed.
    /// Ctrl+F6, Utilities > *Calculator*: `InsertCalc` -- the one calculator
    /// window, brought forward if it is open, else opened where DN put it.
    /// Python puts the console away first; here the window's opening does
    /// (`on_desktop_opened`), and bringing one forward puts it away after.
    pub fn open_calculator(&self, tree: &mut Tree) {
        use crate::widgets::shell::calculator_window::CalculatorWindow;
        use crate::widgets::shell::calculator_window::calculator_window::{HEIGHT, WIDTH, X, Y};

        let desktop = self.desktop;
        let open = Desktop::windows(tree, desktop)
            .into_iter()
            .find(|&window| tree.get::<CalculatorWindow>(window).is_some());
        if let Some(window) = open {
            Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, window));
            self.hide_console(tree);
            return;
        }
        let window = CalculatorWindow::insert(tree, Frame::default());
        Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, window));
        let geometry = tree.geometry(desktop);
        let (desktop_width, desktop_height) = (
            geometry.width.get_untracked(),
            geometry.height.get_untracked(),
        );
        let (width, height) = (WIDTH.min(desktop_width), HEIGHT.min(desktop_height));
        navml::widgets::window::Window::with(tree, window, |on, _| {
            on.locate(
                X.min((desktop_width - width).max(0)),
                Y.min((desktop_height - height).max(0)),
                width,
                height,
            );
        });
        self.hide_console(tree);
    }

    pub fn open_tree_window(&self, tree: &mut Tree) {
        let (start, hidden) = match self.active_manager(tree) {
            Some(manager) => {
                let panel = tree
                    .get::<Manager>(manager)
                    .expect("a Manager")
                    .active_panel
                    .get();
                let hidden = tree
                    .get::<Panel>(panel)
                    .is_none_or(|panel| panel.show_hidden.get());
                (Shell::active_path(tree, manager), hidden)
            }
            None => (Shell::working_directory(), true),
        };
        let window = TreeWindow::insert_at(tree, Frame::default(), &start, hidden);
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
        let Some(path) = path_of(&event.node) else {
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
        hide_console_in(tree, self.desktop, self.console_visible);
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
        // Interface's *History size* is how long every input-line list grows:
        // navml's store keeps DN's 20 unless told otherwise, and knows nothing
        // of Navigator's settings, so it is told from here.
        let size = crate::settings::shared().interface.history_size;
        tree.effect(id, move || {
            navml::history::shared().borrow_mut().limit = history_limit(size.get());
        })
        .named("Shell.size_histories");
        // System Setup's *Use system clipboard*: the desktop's, or
        // Navigator's own.  navkit knows nothing of Navigator's settings
        // either.
        let system_clipboard = crate::settings::shared().system.system_clipboard;
        let chosen = tree.system_clipboard();
        tree.effect(id, move || chosen.set(system_clipboard.get()))
            .named("Shell.choose_clipboard");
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
            EventType::of::<HideLeft>(),
            EventType::of::<HideRight>(),
            EventType::of::<About>(),
            EventType::of::<AsciiTable>(),
            EventType::of::<OpenSmartpad>(),
            EventType::of::<Calculator>(),
            EventType::of::<ViewHistory>(),
            EventType::of::<EditHistory>(),
            EventType::of::<SystemSetup>(),
            EventType::of::<StartupSetup>(),
            EventType::of::<InterfaceSetup>(),
            EventType::of::<SetupConfirmation>(),
            EventType::of::<DriveInfoSetup>(),
            EventType::of::<EditorDefaults>(),
            EventType::of::<FileManagerSetup>(),
            EventType::of::<FileManagerDefaults>(),
            EventType::of::<ExecuteCommandLine>(),
            EventType::of::<CommandLineHome>(),
            EventType::of::<CommandLineEnd>(),
            EventType::of::<CompleteCommandLine>(),
            EventType::of::<InsertName>(),
            EventType::of::<InsertPath>(),
            EventType::of::<ToggleMarkBySpace>(),
            EventType::of::<UserMenu>(),
            EventType::of::<MenuFileEdit>(),
            EventType::of::<LocalMenuFileEdit>(),
        ]
    }

    /// Enter, Home, End and Tab are the command line's only while it has
    /// text.
    ///
    /// And Enter only while no command is running: the program has the keys
    /// then, and a second command would be typed at it.  Tab only while the
    /// shell can be asked -- running, idle, and one with a hook.  Nothing
    /// here runs while a program holds the keyboard
    /// ([`Shell::program_has_keys`]).
    fn enables(&self, _id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        if self.program_has_keys() {
            return false;
        }
        let command = command as &dyn std::any::Any;
        if command.is::<AsciiTable>() {
            // `ouiHideCmdline`: a hidden line takes no character either.
            return !crate::settings::shared()
                .interface
                .hide_command_line
                .get_untracked();
        }
        let line_keys = command.is::<ExecuteCommandLine>()
            || command.is::<CommandLineHome>()
            || command.is::<CommandLineEnd>()
            || command.is::<CompleteCommandLine>()
            || command.is::<InsertName>()
            || command.is::<InsertPath>();
        // A hidden command line runs and takes nothing: DN's
        // `cmExecCommandLine` and `cmInsertName` did nothing under
        // `ouiHideCmdline`, and the keys fall through to the panel.
        if line_keys
            && (Shell::editor_has_keys(tree)
                || crate::settings::shared()
                    .interface
                    .hide_command_line
                    .get_untracked())
        {
            return false;
        }
        if command.is::<InsertName>() || command.is::<InsertPath>() {
            return self.panel_entry(tree).is_some();
        }
        if command.is::<HideLeft>() || command.is::<HideRight>() {
            // Reached here only from outside a file manager: from the
            // console, DN's user screen, and not from a viewer or an editor.
            return self.console_visible.get() && self.active_manager(tree).is_some();
        }
        if command.is::<ToggleMarkBySpace>() {
            // `CmdLine.Str <> ''`: once anything is on the line -- a blank
            // included -- Space types.  Otherwise it is Insert, wherever the
            // file manager would take Insert.  File Manager Setup's *Space
            // toggles* off, it always types.
            return crate::settings::shared()
                .file_manager
                .space_toggles_selection
                .get_untracked()
                && self.command_line(tree).value().is_empty()
                && self.active_manager(tree).is_some_and(|manager| {
                    tree.get::<Manager>(manager)
                        .is_some_and(|found| found.enables(manager, tree, &ToggleMark))
                });
        }
        if command.is::<ExecuteCommandLine>()
            || command.is::<CommandLineHome>()
            || command.is::<CommandLineEnd>()
            || command.is::<CompleteCommandLine>()
        {
            if self.command_line(tree).value.get().trim().is_empty() {
                return false;
            }
            if command.is::<ExecuteCommandLine>() {
                return !self.busy.get();
            }
            if command.is::<CompleteCommandLine>() {
                return tree
                    .get::<Console>(self.console)
                    .is_some_and(Console::can_complete);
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
        if event.downcast_ref::<HideLeft>().is_some() {
            self.show_manager_side(tree, Side::Left);
            return handled(true);
        }
        if event.downcast_ref::<HideRight>().is_some() {
            self.show_manager_side(tree, Side::Right);
            return handled(true);
        }
        if event.downcast_ref::<OpenTreeWindow>().is_some() {
            self.open_tree_window(tree);
            return handled(true);
        }
        // Options: each setup dialog over its section of `navigator.ini`.
        let setup: Option<fn(&mut Tree, Frame) -> WidgetId> = if event.is::<SystemSetup>() {
            Some(SystemSetupDialog::insert)
        } else if event.is::<StartupSetup>() {
            Some(StartupDialog::insert)
        } else if event.is::<InterfaceSetup>() {
            Some(InterfaceDialog::insert)
        } else if event.is::<SetupConfirmation>() {
            Some(ConfirmationsDialog::insert)
        } else if event.is::<EditorDefaults>() {
            Some(EditorDefaultsDialog::insert)
        } else if event.is::<FileManagerSetup>() {
            Some(FMSetupDialog::insert)
        } else if event.is::<DriveInfoSetup>() {
            Some(crate::widgets::setup::drive_info_dialog::DriveInfoDialog::insert)
        } else if event.is::<FileManagerDefaults>() {
            Some(FMDefaultsDialog::insert)
        } else {
            None
        };
        if let Some(make) = setup {
            // Started, not awaited: a handler never waits on a dialog.
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(setup_dialog(waker, make));
            }
            return handled(true);
        }
        // File View History, File Edit History: started, not awaited.
        let history = if event.is::<ViewHistory>() {
            Some(HistoryKind::View)
        } else if event.is::<EditHistory>() {
            Some(HistoryKind::Edit)
        } else {
            None
        };
        if let Some(kind) = history {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(file_history(waker, kind, self.desktop));
            }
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
        if event.downcast_ref::<Calculator>().is_some() {
            self.open_calculator(tree);
            return handled(true);
        }
        if event.downcast_ref::<OpenSmartpad>().is_some() {
            // Alt+Q, ≡ > *SmartPad (TM)*: `OpenSmartpad` (`crate::smartpad`).
            // A departure: a pad that will not open is said, where Python's
            // handler raises.
            // The pad is read on a thread; the console is put away once its
            // window is up, as before.
            if let Some(waker) = tree.waker() {
                let (desktop, console_visible) = (self.desktop, self.console_visible);
                let _ = tree.spawn(async move {
                    let error = match crate::smartpad::open_smartpad(&waker, desktop).await {
                        Ok(Some(_)) => {
                            waker.call(move |context| {
                                hide_console_in(&mut context.tree, desktop, console_visible);
                            });
                            return;
                        }
                        Ok(None) => return,
                        Err(error) => error,
                    };
                    let message = format!(
                        "Cannot open {}: {}",
                        crate::settings::smartpad_path().display(),
                        crate::widgets::manager::panel::panel::error_text(&error)
                    );
                    let _ = Dialog::execute(&waker, move |tree| {
                        let id = Dialog::insert(tree, Frame::default());
                        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
                        dialog.modal().title.set("Error".to_string());
                        dialog.prompt.set(message);
                        dialog.buttons.set("ok".to_string());
                        id
                    })
                    .await;
                });
            }
            return handled(true);
        }
        if event.is::<UserMenu>() {
            // F2, Utilities > *User menu*: `cmUserMenu`, DN's `ExecUserMenu`.
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(user_menu(waker, false));
            }
            return handled(true);
        }
        let menu_file = if event.is::<MenuFileEdit>() {
            Some(crate::usermenu::global_menu())
        } else if event.is::<LocalMenuFileEdit>() {
            Some(self.menu_directory(tree).join(crate::usermenu::MENU_NAME))
        } else {
            None
        };
        if let Some(path) = menu_file {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(edit_menu_file(waker, path));
            }
            return handled(true);
        }
        if event.downcast_ref::<AsciiTable>().is_some() {
            // Ctrl+B, Utilities > *Character table*: DN's `ASCIITable`.
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(ascii_table(waker, self.command_line));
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
        if event.downcast_ref::<ToggleMarkBySpace>().is_some() {
            if let Some(manager) = self.active_manager(tree) {
                let panel = tree
                    .get::<Manager>(manager)
                    .expect("a Manager")
                    .active_panel
                    .get();
                if let Some(panel) = tree.get::<Panel>(panel) {
                    panel.toggle_mark();
                }
            }
            return handled(true);
        }
        if event.downcast_ref::<InsertName>().is_some() {
            self.insert_entry(tree, false);
            return handled(true);
        }
        if event.downcast_ref::<InsertPath>().is_some() {
            self.insert_entry(tree, true);
            return handled(true);
        }
        if let Some(execute) = event.downcast_ref::<ExecuteFile>() {
            self.execute_file(tree, execute);
            return handled(true);
        }
        if let Some(external) = event.downcast_ref::<RunExternal>() {
            self.run_command(tree, &external.command);
            return handled(true);
        }
        if let Some(saved) = event.downcast_ref::<FileSaved>() {
            self.file_saved(tree, saved);
            return handled(true);
        }
        if event.downcast_ref::<CompleteCommandLine>().is_some() {
            // The answer comes back later, raised from the pty's reader.
            self.ask_completions(tree);
            return handled(true);
        }
        if let Some(ready) = event.downcast_ref::<CompletionsReady>() {
            self.completions_ready(tree, ready);
            return handled(true);
        }
        if let Some(ready) = event.downcast_ref::<HistoryReady>() {
            self.history_ready(tree, ready.entries.clone());
            return handled(true);
        }
        if let Some(chosen) = event.downcast_ref::<HistoryChosen>() {
            self.history_chosen(tree, &chosen.text);
            return handled(true);
        }
        if let Some(chosen) = event.downcast_ref::<CompletionChosen>() {
            if let Some(state) = self.completing.clone() {
                self.complete_word(tree, &state, &chosen.text, true);
            }
            return handled(true);
        }
        if let Some(typed) = event.downcast_ref::<CompletionTyped>() {
            let event = typed.event.clone();
            return Box::pin(async move {
                self.type_in_completions(tree, &event).await;
                true
            });
        }
        if event.downcast_ref::<ShellExited>().is_some() {
            // A shell that exits while it has the real terminal -- `exit`
            // typed at it -- can no longer hand it back, so Navigator takes it.
            end_relay(tree, self.console, self.desktop, true);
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
        // Ctrl+Ins over a selection in the console copies that, not the line.
        if tree
            .get::<Console>(self.console)
            .is_some_and(|console| console.copy_key(tree, event))
        {
            return handled(true);
        }
        let interface = crate::settings::shared().interface;
        // `ouiHideCmdline`: a hidden line takes no keys at all, as
        // `TCommandLine.HandleEvent` took none.
        if interface.hide_command_line.get_untracked() {
            return handled(false);
        }
        if self.console_is_the_terminal(tree) && self.terminal_key(tree, event) {
            return handled(true);
        }
        Box::pin(async move {
            if self.type_on_line(tree, event).await {
                return true;
            }
            // *ESC for user screen* (`ouiEsc`): Esc with nothing on the line
            // sends `cmShowUserScreen` -- here Ctrl+O's console, which Esc
            // puts away again as any key closed DN's user screen.  A line
            // with text was cleared by the Esc above instead.
            if event.matches(&["escape"]) && interface.esc_user_screen.get_untracked() {
                toggle(tree, self.console, self.desktop, self.console_visible);
                return true;
            }
            false
        })
    }
}

/// `text`'s characters from `start` up to `end`.
fn char_slice(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

/// What every string in `strings` starts with, Python's `os.path.commonprefix`.
fn common_prefix(strings: &[String]) -> String {
    let Some(first) = strings.first() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for other in &strings[1..] {
        let shared = prefix
            .iter()
            .zip(other.chars())
            .take_while(|(a, b)| **a == *b)
            .count();
        prefix.truncate(shared);
    }
    prefix.into_iter().collect()
}

/// `text` with every character a shell would split or expand backslashed.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if SHELL_SPECIAL.contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// *ASCII Chart*, then the character picked on the command line `line`.
///
/// DN put it back as a key press (`PutEvent`), which reached the command line
/// wherever the panels had the keyboard; here it goes into the line directly.
/// Code 0 is no key, and nothing.  The character is the one the chart shows
/// (`│` for 179), the line being Unicode.
async fn ascii_table(waker: navkit::application::Waker, line: WidgetId) {
    let answer = Dialog::execute(&waker, |tree| AsciiChart::insert(tree, Frame::default())).await;
    let code = answer.ok().and_then(|answer| answer.get::<u8>().copied());
    let Some(code) = code.filter(|&code| code != 0) else {
        return;
    };
    waker.call(move |context| {
        if let Some(found) = context.tree.get::<CommandLine>(line) {
            found.type_text(&glyph(code).to_string());
        }
    });
}

/// The windows over the console, the active one activated: `hide_console`
/// over the shell's cells, for a task that cannot lift the shell.
fn hide_console_in(tree: &mut Tree, desktop: WidgetId, console_visible: Reactive<bool>) {
    if !console_visible.get() {
        return;
    }
    let Some(window) = tree
        .get::<Desktop>(desktop)
        .and_then(|on| on.active_window.get())
    else {
        return;
    };
    console_visible.set(false);
    Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, window));
}
