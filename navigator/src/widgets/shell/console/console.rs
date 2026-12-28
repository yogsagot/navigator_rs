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

use navkit::console::{ConsoleScreen, ordered, seed_from_host};
use navkit::events::{DoubleClickEvent, MouseAction, MouseButton};
use navkit::process::PtyProcess;
use navkit::reactive::{Reactive, effect};
use navkit::screen::Cell as ScreenCell;
use navkit::terminal::{encode_key_with, encode_mouse};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, MouseClickEvent, Surface, Tree, Widget, WidgetId, handled};

use crate::subshell::{
    CommandFinished, CompletionsReady, Connection, HistoryChosen, HistoryReady, Report, Subshell,
};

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

/// What a test answers Tab with in place of a shell: handed the line, the
/// caret and the directory, it gives where the word starts and the
/// candidates (Python's tests replace `Subshell.complete`).
pub type Completer = Box<dyn Fn(&str, usize, Option<&Path>) -> (usize, Vec<String>)>;

/// An atuin search [`Console::search_history`] was asked to run: the line
/// and the arguments.
pub type Search = (String, Vec<String>);

/// How a question for the shell went: it could not be asked, its answer
/// comes later (raised from the console), or a test answered it at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked<T> {
    Refused,
    Pending,
    Answered(T),
}

/// A run of cells the mouse selected: where it started and where it is now,
/// both `(x, y)` in the view.
pub type Selection = ((i32, i32), (i32, i32));

/// The shell behind the console exited.  Raised from the console, for the
/// `Shell` to take back a terminal it lent that shell -- `exit` typed at it
/// -- which the shell can no longer hand back (Python's `on_exit` callback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellExited;

impl navkit::events::CustomEvent for ShellExited {}

