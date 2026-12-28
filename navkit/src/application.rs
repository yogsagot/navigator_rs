//! The application object and its event loop.
//!
//! [`Application`] is the only place in navkit that owns an async runtime.  It
//! wires the terminal's input to an event queue, dispatches events to the
//! widget tree, and repaints the screen once per batch of events rather than
//! once per event -- so a burst of keystrokes or a fast mouse drag costs a
//! single frame.
//!
//! The order within one turn of the loop is fixed: dispatch the whole batch,
//! run the reactive effects it queued, then paint.  Effects may change state
//! and so must run before the frame is composed; nothing reactive runs during
//! the paint itself.
//!
//! What a Python application did by subclassing, a Rust one does by
//! implementing [`Hooks`]:
//!
//! ```no_run
//! use navkit::{AppContext, Application, Hooks, KeyEvent};
//!
//! struct Hello;
//!
//! impl Hooks for Hello {
//!     async fn on_key(&mut self, context: &mut AppContext, event: &KeyEvent) -> bool {
//!         if event.matches(&["f10", "ctrl+q"]) {
//!             context.exit();
//!             return true;
//!         }
//!         false
//!     }
//! }
//!
//! Application::new(Hello).run().unwrap();
//! ```

use std::cell::Cell;
use std::future::Future;
use std::io;
use std::panic::resume_unwind;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::LocalSet;
use tokio::time::Instant;

use crate::capabilities::Palette;
use crate::clipboard;
use crate::commands::{ApplicationCommands, Binding, Command, KeyTable, parse_key};
use crate::events::{
    ClickOutsideEvent, CustomEvent, DoubleClickEvent, Event, EventType, KeyEvent, MouseAction,
    MouseButton, MouseClickEvent, PasteEvent, ResizeEvent,
};
use crate::reactive::{arm_wake, flush_effects, set_wake};
use crate::screen::{ScreenBuffer, render_diff};
use crate::style::{DEFAULT_STYLE, Style};
use crate::stylesheet::{Stylesheet, Value};
use crate::tasks::{CatchUnwind, SpawnError};
use crate::terminal::{
    CLIPBOARD_HEAD_WAIT, HIDE_CURSOR, KeyboardState, Terminal, TerminalDevice, move_cursor,
    place_cursor,
};
use crate::widget::{
    CARET, ClipboardRequest, PointerEvent, TerminalBorrower, TerminalRequest, Tree, WidgetId,
};

thread_local! {
    /// Set while the loop awaits the handling of one event; see
    /// [`is_dispatching`].
    static DISPATCHING: Cell<bool> = const { Cell::new(false) };
}

/// Whether an event is being handled on this thread right now.
///
/// What makes the deadlock a handler can walk into *refusable*.  The loop is
/// the event queue's only consumer and awaits each event's handling before
/// it reads the next, so a handler that awaits something a **later
/// keystroke** must resolve -- a dialog's answer -- waits for ever, with the
/// old frame still on the screen.  Work that waits is spawned instead
/// ([`Tree::spawn`]), and a spawned task first runs once the handler has
/// returned, when this is false again; so a waiter that finds it true was
/// awaited from inside a handler, and can say so rather than hang.
/// Python's `Application._dispatching`, thread-local here because the loop
/// and its tasks share one thread and nothing else reads it.
pub fn is_dispatching() -> bool {
    DISPATCHING.get()
}

/// How often the input thread looks up from the tty to see whether the
/// application is shutting down.
const INPUT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long after a press a second one at the same cell is a double-click,
/// in seconds.  What GTK and Qt both default to.  Unlike the escape timeout
/// (crossterm's here) the application states it
/// ([`Application::with_double_click`]): the escape window is calibrated
/// against a terminal's transmission, which is nobody's preference, and this
/// one against a user's hand, which is the application's to state.
pub const DOUBLE_CLICK_TIMEOUT: f64 = 0.4;

/// Counts presses of one button at one cell into a run of clicks.
///
/// **Deliberately clockless**: [`ClickTracker::press`] is told the time
/// rather than reading one.  That is what lets the whole rule be tested in a
/// plain function with no event loop, no application and no fake clock.  The
/// application owns the clock and passes it in.
#[derive(Debug, Clone)]
pub struct ClickTracker {
    /// Seconds.  Zero disables double-click detection altogether.
    pub timeout: f64,
    location: Option<(i32, i32, MouseButton)>,
    when: f64,
    count: u32,
}

impl Default for ClickTracker {
    fn default() -> ClickTracker {
        ClickTracker::new(DOUBLE_CLICK_TIMEOUT)
    }
}

impl ClickTracker {
    pub fn new(timeout: f64) -> ClickTracker {
        ClickTracker {
            timeout,
            location: None,
            when: 0.0,
            count: 0,
        }
    }

    /// How many clicks `event` completes -- 1, 2, 3... -- or 0 for none, at
    /// `now` seconds on whatever clock the caller keeps.
    ///
    /// **The run counts upward and never restarts inside itself**, so a
    /// triple click reports 3 and a fourth press 4.  Only a count of exactly
    /// two raises anything, which is how a fast triple click cannot fire a
    /// second double-click: restarting at 1 after each pair would have
    /// entered the same directory twice.
    ///
    /// A wheel detent arrives as a press and is not one -- two notches at one
    /// cell inside the window is the *normal* way to use a wheel.  It ends
    /// the run as well as being excluded from it, because the content under
    /// the pointer has just moved and the cell no longer denotes what it did.
    pub fn press(&mut self, event: &MouseClickEvent, now: f64) -> u32 {
        if event.action != MouseAction::Press || event.button == MouseButton::None {
            return 0;
        }
        if event.is_wheel() {
            self.reset();
            return 0;
        }
        let location = Some((event.x, event.y, event.button));
        if self.timeout > 0.0 && location == self.location && now - self.when <= self.timeout {
            self.count += 1;
        } else {
            self.count = 1;
        }
        self.location = location;
        self.when = now;
        self.count
    }

