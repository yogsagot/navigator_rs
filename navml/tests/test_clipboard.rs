//! Python's `test_clipboard.py`, the input line's half: the drag, the double
//! click, the keys and the paste.  Where Python reads what reached its fake
//! terminal, these read what the line asked of the tree
//! ([`Tree::take_clipboard_requests`]), which the application carries out
//! after the dispatch -- navkit's `test_clipboard.rs` tests that part.

use navkit::events::{DoubleClickEvent, MouseAction, MouseButton, MouseClickEvent, PasteEvent};
use navkit::testing::{Action, FakeTerminal, NoHooks, awaited, key, run_app, settle};
use navkit::widget::ClipboardRequest;
use navkit::{Application, Event, Frame, KeyEvent, Tree, Widget, WidgetId};
use navml::widgets::InputLine;

fn line(value: &str) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = InputLine::insert(
        &mut tree,
        Frame {
            width: 40,
            height: 1,
            ..Frame::default()
        },
    );
    tree.set_root(Some(id));
    tree.get::<InputLine>(id)
        .unwrap()
        .value
        .set(value.to_string());
    settle();
    (tree, id)
}

fn hello() -> (Tree, WidgetId) {
    line("hello big world")
}

fn press(x: i32, action: MouseAction, button: MouseButton) -> MouseClickEvent {
    MouseClickEvent {
        x,
        y: 0,
        button,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

fn left(x: i32, action: MouseAction) -> MouseClickEvent {
    press(x, action, MouseButton::Left)
}

/// Run `call` on the line as its own method runs: out of the tree.
fn with_line<R>(
    tree: &mut Tree,
    id: WidgetId,
    call: impl FnOnce(&mut Box<dyn Widget>, &mut Tree) -> R,
) -> R {
    let mut widget = tree.lift_widget(id).unwrap();
    let answer = call(&mut widget, tree);
    tree.restore_widget(id, widget);
    answer
}

fn input(tree: &Tree, id: WidgetId) -> &InputLine {
    tree.get::<InputLine>(id).unwrap()
}

fn copied(text: &str, primary: bool) -> ClipboardRequest {
    ClipboardRequest::Copy {
        text: text.to_string(),
        primary,
    }
}

fn select(tree: &Tree, id: WidgetId, anchor: usize, cursor: usize) {
    let line = input(tree, id);
    line.anchor.set(Some(anchor));
    line.cursor.set(cursor);
}

#[test]
fn a_drag_selects_and_becomes_the_primary_selection() {
    let (mut tree, id) = hello();
    // Text starts in column 1, past the left arrow.
    for event in [
        left(1 + 6, MouseAction::Press),
        left(1 + 9, MouseAction::Move),
    ] {
        with_line(&mut tree, id, |line, tree| {
            awaited(line.on_mouse_click(id, tree, &event))
        });
    }
    assert_eq!(input(&tree, id).selected_text(), "big");
    assert_eq!(tree.mouse_capture(), Some(id));
    with_line(&mut tree, id, |line, tree| {
        awaited(line.on_mouse_click(id, tree, &left(1 + 9, MouseAction::Release)))
    });
    assert_eq!(tree.take_clipboard_requests(), [copied("big", true)]);
}

#[test]
fn a_click_without_a_drag_selects_nothing() {
    let (mut tree, id) = hello();
    for event in [left(3, MouseAction::Press), left(3, MouseAction::Release)] {
        with_line(&mut tree, id, |line, tree| {
            awaited(line.on_mouse_click(id, tree, &event))
        });
    }
    assert_eq!(input(&tree, id).selected_text(), "");
    assert_eq!(tree.take_clipboard_requests(), []);
}

#[test]
fn a_double_click_selects_the_word() {
    let (mut tree, id) = hello();
    let event = DoubleClickEvent::of(&left(1 + 7, MouseAction::Press));
    with_line(&mut tree, id, |line, tree| {
        awaited(line.on_double_click(id, tree, &event))
    });
    assert_eq!(input(&tree, id).selected_text(), "big");
}

fn on_key(tree: &mut Tree, id: WidgetId, event: KeyEvent) -> bool {
    with_line(tree, id, |line, tree| {
        awaited(line.on_key(id, tree, &event))
    })
}

fn with_modifier(name: &str, ctrl: bool, shift: bool) -> KeyEvent {
    KeyEvent {
        ctrl,
        shift,
        ..key(name)
    }
}

#[test]
fn ctrl_insert_copies_the_selection_or_else_the_whole_line() {
    let (mut tree, id) = hello();
    on_key(&mut tree, id, with_modifier("insert", true, false));
    select(&tree, id, 0, 5);
    on_key(&mut tree, id, with_modifier("insert", true, false));
    assert_eq!(
        tree.take_clipboard_requests(),
        [copied("hello big world", false), copied("hello", false)]
    );
}

#[test]
fn ctrl_c_copies_only_a_selection() {
    let (mut tree, id) = hello();
    assert!(!on_key(&mut tree, id, with_modifier("c", true, false)));
    select(&tree, id, 6, 9);
    assert!(on_key(&mut tree, id, with_modifier("c", true, false)));
    assert_eq!(tree.take_clipboard_requests(), [copied("big", false)]);
}

#[test]
fn shift_delete_cuts() {
    let (mut tree, id) = hello();
    select(&tree, id, 5, 9);
    on_key(&mut tree, id, with_modifier("delete", false, true));
    assert_eq!(input(&tree, id).value.get(), "hello world");
    assert_eq!(tree.take_clipboard_requests(), [copied(" big", false)]);
}

#[test]
fn ctrl_v_and_shift_insert_ask_for_the_clipboard() {
    for event in [
        with_modifier("v", true, false),
        with_modifier("insert", false, true),
    ] {
        let (mut tree, id) = hello();
        on_key(&mut tree, id, event);
        assert_eq!(
            tree.take_clipboard_requests(),
            [ClipboardRequest::Paste { primary: false }]
        );
    }
}

#[test]
fn a_middle_click_asks_for_the_primary_selection() {
    let (mut tree, id) = hello();
    let event = press(2, MouseAction::Press, MouseButton::Middle);
    with_line(&mut tree, id, |line, tree| {
        awaited(line.on_mouse_click(id, tree, &event))
    });
    assert_eq!(
        tree.take_clipboard_requests(),
        [ClipboardRequest::Paste { primary: true }]
    );
}

#[test]
fn a_paste_replaces_the_selection_on_one_line() {
    let (mut tree, id) = hello();
    select(&tree, id, 6, 9);
    let event = PasteEvent {
        text: "small\nand".to_string(),
    };
    with_line(&mut tree, id, |line, tree| {
        awaited(line.on_paste(id, tree, &event))
    });
    assert_eq!(input(&tree, id).value.get(), "hello small and world");
}

#[test]
fn a_paste_reaches_the_focused_line_when_the_application_declines_it() {
    let terminal = FakeTerminal::new(40, 3);
    let mut app = Application::new(NoHooks).with_terminal(terminal);
    let tree = &mut app.context.tree;
    let root = tree.insert(
        navkit::testing::RecordingWidget::default(),
        Frame::default(),
    );
    let field = InputLine::insert(
        tree,
        Frame {
            width: 20,
            height: 1,
            ..Frame::default()
        },
    );
    tree.add(root, field);
    app.set_root(Some(root));
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                context.tree.focus(field);
            }),
            Event::Paste(PasteEvent {
                text: "pasted".to_string(),
            })
            .into(),
        ],
    )
    .unwrap();
    assert_eq!(input(&app.context.tree, field).value.get(), "pasted");
}
