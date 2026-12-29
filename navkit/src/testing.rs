//! Shared test helpers (feature `testing`).
//!
//! The application takes over a real tty, which a test cannot provide, so
//! tests run it against [`FakeTerminal`] and drive it with [`run_app`].

use std::cell::Cell;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::application::{AppContext, Application, Hooks};
use crate::capabilities::{FULL, TerminalInfo};
use crate::events::{DoubleClickEvent, Event, KeyEvent, MouseClickEvent};
use crate::screen::Surface;
use crate::terminal::TerminalDevice;
use crate::widget::{Frame, Handled, Tree, Widget, WidgetId, handled};

/// What a [`FakeTerminal`] recorded.
#[derive(Debug)]
pub struct FakeState {
    pub size: (i32, i32),
    /// What the fake claims to support.  Full capability by default, so a
    /// test asserting on painted escapes sees what the styles say and not
    /// what the environment running the suite allows; set a smaller one to
    /// assert on the downgrade.
    pub info: TerminalInfo,
    /// One entry per flush, so its length is the number of repaints that
    /// produced output.
    pub frames: Vec<String>,
    pub started: bool,
    pub stopped: bool,
    pub title: Option<String>,
    /// What was copied, as `(text, primary)`, and which reads were asked for.
    pub clipboard: Vec<(String, bool)>,
    pub clipboard_queries: Vec<bool>,
    /// What [`TerminalDevice::erase`] answers.
    pub erase: Option<u8>,
    /// Between suspend and resume, and what was written raw meanwhile.
    pub suspended: bool,
    pub relayed: Vec<Vec<u8>>,
    pending: String,
}

impl Default for FakeState {
    fn default() -> FakeState {
        FakeState {
            size: (40, 10),
            info: FULL,
            frames: Vec::new(),
            started: false,
            stopped: false,
            title: None,
            clipboard: Vec::new(),
            clipboard_queries: Vec::new(),
            erase: None,
            suspended: false,
            relayed: Vec::new(),
            pending: String::new(),
        }
    }
}

impl FakeState {
    /// Everything painted so far, as one string.
    pub fn painted(&self) -> String {
        self.frames.concat()
    }
}

/// A terminal that records what would have been written.  Clones share one
/// record, so a test keeps a clone to inspect after the application ran.
#[derive(Debug, Clone)]
pub struct FakeTerminal(Arc<Mutex<FakeState>>);

impl FakeTerminal {
    pub fn new(width: i32, height: i32) -> FakeTerminal {
        FakeTerminal(Arc::new(Mutex::new(FakeState {
            size: (width, height),
            ..FakeState::default()
        })))
    }

    /// A fake claiming to support only what `info` says.
    pub fn with_info(width: i32, height: i32, info: TerminalInfo) -> FakeTerminal {
        let terminal = FakeTerminal::new(width, height);
        terminal.state().info = info;
        terminal
    }

    /// The record, for reading or changing (such as the size).
    pub fn state(&self) -> MutexGuard<'_, FakeState> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Default for FakeTerminal {
    fn default() -> FakeTerminal {
        FakeTerminal::new(40, 10)
    }
}

impl TerminalDevice for FakeTerminal {
    fn is_tty(&self) -> bool {
        false
    }

    fn size(&self) -> (i32, i32) {
        self.state().size
    }

    fn info(&self) -> TerminalInfo {
        self.state().info
    }

    fn erase(&self) -> Option<u8> {
        self.state().erase
    }

    fn start(&mut self) {
        self.state().started = true;
    }

    fn stop(&mut self) {
        self.state().stopped = true;
    }

    fn set_title(&mut self, title: &str) {
        self.state().title = Some(title.to_string());
    }

    fn write(&mut self, text: &str) {
        self.state().pending.push_str(text);
    }

    fn flush(&mut self) {
        let mut state = self.state();
        if !state.pending.is_empty() {
            let frame = std::mem::take(&mut state.pending);
            state.frames.push(frame);
        }
    }

