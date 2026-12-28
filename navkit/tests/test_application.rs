//! The application lifecycle and its event loop.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use navkit::application::ClickTracker;
use navkit::application::is_dispatching;
use navkit::events::{CustomEvent, MouseAction, MouseButton, Posted};
use navkit::reactive::{Reactive, effect};
use navkit::style::{BLUE, DEFAULT_STYLE};
use navkit::stylesheet::parse;
use navkit::terminal::{HIDE_CURSOR, SHOW_CURSOR, TerminalDevice};
use navkit::testing::{
    Action, FakeTerminal, NoHooks, RecordingWidget, awaited, key, run_app, run_app_settling,
};
use navkit::timers::TickFuture;
use navkit::{
    AppContext, Application, Event, Frame, Handled, Hooks, KeyEvent, MouseClickEvent, PasteEvent,
    ResizeEvent, Style, Surface, Tree, Widget, WidgetId, handled,
};
use std::time::Duration;

/// An application on `terminal` whose root is `root`.
fn application<H: Hooks>(
    hooks: H,
    root: RecordingWidget,
    terminal: &FakeTerminal,
) -> (Application<H>, WidgetId) {
    let mut app = Application::new(hooks).with_terminal(terminal.clone());
    let id = app.context.tree.insert(root, Frame::default());
    app.set_root(Some(id));
    (app, id)
}

fn recording<H: Hooks>(app: &Application<H>, id: WidgetId) -> &RecordingWidget {
    app.context
        .tree
        .get::<RecordingWidget>(id)
        .expect("a RecordingWidget")
}

/// Change a plain field, which is not observed: ask for the repaint too.
fn set_fill(context: &mut AppContext, id: WidgetId, fill: char) {
    if let Some(widget) = context.tree.get_mut::<RecordingWidget>(id) {
        widget.fill = Some(fill);
    }
    context.invalidate();
}

#[test]
fn run_starts_and_restores_the_terminal() {
    let terminal = FakeTerminal::default();
    let (app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    let mut app = app.with_title("Navigator");
    run_app(&mut app, vec![]).unwrap();
    let state = terminal.state();
    assert_eq!((state.started, state.stopped), (true, true));
    assert_eq!(state.title.as_deref(), Some("Navigator"));
}

#[test]
fn exit_stops_the_loop_before_later_events() {
    // Python's exit("bye") also returned a result from run(); in Rust the
    // hooks keep whatever result the application produces.
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    run_app(
        &mut app,
        vec![Action::call(|context| context.exit()), key("a").into()],
    )
    .unwrap();
    assert!(!app.is_running());
    assert!(recording(&app, root).keys.is_empty());
}

#[test]
fn the_first_frame_is_painted_before_any_event() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::new('#'), &terminal);
    run_app(&mut app, vec![]).unwrap();
    assert!(recording(&app, root).renders.get() >= 1);
    let state = terminal.state();
    assert_eq!(state.frames.len(), 1);
    assert!(state.frames[0].contains('#'));
}

#[test]
fn keys_reach_the_root_widget() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let a = KeyEvent {
        char: Some('a'),
        ..key("a")
    };
    let ctrl_q = KeyEvent {
        ctrl: true,
        ..key("q")
    };
    run_app(&mut app, vec![a.into(), ctrl_q.into()]).unwrap();
    assert_eq!(recording(&app, root).keys, ["a", "ctrl+q"]);
}

#[test]
fn mouse_events_reach_the_root_widget() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let click = MouseClickEvent {
        x: 3,
        y: 4,
        button: MouseButton::Left,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    };
    run_app(&mut app, vec![click.into()]).unwrap();
    assert_eq!(recording(&app, root).mice, [(3, 4)]);
}

#[derive(Default)]
struct Watching {
    seen: Vec<String>,
}

impl Hooks for Watching {
    async fn on_event(&mut self, _context: &mut AppContext, event: &Event) -> bool {
        let kind = match event {
            Event::Key(_) => "Key",
            Event::MouseClick(_) => "MouseClick",
            Event::DoubleClick(_) => "DoubleClick",
            Event::Resize(_) => "Resize",
            Event::Paste(_) => "Paste",
            Event::Modifiers(_) => "Modifiers",
            Event::KeyRelease(_) => "KeyRelease",
            Event::Wake => "Wake",
            Event::Custom(_) => "Custom",
        };
        self.seen.push(kind.to_string());
        matches!(event, Event::Key(key) if key.key == "swallowed")
    }

    async fn on_key(&mut self, _context: &mut AppContext, event: &KeyEvent) -> bool {
        event.key == "handled"
    }

    async fn on_paste(&mut self, _context: &mut AppContext, event: &PasteEvent) -> bool {
        self.seen.push(event.text.clone());
        true
    }
}

#[test]
fn application_hooks_see_events_before_the_widgets() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(Watching::default(), RecordingWidget::default(), &terminal);
    let paste = Event::Paste(PasteEvent {
        text: "text".to_string(),
    });
    run_app(
        &mut app,
        vec![
            key("swallowed").into(),
            key("handled").into(),
            key("passed").into(),
            paste.into(),
        ],
    )
    .unwrap();
    assert_eq!(recording(&app, root).keys, ["passed"]); // the other two never got there
    assert!(app.hooks.seen.contains(&"Paste".to_string()));
    assert!(app.hooks.seen.contains(&"text".to_string()));
}

#[test]
fn a_batch_of_events_costs_a_single_frame() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    // All five are queued before the loop wakes, so they form one batch.
    let burst = (0..5)
        .map(|index| Event::Key(key(&index.to_string())))
        .collect();
    run_app(&mut app, vec![Action::Batch(burst)]).unwrap();
    assert_eq!(recording(&app, root).keys, ["0", "1", "2", "3", "4"]);
    // One render for the initial paint, one for the whole batch.
    assert_eq!(recording(&app, root).renders.get(), 2);
}

