//! Alt+B and the *New Manager defaults*' sort: `CM_SortBy` and
//! `TFilesCollection.Compare` -- Python's `test_panel_sort.py`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree, WidgetId};
use navml::widgets::menu::menu_box::MenuBox;
use navml::widgets::menu::popup_menu::PopupMenu;
use tempfile::TempDir;

use super::{quiet_navigator, typed};
use crate::widgets::manager::panel::panel::{KindsFirst, order_entries};
use crate::widgets::manager::panel::{DirEntry, Panel};
use crate::widgets::{Manager, Shell};

const FILE: u32 = 0o100644;
const RUN: u32 = 0o100755;
const DIR: u32 = 0o040755;

fn entry(name: &str, mode: u32, size: u64, mtime: f64) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        is_dir: mode == DIR,
        size,
        mode,
        mtime,
        ..DirEntry::default()
    }
}

fn names(entries: &[DirEntry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.name.as_str()).collect()
}

fn entries() -> Vec<DirEntry> {
    vec![
        entry("b.txt", FILE, 5, 3.0),
        entry("A.zip", FILE, 50, 1.0),
        entry("run", RUN, 1, 2.0),
        entry("zdir", DIR, 0, 9.0),
        entry("..", DIR, 0, 0.0),
        entry("adir", DIR, 0, 1.0),
        entry("c.png", FILE, 7, 5.0),
    ]
}

const BOTH: KindsFirst = KindsFirst {
    executables: true,
    archives: true,
};

fn sorted(sort: &str, first: KindsFirst) -> Vec<String> {
    names(&order_entries(entries(), sort, first))
        .into_iter()
        .map(String::from)
        .collect()
}

#[test]
fn name_puts_up_and_the_directories_first_and_ignores_case() {
    assert_eq!(
        sorted("name", KindsFirst::default()),
        ["..", "adir", "zdir", "A.zip", "b.txt", "c.png", "run"]
    );
}

#[test]
fn executables_and_archives_first_lead_the_files() {
    assert_eq!(
        sorted("name", BOTH),
        ["..", "adir", "zdir", "run", "A.zip", "b.txt", "c.png"]
    );
    let archives = KindsFirst {
        archives: true,
        ..KindsFirst::default()
    };
    assert_eq!(
        sorted("name", archives),
        ["..", "adir", "zdir", "A.zip", "b.txt", "c.png", "run"]
    );
}

#[test]
fn extension_sorts_by_what_follows_the_last_dot_none_first() {
    let mut all = entries();
    all.push(entry(".hidden", FILE, 0, 0.0));
    assert_eq!(
        names(&order_entries(all, "extension", KindsFirst::default())),
        [
            "..", "adir", "zdir", ".hidden", "run", "c.png", "b.txt", "A.zip"
        ]
    );
}

#[test]
fn size_and_time_go_largest_and_newest_first_without_the_two_flags() {
    assert_eq!(
        sorted("size", BOTH),
        ["..", "adir", "zdir", "A.zip", "c.png", "b.txt", "run"]
    );
    assert_eq!(
        sorted("time", BOTH),
        ["..", "zdir", "adir", "c.png", "b.txt", "run", "A.zip"]
    );
}

#[test]
fn type_is_dns_group_directories_executables_archives_then_the_rest() {
    let mut all = entries();
    all.push(entry("notes.md", FILE, 0, 0.0));
    all.push(entry("plain", FILE, 0, 0.0));
    // Image before document before none, as CATEGORIES orders them after
    // archive.
    assert_eq!(
        names(&order_entries(all, "type", KindsFirst::default())),
        [
            "..", "adir", "zdir", "run", "A.zip", "c.png", "b.txt", "notes.md", "plain"
        ]
    );
}

#[test]
fn unsorted_keeps_the_directory_order_after_up() {
    assert_eq!(
        sorted("unsorted", BOTH),
        ["..", "b.txt", "A.zip", "run", "zdir", "adir", "c.png"]
    );
}

// -- the panel ----------------------------------------------------------------

/// By name a, b, c; by size b, c, a; by time (newest first) c, b, a; and a
/// directory, sub.
fn place() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for (name, size, age) in [("a.txt", 1, 30), ("b.txt", 300, 20), ("c.txt", 20, 10)] {
        let path = root.join(name);
        fs::write(&path, vec![b'x'; size]).unwrap();
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    fs::create_dir(root.join("sub")).unwrap();
    (directory, root)
}