    fn set_clipboard(&mut self, text: &str, primary: bool) {
        self.state().clipboard.push((text.to_string(), primary));
    }

    fn query_clipboard(&mut self, primary: bool) {
        self.state().clipboard_queries.push(primary);
    }

    fn suspend(&mut self) {
        self.state().suspended = true;
    }

    fn resume(&mut self) {
        self.state().suspended = false;
    }

    fn write_bytes(&mut self, data: &[u8]) {
        self.state().relayed.push(data.to_vec());
    }
}

/// A widget that fills its area and remembers the events it received.
pub struct RecordingWidget {
    /// What it fills with; `None` paints nothing.
    pub fill: Option<char>,
    pub keys: Vec<String>,
    pub mice: Vec<(i32, i32)>,
    /// Separate from `mice`: a double-click is delivered *as well as* the
    /// press that completed it, so a test wants to see the two apart.
    pub doubles: Vec<(i32, i32)>,
    pub renders: Cell<u32>,
    /// Whether it reports the events it receives as handled.
    pub handles: bool,
    /// Whether receiving an event asks for a repaint.
    pub invalidates: bool,
}

impl RecordingWidget {
    pub fn new(fill: char) -> RecordingWidget {
        RecordingWidget {
            fill: Some(fill),
            keys: Vec::new(),
            mice: Vec::new(),
            doubles: Vec::new(),
            renders: Cell::new(0),
            handles: true,
            invalidates: true,
        }
    }
}

impl Default for RecordingWidget {
    fn default() -> RecordingWidget {
        RecordingWidget::new('.')
    }
}

impl Widget for RecordingWidget {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.renders.set(self.renders.get() + 1);
        if let Some(fill) = self.fill {
            // From 0, 0: the surface already covers exactly this widget.
            surface.fill(0, 0, frame.width, frame.height, fill, frame.style);
        }
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.keys.push(event.name());
        if self.invalidates {
            tree.invalidate();
        }
        handled(self.handles)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.mice.push((event.x, event.y));
        if self.invalidates {
            tree.invalidate();
        }
        handled(self.handles)
    }

    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.doubles.push((event.x, event.y));
        if self.invalidates {
            tree.invalidate();
        }
        handled(self.handles)
    }
}

/// Run one future to completion, for a test calling a handler directly.
///
/// Every event handler is asynchronous, so a test that reaches past the
/// event loop -- `awaited(tree.dispatch_key(root, &key))` -- needs a runtime
/// of its own: a current-thread one, on this thread, where the reactive state
/// lives.  Not from inside a [`run_app`] action, which already runs on one.
pub fn awaited<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime")
        .block_on(future)
}

/// Hooks that do nothing: the widgets get every event.
pub struct NoHooks;

impl Hooks for NoHooks {}

/// One step of [`run_app`].
pub enum Action {
    /// Post an event.
    Event(Event),
    /// Post several events at once, so they form one batch.
    Batch(Vec<Event>),
    /// Run a closure on the loop with the application's context.
    Call(Box<dyn FnOnce(&mut AppContext) + Send>),
    /// Run a closure from the driver, outside any dispatch -- as a timer
    /// would.  Only the reactive runtime's wake hook can get a parked loop to
    /// notice what it changes.
    Now(Box<dyn FnOnce()>),
    /// Wait until the predicate holds, asked on the loop every few
    /// milliseconds: Python's conftest `Until`, for work on a thread -- a file
    /// read, a search -- whose end is not a fixed number of steps away.  The
    /// run fails if the timeout passes first, rather than letting the next
    /// action act too soon.
    Until(Until),
}

/// The predicate and timeout of an [`Action::Until`].
pub struct Until {
    predicate: Arc<dyn Fn(&mut AppContext) -> bool + Send + Sync>,
    timeout: Duration,
}

