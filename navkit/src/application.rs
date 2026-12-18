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
//!     fn on_key(&mut self, context: &mut AppContext, event: &KeyEvent) -> bool {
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

use std::future::Future;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::capabilities::Palette;
use crate::events::{CustomEvent, Event, KeyEvent, MouseEvent, PasteEvent, ResizeEvent};
use crate::reactive::{arm_wake, flush_effects, set_wake};
use crate::screen::{ScreenBuffer, render_diff};
use crate::style::{DEFAULT_STYLE, Style};
use crate::stylesheet::Stylesheet;
use crate::terminal::{Terminal, TerminalDevice, from_crossterm};
use crate::widget::{Tree, WidgetId};

/// How often the input thread looks up from the tty to see whether the
/// application is shutting down.
const INPUT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Something to run on the event loop, with the application's context.
type Call = Box<dyn FnOnce(&mut AppContext) + Send>;

/// What reaches the event loop's queue.
enum Message {
    Event(Event),
    /// Run a closure on the loop, as part of the current batch.
    Call(Call),
    /// The tty went away: there is nothing left to do.
    InputClosed,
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
    size: (i32, i32),
    sender: UnboundedSender<Message>,
}

impl AppContext {
    /// True between the first frame and [`AppContext::exit`].
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// The screen's `(width, height)`.
    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    /// Make `root` the widget filling the screen, laid out to its size.
    pub fn set_root(&mut self, root: Option<WidgetId>) {
        self.tree.set_root(root);
        if let Some(root) = root {
            let (width, height) = self.size;
            self.tree.layout(root, width, height);
        }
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
}

/// An application's hooks: they see every event before the widgets do.
#[allow(unused_variables)]
pub trait Hooks {
    /// Called once the terminal is ready, before the first frame.
    fn on_start(&mut self, context: &mut AppContext) {}

    /// Called after the loop ends, before the terminal is restored.
    fn on_stop(&mut self, context: &mut AppContext) {}

    /// Handle any event.  Return true to stop it reaching the widgets.
    fn on_event(&mut self, context: &mut AppContext, event: &Event) -> bool {
        false
    }

    fn on_key(&mut self, context: &mut AppContext, event: &KeyEvent) -> bool {
        false
    }

    fn on_mouse(&mut self, context: &mut AppContext, event: &MouseEvent) -> bool {
        false
    }

    fn on_resize(&mut self, context: &mut AppContext, event: &ResizeEvent) {}

    fn on_paste(&mut self, context: &mut AppContext, event: &PasteEvent) {}