fn manager(tree: &Tree) -> &Manager {
    let manager = tree.get::<Shell>(tree.root().unwrap()).unwrap().manager;
    tree.get::<Manager>(manager).unwrap()
}

fn left(tree: &Tree) -> &Panel {
    tree.get::<Panel>(manager(tree).left).unwrap()
}

fn right(tree: &Tree) -> &Panel {
    tree.get::<Panel>(manager(tree).right).unwrap()
}

/// The panel's names, `..` left out.
fn listed(panel: &Panel) -> Vec<String> {
    panel
        .items
        .get_untracked()
        .iter()
        .filter_map(|item| item.get::<DirEntry>().map(|entry| entry.name.clone()))
        .filter(|name| name != "..")
        .collect()
}

fn record<T: Send + 'static>(
    seen: &Arc<Mutex<Vec<T>>>,
    read: impl FnOnce(&Tree) -> T + Send + 'static,
) -> Action {
    let seen = seen.clone();
    Action::call(move |context| seen.lock().unwrap().push(read(&context.tree)))
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn alt(name: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(name)
    }
    .into()
}

/// The popup over the screen, if one is up.
fn popup(tree: &Tree) -> Option<WidgetId> {
    let root = tree.root()?;
    tree.children(root)
        .iter()
        .copied()
        .find(|&child| tree.get::<PopupMenu>(child).is_some())
}

fn run(root: &Path, actions: Vec<Action>) {
    let mut app = quiet_navigator(root);
    run_app(&mut app, actions).unwrap();
}

#[test]
fn a_new_panel_takes_the_new_manager_defaults_sort() {
    crate::settings::shared()
        .panel_defaults
        .sort_by
        .set("size".to_string());
    let (_directory, root) = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        vec![record(&seen, |tree| {
            (left(tree).sort_mode.get_untracked(), listed(left(tree)))
        })],
    );
    let (mode, names) = seen.lock().unwrap()[0].clone();
    assert_eq!(mode, "size");
    assert_eq!(names, ["sub", "b.txt", "c.txt", "a.txt"]);
}

#[test]
fn sort_by_re_sorts_keeping_the_cursor_on_its_entry() {
    let (_directory, root) = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let go = Action::call(|context| {
        let panel = left(&context.tree);
        let index = panel
            .items
            .get_untracked()
            .iter()
            .position(|item| {
                item.get::<DirEntry>()
                    .is_some_and(|entry| entry.name == "a.txt")
            })
            .unwrap();
        panel.cursor.set(index as i32);
        panel.sort_by("time");
    });
    run(
        &root,
        vec![
            go,
            pause(),
            record(&seen, |tree| {
                let panel = left(tree);
                let selected = panel
                    .selected
                    .get_untracked()
                    .and_then(|item| item.get::<DirEntry>().map(|entry| entry.name.clone()));
                (listed(panel), selected)
            }),
        ],
    );
    let (names, selected) = seen.lock().unwrap()[0].clone();
    assert_eq!(names, ["sub", "c.txt", "b.txt", "a.txt"]);
    assert_eq!(selected.as_deref(), Some("a.txt"));
}

#[test]
#[should_panic(expected = "unknown sort mode")]
fn an_unknown_sort_mode_is_refused() {
    let mut tree = Tree::new();
    let id = Panel::insert(&mut tree, navkit::Frame::default());
    tree.get::<Panel>(id).unwrap().sort_by("colour");
}

