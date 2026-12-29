//! F5 and F6: the Copy dialog, the columns its check boxes need, and the copy
//! end to end.  Python's `tests/test_copy_dialog.py`.
//!
//! Python's autouse fixture resets the dialog's session memory; here it is
//! the thread's, and every test has its own thread.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use navkit::application::{AppContext, Application};
use navkit::events::{MouseAction, MouseButton, MouseClickEvent};
use navkit::style::DEFAULT_STYLE;
use navkit::testing::{Action, FakeTerminal, awaited, run_app_settling, settle};
use navkit::{Frame, KeyEvent, ScreenBuffer, Tree, Widget, WidgetId};
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::cluster::Cluster;
use navml::widgets::dialog::control::{caption_runs, escape_caption, parse_shortcut};
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::input_line::InputLine;
use navml::widgets::dialog::label::Label;
use navml::widgets::dialog::radio_buttons::RadioButtons;
use navml::widgets::progress_bar::ProgressBar;
use tempfile::TempDir;

use super::row_of;
use crate::Navigator;
use crate::filecopy::{ASK, CHECK_FREE, CopyRequest, MOVE, OVERWRITE, Overwrite, PRESERVE};
use crate::scheme::{default_scheme, load_scheme};
use crate::widgets::file_ops::copy_dialog::CopyDialog;
use crate::widgets::file_ops::copy_dialog::copy_dialog::{prompt_for, target_for};
use crate::widgets::file_ops::copy_progress::CopyProgress;
use crate::widgets::file_ops::copy_progress::copy_progress::{count, fit};
use crate::widgets::file_ops::overwrite_query::OverwriteQuery;
use crate::widgets::manager::commands::Copy;
use crate::widgets::manager::panel::{DirEntry, Panel};
use crate::widgets::{Manager, Shell};

pub(super) fn entry(name: &str, is_dir: bool) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        is_dir,
        ..DirEntry::default()
    }
}

pub(super) fn file(name: &str) -> DirEntry {
    entry(name, false)
}

// -- captions -----------------------------------------------------------------

#[test]
fn every_marked_run_is_highlighted_and_the_first_is_the_shortcut() {
    let text = "~C~opy file ~a~~b.txt~ to";
    let runs: Vec<(String, bool)> = [
        ("C", true),
        ("opy file ", false),
        ("a~b.txt", true),
        (" to", false),
    ]
    .iter()
    .map(|&(run, marked)| (run.to_string(), marked))
    .collect();
    assert_eq!(caption_runs(text), runs);
    assert_eq!(parse_shortcut(text).2, "c");
    assert_eq!(escape_caption("a~b"), "a~~b");
}

// -- the prompt and the target ------------------------------------------------

#[test]
fn the_prompt_says_what_is_being_copied() {
    assert_eq!(
        prompt_for(&[file("a.txt")], false),
        "~C~opy file ~a.txt~ to"
    );
    assert_eq!(
        prompt_for(&[entry("docs", true)], false),
        "~C~opy Directory ~docs~ to"
    );
    assert_eq!(
        prompt_for(&[file("a"), file("b"), file("c")], false),
        "~C~opy ~3 files~ to"
    );
    assert_eq!(
        prompt_for(&[file("a.txt")], true),
        "~R~ename or move file ~a.txt~ to"
    );
    assert_eq!(prompt_for(&[file("x~y")], false), "~C~opy file ~x~~y~ to");
}

#[test]
fn the_target_is_the_other_panel() {
    let (here, there) = (Path::new("/tmp/a"), Path::new("/tmp/b"));
    assert_eq!(
        target_for(&[file("f.txt")], here, Some(there), false),
        "/tmp/b/f.txt"
    );
    assert_eq!(
        target_for(&[entry("d", true)], here, Some(there), false),
        "/tmp/b/"
    );
    assert_eq!(
        target_for(&[file("f"), file("g")], here, Some(there), false),
        "/tmp/b/"
    );
}

