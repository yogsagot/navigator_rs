//! The application object and its event loop.
//!
//! [`Application`] is the only place in navkit that owns an async runtime.  It
//! wires the terminal's input to an event queue, dispatches events to the
//! widget tree, and repaints the screen once per batch of events rather than
//! once per event -- so a burst of keystrokes or a fast mouse drag costs a
//! single frame.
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

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::events::{Event, KeyEvent, MouseEvent, PasteEvent, ResizeEvent};
use crate::screen::{ScreenBuffer, render_diff};
use crate::style::{DEFAULT_STYLE, Style};
use crate::terminal::{Terminal, from_crossterm};
use crate::widget::{Tree, WidgetId};

/// How often the input thread looks up from the tty to see whether the
/// application is shutting down.
const INPUT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What reaches the event loop's queue.
enum Message {
    Event(Event),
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
    pub fn post(&self, event: Event) {
        let _ = self.0.send(Message::Event(event));
    }
}

/// What the hooks get to work with: the widget tree and the loop's controls.
pub struct AppContext {
    pub tree: Tree,
    running: bool,
    sender: UnboundedSender<Message>,
}

impl AppContext {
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
}

/// Owns the event loop, the terminal and the widget tree.
pub struct Application<H: Hooks> {
    pub hooks: H,
    pub context: AppContext,
    pub terminal: Terminal,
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
        Application {
            hooks,
            context: AppContext {
                tree: Tree::new(),
                running: false,
                sender,
            },
            terminal,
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

    /// At most `max_fps` frames a second; 0 means no limit.
    pub fn with_max_fps(mut self, max_fps: u32) -> Self {
        self.min_frame_interval = if max_fps > 0 {
            Duration::from_secs_f64(1.0 / f64::from(max_fps))
        } else {
            Duration::ZERO
        };
        self
    }

    pub fn with_mouse(mut self, mouse: bool) -> Self {
        self.terminal.mouse = mouse;
        self
    }

    /// Make `root` the widget filling the screen.
    pub fn set_root(&mut self, root: Option<WidgetId>) {
        self.context.tree.set_root(root);
        if let Some(root) = root {
            let (width, height) = self.terminal.size();
            self.context.tree.layout(root, width, height);
        }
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

        let (width, height) = self.terminal.size();
        self.resize(width, height);
        self.hooks.on_start(&mut self.context);
        let result = self.main_loop().await;

        self.context.running = false;
        stop.store(true, Ordering::Relaxed);
        if let Some(input) = input {
            let _ = input.join();
        }
        self.hooks.on_stop(&mut self.context);
        self.terminal.stop();
        result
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

        let output = render_diff(self.front.as_ref(), &self.back);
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
        self.render().await;
        while self.context.running {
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
            if self.context.running && self.context.tree.is_dirty() {
                self.render().await;
            }
        }
        Ok(())
    }

    fn receive(&mut self, message: Option<Message>) {
        match message {
            Some(Message::Event(event)) => self.handle(event),
            Some(Message::InputClosed) | None => self.context.exit(),
        }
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
            Event::Wake => {}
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
