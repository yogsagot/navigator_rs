//! The widget tree: parenting, geometry, event dispatch and emitted events.
//!
//! Python's checks that a synchronous `on_*` is refused -- at class creation,
//! and when an assigned one is called -- are the compiler's here: a handler
//! returns a `Handled` future, and the `compile_fail` examples on
//! `navkit::widget::Handled` show both refusals.  Python's test that a plain
//! attribute named `on_something` is not mistaken for a handler has no
//! counterpart, since nothing here goes by name.
//!
//! Python's `test_application_is_none_outside_a_running_app` has no
//! counterpart: a widget reaches nothing but the tree it lives in, and
//! invalidating a tree outside an application only sets its flag (checked
//! below).

use std::cell::RefCell;
use std::rc::Rc;

use navkit::events::{CustomEvent, DoubleClickEvent, Event, MouseAction, MouseButton};
use navkit::reactive::flush_effects;
use navkit::style::{Color, DEFAULT_STYLE, SHADOW};
use navkit::stylesheet::parse;
use navkit::testing::{Action, FakeTerminal, NoHooks, RecordingWidget, awaited, run_app};
use navkit::{
    Application, Container, Declarations, Frame, Handled, KeyEvent, MouseClickEvent, ScreenBuffer,
    Style, Surface, Tree, Widget, WidgetId, handled,
};

fn frame(x: i32, y: i32, width: i32, height: i32) -> Frame {
    Frame {
        x,
        y,
        width,
        height,
        ..Frame::default()
    }
}

fn recording(tree: &Tree, id: WidgetId) -> &RecordingWidget {
    tree.get::<RecordingWidget>(id).expect("a RecordingWidget")
}

fn recording_mut(tree: &mut Tree, id: WidgetId) -> &mut RecordingWidget {
    tree.get_mut::<RecordingWidget>(id)
        .expect("a RecordingWidget")
}

fn click(x: i32, y: i32) -> MouseClickEvent {
    MouseClickEvent {
        x,
        y,
        button: MouseButton::Left,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

#[test]
fn add_sets_the_parent() {
    let mut tree = Tree::new();
    let parent = tree.insert(Container, Frame::default());
    let child = tree.insert(Container, Frame::default());
    tree.add(parent, child);
    assert_eq!(tree.parent(child), Some(parent));
    assert_eq!(tree.children(parent), [child]);
}

#[test]
fn adding_to_a_new_parent_reparents() {
    let mut tree = Tree::new();
    let first = tree.insert(Container, Frame::default());
    let second = tree.insert(Container, Frame::default());
    let child = tree.insert_child(first, Container, Frame::default());
    tree.add(second, child);
    assert!(tree.children(first).is_empty());
    assert_eq!(tree.children(second), [child]);
    assert_eq!(tree.parent(child), Some(second));
}

#[test]
fn insert_child_adds_to_the_tree() {
    let mut tree = Tree::new();
    let parent = tree.insert(Container, Frame::default());
    let child = tree.insert_child(parent, Container, Frame::default());
    assert_eq!(tree.children(parent), [child]);
}

#[test]
fn remove() {
    let mut tree = Tree::new();
    let parent = tree.insert(Container, Frame::default());
    let child = tree.insert_child(parent, Container, Frame::default());
    tree.remove(parent, child);
    assert!(tree.children(parent).is_empty());
    assert_eq!(tree.parent(child), None);
}

#[test]
fn remove_ignores_a_stranger() {
    let mut tree = Tree::new();
    let parent = tree.insert(Container, Frame::default());
    let stranger = tree.insert(Container, Frame::default());
    tree.remove(parent, stranger); // must not panic
    assert!(tree.children(parent).is_empty());
}

#[test]
fn contains() {
    let frame = frame(2, 3, 4, 2);
    assert!(frame.contains(2, 3));
    assert!(frame.contains(5, 4));
    assert!(!frame.contains(1, 3));
    assert!(!frame.contains(6, 3));
    assert!(!frame.contains(2, 5));
}

#[test]
fn layout_cascades_to_children() {
    let mut tree = Tree::new();
    let parent = tree.insert(Container, Frame::default());
    let child = tree.insert_child(parent, Container, Frame::default());
    tree.layout(parent, 20, 10);
    assert_eq!(
        (tree.frame(parent).width, tree.frame(parent).height),
        (20, 10)
    );
    assert_eq!(
        (tree.frame(child).width, tree.frame(child).height),
        (20, 10)
    );
}

#[test]
fn render_tree_paints_children_over_the_parent() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::new('-'), frame(0, 0, 4, 1));
    tree.insert_child(parent, RecordingWidget::new('#'), frame(1, 0, 2, 1));
    let mut buffer = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
    tree.render_tree(parent, &mut buffer);
    let row: String = (0..4).map(|x| buffer.get(x, 0).text.to_string()).collect();
    assert_eq!(row, "-##-");
}

#[test]
fn invisible_widgets_and_their_children_are_skipped() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::new('-'), frame(0, 0, 4, 1));
    let child = tree.insert_child(parent, RecordingWidget::new('#'), frame(0, 0, 4, 1));
    tree.geometry(parent).visible.set(false);
    tree.render_tree(parent, &mut ScreenBuffer::new(4, 1, DEFAULT_STYLE));
    assert_eq!(
        (
            recording(&tree, parent).renders.get(),
            recording(&tree, child).renders.get()
        ),
        (0, 0)
    );
}

#[test]
fn keys_go_to_the_focused_widget_and_not_its_siblings() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), Frame::default());
    let lower = tree.insert_child(parent, RecordingWidget::default(), Frame::default());
    let upper = tree.insert_child(parent, RecordingWidget::default(), Frame::default());
    tree.set_root(Some(parent));
    tree.geometry(lower).can_focus.set(true);
    tree.focus(lower);
    assert!(awaited(tree.dispatch_key(parent, &KeyEvent::new("a"))));
    assert_eq!(recording(&tree, lower).keys, ["a"]);
    assert!(recording(&tree, upper).keys.is_empty());
    assert!(recording(&tree, parent).keys.is_empty());
}

#[test]
fn unhandled_keys_fall_through_to_the_parent() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), Frame::default());
    let child = tree.insert_child(parent, RecordingWidget::default(), Frame::default());
    tree.set_root(Some(parent));
    tree.geometry(child).can_focus.set(true);
    tree.focus(child);
    recording_mut(&mut tree, child).handles = false;
    awaited(tree.dispatch_key(parent, &KeyEvent::new("a")));
    assert_eq!(recording(&tree, child).keys, ["a"]);
    assert_eq!(recording(&tree, parent).keys, ["a"]);
}

/// Touring every descendant until one claimed the key was the old way.  A
/// key belongs to whatever holds the keyboard, and when nothing does, only
/// the widget it was dispatched on is asked.
#[test]
fn with_nothing_focused_a_key_reaches_nobody_in_the_tree() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), Frame::default());
    let child = tree.insert_child(parent, RecordingWidget::default(), Frame::default());
    tree.set_root(Some(parent));
    assert!(awaited(tree.dispatch_key(parent, &KeyEvent::new("a"))));
    assert_eq!(recording(&tree, parent).keys, ["a"]);
    assert!(recording(&tree, child).keys.is_empty());
}

#[test]
fn mouse_goes_to_the_widget_under_the_pointer() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), frame(0, 0, 10, 10));
    let left = tree.insert_child(parent, RecordingWidget::default(), frame(0, 0, 5, 10));
    let right = tree.insert_child(parent, RecordingWidget::default(), frame(5, 0, 5, 10));
    awaited(tree.dispatch_mouse(parent, &click(7, 2)));
    // Column 7 of the parent is column 2 of the right-hand child.
    assert_eq!(recording(&tree, right).mice, [(2, 2)]);
    assert!(recording(&tree, left).mice.is_empty());
}

#[test]
fn mouse_outside_every_child_lands_on_the_parent() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), frame(0, 0, 10, 10));
    let child = tree.insert_child(parent, RecordingWidget::default(), frame(0, 0, 2, 2));
    awaited(tree.dispatch_mouse(parent, &click(8, 8)));
    assert!(recording(&tree, child).mice.is_empty());
    assert_eq!(recording(&tree, parent).mice, [(8, 8)]);
}

#[test]
fn default_widget_handles_nothing() {
    let mut tree = Tree::new();
    let widget = tree.insert(Container, Frame::default());
    assert!(!awaited(tree.dispatch_key(widget, &KeyEvent::new("a"))));
    assert!(!awaited(tree.dispatch_mouse(widget, &click(0, 0))));
}

#[test]
fn invalidate_outside_an_application_only_marks_the_tree() {
    let mut tree = Tree::new();
    tree.mark_clean();
    tree.invalidate(); // must not panic
    assert!(tree.is_dirty());
}