#[test]
fn an_unchanged_frame_writes_nothing() {
    // The widget asks for a repaint, but paints the same thing.
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    run_app(&mut app, vec![key("a").into()]).unwrap();
    assert_eq!(recording(&app, root).renders.get(), 2);
    assert_eq!(terminal.state().frames.len(), 1); // the diff was empty, so nothing was sent
}

#[test]
fn nothing_is_rendered_when_no_repaint_was_asked_for() {
    let terminal = FakeTerminal::default();
    let silent = RecordingWidget {
        invalidates: false, // handled, and does not invalidate
        ..RecordingWidget::default()
    };
    let (mut app, root) = application(NoHooks, silent, &terminal);
    run_app(&mut app, vec![key("a").into()]).unwrap();
    assert_eq!(recording(&app, root).renders.get(), 1);
}

#[test]
fn invalidate_wakes_an_idle_loop() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::new('a'), &terminal);
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            set_fill(context, root, 'b');
            context.invalidate();
        })],
    )
    .unwrap();
    let state = terminal.state();
    assert_eq!(state.frames.len(), 2);
    assert!(state.frames[1].contains('b'));
}

#[test]
fn resize_relayouts_and_fully_repaints() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let resize = Event::Resize(ResizeEvent {
        width: 80,
        height: 24,
    });
    run_app(&mut app, vec![resize.into()]).unwrap();
    let frame = app.context.tree.frame(root);
    assert_eq!((frame.width, frame.height), (80, 24));
    assert!(terminal.state().frames.last().unwrap().contains("\x1b[2J")); // a full clear, not a partial diff
}

#[derive(Default)]
struct Sizes(Vec<(i32, i32)>);

impl Hooks for Sizes {
    async fn on_resize(&mut self, _context: &mut AppContext, event: &ResizeEvent) {
        self.0.push((event.width, event.height));
    }
}

#[test]
fn resize_hook_is_called() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(Sizes::default(), RecordingWidget::default(), &terminal);
    let resize = Event::Resize(ResizeEvent {
        width: 100,
        height: 40,
    });
    run_app(&mut app, vec![resize.into()]).unwrap();
    assert_eq!(app.hooks.0, [(100, 40)]);
}

#[test]
fn root_can_be_replaced_while_running() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::new('1'), &terminal);
    let second = app
        .context
        .tree
        .insert(RecordingWidget::new('2'), Frame::default());
    run_app(
        &mut app,
        vec![Action::call(move |context| context.set_root(Some(second)))],
    )
    .unwrap();
    assert_eq!(app.context.tree.root(), Some(second));
    let frame = app.context.tree.frame(second);
    assert_eq!((frame.width, frame.height), terminal.state().size);
    assert!(terminal.state().painted().contains('2'));
}

#[test]
fn widget_changes_reach_the_application() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::new('x'), &terminal);
    let child = app.context.tree.insert_child(
        root,
        RecordingWidget::new('y'),
        Frame {
            width: 2,
            height: 1,
            ..Frame::default()
        },
    );
    run_app(
        &mut app,
        vec![Action::call(move |context| set_fill(context, child, 'z'))],
    )
    .unwrap();
    assert!(terminal.state().painted().contains('z'));
}

#[test]
fn is_running_tracks_the_loop() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    let states = Arc::new(Mutex::new(Vec::new()));
    let record = states.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            record.lock().unwrap().push(context.is_running())
        })],
    )
    .unwrap();
    assert_eq!(*states.lock().unwrap(), [true]);
    assert!(!app.is_running());
}

#[test]
fn the_background_style_fills_unpainted_cells() {
    let terminal = FakeTerminal::default();
    let empty = RecordingWidget {
        fill: None,
        ..RecordingWidget::default()
    };
    let background = Style {
        bg: Some(BLUE),
        ..DEFAULT_STYLE
    };
    let (app, _) = application(NoHooks, empty, &terminal);
    let mut app = app.with_background(background);
    run_app(&mut app, vec![]).unwrap();
    assert!(terminal.state().frames[0].contains(&background.sgr()));
}

struct Boom;

impl Hooks for Boom {
    async fn on_key(&mut self, _context: &mut AppContext, _event: &KeyEvent) -> bool {
        panic!("boom");
    }
}

#[test]
fn a_panic_in_a_handler_stops_the_application() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(Boom, RecordingWidget::default(), &terminal);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        run_app(&mut app, vec![key("a").into()])
    }));
    let panic = outcome.expect_err("the panic should have propagated");
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"boom"));
    // The terminal is still restored, so the tty is left usable.
    assert!(terminal.state().stopped);
}

#[test]
fn end_of_input_exits() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    run_app(
        &mut app,
        vec![
            Action::call(|context| context.waker().close_input()), // the tty went away
            key("a").into(),
        ],
    )
    .unwrap();
    assert!(!app.is_running());
    assert!(recording(&app, root).keys.is_empty());
}

#[test]
fn max_fps_throttles_repaints() {
    // Frames are paced, so a flood of repaints cannot outrun the terminal;
    // what matters is that every paint was serialised, not dropped.
    let terminal = FakeTerminal::default();
    let (app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let mut app = app.with_max_fps(20);
    let actions = ['0', '1', '2', '3']
        .into_iter()
        .map(|fill| {
            Action::call(move |context| {
                set_fill(context, root, fill);
                context.invalidate();
            })
        })
        .collect();
    run_app(&mut app, actions).unwrap();
    let state = terminal.state();
    assert!(state.frames.len() >= 2);
    assert!(state.frames.last().unwrap().contains('3'));
    // A change arrives every 20ms but a frame only every 50ms: the changes
    // that queue up while a frame waits share the next one.  Unpaced, each of
    // the four would have had a frame of its own after the first.
    assert!(state.frames.len() < 5, "{} frames", state.frames.len());
}

#[test]
fn a_second_terminal_size_is_picked_up_on_resize() {
    let terminal = FakeTerminal::new(20, 5);
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let shared = terminal.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            shared.state().size = (60, 20);
            context.waker().post(Event::Resize(ResizeEvent {
                width: 60,
                height: 20,
            }));
        })],
    )
    .unwrap();
    let frame = app.context.tree.frame(root);
    assert_eq!((frame.width, frame.height), (60, 20));
}

