//! Panel > Compare directories: `CM_CompareDirs`, what each panel has that
//! the other lacks or has older -- Python's `test_compare_dirs.py`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use navkit::application::Application;
use navkit::testing::{Action, awaited, run_app, settle};
use navkit::{Frame, KeyEvent, Tree};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::modal::Modal;
use tempfile::TempDir;

use super::{quiet_navigator_on_two, the_manager};
use crate::Navigator;
use crate::dircompare::{CompareRequest, differing, tagged};
use crate::widgets::manager::compare_dialog::CompareDialog;
use crate::widgets::manager::manager::manager::compare_directories;
use crate::widgets::manager::panel::{DirEntry, Panel};

fn file(name: &str, size: u64, mtime: f64, mode: u32) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        size,
        mode,
        mtime,
        ..DirEntry::default()
    }
}

fn plain(name: &str) -> DirEntry {
    file(name, 1, 100.0, 0o100644)
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|name| name.to_string()).collect()
}

fn request() -> CompareRequest {
    CompareRequest::default()
}

#[test]
fn a_file_matches_one_of_its_name_passing_every_check_asked() {
    let dir = DirEntry {
        name: "dir".to_string(),
        is_dir: true,
        ..DirEntry::default()
    };
    let mine = [
        plain("same"),
        file("newer", 1, 200.0, 0o100644),
        plain("only"),
        file("bigger", 9, 100.0, 0o100644),
        file("mode", 1, 100.0, 0o100755),
        dir,
    ];
    let theirs = [
        plain("same"),
        plain("newer"),
        plain("bigger"),
        plain("mode"),
        plain("Only"),
    ];
    assert_eq!(
        differing(&mine, &theirs, request(), None, None),
        Some(names(&["newer", "only", "bigger"]))
    );
    let loose = CompareRequest {
        size: false,
        time: false,
        ..request()
    };
    assert_eq!(
        differing(&mine, &theirs, loose, None, None),
        Some(names(&["only"]))
    );
    let attributes = CompareRequest {
        attributes: true,
        ..request()
    };
    assert_eq!(
        differing(&mine, &theirs, attributes, None, None),
        Some(names(&["newer", "only", "bigger", "mode"]))
    );
    // An older copy here matches a newer one there; a fraction of a second
    // is no newer.
    let a = |mtime| [file("a", 1, mtime, 0o100644)];
    assert_eq!(
        differing(&a(100.9), &a(100.1), request(), None, None),
        Some(BTreeSet::new())
    );
    assert_eq!(
        differing(&a(100.0), &a(200.0), request(), None, None),
        Some(BTreeSet::new())
    );
}

#[test]
fn contents_reads_both_files() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    for (side, text) in [("one", b"abc"), ("two", b"abd")] {
        fs::create_dir(root.join(side)).unwrap();
        fs::write(root.join(side).join("f"), text).unwrap();
        fs::write(root.join(side).join("g"), b"same").unwrap();
    }
    let list = [file("f", 3, 100.0, 0o100644), file("g", 4, 100.0, 0o100644)];
    let contents = CompareRequest {
        contents: true,
        ..request()
    };
    let (one, two) = (root.join("one"), root.join("two"));
    assert_eq!(
        differing(&list, &list, contents, Some((&one, &two)), None),
        Some(names(&["f"]))
    );
}

#[test]
fn select_tags_exactly_what_differs_and_unselect_only_untags() {
    assert_eq!(
        tagged(&names(&["x", "dir"]), &names(&["a"]), request()),
        names(&["a"])
    );
    let unselect = CompareRequest {
        select: false,
        ..request()
    };
    assert_eq!(
        tagged(&names(&["x", "a"]), &names(&["a", "b"]), unselect),
        names(&["x"])
    );
}

#[test]
fn the_dialog_opens_on_size_and_time_and_select() {
    let mut tree = Tree::new();
    let id = CompareDialog::insert(&mut tree, Frame::default());
    let answer = tree.find::<Dialog>(id).unwrap().accept();
    assert_eq!(answer.get::<CompareRequest>(), Some(&request()));
}