pub struct Console {
    pub geometry: Geometry,
    /// The shell has the real terminal (`Shell`'s relay): its pty is then
    /// the whole terminal's size, `full_size`, which the `Shell` binds to its
    /// own, rather than this widget's.
    pub relayed: Reactive<bool>,
    pub full_size: Reactive<(i32, i32)>,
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
    /// Bumped at every prompt, even one identical to the last: a `cd` that
    /// failed prints the same prompt in the same place, and is still news.
    pub prompts: Reactive<u64>,
    /// When set, what [`Console::catching_up`] answers in place of the
    /// subshell (Python's tests replace `Subshell.catching_up`).
    pub pretend_catching_up: Cell<Option<bool>>,
    /// What the mouse has selected, or `None`.  Cleared whenever the view
    /// moves under it -- new output, a scroll -- since the cells it named are
    /// then somewhere else.
    pub selection: Reactive<Option<Selection>>,
    /// Where a left-button drag started, while one is selecting.
    drag_from: Cell<Option<(i32, i32)>>,
    /// When set, Tab is answered by this rather than by the shell, which is
    /// taken to be running and able to answer.
    pub completer: RefCell<Option<Completer>>,
    /// When set, the shell's history is this rather than what it would say.
    pub history_entries: RefCell<Option<Vec<String>>>,
    /// When set, the atuin searches [`Console::search_history`] would have
    /// run are kept here instead, as `(line, arguments)`.
    pub searches: RefCell<Option<Vec<Search>>>,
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
    /// [`Panel::insert`]: crate::widgets::manager::panel::Panel::insert
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| Console::new(PathBuf::from("."), geometry))
    }

    pub fn new(cwd: PathBuf, geometry: Geometry) -> Console {
        let screen = Rc::new(RefCell::new(ConsoleScreen::new(80, 24)));
        let subshell = Subshell::new(screen.clone());
        let busy = subshell.busy;
        let subshell = RefCell::new(subshell);
        let relayed = Reactive::new(false).named("Console.relayed");
        let full_size = Reactive::new((80, 24)).named("Console.full_size");
        Console::follow_size(geometry, relayed, full_size, &screen, &subshell);
        // It has the screen, so it should have the keyboard -- which is what
        // `Navigator::on_key' always said in words.  Saying it to navkit as
        // well is what gets the child's own cursor drawn: the application
        // asks whichever widget the keys are going to where its caret belongs.
        geometry.can_focus.set(true);
        Console {
            geometry,
            relayed,
            full_size,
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
            prompts: Reactive::new(0).named("Console.prompts"),
            pretend_catching_up: Cell::new(None),
            selection: Reactive::new(None).named("Console.selection"),
            drag_from: Cell::new(None),
            completer: RefCell::new(None),
            history_entries: RefCell::new(None),
            searches: RefCell::new(None),
        }
    }

    /// The pty is told how big it is whenever this widget is, which is the
    /// whole of the resize handling: the kernel raises SIGWINCH on the child
    /// itself once the size is set.
    fn follow_size(
        geometry: Geometry,
        relayed: Reactive<bool>,
        full_size: Reactive<(i32, i32)>,
        screen: &Rc<RefCell<ConsoleScreen>>,
        subshell: &RefCell<Subshell>,
    ) {
        let process = subshell.borrow().process.clone();
        let screen = screen.clone();
        effect(move || {
            let (columns, lines) = Console::size_of(geometry, relayed, full_size);
            resize(&screen, &process, columns, lines);
        })
        .named("Console.follow_size");
    }

    /// What the pty is: this widget, or the whole screen while relayed.
    fn size_of(
        geometry: Geometry,
        relayed: Reactive<bool>,
        full_size: Reactive<(i32, i32)>,
    ) -> (i32, i32) {
        let (columns, lines) = if relayed.get() {
            full_size.get()
        } else {
            (geometry.width.get(), geometry.height.get())
        };
        (columns.max(1), lines.max(1))
    }

    fn size(&self) -> (i32, i32) {
        Console::size_of(self.geometry, self.relayed, self.full_size)
    }

    /// The pty's size now rather than at the next flush: a relayed shell is
    /// about to draw its prompt, and should draw it at the terminal's width.
    pub fn follow_size_now(&self) {
        let (columns, lines) = self.size();
        let process = self.subshell.borrow().process.clone();
        resize(&self.screen, &process, columns, lines);
    }

    /// Hand what the relayed shell printed on to the real terminal.
    pub fn drain_relay(&self, tree: &Tree) {
        let data = self.subshell.borrow_mut().take_relayed();
        tree.write_to_terminal(&data);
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
                console.drain_relay(&context.tree);
                let report = console.apply(report);
                Console::raise(&mut context.tree, id, report);
            }),
            on_exit: Arc::new(move |context, status| {
                let Some(console) = context.tree.get::<Console>(id) else {
                    return;
                };
                let report = console.subshell.borrow_mut().on_exit(status);
                console.drain_relay(&context.tree);
                let report = console.apply(report);
                Console::raise(&mut context.tree, id, report);
                context.tree.emit_soon(id, ShellExited);
            }),
        })
    }

    /// Act on what the shell did that is the console's: repaint, and keep a
    /// prompt it printed.  What is left is for [`Console::raise`].
    fn apply(&self, mut report: Report) -> Report {
        if std::mem::take(&mut report.fed) {
            self.changed();
        }
        if let Some((data, cwd)) = report.prompt.take() {
            self.prompted(&data, cwd);
        }
        report
    }

    /// Raise from console `id` what the shell answered -- a finished command,
    /// completions, its history, atuin's choice -- to be heard after the call
    /// returns, as Python posts each to the application.
    fn raise(tree: &mut Tree, id: WidgetId, report: Report) {
        if let Some(finished) = report.finished {
            tree.emit_soon(id, finished);
        }
        for ready in report.completions {
            tree.emit_soon(id, ready);
        }
        for entries in report.histories {
            tree.emit_soon(id, HistoryReady { entries });
        }
        if let Some(text) = report.chosen {
            tree.emit_soon(id, HistoryChosen { text });
        }
    }

    /// The output moved: repaint, and forget a selection of cells that are
    /// now somewhere else.
    fn changed(&self) {
        self.revision.update(|revision| revision + 1);
        self.clear_selection();
    }

    // -- questions for the shell ------------------------------------------------

    /// Whether Tab can be answered: a running shell with a hook, idle.
    pub fn can_complete(&self) -> bool {
        if self.completer.borrow().is_some() {
            return !self.busy.get();
        }
        let subshell = self.subshell.borrow();
        subshell.is_running() && subshell.can_complete && !self.busy.get()
    }

    /// Ask what the word at `point` in `line` could become, in `cwd`; the
    /// shell's answer is raised from the console as a [`CompletionsReady`].
    pub fn complete(
        &self,
        line: &str,
        point: usize,
        cwd: Option<&Path>,
    ) -> Asked<CompletionsReady> {
        if let Some(completer) = self.completer.borrow().as_ref() {
            let (start, candidates) = completer(line, point, cwd);
            return Asked::Answered(CompletionsReady {
                line: line.to_string(),
                point,
                start,
                candidates,
            });
        }
        if self.subshell.borrow_mut().complete(line, point, cwd) {
            Asked::Pending
        } else {
            Asked::Refused
        }
    }

    /// Ask for the shell's history; its answer is raised from the console
    /// as a [`HistoryReady`].
    pub fn history(&self) -> Asked<HistoryReady> {
        if let Some(entries) = self.history_entries.borrow().as_ref() {
            return Asked::Answered(HistoryReady {
                entries: entries.clone(),
            });
        }
        if self.subshell.borrow_mut().history() {
            Asked::Pending
        } else {
            Asked::Refused
        }
    }

    /// Run atuin's search on the console with `arguments`, seeded with
    /// `line`; its choice is raised as a [`HistoryChosen`].  False if the
    /// shell cannot be asked.
    pub fn search_history(&self, line: &str, arguments: &[&str]) -> bool {
        if let Some(searches) = self.searches.borrow_mut().as_mut() {
            searches.push((
                line.to_string(),
                arguments.iter().map(|word| word.to_string()).collect(),
            ));
            return true;
        }
        self.subshell.borrow_mut().search_history(line, arguments)
    }

    /// What the user's Up and Ctrl+R run in their own terminal, as the
    /// shell's hook found at its start: `Some("atuin")`, or `None`.
    pub fn bindings(&self) -> (Option<String>, Option<String>) {
        let subshell = self.subshell.borrow();
        (subshell.up_binding.clone(), subshell.search_binding.clone())
    }

    /// The shell printed `data` as its prompt, in `cwd`.
    pub fn prompted(&self, data: &[u8], cwd: Option<PathBuf>) {
        self.prompt.set(prompt_cells(data));
        self.prompt_cwd.set(cwd);
        self.prompts.update(|prompts| prompts + 1);
    }

    /// A sync is on its way: the shell's next prompt is printed where it
    /// asked ([`Subshell::catching_up`]).
    pub fn catching_up(&self) -> bool {
        match self.pretend_catching_up.get() {
            Some(answer) => answer,
            None => self.subshell.borrow().catching_up(),
        }
    }

    /// Send the idle shell to `cwd`, so its next prompt names it; recorded
    /// instead when [`Console::synced`] is kept.
    pub fn sync(&self, cwd: &Path) {
        if let Some(synced) = self.synced.borrow_mut().as_mut() {
            synced.push(cwd.to_path_buf());
            return;
        }
        let report = self.subshell.borrow_mut().sync(cwd);
        // Nothing is raised here: a silent cd is no command, and the prompt
        // after it arrives with the shell's output.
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
        let (columns, lines) = self.size();
        let connection = self.connection(id, tree);
        self.subshell.borrow_mut().start(
            Some(&self.cwd),
            clamp_u16(columns),
            clamp_u16(lines),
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
        self.drain_relay(tree);
        self.apply(report).finished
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
        self.changed();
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
        self.changed();
    }

    pub fn scroll_forward(&self) {
        self.screen.borrow_mut().next_page();
        self.changed();
    }

    // -- selection --------------------------------------------------------------

    /// The cell under `event`, held inside the console while a drag outruns it.
    fn cell(&self, event: &MouseClickEvent) -> (i32, i32) {
        let frame = self.geometry.frame();
        (
            event.x.clamp(0, (frame.width - 1).max(0)),
            event.y.clamp(0, (frame.height - 1).max(0)),
        )
    }

    /// A left drag selects; a middle click pastes the primary selection.
    fn select(&self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) -> bool {
        if event.button == MouseButton::Middle && event.action == MouseAction::Press {
            tree.request_clipboard(true);
            return true;
        }
        if event.button != MouseButton::Left {
            return false;
        }
        match event.action {
            MouseAction::Press => {
                self.clear_selection();
                self.drag_from.set(Some(self.cell(event)));
                tree.capture_mouse(id);
            }
            MouseAction::Move if self.drag_from.get().is_some() => {
                let from = self.drag_from.get().unwrap_or_default();
                self.selection.set(Some((from, self.cell(event))));
            }
            MouseAction::Release if self.drag_from.get().is_some() => {
                self.drag_from.set(None);
                self.copy_selection(tree, true);
            }
            _ => return false,
        }
        true
    }

    /// The text the selection covers, as the screen shows it now.
    pub fn selected_text(&self) -> String {
        match self.selection.get_untracked() {
            Some((start, end)) => self.screen.borrow_mut().text(start, end),
            None => String::new(),
        }
    }

    pub fn clear_selection(&self) {
        if self.selection.get_untracked().is_some() {
            self.selection.set(None);
        }
    }

    fn copy_selection(&self, tree: &Tree, primary: bool) -> bool {
        let text = self.selected_text();
        if text.is_empty() {
            return false;
        }
        tree.copy_to_clipboard(&text, primary);
        true
    }

    /// Ctrl+Ins copies what is selected here; so does Ctrl+C, unless a
    /// program runs.
    ///
    /// Asked by `Shell` before the command line is offered the key, since
    /// the console holds no keyboard while the windows are up and declines it
    /// while idle.  Ctrl+C belongs to a running program -- it is how one is
    /// interrupted -- and is only a copy while the shell is at its prompt.
    pub fn copy_key(&self, tree: &Tree, event: &KeyEvent) -> bool {
        if self.selection.get_untracked().is_none() {
            return false;
        }
        if event.matches(&["ctrl+insert"])
            || (event.matches(&["ctrl+c"]) && !self.busy.get_untracked())
        {
            return self.copy_selection(tree, false);
        }
        false
    }

    /// Whether the mouse is a running program's, which the console passes
    /// it to, rather than the console's own to select with.
    fn mouse_is_the_program_s(&self) -> bool {
        self.tracks_mouse() && (self.typed.borrow().is_some() || self.is_running())
    }

    /// The selected cells reversed, as a terminal shows its own selection.
    fn render_selection(&self, surface: &mut dyn Surface, selection: Selection) {
        let ((sx, sy), (ex, ey)) = ordered(selection.0, selection.1);
        let mut screen = self.screen.borrow_mut();
        let columns = screen.columns();
        let cells = screen.surface();
        for y in sy..=ey {
            let left = if y == sy { sx } else { 0 };
            let right = if y == ey { ex + 1 } else { columns };
            for x in left..right.min(columns) {
                let mut cell = cells.get(x, y);
                if !cell.text.is_empty() {
                    cell.style.reverse = !cell.style.reverse;
                    surface.put(x, y, cell);
                }
            }
        }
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
        if let Some(selection) = self.selection.get() {
            self.render_selection(surface, selection);
        }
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
    ///
    /// Otherwise the mouse selects, as a terminal's does -- the terminal's
    /// own selection is out of reach while Navigator tracks the mouse.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if !self.mouse_is_the_program_s() {
            return handled(self.select(id, tree, event));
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

    /// The word under the pointer: the run of non-blank cells around it.
    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        if event.button != MouseButton::Left || self.mouse_is_the_program_s() {
            return handled(false);
        }
        let (x, y) = self.cell(event);
        let selection = {
            let mut screen = self.screen.borrow_mut();
            let columns = screen.columns();
            let cells = screen.surface();
            let text = |x: i32| cells.get(x, y).text;
            if text(x).trim().is_empty() {
                return handled(true);
            }
            // Python's: left over every cell with something in it, right up
            // to the next blank -- the empty half of a wide character is not one.
            let mut start = x;
            while start > 0 && !text(start - 1).trim().is_empty() {
                start -= 1;
            }
            let mut stop = x;
            while stop + 1 < columns && text(stop + 1) != " " {
                stop += 1;
            }
            ((start, y), (stop, y))
        };
        self.drag_from.set(None);
        self.selection.set(Some(selection));
        self.copy_selection(tree, true);
        handled(true)
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if event.matches(&["shift+pageup"]) {
            self.scroll_back();
        } else if event.matches(&["shift+pagedown"]) {
            self.scroll_forward();
        } else if self.copy_key(tree, event) {
        } else if event.matches(&["escape"])
            && self.selection.get_untracked().is_some()
            && !self.busy.get_untracked()
        {
            self.clear_selection();
        } else if self.busy.get_untracked() {
            self.send(event);
        } else {
            return handled(false);
        }
        handled(true)
    }
}

/// Size `screen` and the pty behind it to `columns` by `lines`.
fn resize(
    screen: &Rc<RefCell<ConsoleScreen>>,
    process: &Rc<RefCell<Option<PtyProcess>>>,
    columns: i32,
    lines: i32,
) {
    screen.borrow_mut().resize(columns, lines);
    if let Some(process) = process.borrow_mut().as_mut() {
        process.set_size(clamp_u16(columns), clamp_u16(lines));
    }
}