/// A widget whose label is kept in step with the last key by an effect.
struct ReactingWidget {
    last_key: Reactive<String>,
    label: Reactive<String>,
    painted: RefCell<Vec<String>>,
    runs: Rc<Cell<u32>>,
}

impl ReactingWidget {
    fn new() -> ReactingWidget {
        let last_key = Reactive::new("-".to_string());
        let label = Reactive::new(String::new());
        let runs = Rc::new(Cell::new(0));
        let count = runs.clone();
        effect(move || {
            count.set(count.get() + 1);
            label.set(format!("key {}", last_key.get()));
        });
        ReactingWidget {
            last_key,
            label,
            painted: RefCell::new(Vec::new()),
            runs,
        }
    }
}

impl Widget for ReactingWidget {
    fn render(&self, _frame: &Frame, _surface: &mut dyn Surface) {
        self.painted.borrow_mut().push(self.label.get_untracked());
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.last_key.set(event.name());
        handled(true)
    }
}

fn reacting_application(terminal: &FakeTerminal) -> (Application<NoHooks>, WidgetId) {
    let mut app = Application::new(NoHooks).with_terminal(terminal.clone());
    let root = app
        .context
        .tree
        .insert(ReactingWidget::new(), Frame::default());
    app.set_root(Some(root));
    (app, root)
}

#[test]
fn effects_run_before_the_frame_is_painted() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = reacting_application(&terminal);
    run_app(&mut app, vec![key("a").into()]).unwrap();
    let widget = app.context.tree.get::<ReactingWidget>(root).unwrap();
    // The second frame already sees what the effect assigned.
    assert_eq!(*widget.painted.borrow(), ["key -", "key a"]);
}

#[test]
fn a_batch_of_events_flushes_effects_once() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = reacting_application(&terminal);
    // All five are queued before the loop wakes, so they form one batch.
    let burst = (0..5)
        .map(|index| Event::Key(key(&index.to_string())))
        .collect();
    run_app(&mut app, vec![Action::Batch(burst)]).unwrap();
    let widget = app.context.tree.get::<ReactingWidget>(root).unwrap();
    // One run when the effect was created, one for the whole batch.
    assert_eq!(
        (widget.runs.get(), widget.label.get()),
        (2, "key 4".to_string())
    );
}

#[test]
fn an_effect_scheduled_while_the_loop_is_idle_wakes_it() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    let n = Reactive::new(0);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    effect(move || log.borrow_mut().push(n.get()));
    // Assigning from the driver, not from an event handler or a call on the
    // loop: nothing but the runtime's wake hook can get the parked loop to
    // notice.  The driver sleeps long enough for the loop to flush first.
    run_app(&mut app, vec![Action::now(move || n.set(7))]).unwrap();
    assert_eq!(*seen.borrow(), [0, 7]);
}

// -- events the loop does not know about --------------------------------------

/// An event with no sender in the tree: posted, never emitted.
#[derive(Debug)]
struct TickEvent(u32);

impl CustomEvent for TickEvent {}

fn tick(number: u32) -> Action {
    Action::Event(Event::Custom(Posted::new(TickEvent(number))))
}

#[derive(Default)]
struct Ticking {
    ticks: Vec<u32>,
    intercepts: bool,
    offered: usize,
}

impl Hooks for Ticking {
    async fn on_event(&mut self, _context: &mut AppContext, event: &Event) -> bool {
        if matches!(event, Event::Custom(_)) {
            self.offered += 1;
        }
        self.intercepts && matches!(event, Event::Custom(_))
    }

    async fn on_custom_event(
        &mut self,
        _context: &mut AppContext,
        event: &dyn CustomEvent,
    ) -> bool {
        match event.downcast_ref::<TickEvent>() {
            Some(tick) => {
                self.ticks.push(tick.0);
                true
            }
            None => false,
        }
    }
}

#[test]
fn a_posted_event_reaches_the_custom_event_hook() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(Ticking::default(), RecordingWidget::default(), &terminal);
    run_app(&mut app, vec![tick(1), tick(2)]).unwrap();
    assert_eq!(app.hooks.ticks, [1, 2]);
}

#[test]
fn a_posted_event_with_no_hook_is_dropped_quietly() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    run_app(&mut app, vec![tick(1)]).unwrap();
    assert!(!app.context.is_running());
}

#[test]
fn on_event_still_intercepts_a_custom_event() {
    let terminal = FakeTerminal::default();
    let hooks = Ticking {
        intercepts: true,
        ..Ticking::default()
    };
    let (mut app, _) = application(hooks, RecordingWidget::default(), &terminal);
    run_app(&mut app, vec![tick(1)]).unwrap();
    assert!(app.hooks.ticks.is_empty());
}

#[test]
fn a_posted_event_is_offered_to_on_event_once() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(Ticking::default(), RecordingWidget::default(), &terminal);
    run_app(&mut app, vec![tick(1)]).unwrap();
    assert_eq!(app.hooks.offered, 1);
}

// -- emitted events reaching the application -------------------------------------

