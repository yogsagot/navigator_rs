//! A panel reads its directory on a thread: a slow one never stops the screen
//! -- Python's `test_panel_scan.py`.
//!
//! Python's monkeypatched `scan_directory` and `SCAN_GRACE` are
//! `panel::hooks::BEFORE_SCAN` and `SCAN_GRACE`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use navkit::application::{AppContext, Application};
use navkit::style::DEFAULT_STYLE;
use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, ScreenBuffer, Surface, Tree, Widget};
use tempfile::TempDir;

use super::quiet_navigator;
use crate::Navigator;
use crate::widgets::manager::panel::panel::hooks;
use crate::widgets::manager::panel::{DirEntry, Panel};
use crate::widgets::{Manager, Shell};

fn tree() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("slow")).unwrap();
    fs::write(root.join("slow").join("inside.txt"), "x").unwrap();
    fs::create_dir(root.join("slow").join("deeper")).unwrap();
    fs::create_dir(root.join("fast")).unwrap();
    fs::write(root.join("one.txt"), "1").unwrap();
    (directory, root)
}

/// Reading `slow` waits until released, as a dead mount would.
#[derive(Clone, Default)]
struct SlowDir(Arc<AtomicBool>);

impl SlowDir {
    fn new() -> SlowDir {
        let slow = SlowDir::default();
        let release = slow.0.clone();
        hooks::BEFORE_SCAN.with(|hook| {
            *hook.borrow_mut() = Some(Arc::new(move |path: &Path| {
                if path.file_name().is_some_and(|name| name == "slow") {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while !release.load(Ordering::SeqCst) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            }))
        });
        hooks::SCAN_GRACE.with(|grace| grace.set(Some(Duration::from_millis(10))));
        slow
    }

    fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    fn clear(&self) {
        self.0.store(false, Ordering::SeqCst);
    }

    fn setter(&self) -> Action {
        let slow = self.clone();
        Action::call(move |_| slow.set())
    }
}

fn navigator(path: &Path) -> Application<Navigator> {
    quiet_navigator(path)
}

fn left(tree: &Tree) -> &Panel {
    let manager = tree.get::<Shell>(tree.root().unwrap()).unwrap().manager;
    let left = tree.get::<Manager>(manager).unwrap().left;
    tree.get::<Panel>(left).unwrap()
}

fn names(panel: &Panel) -> Vec<String> {
    panel
        .items
        .get_untracked()
        .iter()
        .map(|item| item.to_string())
        .collect()
}

fn selected_name(panel: &Panel) -> Option<String> {
    panel
        .selected
        .get_untracked()
        .and_then(|item| item.get::<DirEntry>().map(|entry| entry.name.clone()))
}

/// The left panel's cursor on `name`.
fn go_to(name: &'static str) -> Action {
    Action::call(move |context| {
        let panel = left(&context.tree);
        let index = names(panel).iter().position(|seen| seen == name).unwrap();
        panel.cursor.set(index as i32);
    })
}

fn until(predicate: impl Fn(&Tree) -> bool + Send + Sync + 'static) -> Action {
    Action::until(move |context| predicate(&context.tree))
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn record<T: Send + 'static>(
    seen: &Arc<Mutex<Vec<T>>>,
    read: impl FnOnce(&mut AppContext) -> T + Send + 'static,
) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let value = read(context);
        seen.lock().unwrap().push(value);
    })
}

/// The panel's row `y`, painted at its own size.
fn row_text(tree: &Tree, panel: &Panel, y: i32) -> String {
    let manager = tree.get::<Shell>(tree.root().unwrap()).unwrap().manager;
    let frame = tree.frame(tree.get::<Manager>(manager).unwrap().left);
    let mut buffer = ScreenBuffer::new(frame.width, frame.height, DEFAULT_STYLE);
    panel.render(&frame, &mut buffer);
    (0..frame.width)
        .map(|x| buffer.get(x, y).text.to_string())
        .collect()
}

#[test]
fn a_slow_directory_says_so_and_the_screen_keeps_going() {
    let (_directory, root) = tree();
    let slow = SlowDir::new();
    let mut app = navigator(&root);
    type Look = (bool, usize, Option<String>, String);
    let seen: Arc<Mutex<Vec<Look>>> = Arc::default();
    let after = Arc::new(Mutex::new(Vec::new()));
    let ticks = Arc::new(AtomicUsize::new(0));
    let counter = ticks.clone();
    run_app(
        &mut app,
        vec![
            go_to("slow"),
            Action::call(move |context| {
                let counter = counter.clone();
                let _ = context
                    .tree
                    .call_every(Duration::from_millis(10), move |_tree| {
                        counter.fetch_add(1, Ordering::SeqCst);
                        Box::pin(async {})
                    });
            }),
            KeyEvent::new("enter").into(),
            pause(),
            until(|tree| left(tree).scanning.get_untracked()),
            record(&seen, |context| {
                let tree = &context.tree;
                let panel = left(tree);
                let y = panel.inset.get_untracked() + panel.header.get_untracked();
                (
                    panel.scanning.get_untracked(),
                    panel.items.get_untracked().len(),
                    selected_name(panel),
                    row_text(tree, panel, y),
                )
            }),
            // Nothing selected: nothing entered.
            KeyEvent::new("enter").into(),
            pause(),
            slow.setter(),
            until(|tree| !left(tree).scanning.get_untracked()),
            record(&after, |context| {
                let panel = left(&context.tree);
                (
                    names(panel),
                    panel.path.get_untracked(),
                    panel.cursor.get_untracked(),
                )
            }),
        ],
    )
    .unwrap();
    let (scanning, items, selected, row) = seen.lock().unwrap()[0].clone();
    assert!(scanning);
    assert_eq!((items, selected), (0, None));
    assert!(row.contains("Reading directory..."), "{row:?}");
    let (names, path, cursor) = after.lock().unwrap()[0].clone();
    assert_eq!(names, ["..", "deeper", "inside.txt"]);
    assert_eq!((path, cursor), (root.join("slow"), 0));
    // The loop went on ticking while the read waited.
    assert!(ticks.load(Ordering::SeqCst) >= 5);
}

