//! Overlapping windows: the navkit pieces they need, Window, Desktop and Modal.
//!
//! Python's `test_windows.py`.  Its `handle` delivers events through the
//! application's private `_handle`; here that is `Application::handle_now`,
//! behind navkit's `testing` feature.

use std::cell::Cell;
use std::rc::Rc;

use navkit::events::{EventType, MouseAction, MouseButton};
use navkit::testing::{Action, FakeTerminal, awaited, key, run_app, settle};
use navkit::{
    Application, Container, Event, Frame, Handled, Hooks, KeyEvent, MouseClickEvent, ScreenBuffer,
    Surface, Tree, Widget, WidgetId, handled,
};
use navml::widgets::desktop::{Desktop, EmptiedEvent, OpenedEvent};
use navml::widgets::window::Chrome;
use navml::widgets::{Dialog, Modal, Window};

/// A child that can hold the keyboard, and counts the clicks it gets.
#[derive(Default)]
struct Focusable {
    clicks: u32,
    unmounted: bool,
}

impl Widget for Focusable {
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if event.action == MouseAction::Press {
            self.clicks += 1;
            tree.focus(id);
            return handled(true);
        }
        handled(false)
    }

    fn unmounting(&mut self, _id: WidgetId, _tree: &mut Tree) {
        self.unmounted = true;
    }
}

fn focusable(tree: &mut Tree, frame: Frame) -> WidgetId {
    let id = tree.insert(Focusable::default(), frame);
    tree.geometry(id).can_focus.set(true);
    id
}

fn at(x: i32, y: i32, width: i32, height: i32) -> Frame {
    Frame {
        x,
        y,
        width,
        height,
        ..Frame::default()
    }
}

fn mouse(x: i32, y: i32, action: MouseAction) -> Event {
    Event::MouseClick(MouseClickEvent {
        x,
        y,
        button: MouseButton::Left,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    })
}

fn press(x: i32, y: i32) -> Event {
    mouse(x, y, MouseAction::Press)
}

fn drag(x: i32, y: i32) -> Event {
    mouse(x, y, MouseAction::Move)
}

fn release(x: i32, y: i32) -> Event {
    mouse(x, y, MouseAction::Release)
}

fn with(name: &str, set: fn(&mut KeyEvent)) -> Event {
    let mut event = key(name);
    set(&mut event);
    Event::Key(event)
}

/// An application that adds nothing to its tree.
struct Plain;

impl Hooks for Plain {}

/// Deliver `events` through the application's own routing, in order.
fn handle(app: &mut Application<Plain>, events: impl IntoIterator<Item = Event>) {
    for event in events {
        awaited(app.handle_now(event));
    }
    settle();
}

/// A window and the one focusable child filling it.
#[derive(Clone, Copy)]
struct Win {
    id: WidgetId,
    inner: WidgetId,
}

/// A window of the given rectangle with one focusable child filling it.
fn window(tree: &mut Tree, x: i32, y: i32, width: i32, height: i32) -> Win {
    let id = Window::insert(tree, at(x, y, width, height));
    let inner = focusable(tree, at(1, 1, width - 2, height - 2));
    tree.add(id, inner);
    Win { id, inner }
}

/// An application whose root holds one desktop at row 1, 80x22.
fn desk() -> (Application<Plain>, WidgetId) {
    let mut app = Application::new(Plain).with_terminal(FakeTerminal::new(80, 24));
    let tree = &mut app.context.tree;
    let root = tree.insert(Container, Frame::default());
    let desktop = Desktop::insert(tree, Frame::default());
    tree.add(root, desktop);
    app.set_root(Some(root));
    let geometry = app.context.tree.geometry(desktop);
    geometry.y.set(1);
    geometry.height.set(22);
    settle();
    (app, desktop)
}

fn open(app: &mut Application<Plain>, desktop: WidgetId, win: Win) -> Win {
    let tree = &mut app.context.tree;
    Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, win.id));
    win
}

/// [`open`] a fresh [`window`].
fn open_new(
    app: &mut Application<Plain>,
    desktop: WidgetId,
    (x, y, width, height): (i32, i32, i32, i32),
) -> Win {
    let win = window(&mut app.context.tree, x, y, width, height);
    open(app, desktop, win)
}

fn activate(app: &mut Application<Plain>, desktop: WidgetId, win: Win) {
    let tree = &mut app.context.tree;
    Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, win.id));
}

fn active_window(app: &Application<Plain>, desktop: WidgetId) -> Option<WidgetId> {
    app.context
        .tree
        .get::<Desktop>(desktop)
        .unwrap()
        .active_window
        .get()
}

fn of(app: &Application<Plain>, win: Win) -> &Window {
    app.context.tree.get::<Window>(win.id).unwrap()
}