/// A widget's own event, emitted from inside the tree.
#[derive(Debug)]
struct ClickEvent(&'static str);

impl CustomEvent for ClickEvent {}

/// Hears clicks without claiming them.
struct Listener(Arc<Mutex<Vec<&'static str>>>);

impl Widget for Listener {
    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if let Some(click) = event.downcast_ref::<ClickEvent>() {
            self.0.lock().unwrap().push(click.0);
        }
        handled(false)
    }
}

#[derive(Default)]
struct HearingClicks {
    heard: Vec<&'static str>,
    intercepted: usize,
}

impl Hooks for HearingClicks {
    async fn on_event(&mut self, _context: &mut AppContext, event: &Event) -> bool {
        if matches!(event, Event::Custom(_)) {
            self.intercepted += 1;
        }
        false
    }

    async fn on_custom_event(
        &mut self,
        _context: &mut AppContext,
        event: &dyn CustomEvent,
    ) -> bool {
        match event.downcast_ref::<ClickEvent>() {
            Some(click) => {
                self.heard.push(click.0);
                true
            }
            None => false,
        }
    }
}

/// The application hears an emitted event after every widget has, and is not
/// offered it through `on_event`, which exists to intercept an event *before*
/// the widgets.  Python's `emit` returns the application's answer too; here
/// it is the tree's, the application's coming once the dispatch returns --
/// or, emitted before the run as here, once the run starts.
#[test]
fn an_emitted_event_reaches_the_application_after_the_tree() {
    let terminal = FakeTerminal::default();
    let mut app = Application::new(HearingClicks::default()).with_terminal(terminal.clone());
    let root_heard = Arc::new(Mutex::new(Vec::new()));
    let root = app
        .context
        .tree
        .insert(Listener(root_heard.clone()), Frame::default());
    let button = app
        .context
        .tree
        .insert_child(root, Listener(Arc::default()), Frame::default());
    app.set_root(Some(root));
    let claimed_by_tree = awaited(app.context.tree.emit(button, ClickEvent("ok")));
    assert!(!claimed_by_tree);
    assert!(app.hooks.heard.is_empty());
    run_app(&mut app, vec![]).unwrap();
    assert_eq!(*root_heard.lock().unwrap(), ["ok"]);
    assert_eq!(app.hooks.heard, ["ok"]);
    assert_eq!(app.hooks.intercepted, 0);
}

// -- the terminal's own cursor ------------------------------------------------

/// A widget that wants a caret, wherever it says it is.
struct Field {
    at: Option<(i32, i32)>,
}

impl Widget for Field {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, '_', frame.style);
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.at
    }
}

/// A root filling the terminal, and a focusable field at 5, 2 in it.
fn field_app(
    terminal: &FakeTerminal,
    sheet: Option<&str>,
) -> (Application<NoHooks>, WidgetId, WidgetId) {
    let mut app = Application::new(NoHooks).with_terminal(terminal.clone());
    if let Some(sheet) = sheet {
        app = app.with_stylesheet(parse(sheet).unwrap());
    }
    let (width, height) = terminal.size();
    let tree = &mut app.context.tree;
    let root = tree.insert(
        RecordingWidget::default(),
        Frame {
            width,
            height,
            ..Frame::default()
        },
    );
    let field = tree.insert(
        Field { at: Some((0, 0)) },
        Frame {
            x: 5,
            y: 2,
            width: 10,
            height: 1,
            ..Frame::default()
        },
    );
    tree.geometry(field).can_focus.set(true);
    tree.add(root, field);
    app.set_root(Some(root));
    // Placed again: the root's layout handed it the whole screen.
    app.context.tree.geometry(field).place(5, 2, 10, 1);
    (app, root, field)
}

fn focus(field: WidgetId) -> Action {
    Action::call(move |context| {
        context.tree.focus(field);
        context.invalidate();
    })
}

fn painted(terminal: &FakeTerminal) -> String {
    terminal.state().painted()
}

#[test]
fn no_cursor_is_shown_while_nothing_asks_for_one() {
    let terminal = FakeTerminal::default();
    let (mut app, _, _) = field_app(&terminal, None);
    run_app(&mut app, vec![]).unwrap();
    assert!(!painted(&terminal).contains(SHOW_CURSOR));
}

#[test]
fn a_focused_field_places_and_shows_the_cursor() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, None);
    run_app(&mut app, vec![focus(field)]).unwrap();
    // The field sits at 5, 2 and wants its own 0, 0: screen 5, 2, which the
    // escape counts from one.
    assert!(painted(&terminal).contains(&format!("\x1b[3;6H{SHOW_CURSOR}")));
}

#[test]
fn the_cursor_follows_the_position_the_widget_reports() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, None);
    let do_move = Action::call(move |context| {
        context.tree.focus(field);
        context.tree.get_mut::<Field>(field).unwrap().at = Some((4, 0));
        context.invalidate();
    });
    run_app(&mut app, vec![do_move]).unwrap();
    assert!(painted(&terminal).contains("\x1b[3;10H"));
}

fn hidden_after_shown(painted: &str) -> bool {
    match (painted.rfind(HIDE_CURSOR), painted.rfind(SHOW_CURSOR)) {
        (Some(hide), Some(show)) => hide > show,
        _ => false,
    }
}

#[test]
fn a_widget_that_wants_no_cursor_hides_it_again() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, None);
    let drop_it = Action::call(move |context| {
        context.tree.get_mut::<Field>(field).unwrap().at = None;
        context.invalidate();
    });
    run_app(&mut app, vec![focus(field), drop_it]).unwrap();
    assert!(hidden_after_shown(&painted(&terminal)));
}

#[test]
fn losing_the_focus_hides_the_cursor() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, None);
    let lose = Action::call(|context| {
        context.tree.set_focused(None);
        context.invalidate();
    });
    run_app(&mut app, vec![focus(field), lose]).unwrap();
    assert!(hidden_after_shown(&painted(&terminal)));
}

#[test]
fn a_cursor_behind_an_invisible_ancestor_is_not_shown() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, None);
    let hide = Action::call(move |context| {
        context.tree.focus(field);
        context.tree.geometry(field).visible.set(false);
        context.invalidate();
    });
    run_app(&mut app, vec![hide]).unwrap();
    assert!(!painted(&terminal).contains(SHOW_CURSOR));
}