#[test]
fn widgets_keep_their_style() {
    let style = Style {
        fg: Some(Color::Indexed(1)),
        ..DEFAULT_STYLE
    };
    let mut tree = Tree::new();
    // A whole Style inline is the seven declarations it makes, so it resolves
    // back to itself -- there is no stylesheet here to cascade under it.
    let widget = tree.insert(Container, Frame::styled(style));
    assert_eq!(tree.frame(widget).style, style);
}

#[test]
fn get_checks_the_widget_type() {
    let mut tree = Tree::new();
    let widget = tree.insert(Container, Frame::default());
    assert!(tree.get::<RecordingWidget>(widget).is_none());
    assert!(tree.get::<Container>(widget).is_some());
}

/// An application on a fake terminal whose root is a `RecordingWidget`.
fn recording_application(frame: Frame) -> (Application<NoHooks>, WidgetId) {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::default());
    let root = app.context.tree.insert(RecordingWidget::default(), frame);
    app.set_root(Some(root));
    (app, root)
}

#[test]
fn changing_the_geometry_asks_for_a_repaint() {
    let (mut app, root) = recording_application(Frame::default());
    let geometry = app.context.tree.geometry(root);
    run_app(&mut app, vec![Action::call(move |_| geometry.x.set(3))]).unwrap();
    // The initial paint, then one more because moving the widget dirtied it.
    assert_eq!(recording(&app.context.tree, root).renders.get(), 2);
}

#[test]
fn a_style_assigned_the_same_value_asks_for_no_repaint() {
    let style = Style {
        fg: Some(Color::Indexed(1)),
        ..DEFAULT_STYLE
    };
    let (mut app, root) = recording_application(Frame::styled(style));
    let geometry = app.context.tree.geometry(root);
    run_app(
        &mut app,
        vec![Action::call(move |_| {
            geometry.inline_style.set(Declarations::from(style))
        })],
    )
    .unwrap();
    assert_eq!(recording(&app.context.tree, root).renders.get(), 1); // an equal style is not a change
}

/// A parent with one child whose width is bound to half the parent's.
fn half_width_child() -> (Tree, WidgetId, WidgetId) {
    let mut tree = Tree::new();
    let parent = tree.insert(Container, Frame::default());
    let child = tree.insert_child(parent, Container, Frame::default());
    let geometry = tree.geometry(child);
    geometry
        .width
        .bind(move || geometry.container().width.get() / 2);
    (tree, parent, child)
}

#[test]
fn layout_does_not_overwrite_a_bound_size() {
    let (mut tree, parent, child) = half_width_child();
    tree.layout(parent, 20, 10);
    let frame = tree.frame(child);
    assert_eq!((frame.width, frame.height), (10, 10));
}

#[test]
fn a_bound_child_follows_the_terminal_across_a_resize() {
    let (mut tree, parent, child) = half_width_child();
    tree.layout(parent, 20, 10);
    tree.layout(parent, 60, 10);
    assert_eq!(tree.frame(child).width, 30);
}

#[test]
fn reparenting_re_evaluates_a_binding() {
    let mut tree = Tree::new();
    let first = tree.insert(Container, frame(0, 0, 20, 0));
    let second = tree.insert(Container, frame(0, 0, 60, 0));
    let child = tree.insert_child(first, Container, Frame::default());
    let geometry = tree.geometry(child);
    geometry
        .width
        .bind(move || geometry.container().width.get() / 2);
    assert_eq!(tree.frame(child).width, 10);
    tree.add(second, child);
    assert_eq!(tree.frame(child).width, 30);
}

/// Paints `text` at its own `0, 0`.
struct Label(&'static str);

impl Widget for Label {
    fn render(&self, _frame: &Frame, surface: &mut dyn Surface) {
        surface.draw_text(0, 0, self.0, DEFAULT_STYLE, None);
    }
}

/// Tries to fill far more than its own area.
struct Greedy;

impl Widget for Greedy {
    fn render(&self, _frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(-5, -5, 99, 99, '#', DEFAULT_STYLE);
    }
}

fn rows(buffer: &ScreenBuffer) -> Vec<String> {
    (0..buffer.height)
        .map(|y| {
            (0..buffer.width)
                .map(|x| buffer.get(x, y).text.to_string())
                .collect()
        })
        .collect()
}

#[test]
fn a_widget_paints_in_its_own_coordinates() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, frame(0, 0, 6, 2));
    tree.insert_child(root, Label("X"), frame(4, 1, 1, 1));
    let mut buffer = ScreenBuffer::new(6, 2, DEFAULT_STYLE);
    tree.render_tree(root, &mut buffer);
    // The widget asked for 0, 0 and landed where it was placed.
    assert_eq!(buffer.get(4, 1).text, "X");
    assert_eq!(buffer.get(0, 0).text, " ");
}

#[test]
fn a_widget_cannot_paint_outside_itself() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, frame(0, 0, 8, 3));
    tree.insert_child(root, Greedy, frame(2, 1, 3, 1));
    let mut buffer = ScreenBuffer::new(8, 3, DEFAULT_STYLE);
    tree.render_tree(root, &mut buffer);
    assert_eq!(rows(&buffer), ["        ", "  ###   ", "        "]);
}

#[test]
fn a_grandchild_is_placed_relative_to_its_parent() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, frame(0, 0, 10, 3));
    let middle = tree.insert_child(root, Container, frame(3, 1, 6, 2));
    tree.insert_child(middle, Label("*"), frame(2, 0, 1, 1));
    let mut buffer = ScreenBuffer::new(10, 3, DEFAULT_STYLE);
    tree.render_tree(root, &mut buffer);
    assert_eq!(buffer.get(5, 1).text, "*"); // 3 + 2 across, 1 + 0 down
}

#[test]
fn a_mouse_position_is_relative_to_the_widget_that_handles_it() {
    let mut tree = Tree::new();
    let root = tree.insert(RecordingWidget::default(), frame(0, 0, 10, 6));
    let middle = tree.insert_child(root, RecordingWidget::default(), frame(3, 1, 6, 4));
    let leaf = tree.insert_child(middle, RecordingWidget::default(), frame(2, 1, 2, 2));
    awaited(tree.dispatch_mouse(root, &click(6, 3)));
    assert_eq!(recording(&tree, leaf).mice, [(1, 1)]); // 6 - 3 - 2 across, 3 - 1 - 1 down
}

// -- emitting -----------------------------------------------------------------

/// A widget's own event, of the kind a button would raise.
#[derive(Debug)]
struct ClickEvent(&'static str);

impl CustomEvent for ClickEvent {}

/// Records the clicks it is offered, and claims them on request.
struct Listener {
    heard: Rc<RefCell<Vec<&'static str>>>,
    claims: bool,
    /// Turns a mouse press on itself into a click, as a button would.
    is_button: bool,
}

impl Widget for Listener {
    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        let Some(click) = event.downcast_ref::<ClickEvent>() else {
            return handled(false);
        };
        self.heard.borrow_mut().push(click.0);
        handled(self.claims)
    }

    /// A press turns into an emitted event: the whole of a mouse-driven
    /// button, with no focus notion in navkit.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if self.is_button && event.action == MouseAction::Press {
                return self.emit(id, tree, ClickEvent("pressed")).await;
            }
            false
        })
    }
}

type Heard = Rc<RefCell<Vec<&'static str>>>;

fn listener(
    tree: &mut Tree,
    parent: Option<WidgetId>,
    claims: bool,
    frame: Frame,
) -> (WidgetId, Heard) {
    insert_listener(tree, parent, claims, false, frame)
}

fn insert_listener(
    tree: &mut Tree,
    parent: Option<WidgetId>,
    claims: bool,
    is_button: bool,
    frame: Frame,
) -> (WidgetId, Heard) {
    let heard = Heard::default();
    let widget = Listener {
        heard: heard.clone(),
        claims,
        is_button,
    };
    let id = tree.insert(widget, frame);
    if let Some(parent) = parent {
        tree.add(parent, id);
    }
    (id, heard)
}

fn heard(heard: &Heard) -> Vec<&'static str> {
    heard.borrow().clone()
}

#[test]
fn an_emitted_event_starts_at_the_widget_that_raised_it() {
    let mut tree = Tree::new();
    let (root, root_heard) = listener(&mut tree, None, false, Frame::default());
    let (boxed, box_heard) = listener(&mut tree, Some(root), false, Frame::default());
    let (button, button_heard) = listener(&mut tree, Some(boxed), false, Frame::default());
    assert!(!awaited(tree.emit(button, ClickEvent("ok"))));
    assert_eq!(
        (heard(&button_heard), heard(&box_heard), heard(&root_heard)),
        (vec!["ok"], vec!["ok"], vec!["ok"])
    );
}