fn rect(app: &Application<Plain>, id: WidgetId) -> (i32, i32, i32, i32) {
    let frame = app.context.tree.frame(id);
    (frame.x, frame.y, frame.width, frame.height)
}

fn size(app: &Application<Plain>, id: WidgetId) -> (i32, i32) {
    let frame = app.context.tree.frame(id);
    (frame.width, frame.height)
}

fn position(app: &Application<Plain>, id: WidgetId) -> (i32, i32) {
    let frame = app.context.tree.frame(id);
    (frame.x, frame.y)
}

fn clicks(app: &Application<Plain>, id: WidgetId) -> u32 {
    app.context.tree.get::<Focusable>(id).unwrap().clicks
}

// -- navkit: raising, capture, painting over children ------------------------

#[test]
fn raise_child_is_a_reorder_that_keeps_the_keyboard() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    tree.set_root(Some(root));
    let (a, b) = (
        focusable(&mut tree, Frame::default()),
        focusable(&mut tree, Frame::default()),
    );
    tree.add(root, a);
    tree.add(root, b);
    tree.focus(a);
    tree.raise_child(root, a);
    assert_eq!(tree.children(root), [b, a]);
    assert!(tree.is_mounted(a) && tree.focused() == Some(a));
    assert!(!tree.get::<Focusable>(a).unwrap().unmounted);
    tree.lower_child(root, a);
    assert_eq!(tree.children(root), [a, b]);
}

/// Records what reaches it, and takes the mouse on a press.
#[derive(Default)]
struct Grabber {
    seen: Vec<(i32, i32, MouseAction)>,
}

impl Widget for Grabber {
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.seen.push((event.x, event.y, event.action));
        if event.action == MouseAction::Press {
            tree.capture_mouse(id);
        }
        handled(true)
    }
}

#[test]
fn a_captured_drag_is_delivered_wherever_the_pointer_goes() {
    let mut app = Application::new(Plain).with_terminal(FakeTerminal::new(80, 24));
    let tree = &mut app.context.tree;
    let root = tree.insert(Container, Frame::default());
    let grabber = tree.insert(Grabber::default(), Frame::default());
    tree.add(root, grabber);
    app.set_root(Some(root));
    let geometry = app.context.tree.geometry(grabber);
    geometry.x.set(10);
    geometry.y.set(5);
    geometry.width.set(4);
    geometry.height.set(2);
    handle(&mut app, [press(11, 5), drag(40, 20), release(41, 21)]);
    let seen = |app: &Application<Plain>| {
        app.context
            .tree
            .get::<Grabber>(grabber)
            .unwrap()
            .seen
            .clone()
    };
    assert_eq!(
        seen(&app),
        [
            (1, 0, MouseAction::Press),
            (30, 15, MouseAction::Move),
            (31, 16, MouseAction::Release)
        ]
    );
    assert_eq!(app.context.tree.mouse_capture(), None);
    handle(&mut app, [press(0, 0)]); // routed by position again
    assert_eq!(seen(&app).len(), 3);
}

#[test]
fn unmounting_the_holder_releases_the_mouse() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    tree.set_root(Some(root));
    let holder = tree.insert(Container, Frame::default());
    tree.add(root, holder);
    tree.capture_mouse(holder);
    tree.remove(root, holder);
    assert_eq!(tree.mouse_capture(), None);
}

struct Over;

impl Widget for Over {
    fn render_after(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.draw_text(0, 0, "X", frame.style, None);
    }
}

struct Painted;

impl Widget for Painted {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.draw_text(0, 0, "ccc", frame.style, None);
    }
}

#[test]
fn render_after_paints_over_the_children() {
    let mut tree = Tree::new();
    let over = tree.insert(Over, at(0, 0, 3, 1));
    let child = tree.insert(Painted, at(0, 0, 3, 1));
    tree.add(over, child);
    let mut buffer = ScreenBuffer::new(3, 1, navkit::style::DEFAULT_STYLE);
    tree.render_tree(over, &mut buffer);
    let row: String = (0..3).map(|x| buffer.get(x, 0).text.to_string()).collect();
    assert_eq!(row, "Xcc");
}

// -- Window and Desktop ------------------------------------------------------

#[test]
fn opening_a_window_activates_it_and_focuses_inside() {
    let (mut app, desktop) = desk();
    let first = open_new(&mut app, desktop, (2, 2, 30, 10));
    assert_eq!(active_window(&app, desktop), Some(first.id));
    assert!(of(&app, first).active.get());
    assert_eq!(app.context.tree.focused(), Some(first.inner));
    let second = open_new(&mut app, desktop, (20, 5, 30, 10));
    assert_eq!(app.context.tree.children(desktop).last(), Some(&second.id));
    assert!(!of(&app, first).active.get());
    assert_eq!(app.context.tree.focused(), Some(second.inner));
}