    /// Forget the run: the cell no longer denotes what it did.
    ///
    /// Called whenever navkit knows that much -- a wheel scrolled the content
    /// out from under the pointer, a resize moved the layout, a modal opened
    /// or closed over it.
    pub fn reset(&mut self) {
        self.location = None;
        self.count = 0;
    }
}

/// Something to run on the event loop, with the application's context.
type Call = Box<dyn FnOnce(&mut AppContext) + Send>;

/// What reaches the event loop's queue.
enum Message {
    Event(Event),
    /// Run a closure on the loop, as part of the current batch.
    Call(Call),
    /// The tty went away: there is nothing left to do.
    InputClosed,
    /// One period of a [`crate::timers::Repeat`] elapsed.  Never offered to
    /// `on_event`: it is how a timer gets into a batch, not something the
    /// terminal said.
    Tick(u64),
    /// No desktop tool could read the clipboard: ask the terminal (the
    /// primary selection if true).
    QueryClipboard(bool),
    /// Bytes read raw while the terminal is lent out
    /// ([`Tree::release_terminal`]).
    Raw(Vec<u8>),
}

/// What the loop and the input thread share about a terminal loan: whether
/// the thread reads raw, and how many raw reads it sent and the loop has
/// handled -- it waits for the loop before reading again, so the read after
/// the key that ends the loan is decoded, not lent.
#[derive(Default)]
struct RawInput {
    is_on: AtomicBool,
    sent: AtomicU64,
    handled: AtomicU64,
}

/// Wakes the event loop from outside it -- another task or thread -- so it
/// repaints or notices that something changed.
#[derive(Clone)]
pub struct Waker(UnboundedSender<Message>);

impl Waker {
    pub fn wake(&self) {
        let _ = self.0.send(Message::Event(Event::Wake));
    }

    /// Queue `event` as if the terminal had reported it.
    ///
    /// The event joins the current batch, so it is dispatched before the
    /// next frame rather than after it.
    pub fn post(&self, event: Event) {
        let _ = self.0.send(Message::Event(event));
    }

    /// Run `call` on the event loop with the application's context, as part
    /// of the current batch.
    pub fn call(&self, call: impl FnOnce(&mut AppContext) + Send + 'static) {
        let _ = self.0.send(Message::Call(Box::new(call)));
    }

    /// Run `ask` on the event loop, as [`Waker::call`] does, and hand its
    /// answer back: what a spawned task does to read or change the tree and
    /// learn the outcome.  None when the loop never ran it -- the
    /// application stopped first.  Python's tasks run on the loop and touch
    /// the application directly; a Rust task holds no tree, so it asks.
    pub async fn ask<R: Send + 'static>(
        &self,
        ask: impl FnOnce(&mut AppContext) -> R + Send + 'static,
    ) -> Option<R> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.call(move |context| {
            let _ = sender.send(ask(context));
        });
        receiver.await.ok()
    }

    /// Queue one tick of the repeat `key`.
    pub(crate) fn tick(&self, key: u64) {
        let _ = self.0.send(Message::Tick(key));
    }

    /// Report that the input went away, as the tty does when it closes: the
    /// application exits.
    pub fn close_input(&self) {
        let _ = self.0.send(Message::InputClosed);
    }
}

/// What the hooks get to work with: the widget tree and the loop's controls.
pub struct AppContext {
    pub tree: Tree,
    running: bool,
    is_tty: bool,
    size: (i32, i32),
    sender: UnboundedSender<Message>,
}

impl AppContext {
    /// True between the first frame and [`AppContext::exit`].
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Whether the terminal is a real one, with somebody looking at it --
    /// Python's `self.terminal.is_tty`, for a hook, which reaches only the
    /// context.  Known from the start of the run.
    pub fn is_tty(&self) -> bool {
        self.is_tty
    }

    /// The screen's `(width, height)`.
    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    /// Make `root` the widget filling the screen, laid out to its size and
    /// then mounted -- after the layout, because a mount handler is owed a
    /// settled geometry.
    pub fn set_root(&mut self, root: Option<WidgetId>) {
        self.tree.replace_root(root, Some(self.size));
    }

    /// Ask the event loop to stop after the current batch of events.
    pub fn exit(&mut self) {
        self.running = false;
    }

    /// Request a repaint.  Cheap and safe to call many times per frame.
    pub fn invalidate(&mut self) {
        self.tree.invalidate();
    }

    /// A handle that wakes the loop from another task or thread.
    pub fn waker(&self) -> Waker {
        Waker(self.sender.clone())
    }

    /// Run `work` beside the event loop, so that it may wait for input; see
    /// [`crate::tasks`] and [`Tree::spawn`], which this is.
    pub fn spawn<F>(&mut self, work: F) -> Result<tokio::task::JoinHandle<F::Output>, SpawnError>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        self.tree.spawn(work)
    }
}

/// An application's hooks: they see every event before the widgets do.
///
/// Every one is `async`, as Python's `async def on_*` are: the loop awaits
/// it, so a hook may await without blocking the loop's other work.  It still
/// cannot cause a repaint mid-batch -- frames are painted only between
/// batches.  `on_start` and `on_stop` are asynchronous too, because
/// [`Application::run_async`] can await them; the rule Python states is that
/// a hook that cannot be awaited where it is called does not get an `on_*`
/// name, which is why the widget lifecycle is [`crate::Widget::mounted`].
///
/// Native `async fn`s: an application has one implementation, never a trait
/// object, so no boxing is needed here as it is for [`crate::Widget`].
#[allow(unused_variables, async_fn_in_trait)]
pub trait Hooks {
    /// Called once the terminal is ready, before the first frame.
    async fn on_start(&mut self, context: &mut AppContext) {}

    /// Called after the loop ends, before the terminal is restored.
    async fn on_stop(&mut self, context: &mut AppContext) {}

    /// Handle any event.  Return true to stop it reaching the widgets.
    async fn on_event(&mut self, context: &mut AppContext, event: &Event) -> bool {
        false
    }

    async fn on_key(&mut self, context: &mut AppContext, event: &KeyEvent) -> bool {
        false
    }