#[test]
fn a_claimed_event_stops_where_it_was_claimed() {
    let mut tree = Tree::new();
    let (root, root_heard) = listener(&mut tree, None, false, Frame::default());
    let (boxed, box_heard) = listener(&mut tree, Some(root), true, Frame::default());
    let (button, button_heard) = listener(&mut tree, Some(boxed), false, Frame::default());
    assert!(awaited(tree.emit(button, ClickEvent("ok"))));
    assert_eq!(heard(&button_heard), ["ok"]);
    assert_eq!(heard(&box_heard), ["ok"]);
    assert!(heard(&root_heard).is_empty());
}

/// What markup compiles to: the handler sits on the block that raises it.
#[test]
fn the_widget_that_emits_gets_first_refusal() {
    let mut tree = Tree::new();
    let (root, root_heard) = listener(&mut tree, None, false, Frame::default());
    let (button, _) = listener(&mut tree, Some(root), true, Frame::default());
    awaited(tree.emit(button, ClickEvent("ok")));
    assert!(heard(&root_heard).is_empty());
}

/// The shape navml's generated code emits: a handler on one widget, under
/// the event's type, shadowing whatever the widget's own method does.
#[test]
fn a_handler_may_be_assigned_onto_one_widget() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let button = tree.insert_child(root, Container, Frame::default());
    let seen = Heard::default();
    let record = seen.clone();
    tree.set_handler::<ClickEvent, _>(button, move |_tree, event| {
        record.borrow_mut().push(event.0);
        handled(true)
    });
    assert!(awaited(tree.emit(button, ClickEvent("ok"))));
    assert_eq!(heard(&seen), ["ok"]);
}

/// An input event's instance handler is found before the widget's method, as
/// Python's assigned `widget.on_key` is found before the class's: what a
/// markup `on_key:` line on a child compiles to.
#[test]
fn an_assigned_key_handler_replaces_the_widget_s_own() {
    let mut tree = Tree::new();
    let id = tree.insert(RecordingWidget::new('#'), Frame::default());
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = seen.clone();
    tree.set_handler::<KeyEvent, _>(id, move |_tree, event| {
        record.borrow_mut().push(event.key.clone());
        handled(true)
    });
    assert!(awaited(tree.dispatch_key(id, &KeyEvent::new("a"))));
    assert_eq!(*seen.borrow(), ["a"]);
    assert!(recording(&tree, id).keys.is_empty());
}

/// The same for a mouse press, which arrives by position.
#[test]
fn an_assigned_mouse_handler_replaces_the_widget_s_own() {
    let mut tree = Tree::new();
    let id = tree.insert(RecordingWidget::new('#'), frame(0, 0, 4, 2));
    let seen = Rc::new(RefCell::new(Vec::<(i32, i32)>::new()));
    let record = seen.clone();
    tree.set_handler::<MouseClickEvent, _>(id, move |_tree, event| {
        record.borrow_mut().push((event.x, event.y));
        handled(true)
    });
    let press = click(2, 1);
    assert!(awaited(tree.dispatch_mouse(id, &press)));
    assert_eq!(*seen.borrow(), [(2, 1)]);
    assert!(recording(&tree, id).mice.is_empty());
}

/// The input events name the handlers they always had.
#[test]
fn the_input_events_derive_the_handlers_they_already_had() {
    let press = click(0, 0);
    assert_eq!(KeyEvent::new("a").handler(), "on_key");
    assert_eq!(press.handler(), "on_mouse_click");
    assert_eq!(DoubleClickEvent(press).handler(), "on_double_click");
}

/// A new event type needs no stub on `Widget`, or anywhere else.
#[test]
fn a_widget_declaring_no_handler_is_skipped() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let middle = tree.insert_child(root, Container, Frame::default());
    let (button, button_heard) = listener(&mut tree, Some(middle), false, Frame::default());
    assert!(!awaited(tree.emit(button, ClickEvent("ok"))));
    assert_eq!(heard(&button_heard), ["ok"]);
}

/// Nothing above it, and not the displayed root: nothing is queued for an
/// application either.
#[test]
fn a_detached_widget_emits_into_nothing() {
    let mut tree = Tree::new();
    let (loose, loose_heard) = listener(&mut tree, None, false, Frame::default());
    assert!(!awaited(tree.emit(loose, ClickEvent("ok"))));
    assert_eq!(heard(&loose_heard), ["ok"]);
    assert!(tree.take_unclaimed().is_empty());
}

#[test]
fn an_unclaimed_event_from_the_displayed_tree_is_queued_for_the_application() {
    let mut tree = Tree::new();
    let (root, _) = listener(&mut tree, None, false, Frame::default());
    let (button, _) = listener(&mut tree, Some(root), false, Frame::default());
    tree.set_root(Some(root));
    awaited(tree.emit(button, ClickEvent("ok")));
    let unclaimed = tree.take_unclaimed();
    assert_eq!(unclaimed.len(), 1);
    assert_eq!(unclaimed[0].downcast_ref::<ClickEvent>().unwrap().0, "ok");
}

/// Routed by position, emitted from there: the emitting widget offers
/// itself first even though its own method is the one running.
#[test]
fn a_mouse_press_can_be_turned_into_an_emitted_event_without_focus() {
    let mut tree = Tree::new();
    let (root, root_heard) = listener(&mut tree, None, false, frame(0, 0, 40, 10));
    let (boxed, box_heard) = listener(&mut tree, Some(root), false, frame(4, 2, 20, 4));
    let (_, button_heard) = insert_listener(&mut tree, Some(boxed), false, true, frame(1, 1, 8, 1));
    awaited(tree.dispatch_mouse(root, &click(5, 3)));
    assert_eq!(heard(&button_heard), ["pressed"]);
    assert_eq!(heard(&box_heard), ["pressed"]);
    assert_eq!(heard(&root_heard), ["pressed"]);
}

// -- focus --------------------------------------------------------------------

/// A mounted tree: a root and `count` plain children under it.
fn mounted(count: usize) -> (Tree, WidgetId, Vec<WidgetId>) {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let children = (0..count)
        .map(|_| tree.insert_child(root, Container, Frame::default()))
        .collect();
    tree.set_root(Some(root));
    (tree, root, children)
}

fn focusable(tree: &Tree, ids: &[WidgetId]) {
    for &id in ids {
        tree.geometry(id).can_focus.set(true);
    }
}

/// False by default: a container, a label and a frame stay out of the tab
/// order by saying nothing at all.
#[test]
fn a_widget_does_not_take_focus_unless_it_says_so() {
    let (tree, _, children) = mounted(1);
    assert!(!tree.geometry(children[0]).can_focus.get());
    assert!(!tree.focus(children[0]));
    assert!(!tree.geometry(children[0]).is_focused());
}

#[test]
fn focus_moves_the_pointer_and_the_state_with_it() {
    let (tree, _, children) = mounted(2);
    let (first, second) = (children[0], children[1]);
    focusable(&tree, &children);
    let state = |tree: &Tree| {
        (
            tree.focused(),
            tree.geometry(first).is_focused(),
            tree.geometry(second).is_focused(),
        )
    };
    assert!(tree.focus(first));
    assert_eq!(state(&tree), (Some(first), true, false));
    assert!(tree.focus(second));
    assert_eq!(state(&tree), (Some(second), false, true));
}

/// Every widget's without registering it -- and moving the focus restyles
/// both widgets untold.
#[test]
fn focused_is_a_stylesheet_state() {
    let (tree, _, children) = mounted(1);
    let widget = children[0];
    tree.set_stylesheet(parse("Widget { bold: false } Widget:focused { bold: true }").unwrap());
    focusable(&tree, &[widget]);
    assert!(!tree.geometry(widget).style.get().bold);
    tree.focus(widget);
    assert!(tree.geometry(widget).style.get().bold);
    tree.set_focused(None);
    assert!(!tree.geometry(widget).style.get().bold);
}

#[test]
fn an_invisible_widget_cannot_be_focused() {
    let (tree, _, children) = mounted(1);
    focusable(&tree, &children);
    tree.geometry(children[0]).visible.set(false);
    assert!(!tree.focus(children[0]));
}

#[test]
fn a_detached_widget_cannot_be_focused() {
    let mut tree = Tree::new();
    let loose = tree.insert(Container, Frame::default());
    focusable(&tree, &[loose]);
    assert!(!tree.focus(loose));
    assert!(!tree.geometry(loose).is_focused());
}

#[test]
fn the_tab_order_is_visible_focusable_widgets_in_tree_order() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let first = tree.insert_child(root, Container, Frame::default());
    let boxed = tree.insert_child(root, Container, Frame::default());
    let second = tree.insert_child(boxed, Container, Frame::default());
    let third = tree.insert_child(boxed, Container, Frame::default());
    let skipped = tree.insert_child(root, Container, Frame::default());
    let hidden = tree.insert_child(root, Container, Frame::default());
    focusable(&tree, &[first, second, third, hidden]);
    tree.geometry(hidden).visible.set(false);
    assert!(!tree.geometry(skipped).can_focus.get());
    assert_eq!(tree.focusable(root), [first, second, third]);
}