#[test]
fn a_press_on_a_background_window_raises_it_and_still_reaches_the_child() {
    let (mut app, desktop) = desk();
    let back = open_new(&mut app, desktop, (0, 0, 30, 10));
    let front = open_new(&mut app, desktop, (40, 0, 30, 10));
    // Desktop row 5 is screen row 6; x 5 is inside `back` only.
    handle(&mut app, [press(5, 6), release(5, 6)]);
    assert_eq!(active_window(&app, desktop), Some(back.id));
    assert_eq!(app.context.tree.children(desktop).last(), Some(&back.id));
    assert_eq!(clicks(&app, back.inner), 1); // the first click was not swallowed
    assert_eq!(app.context.tree.focused(), Some(back.inner));
    assert!(!of(&app, front).active.get());
}

/// A press or release of `button` at `x`, `y`.
fn button_mouse(x: i32, y: i32, action: MouseAction, button: MouseButton) -> Event {
    let Event::MouseClick(event) = mouse(x, y, action) else {
        unreachable!()
    };
    Event::MouseClick(MouseClickEvent { button, ..event })
}

#[test]
fn a_click_nothing_claims_does_not_fall_through_to_the_window_behind() {
    let (mut app, desktop) = desk();
    open_bare(&mut app, desktop, at(0, 0, 30, 10));
    let front = open_bare(&mut app, desktop, at(0, 0, 30, 10));
    // Nothing in either window takes a right click; it used to reach `back`
    // and raise it, so each right click swapped the two.
    for _ in 0..2 {
        handle(
            &mut app,
            [
                button_mouse(5, 6, MouseAction::Press, MouseButton::Right),
                button_mouse(5, 6, MouseAction::Release, MouseButton::Right),
            ],
        );
        assert_eq!(active_window(&app, desktop), Some(front));
    }
}

/// Beyond Python's (a mutation showed it uncaught): a double click is claimed
/// too, so one on the front window's body does not zoom the window whose
/// title lies under it.
#[test]
fn a_double_click_nothing_claims_does_not_fall_through_either() {
    let (mut app, desktop) = desk();
    let back = open_bare(&mut app, desktop, at(0, 2, 30, 10));
    open_bare(&mut app, desktop, at(0, 0, 30, 10));
    // Desktop row 2, screen row 3: `back`'s title, under `front`'s body.
    handle(
        &mut app,
        [press(5, 3), release(5, 3), press(5, 3), release(5, 3)],
    );
    assert!(!app.context.tree.get::<Window>(back).unwrap().zoomed.get());
}

#[test]
fn activation_hands_back_the_focus_a_window_had() {
    let (mut app, desktop) = desk();
    let back = open_new(&mut app, desktop, (0, 0, 30, 10));
    let tree = &mut app.context.tree;
    let other = focusable(tree, at(1, 8, 5, 1));
    tree.add(back.id, other);
    tree.focus(other);
    open_new(&mut app, desktop, (40, 0, 30, 10));
    activate(&mut app, desktop, back);
    assert_eq!(app.context.tree.focused(), Some(other));
}

#[test]
fn dragging_the_title_moves_the_window() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (10, 5, 30, 10));
    // Title row is desktop row 5, screen row 6; grab it at column 15.
    handle(
        &mut app,
        [press(15, 6), drag(25, 9), drag(26, 10), release(26, 10)],
    );
    assert_eq!(rect(&app, win.id), (21, 9, 30, 10));
}

#[test]
fn a_drag_leaves_the_title_on_the_desktop() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (10, 5, 30, 10));
    handle(
        &mut app,
        [press(15, 6), drag(15, 0), drag(-60, 60), release(-60, 60)],
    );
    let (x, y, width, _) = rect(&app, win.id);
    assert_eq!(y, app.context.tree.frame(desktop).height - 1);
    assert_eq!(x, 8 - width);
}

#[test]
fn dragging_the_grip_resizes_down_to_the_minimum() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (10, 5, 30, 10));
    let (corner_x, corner_y) = (10 + 29, 1 + 5 + 9);
    assert_eq!(of(&app, win).chrome_hit(29, 9), Some(Chrome::Resize));
    handle(
        &mut app,
        [press(corner_x, corner_y), drag(corner_x + 5, corner_y + 2)],
    );
    assert_eq!(size(&app, win.id), (35, 12));
    handle(&mut app, [drag(0, 0), release(0, 0)]);
    let window = of(&app, win);
    let minimum = (window.min_width.get(), window.min_height.get());
    assert_eq!(size(&app, win.id), minimum);
}

