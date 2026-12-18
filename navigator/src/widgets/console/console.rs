//! The screen a program Navigator started paints on.
//!
//! Python's `navigator/widgets/console.py`.  Named for what it shows rather
//! than for what drives it: the emulation and the pty are `navkit::console`
//! and `navkit::process`, and what lives here is the widget that puts one on
//! the desktop and gives it the keyboard.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use navkit::application::Waker;
use navkit::console::{ConsoleScreen, seed_from_host};
use navkit::process::PtyProcess;
use navkit::reactive::{Reactive, effect};
use navkit::terminal::encode_key;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};

/// The screen a program Navigator started paints on.
///
/// This is what Ctrl+O reveals.  DOS Navigator could show the last command's
/// output behind its panels because in DOS there was one screen and the
/// output was still in it; a terminal will not give its cells back, so the
/// only way to have them is to have received them.  A shell runs on a pty
/// this widget owns, its output goes through [`ConsoleScreen`], and what
/// arrives is a grid of cells like any other -- which is why the menu bar and
/// the key bar can stay painted over it, and why it can be scrolled back
/// through.
pub struct Console {
    pub geometry: Geometry,
    pub cwd: PathBuf,
    /// Bumped whenever the child writes, so the reactive layer knows the cells
    /// moved.  The screen behind it is not observable -- it is a great deal of
    /// mutable state that changes together -- so one counter stands for it.
    pub revision: Reactive<u64>,
    pub screen: Rc<RefCell<ConsoleScreen>>,
    pub process: Rc<RefCell<Option<PtyProcess>>>,
    pub is_seeded: Cell<bool>,
    /// Never start a child: most of what Ctrl+O does is which widgets paint,
    /// and that is worth testing without a process in the way.
    pub is_quiet: Cell<bool>,
    /// When set, what [`Console::send`] would have typed is kept here instead.
    pub typed: RefCell<Option<Vec<Vec<u8>>>>,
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
        let process = Rc::new(RefCell::new(None::<PtyProcess>));
        // The pty is told how big it is whenever this widget is, which is the
        // whole of the resize handling: the kernel raises SIGWINCH on the
        // child itself once the size is set.
        let (follow_screen, follow_process) = (screen.clone(), process.clone());
        effect(move || {
            let (columns, lines) = (geometry.width.get().max(1), geometry.height.get().max(1));
            follow_screen.borrow_mut().resize(columns, lines);
            if let Some(process) = follow_process.borrow_mut().as_mut() {
                process.set_size(clamp_u16(columns), clamp_u16(lines));
            }
        })
        .named("Console.follow_size");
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
            process,
            is_seeded: Cell::new(false),
            is_quiet: Cell::new(false),
            typed: RefCell::new(None),
        }
    }

    // -- the child ------------------------------------------------------------

    /// Start a program on the console -- `$SHELL` unless `argv` says -- unless
    /// one is already running.  `id` is this widget's, which is how the
    /// child's output finds its way back here on the loop.
    pub fn start(&self, id: WidgetId, waker: &Waker, argv: Option<Vec<String>>) {
        if self.is_quiet.get() || self.is_running() {
            return;
        }
        if !self.is_seeded.get() {
            // Whatever was on the real screen before Navigator ran, if this
            // host happens to keep it.  Once only, and before the shell's
            // first prompt lands on top of it.
            self.is_seeded.set(true);
            seed_from_host(&mut self.screen.borrow_mut());
        }
        let shell = argv.unwrap_or_else(|| {
            vec![
                std::env::var("SHELL")
                    .ok()
                    .filter(|shell| !shell.is_empty())
                    .unwrap_or_else(|| "/bin/sh".to_string()),
            ]
        });
        let frame = self.geometry.frame();
        let mut process = PtyProcess::new(&shell)
            .with_cwd(self.cwd.clone())
            .with_size(clamp_u16(frame.width), clamp_u16(frame.height))
            .on_output(move |context, data| {
                if let Some(console) = context.tree.get::<Console>(id) {
                    console.on_output(&data);
                }
            })
            .on_exit(move |context, _status| {
                if let Some(console) = context.tree.get::<Console>(id) {
                    console.on_exit();
                }
            });
        if process.start(waker).is_ok() {
            *self.process.borrow_mut() = Some(process);
        }
    }

    pub fn is_running(&self) -> bool {
        self.process
            .borrow()
            .as_ref()
            .is_some_and(PtyProcess::is_running)
    }

    pub fn stop(&self) {
        if let Some(mut process) = self.process.borrow_mut().take() {
            process.terminate();
            process.close();
        }
    }

    pub fn on_output(&self, data: &[u8]) {
        self.screen.borrow_mut().feed(data);
        self.revision.update(|revision| revision + 1);
    }

    pub fn on_exit(&self) {
        // Only the child that finished: a newer one may have been started
        // while its exit was on its way here.
        let mut process = self.process.borrow_mut();
        if process
            .as_ref()
            .is_some_and(|process| !process.is_running())
        {
            *process = None;
        }
        drop(process);
        self.revision.update(|revision| revision + 1);
    }

    // -- input ----------------------------------------------------------------

    /// Type `event` at the child; `false` if there is nobody to type at.
    pub fn send(&self, event: &KeyEvent) -> bool {
        if let Some(typed) = self.typed.borrow_mut().as_mut() {
            typed.push(encode_key(event));
            return true;
        }
        let process = self.process.borrow();
        let Some(process) = process.as_ref().filter(|process| process.is_running()) else {
            return false;
        };
        let data = encode_key(event);
        if data.is_empty() {
            return false;
        }
        process.write(&data);
        true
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
    /// `None` while the view is scrolled back: the rows on screen are history
    /// then, and the live cursor's position means nothing among them.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        let screen = self.screen.borrow();
        if screen.scrolled_back() {
            return None;
        }
        let (column, row, is_hidden) = screen.cursor();
        (!is_hidden).then_some((column, row))
    }

    /// Everything typed while the console has the keyboard.
    ///
    /// It has the screen, so it has the keys: the two scrollback bindings are
    /// kept back and the rest goes to the child.  **Including the keys it has
    /// nobody to send to** -- a console with no child still swallows them
    /// rather than letting them fall through to the desktop underneath, which
    /// is showing nothing and would act on keys the user aimed at a shell.
    ///
    /// The way out is not here.  Ctrl+O and quit are the application's, and
    /// the application sees every key before the tree does.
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
        } else {
            self.send(event);
        }
        handled(true)
    }
}