    async fn on_mouse_click(&mut self, context: &mut AppContext, event: &MouseClickEvent) -> bool {
        false
    }

    /// A double-click navkit synthesised, offered here before the widgets,
    /// as [`Hooks::on_mouse_click`] is offered the press that completed it.
    /// Return true to keep it from them.  Python looks the application's
    /// hook up under the event's handler name and finds none unless the
    /// subclass defines one; this default declines the same way.
    async fn on_double_click(
        &mut self,
        context: &mut AppContext,
        event: &DoubleClickEvent,
    ) -> bool {
        false
    }

    async fn on_resize(&mut self, context: &mut AppContext, event: &ResizeEvent) {}

    /// A paste, before the focused widget is offered it; true keeps it.
    async fn on_paste(&mut self, context: &mut AppContext, event: &PasteEvent) -> bool {
        false
    }

    /// Handle a [`CustomEvent`]: one posted as [`Event::Custom`], after
    /// [`Hooks::on_event`] has declined it, or a widget's event that no
    /// widget claimed -- see [`crate::Tree::emit`] -- which `on_event` is not
    /// offered, since it has already passed every widget that could have.
    /// Return true to claim it; one nobody claims is dropped quietly.
    async fn on_custom_event(&mut self, context: &mut AppContext, event: &dyn CustomEvent) -> bool {
        false
    }

    /// The application's key table: keys bound before any widget sees them.
    /// Consulted where [`Hooks::on_key`] runs, before it, and so keeps its
    /// keys from the whole tree; stood aside from while a modal is up,
    /// because a modal means *nothing outside me* and this table is outside
    /// it.  Python's `keys` class attribute: associated rather than a method,
    /// since the tree reads it without the hooks (see [`crate::commands`]).
    fn keys() -> Vec<(&'static str, Binding)>
    where
        Self: Sized,
    {
        Vec::new()
    }

    /// The commands [`Hooks::on_custom_event`] runs; see
    /// [`crate::Widget::handles`].
    fn handles() -> Vec<EventType>
    where
        Self: Sized,
    {
        Vec::new()
    }

    /// Whether the application will run `command` now; see
    /// [`crate::Widget::enables`].  Given the tree, which is all a widget
    /// asking it has.
    fn enables(tree: &Tree, command: &dyn Command) -> bool
    where
        Self: Sized,
    {
        true
    }

    /// Whether a toggle the application runs is on now; see
    /// [`crate::Widget::checks`].
    fn checks(tree: &Tree, command: &dyn Command) -> Option<bool>
    where
        Self: Sized,
    {
        None
    }
}

/// What `H` registers on its tree; panics on a key table that cannot mean
/// anything, as Python's class creation raises.
fn application_commands<H: Hooks>() -> ApplicationCommands {
    let mut keys = KeyTable::new();
    let mut seen = std::collections::BTreeMap::new();
    for (spec, binding) in H::keys() {
        let normal =
            parse_key(spec).unwrap_or_else(|error| panic!("the application's keys: {error}"));
        if let Some(first) = seen.insert(normal.clone(), spec) {
            panic!("the application's keys bind '{normal}' twice, as '{first}' and '{spec}'");
        }
        keys.insert(normal, binding);
    }
    ApplicationCommands {
        keys,
        handles: H::handles().into_iter().collect(),
        enables: H::enables,
        checks: H::checks,
    }
}

/// Owns the event loop, the terminal and the widget tree.
pub struct Application<H: Hooks> {
    pub hooks: H,
    pub context: AppContext,
    pub terminal: Box<dyn TerminalDevice>,
    pub title: Option<String>,
    /// An explicit background; see [`Application::background`].
    background: Option<Style>,
    receiver: UnboundedReceiver<Message>,
    back: ScreenBuffer,
    front: Option<ScreenBuffer>,
    min_frame_interval: Duration,
    last_frame: Option<Instant>,
    /// What the last frame left the terminal's cursor doing, so a frame that
    /// changes nothing about it emits nothing about it either.
    cursor_shown: Option<(i32, i32, String)>,
    /// Turns two presses and a clock into a double-click.
    clicks: ClickTracker,
    /// [`Tree::modal_changes`] when the last press was counted.
    modal_changes: u64,
    /// What the click clock counts from.
    started: Instant,
    /// The private clipboard and primary selection, indexed by `primary`.
    /// Kept whichever way [`Tree::system_clipboard`] is, so turning it off
    /// still has the last copy to paste.
    private_clipboard: [String; 2],
    /// Whether the input decoder reads 0x08 as Ctrl+H: the terminal said its
    /// Backspace is 0x7F.  Set by [`Application::run_async`].
    ctrl_h: bool,
    /// Who the terminal is lent to ([`Tree::release_terminal`]), or `None`.
    borrower: Option<TerminalBorrower>,
    raw_input: Arc<RawInput>,
}

impl<H: Hooks> Application<H> {
    /// Whether the input decoder reads 0x08 as Ctrl+H, as the terminal's
    /// erase byte decided when the application started (Python's
    /// `_parser.ctrl_h`).
    pub fn ctrl_h(&self) -> bool {
        self.ctrl_h
    }

    pub fn new(hooks: H) -> Application<H> {
        let (sender, receiver) = unbounded_channel();
        let terminal = Terminal::new(true);
        let (width, height) = terminal.size();
        // What the terminal's font can draw is the tree's to know, so a
        // widget can read it without reaching for the application.
        let mut tree = Tree::new();
        tree.set_glyphs(terminal.info().glyphs);
        tree.set_application_commands(application_commands::<H>());
        Application {
            hooks,
            context: AppContext {
                tree,
                running: false,
                is_tty: false,
                size: (width, height),
                sender,
            },
            terminal: Box::new(terminal),
            title: None,
            background: None,
            receiver,
            back: ScreenBuffer::new(width, height, DEFAULT_STYLE),
            front: None,
            min_frame_interval: Duration::from_secs_f64(1.0 / 60.0),
            last_frame: None,
            cursor_shown: None,
            clicks: ClickTracker::default(),
            modal_changes: 0,
            started: Instant::now(),
            private_clipboard: Default::default(),
            ctrl_h: false,
            borrower: None,
            raw_input: Arc::default(),
        }
    }