#[test]
fn zoom_fills_the_desktop_and_restore_puts_it_back() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (10, 5, 30, 10));
    let zoom_x = 10 + 30 - 5;
    assert_eq!(of(&app, win).chrome_hit(30 - 5, 0), Some(Chrome::Zoom));
    handle(&mut app, [press(zoom_x, 6), release(zoom_x, 6)]);
    assert!(of(&app, win).zoomed.get());
    assert_eq!(rect(&app, win.id), (0, 0, 80, 22));
    // A zoomed window follows the desktop when the terminal is resized.
    let geometry = app.context.tree.geometry(desktop);
    geometry.width.set(100);
    geometry.height.set(30);
    settle();
    assert_eq!(size(&app, win.id), (100, 30));
    Window::with(&mut app.context.tree, win.id, |on, _| on.toggle_zoom());
    assert_eq!(rect(&app, win.id), (10, 5, 30, 10));
}

#[test]
fn a_double_click_on_the_title_zooms() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (10, 5, 30, 10));
    handle(
        &mut app,
        [press(15, 6), release(15, 6), press(15, 6), release(15, 6)],
    );
    assert!(of(&app, win).zoomed.get());
    assert_eq!(app.context.tree.mouse_capture(), None);
    handle(
        &mut app,
        [press(15, 1), release(15, 1), press(15, 1), release(15, 1)],
    );
    assert!(!of(&app, win).zoomed.get());
    assert_eq!(rect(&app, win.id), (10, 5, 30, 10));
}

#[test]
fn a_single_click_on_a_zoomed_title_does_not_unzoom() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (10, 5, 30, 10));
    Window::with(&mut app.context.tree, win.id, |on, _| on.toggle_zoom());
    handle(&mut app, [press(15, 1), release(15, 1)]);
    assert!(of(&app, win).zoomed.get());
    assert_eq!(app.context.tree.mouse_capture(), None);
}

#[test]
fn dragging_a_zoomed_title_unzooms_under_the_pointer() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (10, 5, 30, 10));
    Window::with(&mut app.context.tree, win.id, |on, _| on.toggle_zoom());
    handle(&mut app, [press(15, 1), drag(20, 4)]);
    assert!(!of(&app, win).zoomed.get());
    assert_eq!(rect(&app, win.id), (5, 3, 30, 10));
    handle(&mut app, [drag(22, 4), release(22, 4)]);
    assert_eq!(position(&app, win.id), (7, 3));
    assert_eq!(app.context.tree.mouse_capture(), None);
}

#[test]
fn the_close_icon_closes_and_the_next_window_takes_over() {
    let (mut app, desktop) = desk();
    let under = open_new(&mut app, desktop, (0, 0, 30, 10));
    let top = open_new(&mut app, desktop, (5, 3, 30, 10));
    assert_eq!(of(&app, top).chrome_hit(2, 0), Some(Chrome::Close));
    handle(&mut app, [press(5 + 2, 1 + 3), release(5 + 2, 1 + 3)]);
    assert_eq!(app.context.tree.parent(top.id), None);
    assert_eq!(active_window(&app, desktop), Some(under.id));
    assert_eq!(app.context.tree.focused(), Some(under.inner));
}

#[test]
fn an_inactive_window_s_icons_are_not_there_to_click() {
    let (mut app, desktop) = desk();
    let back = open_new(&mut app, desktop, (0, 0, 30, 10));
    open_new(&mut app, desktop, (40, 0, 30, 10));
    assert!(of(&app, back).icons().is_empty());
    handle(&mut app, [press(2, 1), release(2, 1)]); // where the close icon would be
    assert_eq!(app.context.tree.parent(back.id), Some(desktop)); // raised, not closed
    assert_eq!(active_window(&app, desktop), Some(back.id));
}