#[test]
fn a_hot_key_shared_with_cancel_goes_to_the_dialogs_own_control_first() {
    let mut tree = Tree::new();
    let id = CompareDialog::insert(&mut tree, Frame::default());
    tree.set_root(Some(id));
    settle();
    assert!(awaited(Modal::activate_shortcut(&mut tree, id, "c")));
    settle();
    let options = tree.get::<CompareDialog>(id).unwrap().options;
    // *Compare contents* ticked, not Cancel pressed.
    assert_eq!(tree.find::<CheckBoxes>(options).unwrap().value.get(), 3 | 8);
}

// -- the file manager ---------------------------------------------------------

/// A file's name, bytes and modification time.
type Written = (&'static str, &'static [u8], u64);

fn sides() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let layout: [(&str, &[Written]); 2] = [
        (
            "west",
            &[
                ("a", b"1", 100),
                ("b", b"2", 300),
                ("c", b"3", 100),
                ("d", b"44", 100),
            ],
        ),
        (
            "east",
            &[
                ("a", b"1", 100),
                ("b", b"2", 100),
                ("d", b"4", 100),
                ("e", b"5", 100),
            ],
        ),
    ];
    for (side, files) in layout {
        fs::create_dir_all(root.join(side).join("sub")).unwrap();
        for (name, data, mtime) in files {
            write_at(&root.join(side).join(name), data, *mtime);
        }
    }
    (directory, root)
}

fn write_at(path: &Path, data: &[u8], mtime: u64) {
    fs::write(path, data).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(mtime))
        .unwrap();
}

fn navigator(root: &Path) -> Application<Navigator> {
    quiet_navigator_on_two(&root.join("west"), &root.join("east"))
}

fn pause() -> Action {
    Action::call(|_| {})
}

/// What the menu entry runs.
fn compare() -> Action {
    Action::call(|context| {
        let tree = &mut context.tree;
        let manager = the_manager(tree);
        let (panel, other) = (
            manager.active_panel.get_untracked(),
            manager.passive_panel.get_untracked(),
        );
        let waker = tree.waker().unwrap();
        let _ = tree.spawn(compare_directories(waker, panel, other));
    })
}

type Tags = (BTreeSet<String>, BTreeSet<String>);

fn tags(tree: &Tree) -> Tags {
    let manager = the_manager(tree);
    let marked = |id| tree.get::<Panel>(id).unwrap().marked.get_untracked();
    (marked(manager.left), marked(manager.right))
}

fn record_tags(seen: &Arc<Mutex<Vec<Tags>>>) -> Action {
    let seen = seen.clone();
    Action::call(move |context| seen.lock().unwrap().push(tags(&context.tree)))
}

fn mark_left(list: &'static [&'static str]) -> Action {
    Action::call(move |context| {
        let tree = &context.tree;
        let left = the_manager(tree).left;
        tree.get::<Panel>(left).unwrap().marked.set(names(list));
    })
}

fn alt(letter: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(letter)
    }
    .into()
}

#[test]
fn ok_tags_on_each_side_what_the_other_lacks_or_has_older() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let title = Arc::new(Mutex::new(None));
    let keep = title.clone();
    run_app(
        &mut app,
        vec![
            pause(),
            mark_left(&["a", "sub"]),
            compare(),
            pause(),
            Action::call(move |context| {
                let tree = &context.tree;
                *keep.lock().unwrap() = tree
                    .modal()
                    .and_then(|modal| tree.find::<Modal>(modal))
                    .map(|modal| modal.title.get_untracked());
            }),
            KeyEvent::new("enter").into(),
            pause(),
            record_tags(&seen),
        ],
    )
    .unwrap();
    assert_eq!(
        title.lock().unwrap().as_deref(),
        Some("Compare directories")
    );
    assert_eq!(
        seen.lock().unwrap()[0],
        (names(&["b", "c", "d"]), names(&["d", "e"]))
    );
}

#[test]
fn unselect_only_takes_what_differs_out_of_the_tags() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            pause(),
            mark_left(&["a", "c"]),
            compare(),
            pause(),
            alt("u"),
            KeyEvent::new("enter").into(),
            pause(),
            record_tags(&seen),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], (names(&["a"]), BTreeSet::new()));
}

