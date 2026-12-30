//! Line drawing: DOS Navigator's `DrawLine` (`MICROED.PAS`) in the editor.
//! Python's `tests/test_linedraw.py`; the model's half is
//! `crate::editor::linedraw`'s own tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree, WidgetId};
use navml::widgets::desktop::Desktop;
use tempfile::TempDir;

use super::quiet_navigator;
use crate::widgets::Shell;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::file_editor::FileEditor;
use crate::widgets::editor::file_editor::file_editor::block_mark;

/// What the editor holds once the keys are in.
#[derive(Debug, Clone, PartialEq)]
struct Drawn {
    text: String,
    info: String,
    mode: u8,
    block: String,
    cursor: (usize, usize),
    modified: bool,
    /// What stands where a click switches the block's kind.
    indicator: String,
}

/// A directory and `text.txt` holding one line break; positions not kept.
fn blank() -> (TempDir, PathBuf) {
    crate::settings::shared()
        .interface
        .store_editor_position
        .set(false);
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    fs::write(root.join("text.txt"), b"\n").unwrap();
    (directory, root)
}

fn key(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn ctrl(name: &str) -> Action {
    KeyEvent {
        ctrl: true,
        ..KeyEvent::new(name)
    }
    .into()
}

fn alt(name: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(name)
    }
    .into()
}

fn shift(name: &str, times: usize) -> Vec<Action> {
    (0..times)
        .map(|_| {
            KeyEvent {
                shift: true,
                ..KeyEvent::new(name)
            }
            .into()
        })
        .collect()
}

fn editor_window(tree: &Tree) -> Option<WidgetId> {
    let desktop = tree.get::<Shell>(tree.root()?)?.desktop;
    let window = tree
        .get::<Desktop>(desktop)?
        .active_window
        .get_untracked()?;
    tree.get::<EditWindow>(window).map(|_| window)
}

fn editor(tree: &Tree) -> &FileEditor {
    let window = editor_window(tree).expect("an editor window");
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    tree.get::<FileEditor>(editor).unwrap()
}

/// End, F4 on text.txt, then `keys`: what the editor holds after.
fn draw(path: &Path, keys: Vec<Action>) -> Drawn {
    let mut app = quiet_navigator(path);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    let mut actions = vec![
        key("end"),
        key("f4"),
        Action::until(|context| editor_window(&context.tree).is_some()),
        Action::call(|_| {}),
    ];
    actions.extend(keys);
    actions.push(Action::call(move |context| {
        let editor = editor(&context.tree);
        into.lock().unwrap().push(Drawn {
            text: String::from_utf8(editor.encode()).unwrap(),
            info: editor.info_text.get_untracked(),
            mode: editor.draw_mode.get_untracked(),
            block: editor.block_text(),
            cursor: (editor.line.get_untracked(), editor.col.get_untracked()),
            modified: editor.modified.get_untracked(),
            indicator: {
                let (start, end) = editor.block_indicator();
                let info = editor.info_text.get_untracked();
                info.chars().skip(start).take(end - start).collect()
            },
        });
    }));
    run_app(&mut app, actions).unwrap();
    seen.lock().unwrap()[0].clone()
}

fn keys(groups: Vec<Vec<Action>>) -> Vec<Action> {
    groups.into_iter().flatten().collect()
}

#[test]
fn f4_and_shift_arrows_draw_a_box() {
    let (_directory, root) = blank();
    let drawn = draw(
        &root,
        keys(vec![
            vec![key("f4")],
            shift("right", 4),
            shift("down", 2),
            shift("left", 4),
            shift("up", 2),
            shift("right", 1),
        ]),
    );
    // "\n" is two lines; going down off the second adds a third, which has
    // no ending.
    assert_eq!(drawn.text, "┌───┐\n│   │\n└───┘");
    assert!(drawn.info.ends_with("{┼}"), "{:?}", drawn.info);
}

#[test]
fn a_second_f4_draws_double_and_a_third_stops() {
    let (_directory, root) = blank();
    let drawn = draw(
        &root,
        keys(vec![vec![key("f4"), key("f4")], shift("right", 3)]),
    );
    assert_eq!(drawn.text, "═══\n");
    assert!(drawn.info.ends_with("{╬}"), "{:?}", drawn.info);
    fs::write(root.join("text.txt"), "abc\n").unwrap();
    let drawn = draw(
        &root,
        keys(vec![
            vec![key("f4"), key("f4"), key("f4")],
            shift("right", 2),
        ]),
    );
    // Shift+arrows mark again.
    assert_eq!(drawn.mode, 0);
    assert_eq!(drawn.block, "ab");
}

#[test]
fn plain_arrows_only_move_and_down_adds_a_line() {
    let (_directory, root) = blank();
    let drawn = draw(
        &root,
        vec![key("f4"), key("down"), key("down"), key("right")],
    );
    // A third line, added by the second Down.
    assert_eq!(drawn.text, "\n\n");
    assert_eq!(drawn.cursor, (2, 1));
}

#[test]
fn ctrl_arrows_erase_and_trim_the_junction_beside() {
    let (_directory, root) = blank();
    fs::write(root.join("text.txt"), " │ \n─┼─\n │ \n").unwrap();
    let drawn = draw(&root, vec![key("f4"), key("down"), ctrl("right")]);
    // The cell (1, 0) is blanked and the cross loses its left arm.
    assert_eq!(drawn.text, " │ \n ├─\n │ \n");
}