#[test]
fn closing_the_last_window_says_so() {
    let mut app = Application::new(Plain).with_terminal(FakeTerminal::new(80, 24));
    let tree = &mut app.context.tree;
    let root = tree.insert(Container, Frame::default());
    let desktop = Desktop::insert(tree, Frame::default());
    tree.add(root, desktop);
    let heard = Rc::new(Cell::new(0));
    let count = heard.clone();
    tree.set_handler::<EmptiedEvent, _>(root, move |_, _| {
        count.set(count.get() + 1);
        handled(true)
    });
    app.set_root(Some(root));
    let win = open_new(&mut app, desktop, (0, 0, 30, 10));
    run_app(
        &mut app,
        vec![
            Action::call(move |context| Window::close(&mut context.tree, win.id)),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert_eq!(active_window(&app, desktop), None);
    assert_eq!(heard.get(), 1);
}

#[test]
fn a_desktop_declares_what_it_emits() {
    let mut tree = Tree::new();
    let desktop = Desktop::insert(&mut tree, Frame::default());
    let declared = tree.get::<Desktop>(desktop).unwrap().emits();
    assert_eq!(
        declared,
        [
            EventType::of::<OpenedEvent>(),
            EventType::of::<EmptiedEvent>()
        ]
    );
}

#[test]
fn the_window_keys() {
    let (mut app, desktop) = desk();
    let first = open_new(&mut app, desktop, (0, 0, 30, 10));
    let second = open_new(&mut app, desktop, (20, 5, 30, 10));
    // DOS Navigator's cmNext and cmPrev keys, F9 and Shift+F9.
    handle(&mut app, [with("f9", |_| {})]);
    assert_eq!(active_window(&app, desktop), Some(first.id));
    handle(&mut app, [with("f9", |key| key.shift = true)]);
    assert_eq!(active_window(&app, desktop), Some(second.id));
    handle(&mut app, [with("f9", |key| key.shift = true)]);
    assert_eq!(active_window(&app, desktop), Some(first.id));
    handle(&mut app, [with("f6", |key| key.ctrl = true)]);
    // Ctrl+F6 is no window key any more.
    assert_eq!(active_window(&app, desktop), Some(first.id));
    handle(
        &mut app,
        [with("z", |key| {
            key.char = Some('z');
            key.alt = true;
        })],
    );
    assert!(of(&app, first).zoomed.get());
    handle(&mut app, [with("f4", |key| key.ctrl = true)]);
    assert_eq!(app.context.tree.parent(first.id), None);
    assert_eq!(active_window(&app, desktop), Some(second.id));
}

#[test]
fn keyboard_move_mode_moves_resizes_and_escape_undoes() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (10, 5, 30, 10));
    handle(&mut app, [with("f5", |key| key.ctrl = true)]);
    assert!(of(&app, win).moving());
    assert_eq!(app.context.tree.focused(), Some(win.id));
    handle(
        &mut app,
        [
            Event::Key(key("right")),
            Event::Key(key("down")),
            with("right", |key| key.shift = true),
        ],
    );
    let (x, y, width, _) = rect(&app, win.id);
    assert_eq!((x, y, width), (11, 6, 31));
    handle(&mut app, [Event::Key(key("escape"))]);
    assert!(!of(&app, win).moving());
    let (x, y, width, _) = rect(&app, win.id);
    assert_eq!((x, y, width), (10, 5, 30));
    assert_eq!(app.context.tree.focused(), Some(win.inner));
    handle(
        &mut app,
        [
            with("f5", |key| key.ctrl = true),
            Event::Key(key("left")),
            Event::Key(key("enter")),
        ],
    );
    assert_eq!(rect(&app, win.id).0, 9);
    assert_eq!(app.context.tree.focused(), Some(win.inner));
}

/// A window with nothing inside, opened on `desktop`.
fn open_bare(app: &mut Application<Plain>, desktop: WidgetId, frame: Frame) -> WidgetId {
    let tree = &mut app.context.tree;
    let bare = Window::insert(tree, frame);
    Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, bare));
    bare
}

/// With no focus at all a key reaches no widget, so the desktop's window
/// keys would be dead while such a window is on top.
#[test]
fn a_window_with_nothing_to_focus_holds_the_keyboard_itself() {
    let (mut app, desktop) = desk();
    let first = open_new(&mut app, desktop, (0, 0, 30, 10));
    let bare = open_bare(&mut app, desktop, at(10, 5, 30, 10));
    assert_eq!(app.context.tree.focused(), Some(bare));
    // Next window still works from it ...
    handle(&mut app, [Event::Key(key("f9"))]);
    assert_eq!(active_window(&app, desktop), Some(first.id));
    assert_eq!(app.context.tree.focused(), Some(first.inner));
    // ... and it gets the keyboard back,
    handle(&mut app, [Event::Key(key("f9"))]);
    assert_eq!(app.context.tree.focused(), Some(bare));
    // as does Close.
    handle(&mut app, [with("f4", |key| key.ctrl = true)]);
    assert_eq!(app.context.tree.parent(bare), None);
    assert_eq!(app.context.tree.focused(), Some(first.inner));
}

#[test]
fn a_bare_window_keeps_the_keyboard_through_move_mode() {
    let (mut app, desktop) = desk();
    let bare = open_bare(&mut app, desktop, at(10, 5, 30, 10));
    handle(
        &mut app,
        [
            with("f5", |key| key.ctrl = true),
            Event::Key(key("right")),
            Event::Key(key("enter")),
        ],
    );
    let tree = &app.context.tree;
    assert_eq!(rect(&app, bare).0, 11);
    assert!(!tree.get::<Window>(bare).unwrap().moving());
    assert_eq!(tree.focused(), Some(bare));
    assert!(tree.geometry(bare).can_focus.get());
    handle(
        &mut app,
        [with("f5", |key| key.ctrl = true), Event::Key(key("escape"))],
    );
    assert_eq!(app.context.tree.focused(), Some(bare));
}