#[test]
fn a_container_that_takes_focus_comes_before_its_children() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let boxed = tree.insert_child(root, Container, Frame::default());
    let inner = tree.insert_child(boxed, Container, Frame::default());
    focusable(&tree, &[boxed, inner]);
    assert_eq!(tree.focusable(root), [boxed, inner]);
}

/// What a modal dialog runs: the same walk over its own subtree, with
/// nothing outside it reachable.
#[test]
fn a_subtree_orders_only_itself() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let outside = tree.insert_child(root, Container, Frame::default());
    let dialog = tree.insert_child(root, Container, Frame::default());
    let inner = tree.insert_child(dialog, Container, Frame::default());
    focusable(&tree, &[outside, dialog, inner]);
    assert_eq!(tree.focusable(dialog), [dialog, inner]);
}

#[test]
fn focus_next_walks_the_order_and_wraps() {
    let (tree, _, children) = mounted(2);
    focusable(&tree, &children);
    assert_eq!(tree.focus_next(false), Some(children[0]));
    assert_eq!(tree.focus_next(false), Some(children[1]));
    assert_eq!(tree.focus_next(false), Some(children[0]));
}

#[test]
fn focus_next_in_reverse_starts_at_the_end() {
    let (tree, _, children) = mounted(2);
    focusable(&tree, &children);
    assert_eq!(tree.focus_next(true), Some(children[1]));
    assert_eq!(tree.focus_next(true), Some(children[0]));
    assert_eq!(tree.focus_next(true), Some(children[1]));
}

#[test]
fn focus_next_answers_none_when_nothing_can_be_focused() {
    let (tree, _, _) = mounted(1);
    assert_eq!(tree.focus_next(false), None);
    assert_eq!(tree.focused(), None);
}

#[test]
fn tab_out_of_a_widget_that_left_the_order_lands_on_the_first() {
    let (tree, _, children) = mounted(2);
    focusable(&tree, &children);
    tree.focus(children[1]);
    tree.geometry(children[1]).visible.set(false);
    assert_eq!(tree.focus_next(false), Some(children[0]));
}

/// Removing the container it sits in, not the widget itself: the focus would
/// otherwise keep pointing into a subtree that is no longer on screen.
#[test]
fn removing_the_focused_widget_clears_the_focus() {
    let (mut tree, root, children) = mounted(1);
    let boxed = children[0];
    let inner = tree.insert_child(boxed, Container, Frame::default());
    focusable(&tree, &[inner]);
    tree.focus(inner);
    tree.remove(root, boxed);
    assert_eq!(tree.focused(), None);
    assert!(!tree.geometry(inner).is_focused());
}

#[test]
fn removing_an_unrelated_widget_leaves_the_focus_alone() {
    let (mut tree, root, children) = mounted(2);
    let (keeper, other) = (children[0], children[1]);
    focusable(&tree, &[keeper]);
    tree.focus(keeper);
    tree.remove(root, other);
    assert_eq!(tree.focused(), Some(keeper));
}

/// The focus is a pointer; whether it can be reached is decided when the key
/// arrives, so hiding a container does not have to chase the focus inside
/// it.  The widget the key was dispatched on is offered it instead.
#[test]
fn a_key_is_not_delivered_through_an_invisible_ancestor() {
    let mut tree = Tree::new();
    let root = tree.insert(RecordingWidget::default(), Frame::default());
    let boxed = tree.insert_child(root, RecordingWidget::default(), Frame::default());
    let inner = tree.insert_child(boxed, RecordingWidget::default(), Frame::default());
    tree.set_root(Some(root));
    focusable(&tree, &[inner]);
    tree.focus(inner);
    tree.geometry(boxed).visible.set(false);
    awaited(tree.dispatch_key(root, &KeyEvent::new("a")));
    assert!(recording(&tree, inner).keys.is_empty());
    assert_eq!(recording(&tree, root).keys, ["a"]);
}

// -- mounting -----------------------------------------------------------------

type Log = Rc<RefCell<Vec<String>>>;

/// Records its own lifecycle, in the order it is told about it.
struct LifecycleWidget {
    log: Log,
    tag: &'static str,
}

impl Widget for LifecycleWidget {
    fn mounted(&mut self, _id: WidgetId, _tree: &mut Tree) {
        self.log.borrow_mut().push(format!("mount {}", self.tag));
    }

    fn unmounting(&mut self, _id: WidgetId, _tree: &mut Tree) {
        self.log.borrow_mut().push(format!("unmount {}", self.tag));
    }
}

fn lifecycle(tree: &mut Tree, log: &Log, tag: &'static str) -> WidgetId {
    let widget = LifecycleWidget {
        log: log.clone(),
        tag,
    };
    tree.insert(widget, Frame::default())
}

fn logged(log: &Log) -> Vec<String> {
    log.borrow().clone()
}

#[test]
fn a_tree_is_not_mounted_until_it_has_a_root() {
    let log = Log::default();
    let mut tree = Tree::new();
    let root = lifecycle(&mut tree, &log, "root");
    let child = lifecycle(&mut tree, &log, "child");
    tree.add(root, child);
    assert!(logged(&log).is_empty());
    assert!(!tree.is_mounted(root));

    tree.set_root(Some(root));
    assert_eq!(logged(&log), ["mount root", "mount child"]);
    assert!(tree.is_mounted(root));
}

#[test]
fn mounting_goes_parents_first_and_unmounting_children_first() {
    let log = Log::default();
    let mut tree = Tree::new();
    let root = lifecycle(&mut tree, &log, "root");
    let boxed = lifecycle(&mut tree, &log, "box");
    let inner = lifecycle(&mut tree, &log, "inner");
    tree.add(root, boxed);
    tree.add(boxed, inner);
    tree.set_root(Some(root));
    assert_eq!(logged(&log), ["mount root", "mount box", "mount inner"]);

    log.borrow_mut().clear();
    tree.set_root(None);
    assert_eq!(
        logged(&log),
        ["unmount inner", "unmount box", "unmount root"]
    );
}

#[test]
fn adding_to_a_mounted_widget_mounts_the_new_subtree() {
    let log = Log::default();
    let mut tree = Tree::new();
    let root = lifecycle(&mut tree, &log, "root");
    tree.set_root(Some(root));
    log.borrow_mut().clear();

    let boxed = lifecycle(&mut tree, &log, "box");
    let inner = lifecycle(&mut tree, &log, "inner");
    tree.add(boxed, inner);
    tree.add(root, boxed);
    assert_eq!(logged(&log), ["mount box", "mount inner"]);
    assert!(tree.is_mounted(boxed));
}

/// Probes what a lifecycle handler can see.
#[derive(Default)]
struct Probe {
    size: Option<(i32, i32)>,
    parent: Option<Option<WidgetId>>,
    was_mounted: Option<bool>,
}

impl Widget for Probe {
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        let frame = tree.frame(id);
        self.size = Some((frame.width, frame.height));
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.parent = Some(tree.parent(id));
        self.was_mounted = Some(tree.is_mounted(id));
    }
}

/// An application lays the root out to its terminal before mounting it.
#[test]
fn a_mount_handler_sees_a_settled_geometry() {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(40, 10));
    let root = app.context.tree.insert(Container, Frame::default());
    let probe = app
        .context
        .tree
        .insert_child(root, Probe::default(), Frame::default());
    app.set_root(Some(root));
    let probe = app.context.tree.get::<Probe>(probe).unwrap();
    assert_eq!(probe.size, Some((40, 10)));
}

#[test]
fn an_unmount_handler_still_has_its_place() {
    let (mut tree, root, _) = mounted(0);
    let probe = tree.insert_child(root, Probe::default(), Frame::default());
    tree.remove(root, probe);
    let seen = tree.get::<Probe>(probe).unwrap();
    assert_eq!(seen.parent, Some(Some(root)));
    assert_eq!(seen.was_mounted, Some(true));
    assert!(!tree.is_mounted(probe));
}

/// Without this it is 0x0 until the next terminal resize, and a dialog
/// opened at run time paints nothing at all -- silently.
#[test]
fn a_widget_added_to_a_running_tree_is_laid_out() {
    let (mut tree, root, _) = mounted(0);
    tree.geometry(root).place(0, 0, 40, 10);
    let child = tree.insert_child(root, Container, Frame::default());
    let frame = tree.frame(child);
    assert_eq!((frame.width, frame.height), (40, 10));
}