#[test]
fn with_nowhere_else_f5_is_blank_and_f6_renames_in_place() {
    let here = Path::new("/tmp/a");
    assert_eq!(target_for(&[file("f.txt")], here, Some(here), false), "");
    assert_eq!(
        target_for(&[file("f.txt")], here, Some(here), true),
        "f.txt"
    );
    assert_eq!(
        target_for(&[file("f"), file("g")], here, Some(here), true),
        ""
    );
}

// -- the dialog ---------------------------------------------------------------

/// A Copy dialog in a tree of its own, not shown.
fn dialog(entries: &[DirEntry], here: &Path, other: &Path, is_move: bool) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = CopyDialog::insert_for(
        &mut tree,
        Frame::default(),
        entries,
        here,
        Some(other),
        true,
        is_move,
    );
    settle();
    (tree, id)
}

fn title(tree: &Tree, id: WidgetId) -> String {
    tree.find::<Dialog>(id).unwrap().modal().title.get()
}

fn target_value(tree: &Tree, id: WidgetId) -> String {
    let dialog = tree.get::<CopyDialog>(id).unwrap();
    tree.get::<Field>(dialog.target).unwrap().value.get()
}

fn mode_value(tree: &Tree, id: WidgetId) -> &navkit::reactive::Reactive<i64> {
    let dialog = tree.get::<CopyDialog>(id).unwrap();
    &tree.find::<Cluster>(dialog.mode).unwrap().value
}

fn options_value(tree: &Tree, id: WidgetId) -> &navkit::reactive::Reactive<i64> {
    let dialog = tree.get::<CopyDialog>(id).unwrap();
    &tree.find::<Cluster>(dialog.options).unwrap().value
}

#[test]
fn the_dialog_opens_seeded() {
    let (tree, id) = dialog(
        &[file("f.txt")],
        Path::new("/tmp/a"),
        Path::new("/tmp/b"),
        false,
    );
    assert_eq!(title(&tree, id), "Copy");
    let found = tree.get::<CopyDialog>(id).unwrap();
    assert_eq!(
        tree.get::<Label>(found.prompt_caption).unwrap().text.get(),
        "~C~opy file ~f.txt~ to"
    );
    assert_eq!(target_value(&tree, id), "/tmp/b/f.txt");
    let line = tree.get::<Field>(found.target).unwrap().entry;
    assert_eq!(
        tree.find::<InputLine>(line).unwrap().selected_text(),
        target_value(&tree, id)
    );
    assert_eq!(mode_value(&tree, id).get(), ASK);
    assert_eq!(options_value(&tree, id).get(), PRESERVE);
}

#[test]
fn f6_ticks_remove_source() {
    let here = Path::new("/tmp/a");
    let (tree, id) = dialog(&[file("f.txt")], here, here, true);
    assert_eq!(title(&tree, id), "Rename/move");
    assert_ne!(options_value(&tree, id).get() & MOVE, 0);
}

#[test]
fn ok_answers_a_request_and_is_remembered() {
    let (here, there) = (Path::new("/tmp/a"), Path::new("/tmp/b"));
    let (tree, id) = dialog(&[file("f.txt"), file("g")], here, there, false);
    mode_value(&tree, id).set(OVERWRITE);
    options_value(&tree, id).set(CHECK_FREE | MOVE);
    let request = tree.get::<CopyDialog>(id).unwrap().accept();
    assert_eq!(
        request,
        Some(CopyRequest {
            sources: vec![here.join("f.txt"), here.join("g")],
            target: "/tmp/b/".to_string(),
            mode: OVERWRITE,
            options: CHECK_FREE | MOVE,
            flush: true,
        })
    );
    // The next F5 opens as this one closed, less F6's *Remove source*.
    let (again, id) = dialog(&[file("f.txt")], here, there, false);
    assert_eq!(mode_value(&again, id).get(), OVERWRITE);
    assert_eq!(options_value(&again, id).get(), CHECK_FREE);
}