#[test]
fn a_window_that_gains_a_control_hands_it_the_keyboard() {
    let (mut app, desktop) = desk();
    let first = open_new(&mut app, desktop, (0, 0, 30, 10));
    let bare = open_bare(&mut app, desktop, at(10, 5, 30, 10));
    let tree = &mut app.context.tree;
    let inner = focusable(tree, at(1, 1, 5, 1));
    tree.add(bare, inner);
    Desktop::with(tree, desktop, |on, tree| {
        on.activate(desktop, tree, first.id)
    });
    Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, bare));
    assert_eq!(tree.focused(), Some(inner));
    assert!(!tree.geometry(bare).can_focus.get());
}

/// Python's overridable `take_keyboard()`: the desktop asks it after saving
/// what the window below had, so closing the window gives that back.
#[test]
fn a_window_told_how_to_take_the_keyboard_is_asked_on_activation() {
    let (mut app, desktop) = desk();
    let back = open_new(&mut app, desktop, (0, 0, 30, 10));
    let tree = &mut app.context.tree;
    let other = focusable(tree, at(1, 8, 5, 1));
    tree.add(back.id, other);
    tree.focus(other);
    let front = window(tree, 40, 0, 30, 10);
    let second = focusable(tree, at(1, 8, 5, 1));
    tree.add(front.id, second);
    tree.get_mut::<Window>(front.id)
        .unwrap()
        .set_take_keyboard(move |tree, _| {
            tree.focus(second);
        });
    open(&mut app, desktop, front);
    assert_eq!(app.context.tree.focused(), Some(second));
    handle(&mut app, [with("f4", |key| key.ctrl = true)]);
    assert_eq!(active_window(&app, desktop), Some(back.id));
    assert_eq!(app.context.tree.focused(), Some(other));
}

/// A window with three controls whose `take_keyboard` picks the last.
fn window_taking_its_last(tree: &mut Tree, x: i32) -> (Win, WidgetId, WidgetId) {
    let win = window(tree, x, 0, 30, 10);
    let third = focusable(tree, at(1, 7, 5, 1));
    tree.add(win.id, third);
    let last = focusable(tree, at(1, 8, 5, 1));
    tree.add(win.id, last);
    tree.get_mut::<Window>(win.id)
        .unwrap()
        .set_take_keyboard(move |tree, _| {
            tree.focus(last);
        });
    (win, third, last)
}

/// A press activates a window while it is out of the tree, so the desktop
/// asks the copy it kept when the window was opened.
#[test]
fn a_press_asks_the_take_keyboard_of_a_lifted_window() {
    let (mut app, desktop) = desk();
    let (back, third, last) = window_taking_its_last(&mut app.context.tree, 0);
    open(&mut app, desktop, back);
    app.context.tree.focus(back.inner);
    open_new(&mut app, desktop, (40, 0, 30, 10));
    // What it had is gone, so it is asked again.
    app.context.tree.remove(back.id, back.inner);
    handle(&mut app, [press(20, 3), release(20, 3)]);
    assert_eq!(active_window(&app, desktop), Some(back.id));
    assert_ne!(app.context.tree.focused(), Some(third));
    assert_eq!(app.context.tree.focused(), Some(last));
}

/// Leaving move mode with what had the keyboard gone asks the window too.
#[test]
fn move_mode_ends_through_the_window_s_take_keyboard() {
    let (mut app, desktop) = desk();
    let (win, third, last) = window_taking_its_last(&mut app.context.tree, 0);
    open(&mut app, desktop, win);
    app.context.tree.focus(third);
    handle(&mut app, [with("f5", |key| key.ctrl = true)]);
    app.context.tree.remove(win.id, third);
    handle(&mut app, [Event::Key(key("enter"))]);
    assert_eq!(app.context.tree.focused(), Some(last));
}

/// Python's `list_name()`: the title, unless the window was told better.
#[test]
fn a_window_is_listed_by_its_title_unless_told_otherwise() {
    let (mut app, desktop) = desk();
    let win = open_new(&mut app, desktop, (0, 0, 30, 10));
    let tree = &mut app.context.tree;
    assert_eq!(Window::list_name(tree, win.id), "");
    tree.get::<Window>(win.id)
        .unwrap()
        .title
        .set("Editor".to_string());
    assert_eq!(Window::list_name(tree, win.id), "Editor");
    tree.get_mut::<Window>(win.id)
        .unwrap()
        .set_list_name(|_, _| "elsewhere".to_string());
    assert_eq!(Window::list_name(tree, win.id), "elsewhere");
}

// -- Modal -------------------------------------------------------------------

