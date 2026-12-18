//! The widget tree: parenting, geometry, event dispatch and announcements.
//!
//! Python's `test_application_is_none_outside_a_running_app` has no
//! counterpart: a widget reaches nothing but the tree it lives in, and
//! invalidating a tree outside an application only sets its flag (checked
//! below).

use std::cell::RefCell;
use std::rc::Rc;

use navkit::events::{CustomEvent, MouseAction, MouseButton};
use navkit::style::{Color, DEFAULT_STYLE};
use navkit::testing::{Action, FakeTerminal, NoHooks, RecordingWidget, run_app};
use navkit::{
    Application, Container, Declarations, Frame, KeyEvent, MouseEvent, ScreenBuffer, Style,
    Surface, Tree, Widget, WidgetId,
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

fn click(x: i32, y: i32) -> MouseEvent {
    MouseEvent {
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
fn keys_reach_the_topmost_child_first() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), Frame::default());
    let lower = tree.insert_child(parent, RecordingWidget::default(), Frame::default());
    let upper = tree.insert_child(parent, RecordingWidget::default(), Frame::default());
    assert!(tree.dispatch_key(parent, &KeyEvent::new("a")));
    assert_eq!(recording(&tree, upper).keys, ["a"]);
    assert!(recording(&tree, lower).keys.is_empty());
    assert!(recording(&tree, parent).keys.is_empty());
}

#[test]
fn unhandled_keys_fall_through_to_the_parent() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), Frame::default());
    let child = tree.insert_child(parent, RecordingWidget::default(), Frame::default());
    recording_mut(&mut tree, child).handles = false;
    tree.dispatch_key(parent, &KeyEvent::new("a"));
    assert_eq!(recording(&tree, child).keys, ["a"]);
    assert_eq!(recording(&tree, parent).keys, ["a"]);
}

#[test]
fn mouse_goes_to_the_widget_under_the_pointer() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), frame(0, 0, 10, 10));
    let left = tree.insert_child(parent, RecordingWidget::default(), frame(0, 0, 5, 10));
    let right = tree.insert_child(parent, RecordingWidget::default(), frame(5, 0, 5, 10));
    tree.dispatch_mouse(parent, &click(7, 2));
    // Column 7 of the parent is column 2 of the right-hand child.
    assert_eq!(recording(&tree, right).mice, [(2, 2)]);
    assert!(recording(&tree, left).mice.is_empty());
}

#[test]
fn mouse_outside_every_child_lands_on_the_parent() {
    let mut tree = Tree::new();
    let parent = tree.insert(RecordingWidget::default(), frame(0, 0, 10, 10));
    let child = tree.insert_child(parent, RecordingWidget::default(), frame(0, 0, 2, 2));
    tree.dispatch_mouse(parent, &click(8, 8));
    assert!(recording(&tree, child).mice.is_empty());
    assert_eq!(recording(&tree, parent).mice, [(8, 8)]);
}

#[test]
fn default_widget_handles_nothing() {
    let mut tree = Tree::new();
    let widget = tree.insert(Container, Frame::default());
    assert!(!tree.dispatch_key(widget, &KeyEvent::new("a")));
    assert!(!tree.dispatch_mouse(widget, &click(0, 0)));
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
    tree.dispatch_mouse(root, &click(6, 3));
    assert_eq!(recording(&tree, leaf).mice, [(1, 1)]); // 6 - 3 - 2 across, 3 - 1 - 1 down
}