/// `layout` hands the parent's size to every unbound child, so laying out at
/// `add` time would overwrite a size the caller just gave.
#[test]
fn adding_to_an_unattached_tree_does_not_touch_the_size() {
    let mut tree = Tree::new();
    let parent = tree.insert(Container, frame(0, 0, 10, 10));
    let child = tree.insert_child(parent, Container, frame(0, 0, 2, 2));
    let frame = tree.frame(child);
    assert_eq!((frame.width, frame.height), (2, 2));
}

#[test]
fn removing_a_widget_disposes_the_effects_it_registered() {
    let (mut tree, root, children) = mounted(1);
    let probe = children[0];
    let runs = Rc::new(RefCell::new(Vec::new()));
    let (record, width) = (runs.clone(), tree.geometry(probe).width);
    tree.effect(probe, move || record.borrow_mut().push(width.get()));
    assert_eq!(runs.borrow().len(), 1);

    tree.remove(root, probe);
    width.set(width.get() + 7);
    flush_effects();
    assert_eq!(runs.borrow().len(), 1);
}

/// The failure the lifecycle exists for: an effect is eager, so the very
/// write that detaches the widget queues it, and it fails at the next flush
/// -- which the application turns into an exit and a re-raise.
#[test]
fn an_effect_reading_the_parent_does_not_take_the_application_down() {
    let (mut tree, root, children) = mounted(1);
    let probe = children[0];
    let widths = Rc::new(RefCell::new(Vec::new()));
    let (record, geometry) = (widths.clone(), tree.geometry(probe));
    tree.effect(probe, move || {
        record.borrow_mut().push(geometry.container().width.get());
    });
    assert_eq!(widths.borrow().len(), 1);

    tree.remove(root, probe);
    flush_effects(); // would panic on the orphan without the disposal
    assert_eq!(widths.borrow().len(), 1);
}

/// Registers an effect each time it is mounted, recording its width.
struct Remounting(Rc<RefCell<Vec<i32>>>);

impl Widget for Remounting {
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        let (runs, width) = (self.0.clone(), tree.geometry(id).width);
        tree.effect(id, move || runs.borrow_mut().push(width.get()));
    }
}

/// The contract disposal buys: a widget that can be detached declares its
/// effects on mount, and gets a live set every time it is put back.
#[test]
fn effects_registered_on_mount_come_back_when_it_is_mounted_again() {
    let runs = Rc::new(RefCell::new(Vec::new()));
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let probe = tree.insert_child(root, Remounting(runs.clone()), Frame::default());
    tree.set_root(Some(root));
    assert_eq!(runs.borrow().len(), 1);

    tree.remove(root, probe);
    tree.add(root, probe);
    assert_eq!(runs.borrow().len(), 2);
    tree.geometry(probe).width.set(3);
    flush_effects();
    assert_eq!(runs.borrow().last(), Some(&3));
    assert_eq!(tree.focused(), None);
}

/// Python calls `_mount()` a second time; the nearest public door here is
/// setting the same root's subtree again through `add`, which is a remount
/// only after a removal.
#[test]
fn mounting_twice_does_nothing_the_second_time() {
    let log = Log::default();
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let child = lifecycle(&mut tree, &log, "child");
    tree.add(root, child);
    tree.set_root(Some(root));
    // Adding it where it already is detaches and re-adds it: one unmount,
    // one mount -- never a second mount on top of the first.
    tree.add(root, child);
    assert_eq!(
        logged(&log),
        ["mount child", "unmount child", "mount child"]
    );
}

// -- modal and overlay --------------------------------------------------------

/// A root with a focusable background widget, and a modal dialog ready to be
/// opened, on an application whose dispatch the tests drive.
fn modal_app() -> (Application<NoHooks>, WidgetId, WidgetId, WidgetId) {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(40, 10));
    let tree = &mut app.context.tree;
    let root = tree.insert(RecordingWidget::default(), frame(0, 0, 40, 10));
    let behind = tree.insert_child(root, RecordingWidget::default(), frame(0, 0, 40, 10));
    tree.geometry(behind).can_focus.set(true);
    let dialog = tree.insert(RecordingWidget::default(), frame(10, 3, 20, 4));
    tree.geometry(dialog).modal.set(true);
    app.set_root(Some(root));
    (app, root, behind, dialog)
}

/// A focusable field inside `parent`.
fn field(tree: &mut Tree, parent: WidgetId) -> WidgetId {
    let field = tree.insert_child(parent, RecordingWidget::default(), Frame::default());
    tree.geometry(field).can_focus.set(true);
    field
}

fn keys(app: &Application<NoHooks>, id: WidgetId) -> Vec<String> {
    recording(&app.context.tree, id).keys.clone()
}

fn mice(app: &Application<NoHooks>, id: WidgetId) -> Vec<(i32, i32)> {
    recording(&app.context.tree, id).mice.clone()
}

#[test]
fn a_modal_takes_the_input_when_it_is_mounted() {
    let (mut app, root, _, dialog) = modal_app();
    let tree = &mut app.context.tree;
    assert_eq!(tree.modal(), None);
    tree.overlay(dialog);
    assert_eq!(tree.modal(), Some(dialog));
    tree.remove(root, dialog);
    assert_eq!(tree.modal(), None);
}

/// Rendering walks children forwards and hit-testing backwards, so last is
/// painted over the rest and asked about a click first.
#[test]
fn an_overlay_goes_on_top_of_everything() {
    let (mut app, root, _, dialog) = modal_app();
    let tree = &mut app.context.tree;
    tree.overlay(dialog);
    assert_eq!(tree.children(root).last(), Some(&dialog));
}

#[test]
fn keys_do_not_reach_what_is_behind_a_modal() {
    let (mut app, root, behind, dialog) = modal_app();
    let tree = &mut app.context.tree;
    tree.focus(behind);
    let field = field(tree, dialog);
    tree.overlay(dialog);
    run_app(&mut app, vec![KeyEvent::new("a").into()]).unwrap();
    assert_eq!(keys(&app, field), ["a"]);
    assert!(keys(&app, behind).is_empty());
    assert!(keys(&app, root).is_empty());
}

#[test]
fn an_unhandled_key_does_not_bubble_out_of_a_modal() {
    let (mut app, root, _, dialog) = modal_app();
    let tree = &mut app.context.tree;
    let field = field(tree, dialog);
    recording_mut(tree, field).handles = false;
    tree.overlay(dialog);
    run_app(&mut app, vec![KeyEvent::new("a").into()]).unwrap();
    assert_eq!(
        (keys(&app, field), keys(&app, dialog)),
        (vec!["a".to_string()], vec!["a".to_string()])
    );
    assert!(keys(&app, root).is_empty());
}

#[test]
fn a_modal_with_nothing_focusable_absorbs_the_keys_itself() {
    let (mut app, _, behind, dialog) = modal_app();
    let tree = &mut app.context.tree;
    tree.focus(behind);
    tree.overlay(dialog);
    assert_eq!(tree.focused(), None);
    run_app(&mut app, vec![KeyEvent::new("a").into()]).unwrap();
    assert_eq!(keys(&app, dialog), ["a"]);
    assert!(keys(&app, behind).is_empty());
}

#[test]
fn a_click_outside_a_modal_reaches_nothing() {
    let (mut app, root, behind, dialog) = modal_app();
    app.context.tree.overlay(dialog);
    run_app(&mut app, vec![click(2, 8).into()]).unwrap();
    assert!(mice(&app, behind).is_empty());
    assert!(mice(&app, root).is_empty());
    assert!(mice(&app, dialog).is_empty());
}

#[test]
fn a_press_outside_a_modal_is_offered_to_the_modal_itself() {
    use navkit::events::ClickOutsideEvent;
    let (mut app, root, behind, dialog) = modal_app();
    let outside = Rc::new(RefCell::new(Vec::new()));
    let seen = outside.clone();
    let tree = &mut app.context.tree;
    tree.set_handler::<ClickOutsideEvent, _>(dialog, move |_, event| {
        seen.borrow_mut().push((event.x, event.y));
        navkit::widget::handled(true)
    });
    tree.overlay(dialog);
    // In the modal's own coordinates, which put it beyond its edges; only a
    // press, never a wheel, a move, a release or a double-click.
    let with = |button, action| MouseClickEvent {
        button,
        action,
        ..click(2, 8)
    };
    for event in [
        Event::MouseClick(click(2, 8)),
        Event::MouseClick(with(MouseButton::WheelUp, MouseAction::Press)),
        Event::MouseClick(with(MouseButton::Left, MouseAction::Release)),
        Event::MouseClick(with(MouseButton::None, MouseAction::Move)),
        Event::DoubleClick(DoubleClickEvent(click(2, 8))),
    ] {
        awaited(app.handle_now(event));
    }
    assert_eq!(*outside.borrow(), [(-8, 5)]);
    assert!(mice(&app, behind).is_empty() && mice(&app, dialog).is_empty());
    assert!(mice(&app, root).is_empty());
}