#[test]
fn a_modal_is_centred_and_stays_centred() {
    let (mut app, _desktop) = desk();
    let tree = &mut app.context.tree;
    let modal = Modal::insert(tree, Frame::default());
    let own = tree.get::<Modal>(modal).unwrap();
    own.modal_width.set(20);
    own.modal_height.set(6);
    tree.overlay(modal);
    settle();
    assert_eq!(rect(&app, modal), (30, 9, 20, 6));
    let root = app.context.tree.root().unwrap();
    let geometry = app.context.tree.geometry(root);
    geometry.width.set(100);
    geometry.height.set(30);
    settle();
    assert_eq!(position(&app, modal), (40, 12));
}

#[test]
fn a_modal_sits_above_every_window_and_blocks_what_is_outside() {
    let (mut app, desktop) = desk();
    let back = open_new(&mut app, desktop, (0, 0, 30, 10));
    let front = open_new(&mut app, desktop, (40, 0, 30, 10));
    let tree = &mut app.context.tree;
    let dialog = Dialog::insert(tree, Frame::default());
    let own = tree.get::<Dialog>(dialog).unwrap();
    own.modal_width.set(20);
    own.modal_height.set(6);
    tree.overlay(dialog);
    settle();
    assert_eq!(app.context.tree.modal(), Some(dialog));
    // A click on the background window reaches nothing: it is not raised.
    handle(&mut app, [press(5, 6), release(5, 6)]);
    assert_eq!(active_window(&app, desktop), Some(front.id));
    assert_eq!(clicks(&app, back.inner), 0);
    // A drag on the modal's title does not move it.
    let (x, y) = position(&app, dialog);
    handle(&mut app, [press(x + 3, y), drag(0, 0), release(0, 0)]);
    assert_eq!(position(&app, dialog), (30, 9));
    // Raising a window under a modal leaves the modal on top.
    activate(&mut app, desktop, back);
    let root = app.context.tree.root().unwrap();
    assert_eq!(app.context.tree.children(root).last(), Some(&dialog));
    assert_ne!(app.context.tree.focused(), Some(back.inner));
}

// -- Window > Tile, Cascade, Close all ---------------------------------------

/// [`open_new`], then `set` on the window before anything reads it.
fn open_with(
    app: &mut Application<Plain>,
    desktop: WidgetId,
    rectangle: (i32, i32, i32, i32),
    set: impl FnOnce(&Window),
) -> Win {
    let (x, y, width, height) = rectangle;
    let win = window(&mut app.context.tree, x, y, width, height);
    set(app.context.tree.get::<Window>(win.id).unwrap());
    open(app, desktop, win)
}

fn rects(app: &Application<Plain>, windows: &[Win]) -> Vec<(i32, i32, i32, i32)> {
    windows.iter().map(|win| rect(app, win.id)).collect()
}

#[test]
fn tile_shares_the_desktop_as_dos_navigator_did() {
    for (count, expected) in [
        (1, vec![(0, 0, 80, 22)]),
        // More rows than columns: TileColumnsFirst was never set.
        (2, vec![(0, 0, 80, 11), (0, 11, 80, 11)]),
        (3, vec![(0, 0, 80, 7), (0, 7, 80, 7), (0, 14, 80, 8)]),
        (
            4,
            vec![
                (0, 0, 40, 11),
                (0, 11, 40, 11),
                (40, 0, 40, 11),
                (40, 11, 40, 11),
            ],
        ),
        // The column the grid cannot fill evenly takes a row more.
        (
            5,
            vec![
                (0, 0, 40, 11),
                (0, 11, 40, 11),
                (40, 0, 40, 7),
                (40, 7, 40, 7),
                (40, 14, 40, 8),
            ],
        ),
    ] {
        let (mut app, desktop) = desk();
        let windows: Vec<Win> = (0..count)
            .map(|i| open_new(&mut app, desktop, (3 * i, i, 30, 10)))
            .collect();
        let top = active_window(&app, desktop);
        Desktop::tile(&app.context.tree, desktop);
        settle();
        // The bottom window gets the first tile, and the z-order is left alone.
        assert_eq!(rects(&app, &windows), expected, "{count} windows");
        let ids: Vec<WidgetId> = windows.iter().map(|win| win.id).collect();
        assert_eq!(Desktop::windows(&app.context.tree, desktop), ids);
        assert_eq!(active_window(&app, desktop), top);
    }
}

#[test]
fn every_window_is_tileable_unless_it_says_not() {
    let mut tree = Tree::new();
    let id = Window::insert(&mut tree, Frame::default());
    assert!(tree.get::<Window>(id).unwrap().tileable.get());
}