    /// Handle a [`CustomEvent`]: one posted as [`Event::Custom`], after
    /// [`Hooks::on_event`] has declined it, or a widget's announcement that
    /// no widget claimed -- see [`crate::Tree::announce`] -- which
    /// `on_event` is not offered, since it has already passed every widget
    /// that could have.  Return true to claim it; one nobody claims is
    /// dropped quietly.
    fn on_custom_event(&mut self, context: &mut AppContext, event: &dyn CustomEvent) -> bool {
        false
    }
}

/// Owns the event loop, the terminal and the widget tree.
pub struct Application<H: Hooks> {
    pub hooks: H,
    pub context: AppContext,
    pub terminal: Box<dyn TerminalDevice>,
    pub title: Option<String>,
    pub background: Style,
    receiver: UnboundedReceiver<Message>,
    back: ScreenBuffer,
    front: Option<ScreenBuffer>,
    min_frame_interval: Duration,
    last_frame: Option<Instant>,
}

impl<H: Hooks> Application<H> {
    pub fn new(hooks: H) -> Application<H> {
        let (sender, receiver) = unbounded_channel();
        let terminal = Terminal::new(true);
        let (width, height) = terminal.size();
        // What the terminal's font can draw is the tree's to know, so a
        // widget can read it without reaching for the application.
        let tree = Tree::new();
        tree.set_glyphs(terminal.info().glyphs);
        Application {
            hooks,
            context: AppContext {
                tree,
                running: false,
                size: (width, height),
                sender,
            },
            terminal: Box::new(terminal),
            title: None,
            background: DEFAULT_STYLE,
            receiver,
            back: ScreenBuffer::new(width, height, DEFAULT_STYLE),
            front: None,
            min_frame_interval: Duration::from_secs_f64(1.0 / 60.0),
            last_frame: None,
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_background(mut self, background: Style) -> Self {
        self.background = background;
        self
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
        if let Some(root) = self.context.tree.root() {
            self.set_root(Some(root));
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
        self.terminal.start();
        if let Some(title) = self.title.clone() {
            self.terminal.set_title(&title);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let input = self
            .terminal
            .is_tty()
            .then(|| spawn_input_thread(self.context.sender.clone(), stop.clone()));

        // An effect queued from outside a dispatch -- a timer callback, or a
        // write to something that is not a widget -- has to be able to nudge
        // a loop that is parked on the event queue.
        let waker = self.context.waker();
        set_wake(Some(Rc::new(move || waker.wake())));
        let outcome = CatchUnwind(Box::pin(async {
            let (width, height) = self.terminal.size();
            self.resize(width, height);
            self.hooks.on_start(&mut self.context);
            self.deliver_unclaimed();
            self.main_loop().await
        }))
        .await;

        self.context.running = false;
        set_wake(None);
        stop.store(true, Ordering::Relaxed);
        if let Some(input) = input {
            let _ = input.join();
        }
        let _ = catch_unwind(AssertUnwindSafe(|| self.hooks.on_stop(&mut self.context)));
        self.terminal.stop();
        match outcome {
            Ok(result) => result,
            Err(panic) => resume_unwind(panic),
        }
    }

    // -- painting -----------------------------------------------------------

    /// Compose a frame and flush the difference to the terminal.
    async fn render(&mut self) {
        if let Some(last_frame) = self.last_frame {
            tokio::time::sleep_until(last_frame + self.min_frame_interval).await;
        }

        self.back.clear(self.background, ' ');
        if let Some(root) = self.context.tree.root() {
            self.context.tree.render_tree(root, &mut self.back);
        }

        let info = self.terminal.info();
        let output = render_diff(self.front.as_ref(), &self.back, Some(&info));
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

    fn resize(&mut self, width: i32, height: i32) {
        self.context.size = (width, height);
        self.back.resize(width, height, self.background);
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
                message = self.receiver.recv() => self.receive(message),
                _ = terminate.recv() => self.context.exit(),
                _ = hangup.recv() => self.context.exit(),
            }
            // Drain whatever else arrived in the meantime: a paste or a mouse
            // drag should cost one frame, not one frame per event.
            while self.context.running {
                let Ok(message) = self.receiver.try_recv() else {
                    break;
                };
                self.receive(Some(message));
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

    fn receive(&mut self, message: Option<Message>) {
        match message {
            Some(Message::Event(event)) => self.handle(event),
            Some(Message::Call(call)) => call(&mut self.context),
            Some(Message::InputClosed) | None => self.context.exit(),
        }
        self.deliver_unclaimed();
    }

    fn handle(&mut self, event: Event) {
        match &event {
            Event::Wake => return,
            Event::Resize(resize) => self.resize(resize.width, resize.height),
            _ => {}
        }
        let (hooks, context) = (&mut self.hooks, &mut self.context);
        if hooks.on_event(context, &event) {
            return;
        }
        let root = context.tree.root();
        match &event {
            Event::Key(key) => {
                if !hooks.on_key(context, key)
                    && let Some(root) = root
                {
                    context.tree.dispatch_key(root, key);
                }
            }
            Event::Mouse(mouse) => {
                if !hooks.on_mouse(context, mouse)
                    && let Some(root) = root
                {
                    context.tree.dispatch_mouse(root, mouse);
                }
            }
            Event::Resize(resize) => hooks.on_resize(context, resize),
            Event::Paste(paste) => hooks.on_paste(context, paste),
            Event::Custom(posted) => {
                hooks.on_custom_event(context, &*posted.0);
            }
            Event::Wake => {}
        }
    }

    /// Offer the application what the tree's widgets left unclaimed, in the
    /// order it was announced -- including whatever the hook itself
    /// announces meanwhile.
    fn deliver_unclaimed(&mut self) {
        loop {
            let unclaimed = self.context.tree.take_unclaimed();
            if unclaimed.is_empty() {
                return;
            }
            for event in unclaimed {
                self.hooks.on_custom_event(&mut self.context, &*event);
            }
        }
    }
}

/// Read the tty on a thread of its own -- crossterm's reader blocks -- and
/// forward what it decodes to the event loop.  The thread stops when `stop`
/// is set or the tty goes away, which it reports as [`Message::InputClosed`].
fn spawn_input_thread(sender: UnboundedSender<Message>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let event = match crossterm::event::poll(INPUT_POLL_INTERVAL) {
                Ok(false) => continue,
                Ok(true) => crossterm::event::read(),
                Err(error) => Err(error),
            };
            let message = match event {
                Ok(event) => match from_crossterm(event) {
                    Some(event) => Message::Event(event),
                    None => continue,
                },
                Err(_) => Message::InputClosed,
            };
            let closed = matches!(message, Message::InputClosed);
            if sender.send(message).is_err() || closed {
                return;
            }
        }
    })
}

/// A future that turns a panic while polling `F` into an `Err`, so the
/// terminal can be restored before the panic carries on.
struct CatchUnwind<F>(Pin<Box<F>>);

impl<F: Future> Future for CatchUnwind<F> {
    type Output = std::thread::Result<F::Output>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let inner = self.0.as_mut();
        match catch_unwind(AssertUnwindSafe(|| inner.poll(context))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Err(panic) => Poll::Ready(Err(panic)),
        }
    }
}