    /// How long, in seconds, after a press a second one at the same cell is a
    /// double-click; zero turns double-clicks off.  Default
    /// [`DOUBLE_CLICK_TIMEOUT`].
    pub fn with_double_click(mut self, timeout: f64) -> Self {
        self.clicks = ClickTracker::new(timeout);
        self
    }

    /// Paint what lies beneath the top modal faint while it is open.  Off by
    /// default and experimental; see [`Tree::set_dim_modal`].
    pub fn with_dim_modal(mut self, dim: bool) -> Self {
        self.context.tree.set_dim_modal(dim);
        self
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Paint `background` where no widget painted, whatever the root's
    /// style says.
    pub fn with_background(mut self, background: Style) -> Self {
        self.background = Some(background);
        self
    }

    /// Replace the explicit background, or with `None` go back to the root's.
    pub fn set_background(&mut self, background: Option<Style>) {
        self.background = background;
        self.context.tree.invalidate();
    }

    /// What a cell looks like where no widget painted.
    ///
    /// **Derived from the root widget's resolved style**, not stated twice:
    /// the sheet already says what the desktop looks like, and an
    /// application that also took the colour as an argument was reading the
    /// same variables by a second route, from before any widget existed to
    /// ask.  Asking the root at paint time is later, and later is when the
    /// answer exists.  [`Application::with_background`] still overrides it,
    /// for a root that paints only part of itself, or for no root at all.
    pub fn background(&self) -> Style {
        self.background.unwrap_or_else(|| {
            self.context.tree.root().map_or(DEFAULT_STYLE, |root| {
                self.context.tree.geometry(root).style.get()
            })
        })
    }

    /// The sheet every widget in the tree resolves against.  Replace it later
    /// with `context.tree.set_stylesheet` -- loading a theme -- and the whole
    /// tree restyles.
    pub fn with_stylesheet(self, sheet: Stylesheet) -> Self {
        self.context.tree.set_stylesheet(sheet);
        self
    }

    /// At most `max_fps` frames a second; 0 means no limit.
    pub fn with_max_fps(mut self, max_fps: u32) -> Self {
        self.min_frame_interval = if max_fps > 0 {
            Duration::from_secs_f64(1.0 / f64::from(max_fps))
        } else {
            Duration::ZERO
        };
        self
    }

    /// Use the real tty, with mouse reporting on or off.
    pub fn with_mouse(self, mouse: bool) -> Self {
        self.with_terminal(Terminal::new(mouse))
    }

    /// Use the real tty, stating the preferences for it: mouse reporting,
    /// what a palette index means, and whether to rewrite the terminal's own
    /// colour registers while running.  A caller handing in its own terminal
    /// with [`Application::with_terminal`] has already stated them.
    pub fn with_terminal_preferences(
        self,
        mouse: bool,
        palette: Option<Palette>,
        reprogram_palette: bool,
    ) -> Self {
        self.with_terminal(
            Terminal::detected(mouse, palette).reprogramming_palette(reprogram_palette),
        )
    }

    /// Draw on `terminal` instead of the real tty -- what tests do.
    pub fn with_terminal(mut self, terminal: impl TerminalDevice + 'static) -> Self {
        self.context.size = terminal.size();
        self.context.tree.set_glyphs(terminal.info().glyphs);
        self.terminal = Box::new(terminal);
        // Laid out again to the new size, but not remounted: it is the same
        // root in the same tree, and its mount handlers have already run.
        if let Some(root) = self.context.tree.root() {
            let (width, height) = self.context.size;
            self.context.tree.layout(root, width, height);
        }
        self
    }

    /// Make `root` the widget filling the screen.
    pub fn set_root(&mut self, root: Option<WidgetId>) {
        self.context.set_root(root);
    }

    /// True between the first frame and [`AppContext::exit`].
    pub fn is_running(&self) -> bool {
        self.context.running
    }

    /// Queue `event` as if it had arrived from the terminal.
    pub fn post_event(&self, event: Event) {
        self.context.waker().post(event);
    }

    /// A handle that wakes the loop, posts events or runs closures on it.
    pub fn waker(&self) -> Waker {
        self.context.waker()
    }

    // -- the clipboard ------------------------------------------------------

    /// Put `text` on the clipboard, or on the primary selection.
    ///
    /// Both ways at once ([`crate::clipboard`]): OSC 52 to the terminal,
    /// which reaches a clipboard over ssh, and the desktop's own tool beside
    /// it, which reaches one whatever the terminal thinks of OSC 52.  The
    /// tool runs on a thread of its own and is not waited for.  A widget
    /// asks with [`Tree::copy_to_clipboard`].  With
    /// [`Tree::system_clipboard`] off the text is only kept, in a clipboard
    /// private to the application.
    pub fn copy_to_clipboard(&mut self, text: &str, primary: bool) {
        if text.is_empty() {
            return;
        }
        self.private_clipboard[usize::from(primary)] = text.to_string();
        if !self.context.tree.system_clipboard().get_untracked() {
            return;
        }
        self.terminal.set_clipboard(text, primary);
        if self.context.running && self.terminal.is_tty() {
            let text = text.to_string();
            std::thread::spawn(move || clipboard::copy(&text, primary));
        }
    }

    /// Ask for the clipboard; what it holds arrives as a paste.
    ///
    /// So a paste the user asked for -- Ctrl+V, a middle click -- and one
    /// the terminal made on its own take the one path.  The desktop's tool is
    /// asked first, since it answers without a prompt; the terminal only if
    /// there is none, and a terminal that refuses sends nothing.  Nothing
    /// while no loop runs to hear the answer.  A widget asks with
    /// [`Tree::request_clipboard`].  With [`Tree::system_clipboard`] off the
    /// private clipboard's text comes back as the paste.
    pub fn request_clipboard(&mut self, primary: bool) {
        if !self.context.running {
            return;
        }
        if !self.context.tree.system_clipboard().get_untracked() {
            // A paste the terminal makes itself (its own Ctrl+Shift+V) is
            // still the desktop's: that never asks the application.
            let text = self.private_clipboard[usize::from(primary)].clone();
            if !text.is_empty() {
                let _ = self
                    .context
                    .sender
                    .send(Message::Event(Event::Paste(PasteEvent { text })));
            }
            return;
        }
        if !self.terminal.is_tty() {
            self.terminal.query_clipboard(primary);
            return;
        }
        let sender = self.context.sender.clone();
        std::thread::spawn(move || {
            let message = match clipboard::paste(primary) {
                None => Message::QueryClipboard(primary),
                Some(text) if text.is_empty() => return,
                Some(text) => Message::Event(Event::Paste(PasteEvent { text })),
            };
            let _ = sender.send(message);
        });
    }

    /// Carry out what widgets asked of the real terminal during the
    /// dispatch, in order: lend it, take it back, write to it.
    fn carry_out_terminal(&mut self) {
        for request in self.context.tree.take_terminal_requests() {
            match request {
                TerminalRequest::Release(borrower) => {
                    self.borrower = Some(borrower);
                    self.terminal.suspend();
                    self.cursor_shown = None;
                    self.raw_input.is_on.store(true, Ordering::Relaxed);
                }
                TerminalRequest::Reclaim => {
                    if self.borrower.take().is_none() {
                        continue;
                    }
                    self.raw_input.is_on.store(false, Ordering::Relaxed);
                    self.terminal.resume();
                    self.front = None;
                    self.cursor_shown = None;
                    self.context.tree.invalidate();
                }
                TerminalRequest::Write(data) => self.terminal.write_bytes(&data),
            }
        }
    }

    /// Hand `data`, read while the terminal is lent out, to its borrower.
    /// What the borrower hands back -- typed after the key that ended the
    /// loan, in the same read -- is dropped: crossterm decodes the tty
    /// itself and cannot be fed bytes (a known difference; Python feeds them
    /// to its parser).
    fn lend(&mut self, data: &[u8]) {
        if let Some(borrower) = self.borrower.as_mut() {
            let _ = borrower(&mut self.context.tree, data);
        }
    }

    /// Carry out what widgets asked of the clipboard during the dispatch.
    fn carry_out_clipboard(&mut self) {
        for request in self.context.tree.take_clipboard_requests() {
            match request {
                ClipboardRequest::Copy { text, primary } => self.copy_to_clipboard(&text, primary),
                ClipboardRequest::Paste { primary } => self.request_clipboard(primary),
            }
        }
    }

    /// Handle `event` now, as the loop does with one it received -- the
    /// dispatch, then whatever was emitted and left unclaimed -- without
    /// running the loop.  Python's tests call the private `_handle` for this;
    /// a test that wants the routing without the loop's timing awaits it.
    #[cfg(feature = "testing")]
    pub async fn handle_now(&mut self, event: Event) {
        self.receive(Some(Message::Event(event))).await;
    }

    // -- lifecycle ----------------------------------------------------------

    /// Run the application until it exits.
    pub fn run(&mut self) -> io::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(self.run_async())
    }