#[test]
fn a_click_inside_a_modal_arrives_in_its_own_coordinates() {
    let (mut app, _, behind, dialog) = modal_app();
    app.context.tree.overlay(dialog);
    // The dialog sits at 10, 3; screen 12, 4 is its own 2, 1.
    run_app(&mut app, vec![click(12, 4).into()]).unwrap();
    assert_eq!(mice(&app, dialog), [(2, 1)]);
    assert!(mice(&app, behind).is_empty());
}

#[test]
fn a_click_reaches_a_modal_nested_below_the_root() {
    let (mut app, root, _, dialog) = modal_app();
    let tree = &mut app.context.tree;
    let boxed = tree.insert(RecordingWidget::default(), frame(4, 2, 30, 8));
    tree.add(root, boxed);
    tree.geometry(boxed).place(4, 2, 30, 8);
    tree.add(boxed, dialog);
    tree.geometry(dialog).place(10, 3, 20, 4);
    assert!(tree.is_mounted(dialog) && tree.modal() == Some(dialog));
    // The box at 4, 2 and the dialog at 10, 3 within it: screen 15, 6 is its
    // own 1, 1.
    run_app(&mut app, vec![click(15, 6).into()]).unwrap();
    assert_eq!(mice(&app, dialog), [(1, 1)]);
}

#[test]
fn focus_cannot_be_moved_outside_an_active_modal() {
    let (mut app, _, behind, dialog) = modal_app();
    let tree = &mut app.context.tree;
    let field = field(tree, dialog);
    tree.overlay(dialog);
    assert_eq!(tree.focused(), Some(field));
    assert!(!tree.focus(behind));
    assert_eq!(tree.focused(), Some(field));
}

#[test]
fn tab_stays_inside_the_modal_and_wraps() {
    let (mut app, _, _, dialog) = modal_app();
    let tree = &mut app.context.tree;
    let first = field(tree, dialog);
    let second = field(tree, dialog);
    tree.overlay(dialog);
    assert_eq!(tree.focused(), Some(first));
    assert_eq!(tree.focus_next(false), Some(second));
    assert_eq!(tree.focus_next(false), Some(first));
}

#[test]
fn opening_a_modal_focuses_its_first_field_and_closing_gives_it_back() {
    let (mut app, root, behind, dialog) = modal_app();
    let tree = &mut app.context.tree;
    let field = field(tree, dialog);
    tree.focus(behind);
    assert_eq!(tree.focused(), Some(behind));
    tree.overlay(dialog);
    assert_eq!(tree.focused(), Some(field));
    tree.remove(root, dialog);
    assert_eq!(tree.focused(), Some(behind));
}

/// A modal dialog that focuses a field of its choosing when it is mounted.
struct Chooser(Option<WidgetId>);

impl Widget for Chooser {
    fn mounted(&mut self, _id: WidgetId, tree: &mut Tree) {
        if let Some(choice) = self.0 {
            tree.focus(choice);
        }
    }
}

/// Python assigns `dialog.mounted` onto the instance; a Rust widget's
/// lifecycle callbacks are its own methods, so the dialog here is one that
/// says what it focuses.
#[test]
fn a_mount_callback_may_choose_the_field_itself() {
    let (mut app, _, _, _) = modal_app();
    let tree = &mut app.context.tree;
    let dialog = tree.insert(Chooser(None), frame(10, 3, 20, 4));
    tree.geometry(dialog).modal.set(true);
    let _first = field(tree, dialog);
    let second = field(tree, dialog);
    tree.get_mut::<Chooser>(dialog).unwrap().0 = Some(second);
    tree.overlay(dialog);
    assert_eq!(tree.focused(), Some(second));
}

#[test]
fn modals_nest_and_unwind_in_order() {
    let (mut app, root, behind, dialog) = modal_app();
    let tree = &mut app.context.tree;
    let inner = tree.insert(RecordingWidget::default(), frame(1, 1, 5, 2));
    tree.geometry(inner).modal.set(true);
    let outer_field = field(tree, dialog);
    let inner_field = field(tree, inner);
    tree.focus(behind);

    tree.overlay(dialog);
    assert_eq!(
        (tree.modal(), tree.focused()),
        (Some(dialog), Some(outer_field))
    );
    tree.add(dialog, inner);
    assert_eq!(
        (tree.modal(), tree.focused()),
        (Some(inner), Some(inner_field))
    );

    tree.remove(dialog, inner);
    assert_eq!(
        (tree.modal(), tree.focused()),
        (Some(dialog), Some(outer_field))
    );
    tree.remove(root, dialog);
    assert_eq!((tree.modal(), tree.focused()), (None, Some(behind)));
}

#[test]
fn a_modal_carried_off_by_an_ancestor_releases_the_input() {
    let (mut app, root, _, dialog) = modal_app();
    let tree = &mut app.context.tree;
    let boxed = tree.insert_child(root, RecordingWidget::default(), frame(0, 0, 30, 8));
    tree.add(boxed, dialog);
    assert_eq!(tree.modal(), Some(dialog));
    tree.remove(root, boxed);
    assert_eq!(tree.modal(), None);
    assert!(!tree.is_mounted(dialog));
}

#[test]
#[should_panic(expected = "no root")]
fn overlay_refuses_when_there_is_no_root() {
    let mut tree = Tree::new();
    let widget = tree.insert(Container, Frame::default());
    tree.overlay(widget);
}

// -- dimming what a modal blocks ----------------------------------------------

/// Python's `Filled`: paints its whole area with `x` in green.
struct Filled;

impl Widget for Filled {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let style = Style {
            fg: Some(Color::Indexed(2)),
            ..Style::default()
        };
        surface.fill(0, 0, frame.width, frame.height, 'x', style);
    }
}

/// A 40x10 root and, not yet mounted, a modal dialog over part of it.
fn dimming_tree(dim_modal: bool) -> (Tree, WidgetId, WidgetId) {
    let mut tree = Tree::new();
    tree.set_dim_modal(dim_modal);
    let root = tree.insert(Filled, frame(0, 0, 40, 10));
    tree.set_root(Some(root));
    let dialog = tree.insert(Filled, frame(10, 3, 20, 4));
    tree.geometry(dialog).modal.set(true);
    (tree, root, dialog)
}

fn painted(tree: &Tree, root: WidgetId) -> ScreenBuffer {
    let mut buffer = ScreenBuffer::new(40, 10, DEFAULT_STYLE);
    tree.render_tree(root, &mut buffer);
    buffer
}

fn is_dim(buffer: &ScreenBuffer, x: i32, y: i32) -> bool {
    buffer.get(x, y).style.dim
}

#[test]
fn what_lies_behind_the_top_modal_is_painted_faint() {
    let (mut tree, root, dialog) = dimming_tree(true);
    let drop_down = tree.insert(Filled, frame(30, 8, 4, 2));
    tree.overlay(dialog);
    tree.overlay(drop_down);
    let buffer = painted(&tree, root);
    assert!(is_dim(&buffer, 0, 0));
    assert!(!is_dim(&buffer, 12, 4));
    // Painted after the modal, so above what it blocks: an overlay a control
    // inside the dialog opened stays at full strength outside the dialog.
    assert!(!is_dim(&buffer, 32, 9));
}

#[test]
fn nothing_is_dimmed_unless_asked_for() {
    let (mut tree, root, dialog) = dimming_tree(false);
    tree.overlay(dialog);
    assert!(!is_dim(&painted(&tree, root), 0, 0));
}

#[test]
fn a_closed_modal_leaves_nothing_dimmed() {
    let (mut tree, root, dialog) = dimming_tree(true);
    tree.overlay(dialog);
    assert!(is_dim(&painted(&tree, root), 0, 0));
    tree.remove(root, dialog);
    assert!(!is_dim(&painted(&tree, root), 0, 0));
}

// -- shadows ------------------------------------------------------------------

/// A [`Filled`] that casts a shadow.
struct Shaded;

impl Widget for Shaded {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        Filled.render(frame, surface);
    }

    fn has_shadow(&self) -> bool {
        true
    }
}

fn shaded_cells(x: i32, y: i32, width: i32, height: i32) -> Vec<(i32, i32)> {
    let mut cells: Vec<(i32, i32)> = (1..=height)
        .flat_map(|row| [(x + width, y + row), (x + width + 1, y + row)])
        .collect();
    cells.extend((2..width).map(|column| (x + column, y + height)));
    cells
}

/// `buffer`'s cell at `x`, `y` as its character and its style.
fn cell_at(buffer: &ScreenBuffer, x: i32, y: i32) -> (String, Style) {
    let cell = buffer.get(x, y);
    (cell.text.to_string(), cell.style)
}

