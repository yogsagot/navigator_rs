//! Work that outlives the handler that started it.
//!
//! Python's `tests/test_spawn.py`.  Its tests drive the loop from a
//! coroutine beside it; here [`run_app`]'s actions do: a `call` runs on the
//! loop with the context, a `now` runs from the driver while the loop is free
//! to be anywhere -- including parked inside a handler.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use navkit::events::KeyEvent;
use navkit::testing::{Action, FakeTerminal, NoHooks, run_app};
use navkit::{
    AppContext, Application, Declarations, Frame, Hooks, Surface, Tree, Widget, WidgetId,
};
use tokio::sync::Notify;

struct Painter;

impl Widget for Painter {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, '.', frame.style);
    }
}

fn painted<H: Hooks>(hooks: H, terminal: &FakeTerminal) -> (Application<H>, WidgetId) {
    let mut app = Application::new(hooks).with_terminal(terminal.clone());
    let root = app.context.tree.insert(Painter, Frame::default());
    app.set_root(Some(root));
    (app, root)
}

/// Ask for a repaint the way any change does: by restyling.
fn restyle(tree: &Tree, root: WidgetId, text: &str) {
    tree.geometry(root)
        .inline_style
        .set(Declarations::parse(text).unwrap());
}

/// The measurement the whole dialog API rests on, pinned as a fact.
///
/// The loop awaits each dispatch and only then paints, so a handler that
/// waits -- for a later keystroke, or for anything -- holds the one consumer
/// of the queue, and no frame is produced until it returns.  This is why
/// `spawn` exists, and the test is here so that a change to the loop tells us
/// the constraint has moved.  The handler restyles before it waits, so a
/// frame is owed the whole time.
#[test]
fn a_handler_that_awaits_never_paints_meanwhile() {
    let terminal = FakeTerminal::new(10, 3);
    let (mut app, root) = painted(NoHooks, &terminal);
    let waited = Rc::new(Cell::new(false));
    let handler_waited = waited.clone();
    app.context
        .tree
        .set_handler::<KeyEvent, _>(root, move |tree, _| {
            handler_waited.set(true);
            restyle(tree, root, "bg: red");
            Box::pin(async {
                tokio::time::sleep(Duration::from_millis(60)).await;
                true
            })
        });
    let before = Rc::new(Cell::new(0));
    let parked = Rc::new(Cell::new(usize::MAX));
    let (record, check) = (terminal.clone(), terminal.clone());
    let (before_written, before_read, parked_written) =
        (before.clone(), before.clone(), parked.clone());
    run_app(
        &mut app,
        vec![
            Action::now(move || before_written.set(record.state().frames.len())),
            navkit::testing::key("a").into(),
            Action::now(move || parked_written.set(check.state().frames.len())),
            Action::now(|| {}),
            Action::now(|| {}),
            Action::now(|| {}),
        ],
    )
    .unwrap();
    assert!(waited.get());
    // The handler is parked twenty milliseconds in: nothing may have painted.
    assert_eq!(parked.get(), before_read.get());
    // And once it returned, the frame it owed arrived.
    assert!(terminal.state().frames.len() > before.get());
}

#[test]
fn spawn_lets_the_frame_paint_before_the_work_finishes() {
    let terminal = FakeTerminal::new(10, 3);
    let (mut app, root) = painted(NoHooks, &terminal);
    let done = Arc::new(Notify::new());
    let answer = Arc::new(Mutex::new(None));
    let frames_while_waiting = Rc::new(Cell::new(0));
    let (work_done, release, answered, record, recorded) = (
        done.clone(),
        done.clone(),
        answer.clone(),
        terminal.clone(),
        frames_while_waiting.clone(),
    );
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                let job = context
                    .spawn(async move {
                        work_done.notified().await;
                        "answer"
                    })
                    .unwrap();
                context
                    .spawn(async move { *answered.lock().unwrap() = Some(job.await.unwrap()) })
                    .unwrap();
            }),
            Action::call(move |context| restyle(&context.tree, root, "bg: red")),
            Action::now(move || recorded.set(record.state().frames.len())),
            Action::now(move || release.notify_one()),
        ],
    )
    .unwrap();
    assert!(
        frames_while_waiting.get() >= 2,
        "the loop kept painting while work waited"
    );
    assert_eq!(*answer.lock().unwrap(), Some("answer"));
}