/// How long an [`Action::until`] waits by default: Python's two seconds.
pub const UNTIL_TIMEOUT: Duration = Duration::from_secs(2);

impl Action {
    pub fn call(call: impl FnOnce(&mut AppContext) + Send + 'static) -> Action {
        Action::Call(Box::new(call))
    }

    pub fn now(call: impl FnOnce() + 'static) -> Action {
        Action::Now(Box::new(call))
    }

    /// Wait until `predicate` holds, for at most [`UNTIL_TIMEOUT`].
    pub fn until(predicate: impl Fn(&mut AppContext) -> bool + Send + Sync + 'static) -> Action {
        Action::until_within(UNTIL_TIMEOUT, predicate)
    }

    /// [`Action::until`] with a timeout of its own.
    pub fn until_within(
        timeout: Duration,
        predicate: impl Fn(&mut AppContext) -> bool + Send + Sync + 'static,
    ) -> Action {
        Action::Until(Until {
            predicate: Arc::new(predicate),
            timeout,
        })
    }
}

impl From<Event> for Action {
    fn from(event: Event) -> Action {
        Action::Event(event)
    }
}

impl From<KeyEvent> for Action {
    fn from(event: KeyEvent) -> Action {
        Action::Event(Event::Key(event))
    }
}

impl From<MouseClickEvent> for Action {
    fn from(event: MouseClickEvent) -> Action {
        Action::Event(Event::MouseClick(event))
    }
}

/// How long the driver waits for the loop between actions.
pub const SETTLE: Duration = Duration::from_millis(20);

/// Run `app` until it exits, applying `actions` once the loop is live, with
/// a pause after each.  The application is asked to exit after the last
/// action unless it already stopped on its own.  Everything runs under a
/// timeout, so a stuck loop fails the test instead of hanging it.
pub fn run_app<H: Hooks>(app: &mut Application<H>, actions: Vec<Action>) -> io::Result<()> {
    run_app_settling(app, actions, SETTLE)
}

/// [`run_app`] with another pause than [`SETTLE`] -- Python's `settle=`
/// keyword: a test of a timer lets the loop run a while.
pub fn run_app_settling<H: Hooks>(
    app: &mut Application<H>,
    actions: Vec<Action>,
    settle: Duration,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let waker = app.waker();
    let drive = async move {
        tokio::time::sleep(settle).await;
        for action in actions {
            match action {
                Action::Event(event) => waker.post(event),
                Action::Batch(events) => events.into_iter().for_each(|event| waker.post(event)),
                Action::Call(call) => waker.call(call),
                Action::Now(call) => call(),
                Action::Until(until) => {
                    let deadline = tokio::time::Instant::now() + until.timeout;
                    loop {
                        let predicate = until.predicate.clone();
                        if waker.ask(move |context| predicate(context)).await != Some(false) {
                            break;
                        }
                        if tokio::time::Instant::now() > deadline {
                            waker.call(|context| context.exit());
                            return Some(until.timeout);
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    continue;
                }
            }
            tokio::time::sleep(settle).await;
        }
        waker.call(|context| context.exit());
        None
    };
    runtime.block_on(async {
        let run = async {
            let (result, waited_out) = tokio::join!(app.run_async(), drive);
            if let Some(timeout) = waited_out {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("Until: still waiting after {timeout:?}"),
                ));
            }
            result
        };
        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the application did not stop"))?
    })
}

/// Run the effects a change has queued, as the event loop would.
///
/// Only needed by tests that drive a widget's model directly: with no
/// application running, nothing drains the scheduler, so a deferred reaction
/// such as rescanning a directory has not happened yet.  (Each test runs on
/// its own thread with its own reactive runtime, so one test's queued effects
/// never leak into the next.)
pub fn settle() {
    crate::reactive::flush_effects();
}

/// Convenience: a key press.
pub fn key(name: &str) -> KeyEvent {
    KeyEvent::new(name)
}