#[test]
fn a_shadow_falls_two_columns_right_and_one_row_down() {
    let mut tree = Tree::new();
    let root = tree.insert(Filled, frame(0, 0, 12, 8));
    let shaded = tree.insert_child(root, Shaded, frame(2, 1, 5, 3));
    tree.geometry(shaded)
        .inline_style
        .set(Declarations::parse("fg: 4").unwrap());
    let mut buffer = ScreenBuffer::new(12, 8, DEFAULT_STYLE);
    tree.render_tree(root, &mut buffer);
    let expected = shaded_cells(2, 1, 5, 3);
    for y in 0..8 {
        for x in 0..12 {
            if (2..7).contains(&x) && (1..4).contains(&y) {
                continue; // the widget itself
            }
            let (char, style) = cell_at(&buffer, x, y);
            // The character beneath is kept; only its colours change.
            assert_eq!(char, "x");
            assert_eq!(style == SHADOW, expected.contains(&(x, y)), "{x},{y}");
        }
    }
}

#[test]
fn a_shadow_is_clipped_by_the_parent() {
    let mut tree = Tree::new();
    let root = tree.insert(Filled, frame(0, 0, 6, 4));
    tree.insert_child(root, Shaded, frame(3, 1, 3, 3));
    let mut buffer = ScreenBuffer::new(8, 6, DEFAULT_STYLE);
    tree.render_tree(root, &mut buffer);
    assert_eq!(cell_at(&buffer, 6, 2), (" ".to_string(), DEFAULT_STYLE));
    assert_eq!(cell_at(&buffer, 4, 4), (" ".to_string(), DEFAULT_STYLE));
}

#[test]
fn a_later_sibling_shades_an_earlier_one_and_not_the_reverse() {
    let mut tree = Tree::new();
    let root = tree.insert(Filled, frame(0, 0, 20, 10));
    let lower = tree.insert_child(root, Shaded, frame(0, 0, 6, 4));
    let upper = tree.insert_child(root, Shaded, frame(3, 2, 6, 4));
    let mut buffer = ScreenBuffer::new(20, 10, DEFAULT_STYLE);
    tree.render_tree(root, &mut buffer);
    assert!(tree.frame(lower).contains(5, 3) && tree.frame(upper).contains(5, 3));
    // Lower's shadow would fall on (6, 3), under upper: upper covers it.
    assert_ne!(buffer.get(6, 3).style, SHADOW);
    // Upper's shadow falls on lower's bottom-right corner region outside upper.
    assert_eq!(cell_at(&buffer, 9, 3), ("x".to_string(), SHADOW));
}

#[test]
fn a_modal_shadow_is_laid_over_the_dim_at_full_strength() {
    let (mut tree, root, dialog) = dimming_tree(true);
    tree.set_shadow(dialog, true);
    // Bound, or overlay() lays the dialog out over the whole screen.
    let geometry = tree.geometry(dialog);
    geometry.width.bind(|| 20);
    geometry.height.bind(|| 4);
    tree.overlay(dialog);
    let buffer = painted(&tree, root);
    for (x, y) in shaded_cells(10, 3, 20, 4) {
        assert_eq!(cell_at(&buffer, x, y), ("x".to_string(), SHADOW), "{x},{y}");
    }
    assert!(is_dim(&buffer, 0, 0));
    assert!(is_dim(&buffer, 10, 7)); // the bottom row starts two in
}

/// A shadow is a fact about the kind of widget, read at insert down its
/// bases, as `edits_text` is; [`Tree::set_shadow`] changes one widget's.
#[test]
fn a_shadow_is_declared_by_the_widget_and_set_per_instance() {
    let mut tree = Tree::new();
    let shaded = tree.insert(Shaded, frame(0, 0, 4, 2));
    let plain = tree.insert(Filled, frame(0, 0, 4, 2));
    assert!(tree.has_shadow(shaded) && !tree.has_shadow(plain));
    tree.set_shadow(shaded, false);
    assert!(!tree.has_shadow(shaded));
}

/// Python's `Application(dim_modal=...)`: the application's option, kept on
/// the tree its render walk reads.
#[test]
fn the_application_says_whether_to_dim() {
    let app = Application::new(NoHooks).with_terminal(FakeTerminal::new(40, 10));
    assert!(!app.context.tree.is_dim_modal());
    let app = app.with_dim_modal(true);
    assert!(app.context.tree.is_dim_modal());
}

// -- dispatching a refinement of a mouse action ------------------------------
//
// Python's `dispatch_mouse` looks the handler up under `event.handler`, the
// way `emit` does; here the walk is generic over `PointerEvent`, and each
// kind is offered to its own method.  A plain `MouseClickEvent` reaches
// `on_mouse_click`, so that path is the one it always was.

/// Records mouse actions, keeping the two gestures apart.  Python assigns an
/// `on_double_click` onto the instances that want one; here `doubles` says
/// whether this one does, and one that does not declines, as the default
/// handler would.
struct Clickable {
    name: &'static str,
    wants_doubles: bool,
    presses: Vec<&'static str>,
    doubles: Vec<&'static str>,
    seen: Vec<(i32, i32)>,
}

impl Clickable {
    fn new(name: &'static str, wants_doubles: bool) -> Clickable {
        Clickable {
            name,
            wants_doubles,
            presses: Vec::new(),
            doubles: Vec::new(),
            seen: Vec::new(),
        }
    }
}

impl Widget for Clickable {
    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.presses.push(self.name);
        handled(true)
    }

    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        if !self.wants_doubles {
            return handled(false);
        }
        self.doubles.push(self.name);
        self.seen.push((event.x, event.y));
        handled(true)
    }
}

fn clickable(tree: &Tree, id: WidgetId) -> &Clickable {
    tree.get::<Clickable>(id).expect("a Clickable")
}