#[test]
fn ctrl_q_ctrl_m_switches_too_and_each_stroke_is_one_undo() {
    let (_directory, root) = blank();
    let drawn = draw(
        &root,
        keys(vec![
            vec![ctrl("q"), key("enter")],
            shift("right", 2),
            vec![alt("backspace")],
        ]),
    );
    assert_eq!(drawn.mode, 1);
    assert_eq!(drawn.text, "─\n");
}

// -- beyond Python's: what mutations showed uncaught -------------------------------------

#[test]
fn ctrl_q_m_switches_as_ctrl_q_ctrl_m_does() {
    let (_directory, root) = blank();
    let drawn = draw(&root, vec![ctrl("q"), key("m"), ctrl("q"), ctrl("m")]);
    assert_eq!(drawn.mode, 2);
}

#[test]
fn going_straight_back_draws_nothing() {
    let (_directory, root) = blank();
    let drawn = draw(
        &root,
        keys(vec![vec![key("f4")], shift("right", 1), shift("left", 1)]),
    );
    assert_eq!(drawn.text, "─\n");
    assert_eq!(drawn.cursor, (0, 0));
}

#[test]
fn a_plain_move_leaves_the_pen_where_it_came_in() {
    // DN's `LastDir` changes only with a stroke: after Down the pen still
    // came in from the left, so the next stroke right is straight.
    let (_directory, root) = blank();
    let drawn = draw(
        &root,
        keys(vec![
            vec![key("f4")],
            shift("right", 1),
            vec![key("down")],
            shift("right", 1),
        ]),
    );
    assert_eq!(drawn.text, "─\n ─");
}

#[test]
fn switching_lifts_the_pen() {
    let (_directory, root) = blank();
    let drawn = draw(
        &root,
        keys(vec![
            vec![key("f4")],
            shift("right", 1),
            vec![key("f4")],
            shift("left", 1),
        ]),
    );
    // Straight back would draw nothing; with the pen lifted it draws double.
    assert_eq!(drawn.text, "─═\n");
}

#[test]
fn alt_and_a_bare_letter_are_not_drawing_keys() {
    let (_directory, root) = blank();
    fs::write(root.join("text.txt"), "(x)\n").unwrap();
    // Alt+Right is the bracket pair; a plain e is typed.
    let typed_e = KeyEvent {
        char: Some('e'),
        ..KeyEvent::new("e")
    };
    let drawn = draw(&root, vec![key("f4"), alt("right"), typed_e.into()]);
    assert_eq!(drawn.text, "(xe)\n");
    // Ctrl+X and Ctrl+E are Down and Up, erasing as Ctrl+arrows do -- but
    // not straight back the way the pen came.
    let drawn = draw(&root, vec![key("f4"), key("down"), ctrl("x"), ctrl("e")]);
    assert_eq!(drawn.cursor, (1, 0));
    assert_eq!(drawn.text, "(x)\n \n");
}

#[test]
fn drawing_what_is_already_there_changes_nothing() {
    let (_directory, root) = blank();
    fs::write(root.join("text.txt"), "─\n").unwrap();
    let drawn = draw(&root, keys(vec![vec![key("f4")], shift("right", 1)]));
    assert_eq!(drawn.text, "─\n");
    assert!(!drawn.modified);
}

#[test]
fn erasing_trims_the_junction_above_below_and_left() {
    let (_directory, root) = blank();
    fs::write(root.join("text.txt"), "─┬─\n │ \n").unwrap();
    let drawn = draw(
        &root,
        vec![key("f4"), key("down"), key("right"), ctrl("up")],
    );
    assert_eq!(drawn.text, "───\n   \n");
    fs::write(root.join("text.txt"), " │ \n─┴─\n").unwrap();
    let drawn = draw(&root, vec![key("f4"), key("right"), ctrl("down")]);
    assert_eq!(drawn.text, "   \n───\n");
    fs::write(root.join("text.txt"), " │ \n├─ \n │ \n").unwrap();
    let drawn = draw(
        &root,
        vec![key("f4"), key("down"), key("right"), ctrl("right")],
    );
    assert_eq!(drawn.text, " │ \n│  \n │ \n");
}

#[test]
fn a_click_on_the_pen_s_mark_is_where_the_block_s_kind_was() {
    let (_directory, root) = blank();
    let drawn = draw(&root, vec![key("f4")]);
    assert_eq!(drawn.indicator, "{┼}");
}

#[test]
fn the_mark_shows_the_pen_over_either_kind_of_block() {
    assert_eq!(block_mark(true, 0, true), "(↕)");
    assert_eq!(block_mark(false, 0, true), "(↔)");
    assert_eq!(block_mark(true, 1, true), "{┼}");
    assert_eq!(block_mark(false, 2, true), "{╬}");
    assert_eq!(block_mark(true, 0, false), "(|)");
    assert_eq!(block_mark(false, 0, false), "(-)");
    assert_eq!(block_mark(true, 1, false), "{+}");
    assert_eq!(block_mark(false, 2, false), "{#}");
}
