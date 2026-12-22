//! The screen a program Navigator started paints on.
//!
//! Python's `navigator/widgets/console.py`.  Named for what it shows rather
//! than for what drives it: the emulation and the pty are `navkit::console`
//! and `navkit::process`, and what lives here is the widget that puts one on
//! the desktop and gives it the keyboard.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use navkit::console::{ConsoleScreen, seed_from_host};
use navkit::reactive::{Reactive, effect};
use navkit::screen::Cell as ScreenCell;
use navkit::terminal::{encode_key_with, encode_mouse};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, MouseClickEvent, Surface, Tree, Widget, WidgetId, handled};

use crate::subshell::{CommandFinished, Connection, Report, Subshell};

/// The screen a program Navigator started paints on.
///
/// This is what Ctrl+O reveals.  DOS Navigator could show the last command's
/// output behind its panels because in DOS there was one screen and the
/// output was still in it; a terminal will not give its cells back, so the
/// only way to have them is to have received them.  The command line's shell
/// ([`Subshell`]) runs on a pty this widget owns, its output goes through
/// [`ConsoleScreen`], and what arrives is a grid of cells like any other --
/// which is why the menu bar and the key bar can stay painted over it, and
/// why it can be scrolled back through.
/// A command [`Console::run`] was asked to run, and where.
pub type Ran = (String, Option<PathBuf>);

pub struct Console {
    pub geometry: Geometry,
    pub cwd: PathBuf,
    /// Bumped whenever the child writes, so the reactive layer knows the cells
    /// moved.  The screen behind it is not observable -- it is a great deal of
    /// mutable state that changes together -- so one counter stands for it.
    pub revision: Reactive<u64>,
    pub screen: Rc<RefCell<ConsoleScreen>>,
    /// The shell the command line runs its commands in.  What a finished
    /// command means is the `Shell`'s: the console only raises
    /// [`CommandFinished`].
    pub subshell: RefCell<Subshell>,
    /// A command the command line sent is running, so what is typed is the
    /// program's: the subshell's own cell, kept here as a `Copy` handle.
    pub busy: Reactive<bool>,
    pub is_seeded: Cell<bool>,
    /// Never start a shell: most of what Ctrl+O does is which widgets paint,
    /// and that is worth testing without a process in the way.  A command run
    /// on a quiet console finishes at once, with 127, as a failed start does.
    pub is_quiet: Cell<bool>,
    /// When set, what [`Console::send`] would have typed is kept here instead.
    pub typed: RefCell<Option<Vec<Vec<u8>>>>,
    /// When set, what [`Console::run`] would have run is kept here instead,
    /// and nothing finishes -- a test says when, as Python's replaces `run`.
    pub ran: RefCell<Option<Vec<Ran>>>,
    /// When set, where [`Console::sync`] would have sent the shell is kept
    /// here instead (Python's tests replace `Subshell.sync`).
    pub synced: RefCell<Option<Vec<PathBuf>>>,
    /// The shell's last prompt, as [`prompt_cells`] decodes it, and the
    /// directory it was printed in.  Empty and `None` until the shell prints
    /// one.
    pub prompt: Reactive<Vec<ScreenCell>>,
    pub prompt_cwd: Reactive<Option<PathBuf>>,
}

/// Wider than any row a prompt is typed on; a longer one wraps, and the row
/// it wraps onto is the one the typing happens on.
pub const PROMPT_COLUMNS: i32 = 256;

/// The row a prompt leaves the cursor on, as cells: what the user types after.
///
/// Decoded by the same emulator the console is, on a screen one row tall, so
/// every line break scrolls the one before it away and a multi-line prompt --
/// starship's, say -- leaves its last line, with whatever colour the lines
/// above it set still in force.  Cut at the cursor rather than at the last
/// character, which keeps the space most prompts end in.
pub fn prompt_cells(data: &[u8]) -> Vec<ScreenCell> {
    let mut screen = ConsoleScreen::with_history(PROMPT_COLUMNS, 1, 1);
    screen.feed(data);
    let (column, _, _) = screen.cursor();
    let surface = screen.surface();
    (0..column).map(|x| surface.get(x, 0).clone()).collect()
}