#[test]
fn the_request_flushes_as_system_setup_says() {
    crate::settings::shared().system.flush_buffers.set(false);
    let (tree, id) = dialog(
        &[file("f.txt")],
        Path::new("/tmp/a"),
        Path::new("/tmp/b"),
        false,
    );
    let request = tree.get::<CopyDialog>(id).unwrap().accept().unwrap();
    assert!(!request.flush);
}

#[test]
fn an_empty_line_answers_nothing() {
    let here = Path::new("/tmp/a");
    let (tree, id) = dialog(&[file("f.txt")], here, here, false);
    assert_eq!(tree.get::<CopyDialog>(id).unwrap().accept(), None);
}

fn captions(tree: &Tree, buttons: &[WidgetId]) -> Vec<(String, i32)> {
    buttons
        .iter()
        .map(|&button| {
            let text = parse_shortcut(&tree.get::<Button>(button).unwrap().text.get()).0;
            (text, tree.frame(button).x)
        })
        .collect()
}

#[test]
fn the_buttons_are_dns_own_row() {
    let (mut tree, id) = dialog(
        &[file("f.txt")],
        Path::new("/tmp/a"),
        Path::new("/tmp/b"),
        false,
    );
    let buttons = tree.get::<CopyDialog>(id).unwrap().buttons_row();
    tree.set_root(Some(id));
    tree.layout(id, 80, 24);
    settle();
    assert_eq!(
        captions(&tree, &buttons),
        [
            ("OK".to_string(), 5),
            ("Cancel".to_string(), 18),
            ("Tree".to_string(), 31),
            ("Help".to_string(), 44)
        ]
    );
    assert!(tree.geometry(buttons[3]).inert.get());
    // The line first, as DN's resource had it: Tab order is building order.
    let line = tree
        .get::<Field>(tree.get::<CopyDialog>(id).unwrap().target)
        .unwrap()
        .entry;
    assert_eq!(tree.focusable(id).first(), Some(&line));
}

#[test]
fn the_overwrite_query_lists_the_files_and_five_buttons() {
    let mut tree = Tree::new();
    let question = Overwrite {
        source: PathBuf::from("/a/x~y.txt"),
        dest: PathBuf::from("/b/x~y.txt"),
        source_size: 1234,
        dest_size: 5,
        source_mtime: 0.0,
        dest_mtime: 0.0,
    };
    let id = OverwriteQuery::insert_for(&mut tree, Frame::default(), &question);
    tree.set_root(Some(id));
    tree.layout(id, 80, 24);
    settle();
    let query = tree.get::<OverwriteQuery>(id).unwrap();
    assert_eq!(
        captions(&tree, &query.buttons_row()),
        [
            ("Overwrite".to_string(), 2),
            ("Append".to_string(), 16),
            ("Rename".to_string(), 28),
            ("Skip".to_string(), 40),
            ("Cancel".to_string(), 52)
        ]
    );
    let details = tree
        .get::<navml::widgets::dialog::static_text::StaticText>(query.details)
        .unwrap()
        .text
        .get();
    let lines: Vec<&str> = details.lines().collect();
    assert_eq!(lines[0], "File x~~y.txt");
    assert_eq!(lines[1], "already exists in destination directory");
    // The sizes right-aligned to one width, with DN's thousands commas.
    assert!(lines[3].ends_with("  1,234 bytes"), "{:?}", lines[3]);
    assert!(lines[4].ends_with("      5 bytes"), "{:?}", lines[4]);
}

// -- clusters in columns ------------------------------------------------------

/// Four check boxes in a 40 by `height` cluster, mounted.
fn four_boxes(height: i32) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = CheckBoxes::insert(&mut tree, Frame::default());
    tree.find::<Cluster>(id).unwrap().items.set(
        ["~A~b", "~C~ccc", "~E~e", "~G~"]
            .iter()
            .map(|item| item.to_string())
            .collect(),
    );
    tree.set_root(Some(id));
    tree.layout(id, 40, height);
    settle();
    (tree, id)
}