// -- announcing ---------------------------------------------------------------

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
    fn on_custom_event(
        &mut self,
        _id: WidgetId,
        _tree: &mut Tree,
        event: &dyn CustomEvent,
    ) -> bool {
        let Some(click) = event.downcast_ref::<ClickEvent>() else {
            return false;
        };
        self.heard.borrow_mut().push(click.0);
        self.claims
    }

    /// A press turns into an announcement: the whole of a mouse-driven
    /// button, with no focus notion in navkit.
    fn on_mouse(&mut self, id: WidgetId, tree: &mut Tree, event: &MouseEvent) -> bool {
        if self.is_button && event.action == MouseAction::Press {
            return self.announce(id, tree, ClickEvent("pressed"));
        }
        false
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
fn an_announcement_starts_at_the_widget_that_made_it() {
    let mut tree = Tree::new();
    let (root, root_heard) = listener(&mut tree, None, false, Frame::default());
    let (boxed, box_heard) = listener(&mut tree, Some(root), false, Frame::default());
    let (button, button_heard) = listener(&mut tree, Some(boxed), false, Frame::default());
    assert!(!tree.announce(button, ClickEvent("ok")));
    assert_eq!(
        (heard(&button_heard), heard(&box_heard), heard(&root_heard)),
        (vec!["ok"], vec!["ok"], vec!["ok"])
    );
}

#[test]
fn a_claimed_announcement_stops_where_it_was_claimed() {
    let mut tree = Tree::new();
    let (root, root_heard) = listener(&mut tree, None, false, Frame::default());
    let (boxed, box_heard) = listener(&mut tree, Some(root), true, Frame::default());
    let (button, button_heard) = listener(&mut tree, Some(boxed), false, Frame::default());
    assert!(tree.announce(button, ClickEvent("ok")));
    assert_eq!(heard(&button_heard), ["ok"]);
    assert_eq!(heard(&box_heard), ["ok"]);
    assert!(heard(&root_heard).is_empty());
}

/// What markup compiles to: the handler sits on the block that raises it.
#[test]
fn the_widget_that_announces_gets_first_refusal() {
    let mut tree = Tree::new();
    let (root, root_heard) = listener(&mut tree, None, false, Frame::default());
    let (button, _) = listener(&mut tree, Some(root), true, Frame::default());
    tree.announce(button, ClickEvent("ok"));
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
    tree.set_handler::<ClickEvent>(button, move |event| {
        record.borrow_mut().push(event.0);
        true
    });
    assert!(tree.announce(button, ClickEvent("ok")));
    assert_eq!(heard(&seen), ["ok"]);
}

/// A new event type needs no stub on `Widget`, or anywhere else.
#[test]
fn a_widget_declaring_no_handler_is_skipped() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    let middle = tree.insert_child(root, Container, Frame::default());
    let (button, button_heard) = listener(&mut tree, Some(middle), false, Frame::default());
    assert!(!tree.announce(button, ClickEvent("ok")));
    assert_eq!(heard(&button_heard), ["ok"]);
}

/// Nothing above it, and not the displayed root: nothing is queued for an
/// application either.
#[test]
fn a_detached_widget_announces_into_nothing() {
    let mut tree = Tree::new();
    let (loose, loose_heard) = listener(&mut tree, None, false, Frame::default());
    assert!(!tree.announce(loose, ClickEvent("ok")));
    assert_eq!(heard(&loose_heard), ["ok"]);
    assert!(tree.take_unclaimed().is_empty());
}

#[test]
fn an_unclaimed_announcement_from_the_displayed_tree_is_queued_for_the_application() {
    let mut tree = Tree::new();
    let (root, _) = listener(&mut tree, None, false, Frame::default());
    let (button, _) = listener(&mut tree, Some(root), false, Frame::default());
    tree.set_root(Some(root));
    tree.announce(button, ClickEvent("ok"));
    let unclaimed = tree.take_unclaimed();
    assert_eq!(unclaimed.len(), 1);
    assert_eq!(unclaimed[0].downcast_ref::<ClickEvent>().unwrap().0, "ok");
}

/// Routed by position, announced from there: the announcing widget offers
/// itself first even though its own method is the one running.
#[test]
fn a_mouse_press_can_be_turned_into_an_announcement_without_focus() {
    let mut tree = Tree::new();
    let (root, root_heard) = listener(&mut tree, None, false, frame(0, 0, 40, 10));
    let (boxed, box_heard) = listener(&mut tree, Some(root), false, frame(4, 2, 20, 4));
    let (_, button_heard) = insert_listener(&mut tree, Some(boxed), false, true, frame(1, 1, 8, 1));
    tree.dispatch_mouse(root, &click(5, 3));
    assert_eq!(heard(&button_heard), ["pressed"]);
    assert_eq!(heard(&box_heard), ["pressed"]);
    assert_eq!(heard(&root_heard), ["pressed"]);
}