impl Console {
    /// A console starting its shell in `.` until `cwd` is set: how markup
    /// builds one.  The same rule as [`Panel::insert`]: a child block compiles
    /// to `insert(tree, frame)` and nothing else.
    ///
    /// [`Panel::insert`]: crate::widgets::panel::Panel::insert
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| Console::new(PathBuf::from("."), geometry))
    }

    pub fn new(cwd: PathBuf, geometry: Geometry) -> Console {
        let screen = Rc::new(RefCell::new(ConsoleScreen::new(80, 24)));
        let subshell = Subshell::new(screen.clone());
        let busy = subshell.busy;
        let subshell = RefCell::new(subshell);
        Console::follow_size(geometry, &screen, &subshell);
        // It has the screen, so it should have the keyboard -- which is what
        // `Navigator::on_key' always said in words.  Saying it to navkit as
        // well is what gets the child's own cursor drawn: the application
        // asks whichever widget the keys are going to where its caret belongs.
        geometry.can_focus.set(true);
        Console {
            geometry,
            cwd,
            revision: Reactive::new(0).named("Console.revision"),
            screen,
            subshell,
            busy,
            is_seeded: Cell::new(false),
            is_quiet: Cell::new(false),
            typed: RefCell::new(None),
            ran: RefCell::new(None),
            synced: RefCell::new(None),
            prompt: Reactive::new(Vec::new()).named("Console.prompt"),
            prompt_cwd: Reactive::new(None).named("Console.prompt_cwd"),
        }
    }

    /// The pty is told how big it is whenever this widget is, which is the
    /// whole of the resize handling: the kernel raises SIGWINCH on the child
    /// itself once the size is set.
    fn follow_size(
        geometry: Geometry,
        screen: &Rc<RefCell<ConsoleScreen>>,
        subshell: &RefCell<Subshell>,
    ) {
        let process = subshell.borrow().process.clone();
        let screen = screen.clone();
        effect(move || {
            let (columns, lines) = (geometry.width.get().max(1), geometry.height.get().max(1));
            screen.borrow_mut().resize(columns, lines);
            if let Some(process) = process.borrow_mut().as_mut() {
                process.set_size(clamp_u16(columns), clamp_u16(lines));
            }
        })
        .named("Console.follow_size");
    }

    // -- the child ------------------------------------------------------------

    /// How console `id`'s shell reaches the loop: `None` with no application
    /// running, or on a quiet console.
    fn connection(&self, id: WidgetId, tree: &Tree) -> Option<Connection> {
        if self.is_quiet.get() {
            return None;
        }
        Some(Connection {
            waker: tree.waker()?,
            on_output: Arc::new(move |context, data: Vec<u8>| {
                let Some(console) = context.tree.get::<Console>(id) else {
                    return;
                };
                let report = console.subshell.borrow_mut().on_output(&data);
                if let Some(finished) = console.apply(report) {
                    context.tree.emit_soon(id, finished);
                }
            }),
            on_exit: Arc::new(move |context, status| {
                let Some(console) = context.tree.get::<Console>(id) else {
                    return;
                };
                let report = console.subshell.borrow_mut().on_exit(status);
                if let Some(finished) = console.apply(report) {
                    context.tree.emit_soon(id, finished);
                }
            }),
        })
    }

    /// Act on what the shell did: repaint, keep a prompt it printed, and
    /// answer a finished command for the caller to raise.
    fn apply(&self, report: Report) -> Option<CommandFinished> {
        if report.fed {
            self.revision.update(|revision| revision + 1);
        }
        if let Some((data, cwd)) = report.prompt {
            self.prompted(&data, cwd);
        }
        report.finished
    }

    /// The shell printed `data` as its prompt, in `cwd`.
    pub fn prompted(&self, data: &[u8], cwd: Option<PathBuf>) {
        self.prompt.set(prompt_cells(data));
        self.prompt_cwd.set(cwd);
    }

    /// Send the idle shell to `cwd`, so its next prompt names it; recorded
    /// instead when [`Console::synced`] is kept.
    pub fn sync(&self, cwd: &Path) {
        if let Some(synced) = self.synced.borrow_mut().as_mut() {
            synced.push(cwd.to_path_buf());
            return;
        }
        let report = self.subshell.borrow_mut().sync(cwd);
        // Nothing finishes here: a silent cd is no command.
        let _ = self.apply(report);
    }

    fn seed(&self) {
        if !self.is_seeded.get() {
            // Whatever was on the real screen before Navigator ran, if this
            // host happens to keep it.  Once only, and before the shell's rc
            // files print anything on top of it.
            self.is_seeded.set(true);
            let mut screen = self.screen.borrow_mut();
            seed_from_host(&mut screen);
            // Nobody asked what a seed's bytes ask.
            screen.take_answers();
        }
    }

    /// Start the shell behind the command line, if it is not running.  `id`
    /// is this widget's, which is how the shell's output finds its way back
    /// here on the loop.
    pub fn start(&self, id: WidgetId, tree: &Tree) {
        if self.is_running() {
            return;
        }
        self.seed();
        let frame = self.geometry.frame();
        let connection = self.connection(id, tree);
        self.subshell.borrow_mut().start(
            Some(&self.cwd),
            clamp_u16(frame.width),
            clamp_u16(frame.height),
            connection.as_ref(),
        );
    }

    /// Run `command` in the shell, in `cwd`.  What a command that cannot even
    /// start reports is answered here, for the caller to act on: there is no
    /// shell to say it later.
    pub fn run(
        &self,
        id: WidgetId,
        tree: &Tree,
        command: &str,
        cwd: Option<&Path>,
    ) -> Option<CommandFinished> {
        if let Some(ran) = self.ran.borrow_mut().as_mut() {
            ran.push((command.to_string(), cwd.map(Path::to_path_buf)));
            return None;
        }
        self.seed();
        let connection = self.connection(id, tree);
        let report = self
            .subshell
            .borrow_mut()
            .run(command, cwd, connection.as_ref());
        self.apply(report)
    }

    pub fn is_running(&self) -> bool {
        self.subshell.borrow().is_running()
    }

    pub fn stop(&self) {
        self.subshell.borrow_mut().stop();
    }

    /// Paint `data` straight onto the screen, past the shell's filter.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn on_output(&self, data: &[u8]) {
        self.screen.borrow_mut().feed(data);
        self.revision.update(|revision| revision + 1);
    }

    // -- input ----------------------------------------------------------------

    /// Type `event` at the child; `false` if there is nobody to type at.
    ///
    /// In the cursor mode the child asked for: a full-screen program turns
    /// application mode on and recognises only the arrows that spell it.
    pub fn send(&self, event: &KeyEvent) -> bool {
        let application_cursor = self.screen.borrow().application_cursor();
        let data = encode_key_with(event, application_cursor);
        if self.typed.borrow().is_none() && data.is_empty() {
            return false;
        }
        self.write(data)
    }

    /// `data` down the pty, or into [`Console::typed`] when a test keeps it;
    /// `false` if there is nobody to write to.
    fn write(&self, data: Vec<u8>) -> bool {
        if let Some(typed) = self.typed.borrow_mut().as_mut() {
            typed.push(data);
            return true;
        }
        let subshell = self.subshell.borrow();
        if !subshell.is_running() {
            return false;
        }
        subshell.write(&data);
        true
    }

    /// A running program asked for the mouse, so the console passes it on.
    pub fn tracks_mouse(&self) -> bool {
        self.busy.get() && self.screen.borrow().mouse_tracking() != 0
    }

    pub fn scroll_back(&self) {
        self.screen.borrow_mut().prev_page();
        self.revision.update(|revision| revision + 1);
    }

    pub fn scroll_forward(&self) {
        self.screen.borrow_mut().next_page();
        self.revision.update(|revision| revision + 1);
    }
}