fn painted(tree: &Tree, id: WidgetId) -> ScreenBuffer {
    let frame = tree.frame(id);
    let mut buffer = ScreenBuffer::new(frame.width, frame.height, DEFAULT_STYLE);
    tree.get::<CheckBoxes>(id)
        .unwrap()
        .render(&frame, &mut buffer);
    buffer
}

fn trimmed(buffer: &ScreenBuffer, y: i32) -> String {
    row_of(buffer, y).trim_end().to_string()
}

#[test]
fn a_short_cluster_runs_into_a_second_column() {
    let (tree, id) = four_boxes(2);
    let buffer = painted(&tree, id);
    // The second column two cells past the widest caption, as TCluster's
    // `Column` stepped.
    assert_eq!(trimmed(&buffer, 0), "[ ] Ab    [ ] Ee");
    assert_eq!(trimmed(&buffer, 1), "[ ] Cccc  [ ] G");
    let cluster = tree.find::<Cluster>(id).unwrap();
    assert_eq!(cluster.item_at(12, 1), Some(3));
    assert_eq!(cluster.item_at(2, 0), Some(0));
    assert_eq!(cluster.item_at(12, 5), None);
}

#[test]
fn a_tall_cluster_is_one_column() {
    let (tree, id) = four_boxes(4);
    let buffer = painted(&tree, id);
    let rows: Vec<String> = (0..4).map(|y| trimmed(&buffer, y)).collect();
    assert_eq!(rows, ["[ ] Ab", "[ ] Cccc", "[ ] Ee", "[ ] G"]);
}

#[test]
fn left_and_right_move_a_column() {
    let (mut tree, id) = four_boxes(2);
    let sel = tree.find::<Cluster>(id).unwrap().sel;
    awaited(tree.dispatch_key(id, &KeyEvent::new("right")));
    assert_eq!(sel.get(), 2);
    awaited(tree.dispatch_key(id, &KeyEvent::new("right")));
    assert_eq!(sel.get(), 2);
    awaited(tree.dispatch_key(id, &KeyEvent::new("left")));
    assert_eq!(sel.get(), 0);
}

#[test]
fn a_click_in_the_second_column_toggles_its_item() {
    let (mut tree, id) = four_boxes(2);
    let press = MouseClickEvent {
        x: 13,
        y: 1,
        button: MouseButton::Left,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    };
    awaited(tree.dispatch_mouse(id, &press));
    assert_eq!(tree.find::<Cluster>(id).unwrap().value.get(), 1 << 3);
}

#[test]
fn radio_buttons_choose_as_they_move_across() {
    let mut tree = Tree::new();
    let id = RadioButtons::insert(&mut tree, Frame::default());
    tree.find::<Cluster>(id).unwrap().items.set(vec![
        "a".to_string(),
        "b".to_string(),
        "c".to_string(),
    ]);
    tree.set_root(Some(id));
    tree.layout(id, 40, 2);
    settle();
    awaited(tree.dispatch_key(id, &KeyEvent::new("right")));
    assert_eq!(tree.find::<Cluster>(id).unwrap().value.get(), 2);
}

// -- end to end ---------------------------------------------------------------

/// Directories `a` (holding `one.txt` and `two.txt`) and `b`, empty.
pub(super) fn two() -> (TempDir, PathBuf, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(a.join("one.txt"), "one").unwrap();
    fs::write(a.join("two.txt"), "two").unwrap();
    (directory, a, b)
}

pub(super) fn navigator_on(left: &Path, right: &Path) -> Application<Navigator> {
    Navigator::application(left.to_path_buf(), right.to_path_buf(), default_scheme())
        .unwrap()
        .with_terminal(FakeTerminal::new(80, 24))
}

pub(super) fn manager_of(tree: &Tree) -> &Manager {
    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
    tree.get::<Manager>(shell.manager).unwrap()
}

pub(super) fn left_of(tree: &Tree) -> &Panel {
    tree.get::<Panel>(manager_of(tree).left).unwrap()
}

pub(super) fn right_of(tree: &Tree) -> &Panel {
    tree.get::<Panel>(manager_of(tree).right).unwrap()
}