fn left_press(x: i32, y: i32) -> MouseClickEvent {
    MouseClickEvent {
        x,
        y,
        button: MouseButton::Left,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

fn double(x: i32, y: i32) -> DoubleClickEvent {
    DoubleClickEvent::of(&left_press(x, y))
}

#[test]
fn a_double_click_reaches_on_double_click_and_not_on_mouse() {
    let mut tree = Tree::new();
    let root = tree.insert(Clickable::new("root", true), frame(0, 0, 40, 10));
    awaited(tree.dispatch_mouse(root, &double(1, 1)));
    assert_eq!(clickable(&tree, root).doubles, ["root"]);
    assert!(clickable(&tree, root).presses.is_empty());
}

#[test]
fn a_plain_press_is_unaffected_by_the_handler_lookup() {
    let mut tree = Tree::new();
    let root = tree.insert(Clickable::new("root", true), frame(0, 0, 40, 10));
    awaited(tree.dispatch_mouse(root, &left_press(1, 1)));
    assert_eq!(clickable(&tree, root).presses, ["root"]);
    assert!(clickable(&tree, root).doubles.is_empty());
}

/// Declining is what "did not claim it" already means here, so the event
/// reaches an ancestor exactly as an unhandled press does -- which is why no
/// widget needs a stub.
#[test]
fn a_widget_with_no_double_click_handler_lets_it_fall_outward() {
    let mut tree = Tree::new();
    let root = tree.insert(Clickable::new("root", true), frame(0, 0, 40, 10));
    let inner = tree.insert_child(root, Clickable::new("inner", false), frame(2, 2, 10, 4));
    awaited(tree.dispatch_mouse(root, &double(3, 3)));
    assert!(clickable(&tree, inner).doubles.is_empty());
    assert!(clickable(&tree, inner).presses.is_empty());
    assert_eq!(clickable(&tree, root).doubles, ["root"]);
}

#[test]
fn the_innermost_double_click_handler_wins() {
    let mut tree = Tree::new();
    let root = tree.insert(Clickable::new("root", true), frame(0, 0, 40, 10));
    let inner = tree.insert_child(root, Clickable::new("inner", true), frame(2, 2, 10, 4));
    awaited(tree.dispatch_mouse(root, &double(3, 3)));
    assert_eq!(clickable(&tree, inner).doubles, ["inner"]);
    assert!(clickable(&tree, root).doubles.is_empty());
}

#[test]
fn a_double_click_arrives_in_the_widgets_own_coordinates() {
    let mut tree = Tree::new();
    let root = tree.insert(Clickable::new("root", false), frame(0, 0, 40, 10));
    let inner = tree.insert_child(root, Clickable::new("inner", true), frame(4, 2, 10, 4));
    awaited(tree.dispatch_mouse(root, &double(6, 3)));
    assert_eq!(clickable(&tree, inner).seen, [(2, 1)]);
}

/// The modal reroute is the same walk for both kinds, so it reroutes one
/// without knowing the kind exists.
#[test]
fn a_double_click_outside_a_modal_reaches_nothing() {
    let terminal = FakeTerminal::default();
    let mut app = Application::new(NoHooks).with_terminal(terminal.clone());
    let root = app
        .context
        .tree
        .insert(Clickable::new("root", true), frame(0, 0, 40, 10));
    app.set_root(Some(root));
    let dialog = app
        .context
        .tree
        .insert(Clickable::new("dialog", true), frame(10, 4, 8, 3));
    app.context.tree.geometry(dialog).modal.set(true);
    app.context.tree.add(root, dialog);
    let outside = Action::Event(Event::DoubleClick(double(1, 1)));
    let inside = Action::Event(Event::DoubleClick(double(11, 5)));
    run_app(&mut app, vec![outside]).unwrap();
    let tree = &app.context.tree;
    assert!(clickable(tree, dialog).doubles.is_empty());
    assert!(clickable(tree, root).doubles.is_empty());
    run_app(&mut app, vec![inside]).unwrap();
    assert_eq!(clickable(&app.context.tree, dialog).doubles, ["dialog"]);
}

// -- focus_within, inert and the hit test ----------------------------------

#[test]
fn focus_within_holds_for_the_focused_widget_and_its_ancestors() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let boxed = tree.insert_child(root, Container, Frame::default());
    let inner = tree.insert_child(boxed, Container, Frame::default());
    let other = tree.insert_child(root, Container, Frame::default());
    tree.set_root(Some(root));
    focusable(&tree, &[inner, other]);
    let within = |tree: &Tree, id: WidgetId| tree.geometry(id).focus_within.get();
    assert!(!within(&tree, boxed));
    tree.focus(inner);
    assert_eq!(
        (
            within(&tree, root),
            within(&tree, boxed),
            within(&tree, inner)
        ),
        (true, true, true)
    );
    assert!(!within(&tree, other));
    tree.focus(other);
    assert_eq!((within(&tree, boxed), within(&tree, other)), (false, true));
    tree.set_focused(None);
    assert!(!within(&tree, root));
}

#[test]
fn focus_within_follows_a_reparented_focus() {
    let (mut tree, _, children) = mounted(2);
    let (left, right) = (children[0], children[1]);
    let widget = tree.insert_child(left, Container, Frame::default());
    focusable(&tree, &[widget]);
    tree.focus(widget);
    let within = |tree: &Tree| {
        (
            tree.geometry(left).focus_within.get(),
            tree.geometry(right).focus_within.get(),
        )
    };
    assert_eq!(within(&tree), (true, false));
    // Moving a widget removes it first, which lets go of the focus -- so the
    // move is followed by taking it back, and the answer follows the parent.
    tree.add(right, widget);
    assert_eq!(within(&tree), (false, false));
    tree.focus(widget);
    assert_eq!(within(&tree), (false, true));
}

#[test]
fn focus_within_is_a_stylesheet_state() {
    let mut tree = Tree::new();
    tree.set_stylesheet(parse("Widget:focus_within { bold: true }").unwrap());
    let root = tree.insert(Container, Frame::default());
    let boxed = tree.insert_child(root, Container, Frame::default());
    let inner = tree.insert_child(boxed, Container, Frame::default());
    tree.set_root(Some(root));
    focusable(&tree, &[inner]);
    assert!(!tree.geometry(boxed).style.get().bold);
    tree.focus(inner);
    assert!(tree.geometry(boxed).style.get().bold);
}

#[test]
fn disabling_a_container_makes_its_subtree_inert() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let boxed = tree.insert_child(root, Container, Frame::default());
    let inner = tree.insert_child(boxed, Container, Frame::default());
    let inert = |tree: &Tree| {
        (
            tree.geometry(boxed).inert.get(),
            tree.geometry(inner).inert.get(),
        )
    };
    tree.geometry(inner).disabled.set(true);
    assert_eq!(inert(&tree), (false, true));
    tree.geometry(boxed).disabled.set(true);
    assert_eq!(inert(&tree), (true, true));
    tree.geometry(boxed).disabled.set(false);
    // Re-enabling the container hands back the child's own flag, untouched.
    assert_eq!(inert(&tree), (false, true));
    tree.geometry(inner).disabled.set(false);
    assert!(!tree.geometry(inner).inert.get());
}

#[test]
fn an_inert_subtree_leaves_the_tab_order_and_refuses_focus() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let first = tree.insert_child(root, Container, Frame::default());
    let boxed = tree.insert_child(root, Container, Frame::default());
    let inner = tree.insert_child(boxed, Container, Frame::default());
    tree.set_root(Some(root));
    focusable(&tree, &[first, inner]);
    tree.geometry(boxed).disabled.set(true);
    assert_eq!(tree.focusable(root), [first]);
    assert!(!tree.focus(inner));
    tree.geometry(boxed).disabled.set(false);
    assert_eq!(tree.focusable(root), [first, inner]);
}

/// Decided at delivery, the way visibility is: disabling the container does
/// not move the focus, it stops the keys arriving.
#[test]
fn keys_are_not_delivered_into_an_inert_subtree() {
    let mut tree = Tree::new();
    let root = tree.insert(RecordingWidget::default(), Frame::default());
    let boxed = tree.insert_child(root, RecordingWidget::default(), Frame::default());
    let inner = tree.insert_child(boxed, RecordingWidget::default(), Frame::default());
    tree.set_root(Some(root));
    focusable(&tree, &[inner]);
    tree.focus(inner);
    tree.geometry(boxed).disabled.set(true);
    assert_eq!(tree.focused(), Some(inner));
    awaited(tree.dispatch_key(root, &KeyEvent::new("a")));
    assert!(recording(&tree, inner).keys.is_empty());
    assert!(recording(&tree, boxed).keys.is_empty());
    assert_eq!(recording(&tree, root).keys, ["a"]);
}

#[test]
fn a_click_passes_over_an_inert_child() {
    let mut tree = Tree::new();
    let root = tree.insert(RecordingWidget::default(), frame(0, 0, 10, 4));
    let child = tree.insert_child(root, RecordingWidget::default(), frame(0, 0, 10, 4));
    tree.geometry(child).disabled.set(true);
    awaited(tree.dispatch_mouse(root, &click(2, 1)));
    assert!(recording(&tree, child).mice.is_empty());
    assert_eq!(recording(&tree, root).mice, [(2, 1)]);
}

#[test]
fn widget_at_answers_the_innermost_visible_widget() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, frame(0, 0, 20, 10));
    let lower = tree.insert_child(root, Container, frame(0, 0, 10, 10));
    let upper = tree.insert_child(root, Container, frame(5, 0, 10, 10));
    let inner = tree.insert_child(upper, Container, frame(1, 1, 2, 2));
    assert_eq!(tree.widget_at(root, 2, 2), Some(lower));
    assert_eq!(tree.widget_at(root, 5, 0), Some(upper)); // the topmost of two overlapping
    assert_eq!(tree.widget_at(root, 6, 1), Some(inner)); // upper's (1, 1), in root's frame
    assert_eq!(tree.widget_at(root, 25, 2), None);
    tree.geometry(upper).visible.set(false);
    assert_eq!(tree.widget_at(root, 6, 1), Some(lower));
    tree.geometry(lower).disabled.set(true);
    assert_eq!(tree.widget_at(root, 6, 1), Some(root));
}

/// Python's `edits_text` class attribute, read off the node at insert --
/// and inherited, as a subclass inherits the attribute.
#[test]
fn edits_text_is_read_at_insert_and_down_the_bases() {
    struct Editor;
    impl Widget for Editor {
        fn edits_text(&self) -> bool {
            true
        }
    }
    struct Derived(Editor);
    impl Widget for Derived {
        fn base(&self) -> Option<&dyn Widget> {
            Some(&self.0)
        }
    }
    struct Plain;
    impl Widget for Plain {}
    let mut tree = Tree::new();
    let editor = tree.insert(Editor, Frame::default());
    let derived = tree.insert(Derived(Editor), Frame::default());
    let plain = tree.insert(Plain, Frame::default());
    assert!(tree.edits_text(editor));
    assert!(tree.edits_text(derived));
    assert!(!tree.edits_text(plain));
}

/// Python's `edits_text` property, as a file panel's quick search has it:
/// the widget hands over a cell, and the node's answer follows it -- while
/// the widget is out of the tree too.
#[test]
fn edits_text_follows_the_cell_a_widget_hands_over() {
    use navkit::reactive::{Computed, Reactive};

    struct Searching(Reactive<bool>);
    impl Widget for Searching {
        fn edits_text_now(&self) -> Option<Computed<bool>> {
            let on = self.0;
            Some(Computed::new(move || on.get()))
        }
    }
    let on = Reactive::new(false);
    let mut tree = Tree::new();
    let id = tree.insert(Searching(on), Frame::default());
    assert!(!tree.edits_text(id));
    on.set(true);
    assert!(tree.edits_text(id));
    let lifted = tree.lift_widget(id).unwrap();
    assert!(tree.edits_text(id));
    tree.restore_widget(id, lifted);
    on.set(false);
    assert!(!tree.edits_text(id));
}