#[test]
fn a_cursor_outside_the_widget_is_refused() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, None);
    app.context.tree.get_mut::<Field>(field).unwrap().at = Some((99, 0));
    run_app(&mut app, vec![focus(field)]).unwrap();
    assert!(!painted(&terminal).contains(SHOW_CURSOR));
}

#[test]
fn the_caret_shape_comes_from_the_stylesheet() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, Some("Field { caret: bar }"));
    run_app(&mut app, vec![focus(field)]).unwrap();
    assert!(painted(&terminal).contains("\x1b[6 q"));
}

#[test]
fn the_default_shape_leaves_the_terminals_own_alone() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, None);
    run_app(&mut app, vec![focus(field)]).unwrap();
    assert!(!painted(&terminal).contains(" q"));
}

#[test]
fn an_unchanged_cursor_is_not_reemitted() {
    let terminal = FakeTerminal::default();
    let (mut app, _, field) = field_app(&terminal, None);
    run_app(&mut app, vec![focus(field), Action::call(|_| {})]).unwrap();
    assert_eq!(painted(&terminal).matches(SHOW_CURSOR).count(), 1);
}

/// Painting moves the terminal's own cursor as a side effect, so a frame
/// that drew anything has to place it again even though it did not move.
#[test]
fn a_repaint_puts_the_cursor_back_after_the_painting() {
    let terminal = FakeTerminal::default();
    let (mut app, root, field) = field_app(&terminal, None);
    let repaint = Action::call(move |context| {
        context.tree.get_mut::<RecordingWidget>(root).unwrap().fill = Some('#');
        context.invalidate();
    });
    run_app(&mut app, vec![focus(field), repaint]).unwrap();
    let last = terminal.state().frames.last().unwrap().clone();
    assert!(last.rfind("\x1b[3;6H").unwrap() > last.rfind('#').unwrap());
}

/// The background is the root's resolved style unless one was given.
#[test]
fn the_background_is_the_root_widgets_style() {
    let terminal = FakeTerminal::default();
    let (app, _, _) = field_app(&terminal, Some("RecordingWidget { bg: blue }"));
    assert_eq!(app.background().bg, Some(BLUE));
    let explicit = app.with_background(DEFAULT_STYLE);
    assert_eq!(explicit.background(), DEFAULT_STYLE);
}

/// Yields to the loop in the middle of every key it handles.
struct Slow;

impl Hooks for Slow {
    async fn on_key(&mut self, context: &mut AppContext, _event: &KeyEvent) -> bool {
        tokio::task::yield_now().await; // a real yield to the loop
        context.invalidate();
        true
    }
}

/// The guarantee asynchronous handlers are most likely to break.  A handler
/// may yield to the loop mid-batch, but the render is only ever awaited from
/// the loop itself, so nothing can paint until the batch has drained.
#[test]
fn a_handler_that_awaits_still_costs_one_frame() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(Slow, RecordingWidget::default(), &terminal);
    let both = Action::Batch(vec![
        Event::Key(KeyEvent::new("a")),
        Event::Key(KeyEvent::new("b")),
    ]);
    run_app(&mut app, vec![both]).unwrap();
    // The first frame is painted before any event, so the batch is the
    // second render pass -- one pass, though both keys asked for one.  A
    // pass, not a written frame: nothing on screen changed.
    assert_eq!(recording(&app, root).renders.get(), 2);
}

// -- the double-click navkit synthesises -----------------------------------
//
// The terminal reports no such thing: SGR gives press, release and move, so
// two presses and a clock have to produce it.  `ClickTracker` is clockless on
// purpose -- it is *told* the time -- which is what lets the whole rule be
// tested here with no loop and no fake clock.