#[test]
fn a_read_that_lands_after_the_panel_moved_on_is_dropped() {
    let (_directory, root) = tree();
    let slow = SlowDir::new();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let back = root.clone();
    run_app(
        &mut app,
        vec![
            go_to("slow"),
            KeyEvent::new("enter").into(),
            until(|tree| left(tree).scanning.get_untracked()),
            // Back out before `slow` was read: the parent is fast.
            Action::call(move |context| left(&context.tree).path.set(back)),
            until(|tree| !left(tree).scanning.get_untracked()),
            slow.setter(),
            pause(),
            pause(),
            record(&seen, |context| {
                let panel = left(&context.tree);
                (panel.path.get_untracked(), names(panel))
            }),
        ],
    )
    .unwrap();
    let (path, names) = seen.lock().unwrap()[0].clone();
    assert_eq!(path, root);
    assert!(!names.contains(&"inside.txt".to_string()) && names.contains(&"slow".to_string()));
}

#[test]
fn backing_out_of_a_slow_directory_lands_on_it() {
    // The cursor goes back to where it came from, as it does for a fast one.
    let (_directory, root) = tree();
    let slow = SlowDir::new();
    let mut app = navigator(&root.join("slow").join("deeper"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let hold = slow.clone();
    run_app(
        &mut app,
        vec![
            Action::call(move |_| hold.clear()),
            // ".." from deeper: into slow.
            KeyEvent::new("enter").into(),
            until(|tree| left(tree).scanning.get_untracked()),
            slow.setter(),
            until(|tree| !left(tree).scanning.get_untracked()),
            record(&seen, |context| selected_name(left(&context.tree))),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some("deeper".to_string())]);
}

#[test]
fn a_slow_re_read_keeps_the_rows_and_the_cursor() {
    let (_directory, root) = tree();
    let slow = SlowDir::new();
    // Before the panels' first read, which is waited for.
    slow.set();
    let mut app = navigator(&root.join("slow"));
    let during = Arc::new(Mutex::new(Vec::new()));
    let name = Arc::new(Mutex::new(Vec::new()));
    let hold = slow.clone();
    let added = root.join("slow").join("added.txt");
    run_app(
        &mut app,
        vec![
            until(|tree| left(tree).items.get_untracked().len() == 3),
            go_to("inside.txt"),
            Action::call(move |context| {
                hold.clear();
                left(&context.tree).reload();
            }),
            pause(),
            pause(),
            record(&during, |context| {
                let panel = left(&context.tree);
                (
                    panel.scanning.get_untracked(),
                    panel.items.get_untracked().len(),
                )
            }),
            Action::call(move |_| fs::write(&added, "+").unwrap()),
            slow.setter(),
            until(|tree| left(tree).items.get_untracked().len() == 4),
            record(&name, |context| selected_name(left(&context.tree))),
        ],
    )
    .unwrap();
    // The same directory: its rows stay up.
    assert_eq!(*during.lock().unwrap(), [(false, 3)]);
    assert_eq!(*name.lock().unwrap(), [Some("inside.txt".to_string())]);
}

#[test]
fn with_no_application_the_read_is_waited_for() {
    let (_directory, root) = tree();
    let slow = SlowDir::new();
    let release = slow.clone();
    // Let go from another thread a little later: the model blocks until then.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        release.set();
    });
    let (mounted, _geometry) = super::panel(&root.join("slow"));
    let panel: &Panel = &mounted;
    assert!(!panel.scanning.get_untracked());
    assert_eq!(names(panel), ["..", "deeper", "inside.txt"]);
}

#[test]
fn a_re_read_before_a_slow_read_lands_keeps_where_the_cursor_was_going() {
    // Backing out into a slow directory, then re-reading it before the read
    // lands: the cursor still goes back to where it came from.
    let (_directory, root) = tree();
    let slow = SlowDir::new();
    let mut app = navigator(&root.join("slow").join("deeper"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let hold = slow.clone();
    run_app(
        &mut app,
        vec![
            Action::call(move |_| hold.clear()),
            KeyEvent::new("enter").into(),
            until(|tree| left(tree).scanning.get_untracked()),
            Action::call(|context| left(&context.tree).reload()),
            pause(),
            slow.setter(),
            until(|tree| !left(tree).scanning.get_untracked()),
            record(&seen, |context| selected_name(left(&context.tree))),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some("deeper".to_string())]);
}