    /// Run the application on the current tokio runtime.
    ///
    /// A panic in a hook or a widget stops the application: the terminal is
    /// restored and the panic carries on.
    pub async fn run_async(&mut self) -> io::Result<()> {
        self.context.running = true;
        self.context.is_tty = self.terminal.is_tty();
        self.context.tree.set_tty(self.context.is_tty);
        self.terminal.start();
        // A Backspace that is 0x7F leaves 0x08 to mean Ctrl+H.
        self.ctrl_h = self.terminal.erase() == Some(0x7F);
        if let Some(title) = self.title.clone() {
            self.terminal.set_title(&title);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let input = self.terminal.is_tty().then(|| {
            spawn_input_thread(
                self.context.sender.clone(),
                stop.clone(),
                self.ctrl_h,
                self.raw_input.clone(),
            )
        });

        // An effect queued from outside a dispatch -- a timer callback, or a
        // write to something that is not a widget -- has to be able to nudge
        // a loop that is parked on the event queue.
        let waker = self.context.waker();
        set_wake(Some(Rc::new(move || waker.wake())));
        // What `spawn` starts runs in here, on this thread, beside the loop.
        let tasks = LocalSet::new();
        let waker = self.context.waker();
        self.context.tree.tasks().start(waker);
        let outcome = tasks
            .run_until(CatchUnwind(Box::pin(async {
                // Armed in here: a repeat counts in a task beside the loop.
                let waker = self.context.waker();
                self.context.tree.repeats().start(waker);
                let (width, height) = self.terminal.size();
                self.resize(width, height);
                self.hooks.on_start(&mut self.context).await;
                self.deliver_unclaimed().await;
                self.carry_out_clipboard();
                self.carry_out_terminal();
                if self.context.tree.take_exit_request() {
                    self.context.exit();
                }
                self.main_loop().await
            })))
            .await;

        self.context.running = false;
        set_wake(None);
        // Whatever `spawn` started and is still waiting: cancelled, and
        // dropped with its set, so a dialog left open at exit tears itself
        // down -- its guards run -- before `on_stop`.
        self.context.tree.tasks().stop();
        self.context.tree.repeats().stop();
        drop(tasks);
        stop.store(true, Ordering::Relaxed);
        if let Some(input) = input {
            let _ = input.join();
        }
        let _ = CatchUnwind(Box::pin(self.hooks.on_stop(&mut self.context))).await;
        self.terminal.stop();
        match outcome {
            Ok(result) => result,
            Err(panic) => resume_unwind(panic),
        }
    }

    // -- painting -----------------------------------------------------------

    /// Compose a frame and flush the difference to the terminal.
    async fn render(&mut self) {
        if self.borrower.is_some() {
            // Lent out: the frame waits for the loan to end, which repaints.
            return;
        }
        if let Some(last_frame) = self.last_frame {
            tokio::time::sleep_until(last_frame + self.min_frame_interval).await;
        }

        let background = self.background();
        self.back.clear(background, ' ');
        if let Some(root) = self.context.tree.root() {
            self.context.tree.render_tree(root, &mut self.back);
        }

        let info = self.terminal.info();
        let mut output = render_diff(self.front.as_ref(), &self.back, Some(&info));
        let cursor = self.cursor();
        if cursor != self.cursor_shown {
            // Emitted after the diff, always: painting moves the terminal's
            // own cursor as a side effect, so anything placed before it would
            // be left wherever the last cell was written.
            match &cursor {
                Some((x, y, shape)) => output.push_str(&place_cursor(*x, *y, shape)),
                None => output.push_str(HIDE_CURSOR),
            }
            self.cursor_shown = cursor;
        } else if !output.is_empty()
            && let Some((x, y, _)) = cursor
        {
            // Unchanged, but the paint just moved it.  The position alone --
            // it is already visible and already the right shape.
            output.push_str(&move_cursor(x, y));
        }
        if !output.is_empty() {
            self.terminal.write(&output);
            self.terminal.flush();
        }

        match &mut self.front {
            Some(front) => front.copy_from(&self.back),
            None => self.front = Some(self.back.clone()),
        }
        self.context.tree.mark_clean();
        self.last_frame = Some(Instant::now());
    }

    /// Screen position and shape of the terminal's cursor for the next
    /// frame, or `None` for none.
    ///
    /// **Shown exactly where the keys go.**  The widgets asked are the ones
    /// on the focus path -- the same walk [`Tree::dispatch_key`] makes, so the
    /// same modal, the same visibility test and the same answer of "nobody"
    /// when nothing holds the keyboard.  A caret on a widget that could not
    /// receive what is typed into it would be a lie told once per frame.
    ///
    /// **The nearest one with a caret wins**, head first, which is the order
    /// a key is offered in.  A widget holding the keyboard with no caret of
    /// its own -- a list -- declines the printable keys, they walk up, and an
    /// ancestor that types them somewhere is where they are really going.
    pub fn cursor(&self) -> Option<(i32, i32, String)> {
        let tree = &self.context.tree;
        let scope = tree.modal().or(tree.root())?;
        let (widget, (x, y)) = tree
            .focus_path(scope)
            .into_iter()
            .find_map(|widget| Some((widget, tree.cursor_position(widget)?)))?;
        let frame = tree.frame(widget);
        if !(0..frame.width).contains(&x) || !(0..frame.height).contains(&y) {
            return None;
        }
        let (offset_x, offset_y) = tree.offset(widget);
        let (x, y) = (offset_x + frame.x + x, offset_y + frame.y + y);
        if !(0..self.back.width).contains(&x) || !(0..self.back.height).contains(&y) {
            return None;
        }
        let shape = match tree.geometry(widget).property(&CARET) {
            Value::Keyword(shape) => shape,
            _ => "default".to_string(),
        };
        Some((x, y, shape))
    }

    fn resize(&mut self, width: i32, height: i32) {
        self.clicks.reset(); // the layout moved out from under the pointer
        self.context.size = (width, height);
        let background = self.background();
        self.back.resize(width, height, background);
        self.front = None; // sizes differ -- force a full repaint
        if let Some(root) = self.context.tree.root() {
            self.context.tree.layout(root, width, height);
        }
        self.context.tree.invalidate();
    }

    // -- event loop ---------------------------------------------------------

    async fn main_loop(&mut self) -> io::Result<()> {
        let mut terminate = signal(SignalKind::terminate())?;
        let mut hangup = signal(SignalKind::hangup())?;
        flush_effects();
        self.render().await;
        while self.context.running {
            arm_wake();
            tokio::select! {
                message = self.receiver.recv() => self.receive(message).await,
                _ = terminate.recv() => self.context.exit(),
                _ = hangup.recv() => self.context.exit(),
            }
            // Drain whatever else arrived in the meantime: a paste or a mouse
            // drag should cost one frame, not one frame per event.  A handler
            // that awaits lets the loop's other work run -- the input thread
            // and a child's pty keep queueing -- but cannot produce a frame,
            // because `render` is only ever awaited from here.
            while self.context.running {
                let Ok(message) = self.receiver.try_recv() else {
                    break;
                };
                self.receive(Some(message)).await;
            }
            if let Some(panic) = self.context.tree.tasks().take_failure() {
                // A spawned task failed: stop, then let the panic out the way
                // a handler's does, once `run_async` has restored the terminal.
                self.context.exit();
                resume_unwind(panic);
            }
            if self.context.running {
                // Effects assign reactive values, so they belong here rather
                // than inside the render: whatever they change is part of the
                // frame about to be composed.  A failing reaction takes the
                // application down the same way a failing handler does.
                flush_effects();
            }
            if self.context.running && self.context.tree.is_dirty() {
                self.render().await;
            }
        }
        Ok(())
    }

    async fn receive(&mut self, message: Option<Message>) {
        match message {
            Some(Message::Raw(data)) => {
                let outer = DISPATCHING.replace(true);
                self.lend(&data);
                DISPATCHING.set(outer);
                self.raw_input.handled.fetch_add(1, Ordering::Relaxed);
            }
            Some(Message::Event(Event::Key(key))) if self.borrower.is_some() => {
                // Decoded just before the thread turned raw: spelled back
                // into the bytes it came as, near enough, for the borrower.
                let outer = DISPATCHING.replace(true);
                self.lend(&crate::terminal::encode_key(&key));
                DISPATCHING.set(outer);
            }
            Some(Message::Event(event)) => {
                let outer = DISPATCHING.replace(true);
                self.handle(event).await;
                DISPATCHING.set(outer);
            }
            Some(Message::Call(call)) => call(&mut self.context),
            Some(Message::Tick(key)) => {
                // Run as a handler: inside a dispatch, and a panic stops the
                // application.  A cancelled repeat is skipped here as well as
                // at the timer, because its tick may already have been queued
                // when its owner let go of it.
                if let Some(callback) = self.context.tree.repeats().callback(key) {
                    let outer = DISPATCHING.replace(true);
                    callback(&mut self.context.tree).await;
                    DISPATCHING.set(outer);
                }
            }
            Some(Message::QueryClipboard(primary)) => self.terminal.query_clipboard(primary),
            Some(Message::InputClosed) | None => self.context.exit(),
        }
        self.deliver_unclaimed().await;
        self.carry_out_clipboard();
        self.carry_out_terminal();
        if self.context.tree.take_exit_request() {
            self.context.exit();
        }
    }

    /// Handle one event.  Boxed, because a press that completes a
    /// double-click handles the double-click it raised, inline.
    fn handle(&mut self, event: Event) -> Pin<Box<dyn Future<Output = ()> + '_>> {
        Box::pin(self.handle_event(event))
    }