fn clamp_u16(value: i32) -> u16 {
    value.clamp(1, i32::from(u16::MAX)) as u16
}

impl Widget for Console {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.revision.get(); // read for the dependency: this is what output moves
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
        self.screen.borrow_mut().blit_into(surface, 0, 0);
    }

    /// Where the child program put its cursor, for navkit to place ours.
    ///
    /// This used to be a reversed cell painted by hand, because the
    /// terminal's own cursor was hidden for the whole run.  The real one
    /// blinks the way the user configured it, is the shape they chose, and is
    /// where a screen reader and the terminal's own copy-mode agree it is.
    ///
    /// `None` while the shell is idle: the prompt is the command line's then,
    /// and the caret belongs there.  `None` while the view is scrolled back:
    /// the rows on screen are history then, and the live cursor's position
    /// means nothing among them.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        let screen = self.screen.borrow();
        if !self.busy.get() || screen.scrolled_back() {
            return None;
        }
        let (column, row, is_hidden) = screen.cursor();
        (!is_hidden).then_some((column, row))
    }

    /// Everything typed while the console has the keyboard.
    ///
    /// The two scrollback bindings are kept back.  **While a command runs the
    /// rest is the program's**, swallowed whether or not there is a child to
    /// send it to, so a keystroke aimed at `vim` never lands on the panels
    /// underneath.  While the shell is idle the console is only showing
    /// output, and a key goes on up to the shell's command line -- which is
    /// the prompt the user is looking at.
    ///
    /// The way out is not here.  Ctrl+O and quit are the application's, and
    /// the application sees every key before the tree does.
    /// Clicks, drags and the wheel, for a program that turned the mouse on.
    ///
    /// `mc` and `htop` both do, and a console that kept the mouse for itself
    /// left them with a pointer that did nothing.  The position is already
    /// the console's own -- the tree shifted it on the way down -- which is
    /// the program's screen, cell for cell.
    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if !self.tracks_mouse() {
            return handled(false);
        }
        let (tracking, sgr) = {
            let screen = self.screen.borrow();
            (screen.mouse_tracking(), screen.mouse_sgr())
        };
        let data = encode_mouse(event, tracking, sgr);
        if data.is_empty() {
            let running = self.typed.borrow().is_some() || self.is_running();
            return handled(running);
        }
        handled(self.write(data))
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if event.matches(&["shift+pageup"]) {
            self.scroll_back();
        } else if event.matches(&["shift+pagedown"]) {
            self.scroll_forward();
        } else if self.busy.get_untracked() {
            self.send(event);
        } else {
            return handled(false);
        }
        handled(true)
    }
}