fn mouse(x: i32, y: i32, button: MouseButton, action: MouseAction) -> MouseClickEvent {
    MouseClickEvent {
        x,
        y,
        button,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

const PRESS: MouseClickEvent = MouseClickEvent {
    x: 3,
    y: 4,
    button: MouseButton::Left,
    action: MouseAction::Press,
    ctrl: false,
    alt: false,
    shift: false,
};

#[test]
fn a_second_press_at_the_same_cell_inside_the_window_is_a_double() {
    let mut tracker = ClickTracker::new(0.4);
    assert_eq!(tracker.press(&PRESS, 1.00), 1);
    assert_eq!(tracker.press(&PRESS, 1.10), 2);
}

/// The run counts upward and never restarts inside itself.
///
/// Only a count of exactly two raises anything, so a fast triple click fires
/// one double-click; restarting at 1 after each pair would have entered the
/// same directory twice.
#[test]
fn a_third_rapid_press_is_not_a_second_double_click() {
    let mut tracker = ClickTracker::new(0.4);
    let counts: Vec<u32> = [1.00, 1.10, 1.15, 1.20]
        .into_iter()
        .map(|now| tracker.press(&PRESS, now))
        .collect();
    assert_eq!(counts, [1, 2, 3, 4]);
}

#[test]
fn a_gap_longer_than_the_window_starts_a_new_run() {
    let mut tracker = ClickTracker::new(0.4);
    assert_eq!(tracker.press(&PRESS, 1.0), 1);
    assert_eq!(tracker.press(&PRESS, 1.5), 1);
}

/// The exact cell, with no tolerance: missing a double-click costs the user
/// a repeat, inventing one on the row next door opens something nobody asked
/// to open.
#[test]
fn another_cell_or_another_button_starts_a_new_run() {
    let mut tracker = ClickTracker::new(0.4);
    assert_eq!(tracker.press(&PRESS, 1.00), 1);
    let below = mouse(3, 5, MouseButton::Left, MouseAction::Press);
    assert_eq!(tracker.press(&below, 1.05), 1);
    let right = mouse(3, 5, MouseButton::Right, MouseAction::Press);
    assert_eq!(tracker.press(&right, 1.10), 1);
}

/// Two notches in one cell inside the window is the normal way to use a
/// wheel -- and the content under the pointer has just moved, so the cell no
/// longer denotes what it did.
#[test]
fn a_wheel_detent_is_not_a_click_and_ends_the_run() {
    let mut tracker = ClickTracker::new(0.4);
    let wheel = mouse(3, 4, MouseButton::WheelUp, MouseAction::Press);
    assert_eq!(tracker.press(&PRESS, 1.00), 1);
    assert_eq!(tracker.press(&wheel, 1.02), 0);
    assert_eq!(tracker.press(&PRESS, 1.04), 1);
}

#[test]
fn a_release_or_a_move_is_never_counted() {
    let mut tracker = ClickTracker::new(0.4);
    let release = mouse(3, 4, MouseButton::Left, MouseAction::Release);
    let moved = mouse(3, 4, MouseButton::Left, MouseAction::Move);
    let no_button = mouse(3, 4, MouseButton::None, MouseAction::Press);
    assert_eq!(tracker.press(&release, 1.0), 0);
    assert_eq!(tracker.press(&moved, 1.0), 0);
    assert_eq!(tracker.press(&no_button, 1.0), 0);
}

#[test]
fn a_zero_window_disables_it() {
    let mut tracker = ClickTracker::new(0.0);
    assert_eq!(
        [tracker.press(&PRESS, 1.0), tracker.press(&PRESS, 1.0)],
        [1, 1]
    );
}

fn presses(count: usize) -> Vec<Action> {
    (0..count)
        .map(|_| Action::Event(Event::MouseClick(PRESS)))
        .collect()
}

/// Additive, deliberately: suppressing the second press would take input
/// away from every `on_mouse_click` already written against the stream.
#[test]
fn a_double_click_is_delivered_as_well_as_the_press() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    run_app(&mut app, presses(2)).unwrap();
    let widget = recording(&app, root);
    assert_eq!(widget.mice, [(3, 4), (3, 4)]);
    assert_eq!(widget.doubles, [(3, 4)]);
}

/// Whether anything claimed a press says nothing about whether the user
/// clicked twice -- and Navigator's own hook claims every press in a panel,
/// so the other choice would make the feature unreachable.
#[test]
fn a_press_a_widget_consumed_still_counts_toward_a_double() {
    let terminal = FakeTerminal::default();
    let widget = RecordingWidget {
        handles: true,
        ..RecordingWidget::default()
    };
    let (mut app, root) = application(NoHooks, widget, &terminal);
    run_app(&mut app, presses(2)).unwrap();
    assert_eq!(recording(&app, root).doubles, [(3, 4)]);
}

/// Shrinking the window rather than sleeping 0.4s of real time: `run_app`
/// leaves 20ms between actions, which is twenty times too slow for this.
#[test]
fn a_slow_pair_is_two_presses_and_nothing_else() {
    let terminal = FakeTerminal::default();
    let (app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let mut app = app.with_double_click(0.001);
    run_app(&mut app, presses(2)).unwrap();
    let widget = recording(&app, root);
    assert_eq!(widget.mice, [(3, 4), (3, 4)]);
    assert!(widget.doubles.is_empty());
}

/// It re-enters `handle`, so `on_event` sees it as it sees any other.
#[test]
fn the_double_click_is_offered_to_on_event_like_any_other() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(Watching::default(), RecordingWidget::default(), &terminal);
    run_app(&mut app, presses(2)).unwrap();
    let count = |kind: &str| app.hooks.seen.iter().filter(|seen| *seen == kind).count();
    assert_eq!(count("DoubleClick"), 1);
    assert_eq!(count("MouseClick"), 2);
}

/// What bounds the recursion at one level: four presses raise one
/// double-click, not a cascade.
#[test]
fn a_double_click_is_never_counted_as_a_press() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    run_app(&mut app, presses(4)).unwrap();
    let widget = recording(&app, root);
    assert_eq!(widget.mice, [(3, 4); 4]);
    assert_eq!(widget.doubles, [(3, 4)]);
}

/// The layout moved out from under the pointer, so the cell no longer
/// denotes what it did.
#[test]
fn a_resize_forgets_the_run() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let resize = Action::Event(Event::Resize(ResizeEvent {
        width: 40,
        height: 12,
    }));
    run_app(
        &mut app,
        vec![
            Action::Event(Event::MouseClick(PRESS)),
            resize,
            Action::Event(Event::MouseClick(PRESS)),
        ],
    )
    .unwrap();
    assert!(recording(&app, root).doubles.is_empty());
}

// -- call_every: a timer delivered through the queue -------------------------

const TEN_MILLISECONDS: Duration = Duration::from_millis(10);

/// The callback shape [`Tree::call_every`] takes, for a closure that needs
/// no tree.
fn ticking(call: impl Fn() + 'static) -> impl for<'a> Fn(&'a mut Tree) -> TickFuture<'a> {
    move |_tree| {
        call();
        Box::pin(async {})
    }
}

#[test]
fn call_every_registered_before_the_loop_starts_with_it() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    let ticks = Rc::new(RefCell::new(Vec::new()));
    let seen = ticks.clone();
    app.context.tree.call_every(
        TEN_MILLISECONDS,
        ticking(move || seen.borrow_mut().push(is_dispatching())),
    );
    run_app_settling(&mut app, Vec::new(), Duration::from_millis(100)).unwrap();
    // Ran several times, and every time inside a dispatch like a handler.
    let ticks = ticks.borrow();
    assert!(ticks.len() >= 3, "{ticks:?}");
    assert!(ticks.iter().all(|&dispatching| dispatching));
}

/// Paints its count.
struct Counter {
    count: Reactive<i32>,
}

impl Widget for Counter {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.draw_text(0, 0, &self.count.get().to_string(), frame.style, None);
    }
}

