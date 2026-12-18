//! The widget tree: parenting, geometry and event dispatch.
//!
//! Python's `test_application_is_none_outside_a_running_app` has no
//! counterpart: a widget reaches nothing but the tree it lives in, and
//! invalidating a tree outside an application only sets its flag (checked
//! below).

use navkit::events::{MouseAction, MouseButton};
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