/// The tree holds what it spawned, so everything can be cancelled on the way
/// out, and lets go of it once it finishes.
#[test]
fn a_spawned_task_is_held_and_forgotten_again() {
    let terminal = FakeTerminal::new(10, 3);
    let (mut app, _) = painted(NoHooks, &terminal);
    let release = Arc::new(Notify::new());
    let counts = Arc::new(Mutex::new(Vec::new()));
    let (work_release, released) = (release.clone(), release.clone());
    let (held, forgotten) = (counts.clone(), counts.clone());
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                context
                    .spawn(async move { work_release.notified().await })
                    .unwrap();
                held.lock().unwrap().push(context.tree.tasks().len());
            }),
            Action::now(move || released.notify_one()),
            Action::call(move |context| forgotten.lock().unwrap().push(context.tree.tasks().len())),
        ],
    )
    .unwrap();
    assert_eq!(*counts.lock().unwrap(), [1, 0]);
}

/// Pushes to its list when dropped: a cancelled task's `finally`.
struct Guard(Arc<Mutex<Vec<&'static str>>>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("guard dropped");
    }
}

/// Records what the guard list held when `on_stop` ran.
#[derive(Default)]
struct Stopping {
    cleaned: Arc<Mutex<Vec<&'static str>>>,
    seen_at_stop: Vec<&'static str>,
}

impl Hooks for Stopping {
    async fn on_stop(&mut self, _context: &mut AppContext) {
        self.seen_at_stop = self.cleaned.lock().unwrap().clone();
    }
}

/// A dialog left open at exit tears itself down instead of leaking -- and
/// before `on_stop`, as Python cancels before it.
#[test]
fn exiting_cancels_whatever_is_still_waiting() {
    let terminal = FakeTerminal::new(10, 3);
    let hooks = Stopping::default();
    let cleaned = hooks.cleaned.clone();
    let (mut app, _) = painted(hooks, &terminal);
    let job = Arc::new(Mutex::new(None));
    let kept = job.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let guard = Guard(cleaned);
            let handle = context
                .spawn(async move {
                    let _guard = guard;
                    std::future::pending::<()>().await;
                })
                .unwrap();
            *kept.lock().unwrap() = Some(handle);
        })],
    )
    .unwrap();
    assert_eq!(*app.hooks.cleaned.lock().unwrap(), ["guard dropped"]);
    assert_eq!(app.hooks.seen_at_stop, ["guard dropped"]);
    assert!(job.lock().unwrap().as_ref().unwrap().is_finished());
    assert!(app.context.tree.tasks().is_empty());
}

#[test]
fn spawn_needs_a_running_application() {
    let terminal = FakeTerminal::new(10, 3);
    let (mut app, _) = painted(NoHooks, &terminal);
    let error = app.context.spawn(async {}).unwrap_err();
    assert!(error.to_string().contains("not running"), "{error}");
    // A tree with no application around it has no loop either.
    assert!(Tree::new().spawn(async {}).is_err());
}

#[test]
fn a_widget_spawns_through_its_tree() {
    let terminal = FakeTerminal::new(10, 3);
    let (mut app, root) = painted(NoHooks, &terminal);
    let ran = Arc::new(AtomicBool::new(false));
    let work_ran = ran.clone();
    app.context
        .tree
        .set_handler::<KeyEvent, _>(root, move |tree, _| {
            let ran = work_ran.clone();
            tree.spawn(async move { ran.store(true, Ordering::SeqCst) })
                .unwrap();
            navkit::handled(true)
        });
    run_app(&mut app, vec![navkit::testing::key("a").into()]).unwrap();
    assert!(ran.load(Ordering::SeqCst));
}

/// Not in Python's file, but its `_finished` callback's promise: a task that
/// fails stops the application and the failure carries on, rather than
/// vanishing into a handle nobody awaits.
#[test]
fn a_task_that_panics_stops_the_application() {
    let terminal = FakeTerminal::new(10, 3);
    let (mut app, _) = painted(NoHooks, &terminal);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_app(
            &mut app,
            vec![
                Action::call(|context| {
                    context.spawn(async { panic!("the work failed") }).unwrap();
                }),
                Action::now(|| {}),
            ],
        )
    }));
    let panic = outcome.unwrap_err();
    let message = panic.downcast_ref::<&str>().copied().unwrap_or_default();
    assert_eq!(message, "the work failed");
    assert!(!app.is_running());
}

/// Not Python's, whose task touches the application directly: a Rust task
/// holds no tree, so it asks the loop and awaits the answer.
#[test]
fn a_task_asks_the_loop_and_gets_its_answer() {
    let terminal = FakeTerminal::new(10, 3);
    let (mut app, root) = painted(NoHooks, &terminal);
    let answered = Arc::new(Mutex::new(None));
    let seen = answered.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let waker = context.waker();
            let seen = seen.clone();
            context
                .spawn(async move {
                    let width = waker
                        .ask(move |context| context.tree.frame(root).width)
                        .await;
                    *seen.lock().unwrap() = width;
                })
                .unwrap();
        })],
    )
    .unwrap();
    assert_eq!(*answered.lock().unwrap(), Some(10));
}