/// Put the left panel's cursor on `name`.
pub(super) fn cursor_on(name: &'static str) -> Action {
    Action::call(move |context| {
        let panel = left_of(&context.tree);
        let index = panel
            .entries()
            .iter()
            .position(|entry| entry.name == name)
            .unwrap();
        panel.cursor.set(index as i32);
    })
}

/// The whole screen as text, painted on the loop.
pub(super) fn screen_text(context: &mut AppContext) -> String {
    let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
    let root = context.tree.root().unwrap();
    context.tree.render_tree(root, &mut buffer);
    (0..24)
        .map(|y| row_of(&buffer, y))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn record<T: Send + 'static>(
    seen: &Arc<Mutex<Vec<T>>>,
    read: impl FnOnce(&mut AppContext) -> T + Send + 'static,
) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let value = read(context);
        seen.lock().unwrap().push(value);
    })
}

/// `actions`, then whether every modal is down, asked at each of up to
/// [`CLOSE_STEPS`] steps and recorded in `after` once: a copy or an erase runs
/// on a worker thread, and on a loaded machine its box closes later than a
/// few steps after Enter.
pub(super) fn until_closed(mut actions: Vec<Action>, after: &Arc<Mutex<Vec<bool>>>) -> Vec<Action> {
    let closed = Arc::new(Mutex::new(false));
    for _ in 0..CLOSE_STEPS {
        let closed = closed.clone();
        actions.push(Action::call(move |context| {
            let mut closed = closed.lock().unwrap();
            *closed = *closed || context.tree.modal().is_none();
        }));
    }
    let after = after.clone();
    actions.push(Action::call(move |_| {
        after.lock().unwrap().push(*closed.lock().unwrap());
    }));
    actions
}

/// How many steps [`until_closed`] waits: a second and a half at
/// [`SETTLE`]'s pace, inside the five the run is allowed.
const CLOSE_STEPS: usize = 15;

/// The top modal's prompt and the captions of its buttons on show, if it is
/// a dialog: what a question asks, and what it lets the user answer.
pub(super) fn question_of(context: &mut AppContext) -> Option<(String, Vec<String>)> {
    let tree = &context.tree;
    let modal = tree.modal()?;
    let dialog = tree.find::<Dialog>(modal)?;
    let captions = dialog
        .buttons_row()
        .into_iter()
        .filter(|&button| tree.geometry(button).visible.get())
        .map(|button| tree.find::<Button>(button).unwrap().text.get())
        .collect();
    Some((dialog.prompt.get(), captions))
}

pub(super) fn modal_is<T: Widget>(context: &AppContext) -> bool {
    let tree = &context.tree;
    tree.modal()
        .is_some_and(|modal| tree.get::<T>(modal).is_some())
}

pub(super) const SETTLE: Duration = Duration::from_millis(100);