    async fn handle_event(&mut self, event: Event) {
        if let Event::MouseClick(mouse) = &event
            && is_plain_motion(mouse)
        {
            // The pointer moving with no button held.  A fact the tree keeps
            // rather than an event anybody is offered: mode 1003 reports one
            // per cell crossed, every existing `on_mouse_click` was written
            // for presses, releases and drags, and all a motion can mean on
            // its own is "the pointer is here now".
            hover(&self.context.tree, mouse);
            return;
        }
        match &event {
            Event::Wake => return,
            Event::Resize(resize) => self.resize(resize.width, resize.height),
            Event::Modifiers(held) => {
                // A fact about the keyboard rather than something to act on,
                // kept the way the pointer's position is: nothing is offered
                // it.
                self.context.tree.set_modifiers(held.modifiers);
                return;
            }
            _ => {}
        }
        let (hooks, context) = (&mut self.hooks, &mut self.context);
        if hooks.on_event(context, &event).await {
            return;
        }
        match &event {
            Event::Key(key) => {
                if context.tree.chord_key(key).await {
                    return;
                }
                // Dispatching on the modal rather than the root is the whole
                // of keyboard exclusivity: the walk runs from the focused
                // widget up to whatever it was called on, so it neither
                // starts outside the modal nor bubbles past it.
                let target = context.tree.modal().or(context.tree.root());
                if context.tree.modal().is_none()
                    && let Some(binding) = context.tree.application_keys().get(&key.name()).cloned()
                    && context.tree.run_command(&binding).await
                {
                    return;
                }
                if !hooks.on_key(context, key).await
                    && let Some(target) = target
                {
                    context.tree.dispatch_key(target, key).await;
                }
            }
            Event::MouseClick(mouse) => {
                // Counted from the press itself, before it is delivered and
                // whatever claims it: whether a widget consumed a press says
                // nothing about whether the user clicked twice.  A
                // double-click is a conclusion *about* presses, a variant of
                // its own, and never counted as one, which bounds the
                // recursion below at one level.
                let modal_changes = context.tree.modal_changes();
                if modal_changes != self.modal_changes {
                    // Something else is under the pointer now.
                    self.modal_changes = modal_changes;
                    self.clicks.reset();
                }
                let now = self.started.elapsed().as_secs_f64();
                let clicks = self.clicks.press(mouse, now);
                // A press says where the pointer is as well, which keeps the
                // hover right on a terminal that never reports plain motion.
                if mouse.action == MouseAction::Press {
                    hover(&context.tree, mouse);
                }
                if !hooks.on_mouse_click(context, mouse).await {
                    dispatch_mouse(&mut context.tree, mouse).await;
                }
                if clicks == 2 {
                    // Inline rather than posted, so cause and effect stay
                    // adjacent: the press's own release is usually already
                    // in the queue from the same read, and queueing would
                    // deliver it in between.  Through `handle` so
                    // `on_event` sees it.
                    self.handle(Event::DoubleClick(DoubleClickEvent::of(mouse)))
                        .await;
                }
            }
            Event::DoubleClick(double) => {
                if !hooks.on_double_click(context, double).await {
                    dispatch_mouse(&mut context.tree, double).await;
                }
            }
            Event::Resize(resize) => hooks.on_resize(context, resize).await,
            Event::Paste(paste) => {
                // The application first, as with a key, and then where the
                // keyboard is -- the modal's focused line, under a dialog.
                if !hooks.on_paste(context, paste).await
                    && let Some(target) = context.tree.modal().or(context.tree.root())
                {
                    context.tree.dispatch_paste(target, paste).await;
                }
            }
            Event::Modifiers(_) => {}
            Event::KeyRelease(release) => {
                context.tree.dispatch_key_release(release).await;
            }
            Event::Custom(posted) => {
                hooks.on_custom_event(context, &*posted.0).await;
            }
            Event::Wake => {}
        }
    }