#[test]
fn tile_leaves_untileable_windows_and_unzooms_the_others() {
    let (mut app, desktop) = desk();
    let zoomed = open_new(&mut app, desktop, (0, 0, 30, 10));
    Window::with(&mut app.context.tree, zoomed.id, |on, _| on.toggle_zoom());
    let other = open_with(&mut app, desktop, (5, 5, 30, 10), |window| {
        window.tileable.set(false)
    });
    Desktop::tile(&app.context.tree, desktop);
    settle();
    assert!(!of(&app, zoomed).zoomed.get());
    assert_eq!(rect(&app, zoomed.id), (0, 0, 80, 22));
    assert_eq!(rect(&app, other.id), (5, 5, 30, 10));
}

#[test]
fn cascade_steps_equal_windows_so_a_raised_one_hides_none_above_it() {
    let (mut app, desktop) = desk();
    let windows: Vec<Win> = (0..3)
        .map(|_| open_new(&mut app, desktop, (10, 5, 30, 10)))
        .collect();
    Desktop::cascade(&app.context.tree, desktop);
    settle();
    // One size for all; only the top window reaches the desktop's corner.
    assert_eq!(
        rects(&app, &windows),
        [(0, 0, 78, 20), (1, 1, 78, 20), (2, 2, 78, 20)]
    );
}

#[test]
fn cascade_is_refused_when_the_minimum_size_does_not_fit() {
    let (mut app, desktop) = desk();
    let windows: Vec<Win> = (0..3)
        .map(|_| {
            open_with(&mut app, desktop, (10, 1, 30, 20), |window| {
                window.min_height.set(21)
            })
        })
        .collect();
    let before = rects(&app, &windows);
    Desktop::cascade(&app.context.tree, desktop);
    settle();
    assert_eq!(rects(&app, &windows), before);
    for win in &windows {
        // Exactly the 22 - 2 a three-window cascade leaves.
        of(&app, *win).min_height.set(20);
    }
    Desktop::cascade(&app.context.tree, desktop);
    settle();
    assert_eq!(
        rects(&app, &windows),
        [(0, 0, 78, 20), (1, 1, 78, 20), (2, 2, 78, 20)]
    );
}

#[test]
fn close_all_closes_every_closable_window() {
    let mut app = Application::new(Plain).with_terminal(FakeTerminal::new(80, 24));
    let tree = &mut app.context.tree;
    let root = tree.insert(Container, Frame::default());
    let desktop = Desktop::insert(tree, Frame::default());
    tree.add(root, desktop);
    let heard = Rc::new(Cell::new(0));
    let count = heard.clone();
    tree.set_handler::<EmptiedEvent, _>(root, move |_, _| {
        count.set(count.get() + 1);
        handled(true)
    });
    app.set_root(Some(root));
    let stays = open_with(&mut app, desktop, (0, 0, 30, 10), |window| {
        window.closable.set(false)
    });
    open_new(&mut app, desktop, (5, 5, 30, 10));
    open_new(&mut app, desktop, (10, 8, 30, 10));
    let close_all = move |context: &mut navkit::AppContext| {
        Desktop::with(&mut context.tree, desktop, |on, tree| {
            on.close_all(desktop, tree)
        });
    };
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let look = seen.clone();
    run_app(
        &mut app,
        vec![
            Action::call(close_all),
            Action::call(move |context| {
                let tree = &context.tree;
                let active = tree.get::<Desktop>(desktop).unwrap().active_window.get();
                look.lock()
                    .unwrap()
                    .push((Desktop::windows(tree, desktop), active));
                tree.find::<Window>(stays.id).unwrap().closable.set(true);
            }),
            Action::call(close_all),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(vec![stays.id], Some(stays.id))]);
    assert!(Desktop::windows(&app.context.tree, desktop).is_empty());
    assert_eq!(heard.get(), 1);
}

#[test]
fn tile_cascade_and_close_all_need_a_window_that_consents() {
    use navkit::commands::Command;
    use navml::commands::{CascadeWindows, CloseAllWindows, TileWindows};

    let (mut app, desktop) = desk();
    let commands: [&dyn Command; 3] = [&TileWindows, &CascadeWindows, &CloseAllWindows];
    let enabled = |app: &Application<Plain>| -> Vec<bool> {
        let tree = &app.context.tree;
        let on = tree.get::<Desktop>(desktop).unwrap();
        commands
            .iter()
            .map(|&command| on.enables(desktop, tree, command))
            .collect()
    };
    assert_eq!(enabled(&app), [false, false, false]);
    open_with(&mut app, desktop, (0, 0, 30, 10), |window| {
        window.closable.set(false);
        window.tileable.set(false);
    });
    assert_eq!(enabled(&app), [false, false, false]);
    open_new(&mut app, desktop, (5, 5, 30, 10));
    assert_eq!(enabled(&app), [true, true, true]);
}