#[test]
fn f5_copies_what_is_tagged_to_the_other_panel() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let marked = Arc::new(Mutex::new(Vec::new()));
    let shown = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        KeyEvent::new("insert").into(),
        record(&marked, |context| left_of(&context.tree).marked.get()),
        KeyEvent::new("f5").into(),
        record(&shown, |context| {
            (
                modal_is::<CopyDialog>(context),
                screen_text(context).contains(" Copy "),
            )
        }),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        Action::call(|_| {}),
        record(&after, |context| {
            let tree = &context.tree;
            let right: Vec<String> = right_of(tree)
                .entries()
                .into_iter()
                .map(|entry| entry.name)
                .collect();
            (
                tree.modal().is_none(),
                left_of(tree).marked.get().is_empty(),
                right,
            )
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(
        marked.lock().unwrap()[0].iter().collect::<Vec<_>>(),
        ["one.txt"]
    );
    assert_eq!(*shown.lock().unwrap(), [(true, true)]);
    let (closed, untagged, right) = after.lock().unwrap()[0].clone();
    assert!(closed && untagged);
    assert!(right.contains(&"one.txt".to_string()));
    assert_eq!(fs::read_to_string(b.join("one.txt")).unwrap(), "one");
    assert!(!b.join("two.txt").exists());
}

#[test]
fn f5_asks_before_overwriting() {
    let (_directory, a, b) = two();
    fs::write(b.join("one.txt"), "old").unwrap();
    let mut app = navigator_on(&a, &b);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    // Both tagged: Skip is for this file only, so the copy goes on to
    // `two.txt` -- which a stopped copy would not.
    let actions = vec![
        cursor_on("one.txt"),
        KeyEvent::new("insert").into(),
        KeyEvent::new("insert").into(),
        KeyEvent::new("f5").into(),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        Action::call(|_| {}),
        Action::call(|_| {}),
        record(&asked, |context| {
            (
                modal_is::<OverwriteQuery>(context),
                screen_text(context).contains("already exists"),
            )
        }),
        KeyEvent {
            char: Some('s'),
            alt: true,
            ..KeyEvent::new("s")
        }
        .into(),
        Action::call(|_| {}),
        Action::call(|_| {}),
    ];
    let actions = until_closed(actions, &after);
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*asked.lock().unwrap(), [(true, true)]);
    assert_eq!(*after.lock().unwrap(), [true]);
    assert_eq!(fs::read_to_string(b.join("one.txt")).unwrap(), "old");
    assert_eq!(fs::read_to_string(b.join("two.txt")).unwrap(), "two");
}

/// With *Create non-existing dir* ticked in Confirmations -- not DN's
/// default.  (The tick is Python's `c37485512`, taken with the setting.)
#[test]
fn f5_to_a_missing_directory_asks_yes_or_no_to_create_it() {
    let (_directory, a, b) = two();
    crate::settings::shared().confirmations.create_dir.set(true);
    let mut app = navigator_on(&a, &b);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let target = format!("{}/", b.join("new").display());
    let actions = vec![
        cursor_on("one.txt"),
        KeyEvent::new("f5").into(),
        Action::call(|_| {}),
        Action::call(move |context| {
            let tree = &context.tree;
            let id = tree.modal().unwrap();
            let field = tree.get::<CopyDialog>(id).unwrap().target;
            tree.get::<Field>(field).unwrap().value.set(target);
        }),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        Action::call(|_| {}),
        Action::call(|_| {}),
        record(&asked, question_of),
        KeyEvent {
            char: Some('y'),
            alt: true,
            ..KeyEvent::new("y")
        }
        .into(),
        Action::call(|_| {}),
        Action::call(|_| {}),
        Action::call(|_| {}),
    ];
    let actions = until_closed(actions, &after);
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    let asked = asked.lock().unwrap();
    let (prompt, buttons) = asked[0].clone().unwrap();
    assert!(prompt.starts_with("Would you like to create directory"));
    assert_eq!(buttons, ["~Y~es", "~N~o"]);
    assert_eq!(*after.lock().unwrap(), [true]);
    assert_eq!(fs::read_to_string(b.join("new/one.txt")).unwrap(), "one");
}

/// DN's default `Confirms` leaves `cfCreateSubdir` out.  Python's
/// `c37485512`, taken with the setting.
#[test]
fn f5_to_a_missing_directory_creates_it_unasked_by_default() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let after = Arc::new(Mutex::new(Vec::new()));
    let target = format!("{}/", b.join("new").display());
    let actions = vec![
        cursor_on("one.txt"),
        KeyEvent::new("f5").into(),
        Action::call(|_| {}),
        Action::call(move |context| {
            let tree = &context.tree;
            let id = tree.modal().unwrap();
            let field = tree.get::<CopyDialog>(id).unwrap().target;
            tree.get::<Field>(field).unwrap().value.set(target);
        }),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        Action::call(|_| {}),
        Action::call(|_| {}),
    ];
    let actions = until_closed(actions, &after);
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*after.lock().unwrap(), [true]);
    assert_eq!(fs::read_to_string(b.join("new/one.txt")).unwrap(), "one");
}