#[test]
fn a_tick_that_changes_something_is_painted() {
    let terminal = FakeTerminal::default();
    let mut app = Application::new(NoHooks).with_terminal(terminal.clone());
    let count = Reactive::new(0);
    let root = app.context.tree.insert(Counter { count }, Frame::default());
    app.set_root(Some(root));
    app.context.tree.call_every(TEN_MILLISECONDS, move |tree| {
        let count = tree.get::<Counter>(root).unwrap().count;
        count.set(count.get() + 1);
        Box::pin(async {})
    });
    run_app_settling(&mut app, Vec::new(), Duration::from_millis(100)).unwrap();
    assert!(count.get() >= 3);
    assert!(terminal.state().frames.len() >= 3);
}

#[test]
fn cancel_stops_it_and_is_idempotent() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    let ticks = Rc::new(Cell::new(0));
    let seen = ticks.clone();
    let repeat = app
        .context
        .tree
        .call_every(TEN_MILLISECONDS, ticking(move || seen.set(seen.get() + 1)));
    let cancelled = repeat.clone();
    let cleared = ticks.clone();
    let cancel = Action::now(move || {
        cancelled.cancel();
        cancelled.cancel();
        cleared.set(0);
    });
    run_app_settling(&mut app, vec![cancel], Duration::from_millis(80)).unwrap();
    assert_eq!(ticks.get(), 0);
    assert!(repeat.is_cancelled());
}

#[test]
fn a_tick_already_queued_when_cancelled_is_dropped() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    let ticks = Rc::new(Cell::new(0));
    let seen = ticks.clone();
    let repeat = app.context.tree.call_every(
        Duration::from_secs(1000),
        ticking(move || seen.set(seen.get() + 1)),
    );
    let waker = app.waker();
    let cancel = Action::now(move || {
        repeat.fire(&waker); // a tick lands in the queue
        repeat.cancel(); // ...and its owner lets go before it is dispatched
    });
    run_app(&mut app, vec![cancel]).unwrap();
    assert_eq!(ticks.get(), 0);
}

#[test]
fn stopping_the_application_cancels_every_repeat() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    let repeat = app
        .context
        .tree
        .call_every(TEN_MILLISECONDS, ticking(|| {}));
    run_app(&mut app, Vec::new()).unwrap();
    assert!(repeat.is_cancelled());
    assert!(app.context.tree.repeats().is_empty());
}

#[test]
fn a_failing_tick_stops_the_application() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    app.context
        .tree
        .call_every(TEN_MILLISECONDS, ticking(|| panic!("tick")));
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        run_app_settling(&mut app, Vec::new(), Duration::from_millis(100))
    }));
    let panic = outcome.expect_err("the failure was swallowed");
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"tick"));
    assert!(!app.is_running());
    assert!(terminal.state().stopped);
}

/// A synchronous callback is refused by its type: see the `compile_fail`
/// example on `Repeats::call_every`.
#[test]
#[should_panic(expected = "call_every needs a positive interval")]
fn call_every_refuses_a_zero_interval() {
    let tree = Tree::new();
    tree.call_every(Duration::ZERO, ticking(|| {}));
}

// -- hover ---------------------------------------------------------------------

/// What mode 1003 reports for the pointer moving with no button held.
fn motion(x: i32, y: i32) -> MouseClickEvent {
    MouseClickEvent {
        x,
        y,
        button: MouseButton::None,
        action: MouseAction::Move,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

/// A root and two 20x10 widgets side by side under it, `right` made modal
/// if asked, on a running application's tree.
fn hover_tree<H: Hooks>(
    hooks: H,
    terminal: &FakeTerminal,
    right_is_modal: bool,
) -> (Application<H>, WidgetId, WidgetId, WidgetId) {
    let (mut app, root) = application(hooks, RecordingWidget::default(), terminal);
    let tree = &mut app.context.tree;
    let left = tree.insert(
        RecordingWidget::default(),
        Frame {
            width: 20,
            height: 10,
            ..Frame::default()
        },
    );
    let right = tree.insert(
        RecordingWidget::default(),
        Frame {
            x: 20,
            width: 20,
            height: 10,
            ..Frame::default()
        },
    );
    tree.geometry(right).modal.set(right_is_modal);
    tree.add(root, left);
    tree.add(root, right);
    (app, root, left, right)
}

/// What [`hovers_after`] records: the hovered widget after each motion.
type Hovers = Arc<Mutex<Vec<Option<WidgetId>>>>;

/// Each hover read in turn by a closure the loop runs.
fn hovers_after(events: &[MouseClickEvent]) -> (Vec<Action>, Hovers) {
    let hovered = Arc::new(Mutex::new(Vec::new()));
    let mut actions = Vec::new();
    for &event in events {
        actions.push(event.into());
        let hovered = hovered.clone();
        actions.push(Action::call(move |context| {
            hovered.lock().unwrap().push(context.tree.hovered());
        }));
    }
    (actions, hovered)
}

#[test]
fn the_terminal_asks_for_plain_motion() {
    use navkit::terminal::{MOUSE_OFF, MOUSE_ON};
    assert!(MOUSE_ON.contains("\x1b[?1003h"));
    assert!(MOUSE_OFF.contains("\x1b[?1003l"));
}

#[test]
fn plain_motion_moves_the_hover_and_reaches_nobody() {
    let terminal = FakeTerminal::default();
    let (mut app, root, left, right) = hover_tree(Watching::default(), &terminal, false);
    let (actions, hovered) = hovers_after(&[motion(3, 3), motion(25, 3)]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*hovered.lock().unwrap(), [Some(left), Some(right)]);
    let is_hovered = |id| app.context.tree.geometry(id).hovered.get();
    assert_eq!(
        (is_hovered(left), is_hovered(right), is_hovered(root)),
        (false, true, true)
    );
    assert!(!app.hooks.seen.contains(&"MouseClick".to_string()));
    for id in [root, left, right] {
        assert!(recording(&app, id).mice.is_empty());
    }
}

#[test]
fn a_drag_is_still_delivered() {
    let terminal = FakeTerminal::default();
    let (mut app, _, left, _) = hover_tree(NoHooks, &terminal, false);
    let drag = MouseClickEvent {
        button: MouseButton::Left,
        ..motion(3, 3)
    };
    run_app(&mut app, vec![drag.into()]).unwrap();
    assert_eq!(recording(&app, left).mice, [(3, 3)]);
}

#[test]
fn a_press_moves_the_hover_too() {
    let terminal = FakeTerminal::default();
    let (mut app, _, _, right) = hover_tree(NoHooks, &terminal, false);
    let press = MouseClickEvent {
        button: MouseButton::Left,
        action: MouseAction::Press,
        ..motion(25, 3)
    };
    run_app(&mut app, vec![press.into()]).unwrap();
    assert_eq!(app.context.tree.hovered(), Some(right));
}

#[test]
fn a_modal_confines_the_hover() {
    let terminal = FakeTerminal::default();
    let (mut app, _, _, right) = hover_tree(NoHooks, &terminal, true);
    let (actions, hovered) = hovers_after(&[motion(3, 3), motion(25, 3)]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*hovered.lock().unwrap(), [None, Some(right)]);
}

#[test]
fn removing_the_hovered_widget_clears_the_hover() {
    let terminal = FakeTerminal::default();
    let (mut app, root, left, _) = hover_tree(NoHooks, &terminal, false);
    app.context.tree.set_hovered(Some(left));
    app.context.tree.remove(root, left);
    assert_eq!(app.context.tree.hovered(), None);
}

#[test]
fn hovered_is_a_stylesheet_state_and_repaints() {
    let terminal = FakeTerminal::default();
    let (app, _, _, _) = hover_tree(NoHooks, &terminal, false);
    let mut app =
        app.with_stylesheet(parse("RecordingWidget RecordingWidget:hovered { bg: red }").unwrap());
    let tree = &app.context.tree;
    let root = tree.root().unwrap();
    let (left, right) = (tree.children(root)[0], tree.children(root)[1]);
    run_app(&mut app, vec![motion(3, 3).into()]).unwrap();
    assert_eq!(
        app.context.tree.frame(left).style.bg,
        Some(navkit::style::Color::Indexed(1))
    );
    assert_eq!(app.context.tree.frame(right).style.bg, None);
    // The frame after the motion carries the colour: no second event needed.
    assert!(terminal.state().frames.last().unwrap().contains("41m"));
}

// -- lending the terminal ------------------------------------------------------

/// Lend the terminal out from the loop; what the borrower is handed is kept.
fn lend(seen: &Arc<Mutex<Vec<Vec<u8>>>>) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let seen = seen.clone();
        context.tree.release_terminal(Box::new(move |_tree, data| {
            seen.lock().unwrap().push(data.to_vec());
            Vec::new()
        }));
    })
}