#[test]
fn alt_b_opens_centred_on_the_panels_mode_and_a_choice_re_sorts_that_panel() {
    let (_directory, root) = place();
    type Look = (i32, (i32, i32), (i32, i32, i32, i32), (i32, i32));
    let opened: Arc<Mutex<Vec<Look>>> = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt("b"), pause()];
    actions.push(record(&opened, |tree| {
        let id = popup(tree).unwrap();
        let shown = tree.get::<PopupMenu>(id).unwrap();
        let current = tree
            .find::<MenuBox>(shown.menu_box.unwrap())
            .unwrap()
            .current
            .get_untracked();
        let panel = manager(tree).left;
        let (dx, dy) = tree.offset(panel);
        let frame = tree.frame(panel);
        let size = PopupMenu::measure(tree, shown.menu, Some(tree.parent(panel).unwrap()));
        (
            current,
            shown.at,
            (dx + frame.x, dy + frame.y, frame.width, frame.height),
            size,
        )
    }));
    actions.extend(typed("s"));
    actions.push(pause());
    actions.push(record(&after, |tree| {
        (
            listed(left(tree)),
            listed(right(tree)),
            left(tree).sort_mode.get_untracked(),
            popup(tree).is_none(),
        )
    }));
    run(&root, actions);
    let (current, at, (x, y, width, height), (box_width, box_height)) = opened.lock().unwrap()[0];
    // Name.
    assert_eq!(current, 0);
    assert_eq!(
        at,
        (x + (width - box_width) / 2, y + (height - box_height) / 2)
    );
    let (left, right, mode, closed) = after.lock().unwrap()[0].clone();
    assert_eq!(mode, "size");
    assert!(closed);
    assert_eq!(left, ["sub", "b.txt", "c.txt", "a.txt"]);
    // The other panel keeps its own.
    assert_eq!(right, ["sub", "a.txt", "b.txt", "c.txt"]);
}

#[test]
fn escape_leaves_the_order_alone() {
    let (_directory, root) = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        vec![
            alt("b"),
            pause(),
            KeyEvent::new("escape").into(),
            pause(),
            record(&seen, |tree| left(tree).sort_mode.get_untracked()),
        ],
    );
    assert_eq!(seen.lock().unwrap()[0], "name");
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn extension_folds_case() {
    let all = vec![entry("x.B", FILE, 0, 0.0), entry("y.a", FILE, 0, 0.0)];
    assert_eq!(
        names(&order_entries(all, "extension", KindsFirst::default())),
        ["y.a", "x.B"]
    );
}

#[test]
fn the_exact_name_breaks_a_tie_of_case() {
    let all = vec![entry("b", FILE, 0, 0.0), entry("B", FILE, 0, 0.0)];
    assert_eq!(
        names(&order_entries(all, "name", KindsFirst::default())),
        ["B", "b"]
    );
}

#[test]
fn a_directory_named_like_an_archive_does_not_lead() {
    let all = vec![entry("zdir.zip", DIR, 0, 0.0), entry("adir", DIR, 0, 0.0)];
    assert_eq!(
        names(&order_entries(all, "type", BOTH)),
        ["adir", "zdir.zip"]
    );
}

#[test]
fn an_executable_that_is_not_a_regular_file_does_not_lead() {
    let executables = KindsFirst {
        executables: true,
        ..KindsFirst::default()
    };
    let all = vec![entry("z", 0o010755, 0, 0.0), entry("a", FILE, 0, 0.0)];
    assert_eq!(names(&order_entries(all, "name", executables)), ["a", "z"]);
}

#[test]
fn the_two_flags_are_read_from_the_new_manager_defaults() {
    let (_directory, root) = place();
    let script = root.join("zz");
    fs::write(&script, b"#!/bin/sh\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("pack.zip"), b"").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(&root, vec![record(&seen, |tree| listed(left(tree)))]);
    let defaults = &crate::settings::shared().panel_defaults;
    defaults.executables_first.set(false);
    defaults.archives_first.set(false);
    run(&root, vec![record(&seen, |tree| listed(left(tree)))]);
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0],
        ["sub", "zz", "pack.zip", "a.txt", "b.txt", "c.txt"]
    );
    assert_eq!(
        seen[1],
        ["sub", "a.txt", "b.txt", "c.txt", "pack.zip", "zz"]
    );
}

#[test]
fn alt_b_opens_on_the_mode_the_panel_has() {
    let (_directory, root) = place();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        vec![
            Action::call(|context| left(&context.tree).sort_by("time")),
            pause(),
            alt("b"),
            pause(),
            record(&seen, |tree| {
                let shown = tree.get::<PopupMenu>(popup(tree).unwrap()).unwrap();
                tree.find::<MenuBox>(shown.menu_box.unwrap())
                    .unwrap()
                    .current
                    .get_untracked()
            }),
        ],
    );
    assert_eq!(seen.lock().unwrap()[0], 3);
}