#[test]
fn f5_is_disabled_on_dot_dot() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        Action::call(|context| left_of(&context.tree).cursor.set(0)),
        record(&seen, |context| {
            let tree = &context.tree;
            let manager = manager_of(tree);
            let first = left_of(tree).entries()[0].name.clone();
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            (first, manager.enables(shell.manager, tree, &Copy))
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*seen.lock().unwrap(), [("..".to_string(), false)]);
}

// -- the progress bar ---------------------------------------------------------

fn bar_row(tree: &Tree, id: WidgetId) -> String {
    super::viewer::painted_row(tree, id)
}

#[test]
fn a_progress_bar_fills_its_width() {
    let mut tree = Tree::new();
    let id = ProgressBar::insert(&mut tree, Frame::default());
    tree.set_root(Some(id));
    tree.layout(id, 10, 1);
    let bar = tree.get::<ProgressBar>(id).unwrap();
    let (value, total, percent, fraction) = (bar.value, bar.total, bar.percent, bar.fraction);
    total.set(200);
    value.set(50);
    settle();
    assert_eq!(bar_row(&tree, id), "██▒▒▒▒▒▒▒▒");
    assert_eq!(percent.get(), 25);
    assert_eq!(fraction.get(), 0.25);
    tree.geometry(id).width.set(20);
    assert_eq!(bar_row(&tree, id), format!("█████{}", "▒".repeat(15)));
    total.set(0);
    assert_eq!(bar_row(&tree, id), "█".repeat(20));
    assert_eq!(percent.get(), 100);
    assert_eq!(fraction.get(), 1.0);
}

/// A progress box out of 100 bytes, half done, mounted on an 80 by 24 root.
fn half_done(stylesheet: Option<&str>) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    if let Some(theme) = stylesheet {
        tree.set_stylesheet(load_scheme(theme, &[]).unwrap());
    }
    let id = CopyProgress::insert(&mut tree, Frame::default());
    let progress = tree.get::<CopyProgress>(id).unwrap();
    progress.total.set(100);
    progress.done.set(50);
    tree.find::<Dialog>(id).unwrap().modal().modal_width.set(60);
    tree.set_root(Some(id));
    tree.layout(id, 80, 24);
    settle();
    (tree, id)
}

#[test]
fn the_copy_gauges_follow_the_box() {
    let (tree, id) = half_done(None);
    let bar = tree.get::<CopyProgress>(id).unwrap().total_bar;
    assert_eq!(tree.geometry(bar).width.get(), 52);
    assert_eq!(bar_row(&tree, bar).matches('█').count(), 26);
}

/// `TWhileView.Draw`'s `GetColor(7)`: slot [38], black on light grey in
/// `default`.  Not the dialog frame's white, which is what the bar inherits
/// with no rule.
#[test]
fn the_gauge_is_drawn_in_label_normal() {
    let (mut tree, id) = half_done(Some("default"));
    let caption = Label::insert(&mut tree, Frame::default());
    tree.add(id, caption);
    settle();
    let colours = |widget: WidgetId| {
        let style = tree.geometry(widget).style.get();
        (style.fg, style.bg)
    };
    let progress = tree.get::<CopyProgress>(id).unwrap();
    for bar in [progress.file_bar, progress.total_bar] {
        assert_eq!(colours(bar), colours(caption));
    }
    assert_ne!(colours(progress.total_bar).0, colours(id).0);
}

/// Rust only: what the box writes beside its gauges.  A long path loses its
/// head, never its tail, and a `~` shows as itself.
#[test]
fn the_progress_lines_cut_a_path_from_the_left() {
    assert_eq!(fit(" to ", "/tmp/b/", 60), " to /tmp/b/");
    let long = format!("/{}/end.txt", "x".repeat(80));
    let cut = fit(" Copying ", &long, 60);
    assert_eq!(cut.chars().count(), 60 - 4);
    assert!(cut.starts_with(" Copying ...") && cut.ends_with("x/end.txt"));
    assert_eq!(fit(" to ", "a~b", 60), " to a~~b");
    assert_eq!(count(1234567, 42), "1,234,567 bytes (42%)");
}