#[test]
fn escape_compares_nothing() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            pause(),
            compare(),
            pause(),
            KeyEvent::new("escape").into(),
            pause(),
            record_tags(&seen),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], (BTreeSet::new(), BTreeSet::new()));
}

#[test]
fn compare_contents_finds_the_same_size_and_time_with_other_bytes() {
    let (_directory, root) = sides();
    write_at(&root.join("east").join("a"), b"9", 100);
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            pause(),
            compare(),
            pause(),
            alt("c"),
            KeyEvent::new("enter").into(),
            Action::until(|context| !tags(&context.tree).0.is_empty()),
            record_tags(&seen),
        ],
    )
    .unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (names(&["a", "b", "c", "d"]), names(&["a", "d", "e"]))
    );
}

#[test]
fn the_menu_entry_runs_it_and_ctrl_c_is_left_free() {
    use navml::widgets::menu::menu_item::MenuItem;
    use navml::widgets::menu::sub_menu::{Anchor, item_for};
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let keep = seen.clone();
    run_app(
        &mut app,
        vec![
            pause(),
            Action::call(move |context| {
                let tree = &context.tree;
                let menu = the_manager(tree).panel_menu;
                let item = item_for(
                    tree,
                    menu,
                    &Anchor::kind::<crate::widgets::manager::commands::CompareDir>(),
                )
                .unwrap();
                let key = tree.find::<MenuItem>(item).unwrap().key.get_untracked();
                keep.lock().unwrap().push(Some(key));
            }),
            KeyEvent {
                ctrl: true,
                ..KeyEvent::new("c")
            }
            .into(),
            pause(),
            {
                let keep = seen.clone();
                Action::call(move |context| {
                    let modal = context.tree.modal().map(|_| String::from("a modal"));
                    keep.lock().unwrap().push(modal);
                })
            },
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].as_deref(), Some(""));
    assert_eq!(seen[1], None);
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn a_file_has_no_match_in_a_directory_of_its_name() {
    let dir = DirEntry {
        name: "x".to_string(),
        is_dir: true,
        size: 1,
        mtime: 100.0,
        mode: 0o040644,
        ..DirEntry::default()
    };
    let loose = CompareRequest {
        size: false,
        time: false,
        ..request()
    };
    assert_eq!(
        differing(&[plain("x")], &[dir], loose, None, None),
        Some(names(&["x"]))
    );
}

#[test]
fn a_stopped_comparison_is_none() {
    let job = crate::job::FileJob::new();
    job.stop();
    assert_eq!(
        differing(&[plain("a")], &[plain("a")], request(), None, Some(&job)),
        None
    );
}

#[test]
fn attributes_are_the_permission_bits_alone() {
    let attributes = CompareRequest {
        attributes: true,
        ..request()
    };
    let link = file("a", 1, 100.0, 0o120644);
    assert_eq!(
        differing(&[plain("a")], &[link], attributes, None, None),
        Some(BTreeSet::new())
    );
}

#[test]
fn a_panel_that_moved_on_during_the_comparison_is_left_alone() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    let (_directory, root) = sides();
    let release = Arc::new(AtomicBool::new(false));
    let wait = release.clone();
    crate::dircompare::hooks::BEFORE_COMPARE.with(|hook| {
        *hook.borrow_mut() = Some(Arc::new(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !wait.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }))
    });
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let east = root.join("east");
    let go = release.clone();
    run_app(
        &mut app,
        vec![
            pause(),
            compare(),
            pause(),
            alt("c"),
            KeyEvent::new("enter").into(),
            pause(),
            Action::call(move |context| {
                let tree = &context.tree;
                let left = the_manager(tree).left;
                tree.get::<Panel>(left).unwrap().path.set(east);
                go.store(true, Ordering::SeqCst);
            }),
            Action::until(|context| !tags(&context.tree).1.is_empty()),
            pause(),
            record_tags(&seen),
        ],
    )
    .unwrap();
    let (left, right) = seen.lock().unwrap()[0].clone();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(right, names(&["d", "e"]));
}