    /// Emit what widgets queued with `Tree::emit_soon`, then offer the
    /// application what the tree's widgets left unclaimed, in the order it
    /// was emitted -- including whatever the hook itself emits meanwhile.
    async fn deliver_unclaimed(&mut self) {
        loop {
            // What a widget asked to emit once the dispatch was over
            // (`Tree::emit_soon`) goes first: it may end unclaimed too.
            let emitted = self.context.tree.emit_queued().await;
            let unclaimed = self.context.tree.take_unclaimed();
            if unclaimed.is_empty() {
                if emitted {
                    continue;
                }
                return;
            }
            for event in unclaimed {
                self.hooks.on_custom_event(&mut self.context, &*event).await;
            }
        }
    }
}

/// A report of the pointer moving with no button held -- mode 1003's.
fn is_plain_motion(event: &MouseClickEvent) -> bool {
    event.action == MouseAction::Move && event.button == MouseButton::None
}

/// Move [`Tree::hovered`] to whatever is under `event`'s position.
///
/// Confined to the modal the way delivery is: outside it nothing is hovered,
/// because nothing out there is reachable.  Left alone while the mouse is
/// captured: a drag is not the pointer wandering.
fn hover(tree: &Tree, event: &MouseClickEvent) {
    if tree.mouse_capture().is_some() {
        return;
    }
    if let Some(modal) = tree.modal() {
        let (offset_x, offset_y) = tree.offset(modal);
        tree.set_hovered(tree.widget_at(modal, event.x - offset_x, event.y - offset_y));
    } else if let Some(root) = tree.root() {
        tree.set_hovered(tree.widget_at(root, event.x, event.y));
    }
}

/// Route a mouse action into the tree, or into the modal alone.
///
/// The mouse is where modality costs something, because it routes by
/// position rather than by focus: every widget under the pointer is on the
/// path, whether or not it is supposed to be reachable.  So the event is
/// moved into the modal's parent's frame and offered there, and one that
/// lands outside the modal reaches nothing at all -- not the widgets
/// underneath, and not the modal either, whose coordinates it is not in.
///
/// Dismissing on an outside click is a *policy*, and belongs to whatever
/// widget wants it: a press that misses the modal is offered to the modal
/// itself as a [`ClickOutsideEvent`], and what it does then is its own
/// business.
async fn dispatch_mouse<P: PointerEvent>(tree: &mut Tree, event: &P) {
    // A drag in progress goes to whatever is dragging, wherever the pointer
    // is: see `Tree::capture_mouse`.
    if tree.dispatch_captured(event).await {
        return;
    }
    let Some(modal) = tree.modal() else {
        if let Some(root) = tree.root() {
            tree.dispatch_mouse(root, event).await;
        }
        return;
    };
    let (offset_x, offset_y) = tree.offset(modal);
    let local = event.translated(-offset_x, -offset_y);
    let press = local.mouse();
    if tree.frame(modal).contains(press.x, press.y) {
        tree.dispatch_mouse(modal, &local).await;
    } else if (event as &dyn std::any::Any).is::<MouseClickEvent>()
        && press.action == MouseAction::Press
        && !press.is_wheel()
    {
        // Dismissing on an outside click is the modal's policy: offer it
        // the press, in its own coordinates, and let it decide.
        let frame = tree.frame(modal);
        let outside = ClickOutsideEvent::of(press).translated(-frame.x, -frame.y);
        tree.deliver(modal, &outside).await;
    }
}

/// Read the tty on a thread of its own -- crossterm's reader blocks -- and
/// forward what it decodes to the event loop.  The thread stops when `stop`
/// is set or the tty goes away, which it reports as [`Message::InputClosed`].
/// While the terminal is lent out (`raw`), it reads bytes instead and sends
/// them undecoded.
fn spawn_input_thread(
    sender: UnboundedSender<Message>,
    stop: Arc<AtomicBool>,
    ctrl_h: bool,
    raw: Arc<RawInput>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut keyboard = KeyboardState::default();
        keyboard.ctrl_h = ctrl_h;
        let mut tty: Option<i32> = None;
        while !stop.load(Ordering::Relaxed) {
            if raw.is_on.load(Ordering::Relaxed) {
                let fd = *tty.get_or_insert_with(tty_fd);
                match read_raw(fd) {
                    Ok(None) => {}
                    Ok(Some(data)) => {
                        let sent = raw.sent.fetch_add(1, Ordering::Relaxed) + 1;
                        if sender.send(Message::Raw(data)).is_err() {
                            return;
                        }
                        // Until the loop has handled it: it may end the loan.
                        while raw.handled.load(Ordering::Relaxed) < sent
                            && !stop.load(Ordering::Relaxed)
                        {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                    Err(_) => {
                        let _ = sender.send(Message::InputClosed);
                        return;
                    }
                }
                continue;
            }
            let event = match crossterm::event::poll(INPUT_POLL_INTERVAL) {
                Ok(false) => {
                    // The head of a clipboard answer that nothing finished
                    // was Alt+] and the keys after it.
                    if keyboard
                        .pending_since()
                        .is_some_and(|since| since.elapsed() >= CLIPBOARD_HEAD_WAIT)
                    {
                        for event in keyboard.flush() {
                            if sender.send(Message::Event(event)).is_err() {
                                return;
                            }
                        }
                    }
                    continue;
                }
                Ok(true) => crossterm::event::read(),
                Err(error) => Err(error),
            };
            let message = match event {
                Ok(event) => {
                    let mut events = keyboard.translate(event);
                    match events.pop() {
                        Some(last) => {
                            for event in events {
                                if sender.send(Message::Event(event)).is_err() {
                                    return;
                                }
                            }
                            Message::Event(last)
                        }
                        None => continue,
                    }
                }
                Err(_) => Message::InputClosed,
            };
            let closed = matches!(message, Message::InputClosed);
            if sender.send(message).is_err() || closed {
                return;
            }
        }
    })
}

/// The tty crossterm reads: standard input if it is one, else `/dev/tty`.
fn tty_fd() -> i32 {
    // SAFETY: `isatty` and `open` take a descriptor and a C string we own.
    unsafe {
        if libc::isatty(libc::STDIN_FILENO) == 1 {
            libc::STDIN_FILENO
        } else {
            libc::open(c"/dev/tty".as_ptr(), libc::O_RDONLY)
        }
    }
}

/// What `fd` has to read within [`INPUT_POLL_INTERVAL`], raw: `None` if
/// nothing came, an error once it is closed.
fn read_raw(fd: i32) -> io::Result<Option<Vec<u8>>> {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let timeout = i32::try_from(INPUT_POLL_INTERVAL.as_millis()).unwrap_or(i32::MAX);
    // SAFETY: one `pollfd` of ours, and a buffer of ours as long as we say.
    unsafe {
        match libc::poll(&mut poll, 1, timeout) {
            0 => return Ok(None),
            -1 => {
                let error = io::Error::last_os_error();
                return if error.kind() == io::ErrorKind::Interrupted {
                    Ok(None)
                } else {
                    Err(error)
                };
            }
            _ => {}
        }
        let mut buffer = [0u8; 4096];
        let count = libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len());
        match count {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            -1 => {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
            count => Ok(Some(buffer[..count as usize].to_vec())),
        }
    }
}