#[test]
fn nothing_is_painted_while_the_terminal_is_lent_and_all_of_it_after() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let frames = Arc::new(Mutex::new(Vec::new()));
    let count = |frames: &Arc<Mutex<Vec<(usize, bool)>>>, terminal: &FakeTerminal| {
        let (frames, terminal) = (frames.clone(), terminal.clone());
        Action::call(move |_| {
            let state = terminal.state();
            frames
                .lock()
                .unwrap()
                .push((state.frames.len(), state.suspended));
        })
    };
    run_app(
        &mut app,
        vec![
            lend(&seen),
            count(&frames, &terminal),
            Action::call(move |context| set_fill(context, root, '#')),
            Action::call(|_| {}),
            count(&frames, &terminal),
            Action::call(|context| context.tree.reclaim_terminal()),
            Action::call(|_| {}),
            count(&frames, &terminal),
        ],
    )
    .unwrap();
    let frames = frames.lock().unwrap();
    // Lent: the fill waits.  Taken back: the whole screen is sent again.
    assert_eq!(frames[0], (frames[0].0, true));
    assert_eq!(frames[1], (frames[0].0, true));
    assert!(frames[2].0 > frames[0].0 && !frames[2].1);
    assert!(terminal.state().frames.last().unwrap().contains('#'));
}

#[test]
fn a_key_decoded_while_the_terminal_is_lent_is_spelled_back_to_the_borrower() {
    let terminal = FakeTerminal::default();
    let (mut app, root) = application(NoHooks, RecordingWidget::default(), &terminal);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![lend(&seen), key("a").into(), key("enter").into()],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [b"a".to_vec(), b"\r".to_vec()]);
    assert!(recording(&app, root).keys.is_empty());
}

#[test]
fn bytes_for_the_terminal_are_written_as_they_are() {
    let terminal = FakeTerminal::default();
    let (mut app, _) = application(NoHooks, RecordingWidget::default(), &terminal);
    run_app(
        &mut app,
        vec![Action::call(|context| {
            context.tree.write_to_terminal(b"\xff$ ");
            context.tree.write_to_terminal(b"");
        })],
    )
    .unwrap();
    assert_eq!(terminal.state().relayed, [b"\xff$ ".to_vec()]);
}

#[test]
fn a_terminal_taken_back_is_repainted_whole_though_nothing_changed() {
    // The program the terminal was lent to drew over everything.
    let terminal = FakeTerminal::default();
    let filled = RecordingWidget {
        fill: Some('.'),
        ..RecordingWidget::default()
    };
    let (mut app, _) = application(NoHooks, filled, &terminal);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let before = Arc::new(Mutex::new(0));
    let (count, kept) = (before.clone(), terminal.clone());
    run_app(
        &mut app,
        vec![
            lend(&seen),
            Action::call(move |_| *count.lock().unwrap() = kept.state().frames.len()),
            Action::call(|context| context.tree.reclaim_terminal()),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let state = terminal.state();
    assert!(state.frames.len() > *before.lock().unwrap());
    assert!(state.frames.last().unwrap().contains(".........."));
}
