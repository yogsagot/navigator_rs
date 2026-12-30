//! Alt+G: `cmCountLen`, a directory's bytes in its size column -- Python's
//! `test_dir_length.py`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::KeyEvent;
use navkit::application::Application;
use navkit::testing::{Action, run_app};
use tempfile::TempDir;

use super::{ctrl_key, quiet_navigator, the_manager};
use crate::Navigator;
use crate::dirlength::count_dir_length;
use crate::job::FileJob;
use crate::widgets::manager::panel::{DirEntry, Panel};

fn place() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir_all(root.join("big").join("deep")).unwrap();
    fs::write(root.join("big").join("one"), vec![b'x'; 1000]).unwrap();
    fs::write(root.join("big").join(".hidden"), vec![b'x'; 24]).unwrap();
    fs::write(root.join("big").join("deep").join("two"), vec![b'x'; 2000]).unwrap();
    fs::create_dir(root.join("small")).unwrap();
    fs::write(root.join("small").join("three"), vec![b'x'; 7]).unwrap();
    fs::write(root.join("file.txt"), vec![b'x'; 5]).unwrap();
    (directory, root)
}

#[test]
fn count_takes_every_file_beneath_dot_files_too_and_no_link_targets() {
    let (_directory, root) = place();
    let big = root.join("big");
    std::os::unix::fs::symlink(root.join("small"), big.join("link")).unwrap();
    std::os::unix::fs::symlink(&big, big.join("deep").join("loop")).unwrap();
    let links = fs::read_link(big.join("link")).unwrap().as_os_str().len()
        + fs::read_link(big.join("deep").join("loop"))
            .unwrap()
            .as_os_str()
            .len();
    assert_eq!(count_dir_length(&big, None), Some(3024 + links as u64));
    assert_eq!(count_dir_length(&root.join("missing"), None), Some(0));
}

#[test]
fn a_stopped_count_is_none() {
    let (_directory, root) = place();
    let job = FileJob::new();
    job.stop();
    assert_eq!(count_dir_length(&root.join("big"), Some(&job)), None);
}

fn navigator(root: &Path) -> Application<Navigator> {
    quiet_navigator(root)
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn alt_g() -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new("g")
    }
    .into()
}

/// The left panel's cursor on `name`.
fn to(name: &'static str) -> Action {
    Action::call(move |context| {
        let panel = context
            .tree
            .get::<Panel>(the_manager(&context.tree).left)
            .unwrap();
        let index = panel
            .entries()
            .iter()
            .position(|entry| entry.name == name)
            .unwrap();
        panel.cursor.set(index as i32);
    })
}

/// Each name's counted bytes, or what its size column says while it has
/// none.
fn sizes(panel: &Panel) -> BTreeMap<String, String> {
    panel
        .entries()
        .into_iter()
        .map(|entry| {
            let shown = if entry.counted {
                entry.size.to_string()
            } else {
                entry.display_size().trim().to_string()
            };
            (entry.name, shown)
        })
        .collect()
}

type Seen = Arc<Mutex<Vec<(BTreeMap<String, String>, BTreeMap<String, String>, String)>>>;

fn look(seen: &Seen) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let tree = &context.tree;
        let manager = the_manager(tree);
        let (left, right) = (
            tree.get::<Panel>(manager.left).unwrap(),
            tree.get::<Panel>(manager.right).unwrap(),
        );
        seen.lock()
            .unwrap()
            .push((sizes(left), sizes(right), left.footer_text()));
    })
}

#[test]
fn alt_g_counts_the_directory_at_the_cursor_and_the_tagged_ones() {
    let (_directory, root) = place();
    let mut app = navigator(&root);
    let seen = Seen::default();
    let tag = Action::call(|context| {
        let panel = context
            .tree
            .get::<Panel>(the_manager(&context.tree).left)
            .unwrap();
        panel.marked.set(["small".to_string()].into());
    });
    run_app(
        &mut app,
        vec![
            pause(),
            to("big"),
            tag,
            alt_g(),
            pause(),
            pause(),
            look(&seen),
        ],
    )
    .unwrap();
    let (left, right, footer) = seen.lock().unwrap()[0].clone();
    assert_eq!(left["big"], "3024");
    assert_eq!(left["small"], "7");
    assert_eq!(left[".."], "UP--DIR");
    assert_eq!(right["big"], "DIR");
    assert!(footer.contains("7 bytes in 1 selected files"), "{footer}");
}

#[test]
fn alt_g_on_up_counts_the_directory_listed() {
    let (_directory, root) = place();
    let mut app = navigator(&root);
    let seen = Seen::default();
    run_app(
        &mut app,
        vec![pause(), to(".."), alt_g(), pause(), pause(), look(&seen)],
    )
    .unwrap();
    let (left, _, _) = seen.lock().unwrap()[0].clone();
    assert_eq!(left[".."], "3036");
    assert_eq!(left["big"], "DIR");
}

#[test]
fn alt_g_on_a_file_with_nothing_tagged_does_nothing_and_a_re_read_forgets() {
    let (_directory, root) = place();
    let mut app = navigator(&root);
    let seen = Seen::default();
    run_app(
        &mut app,
        vec![
            pause(),
            to("file.txt"),
            alt_g(),
            pause(),
            look(&seen),
            to("big"),
            alt_g(),
            pause(),
            pause(),
            look(&seen),
            ctrl_key("r"),
            pause(),
            pause(),
            look(&seen),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].0["big"], "DIR");
    assert_eq!(seen[0].0["small"], "DIR");
    assert_eq!(seen[1].0["big"], "3024");
    assert_eq!(seen[2].0["big"], "DIR");
}

#[test]
fn a_counted_directory_shows_its_size_where_dir_was() {
    let mut entry = DirEntry {
        name: "big".to_string(),
        is_dir: true,
        mode: 0o040755,
        ..DirEntry::default()
    };
    assert_eq!(entry.display_size().trim(), "DIR");
    entry.size = 3024;
    entry.counted = true;
    assert_eq!(entry.display_size().trim(), "3K");
    let up = DirEntry {
        name: "..".to_string(),
        is_dir: true,
        size: 12,
        counted: true,
        ..DirEntry::default()
    };
    assert_eq!(up.display_size().trim(), "12");
}

// Beyond Python's: mutations showed these uncaught.

/// A count of `small` waits until `release` is set (or two seconds), and the
/// box comes up at once.
fn slow_small(release: &Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    let release = release.clone();
    crate::dirlength::hooks::BEFORE_COUNT.with(|hook| {
        *hook.borrow_mut() = Some(Arc::new(move |path: &Path| {
            if path.file_name().is_some_and(|name| name == "small") {
                let deadline = Instant::now() + Duration::from_secs(2);
                while !release.load(Ordering::SeqCst) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }))
    });
    crate::widgets::editor::loading::hooks::DELAY
        .with(|delay| delay.set(Some(Duration::from_millis(10))));
}

fn tag_small() -> Action {
    Action::call(|context| {
        let panel = context
            .tree
            .get::<Panel>(the_manager(&context.tree).left)
            .unwrap();
        panel.marked.set(["small".to_string()].into());
    })
}

fn release(flag: &Arc<std::sync::atomic::AtomicBool>) -> Action {
    let flag = flag.clone();
    Action::call(move |_| flag.store(true, std::sync::atomic::Ordering::SeqCst))
}

/// The count's box, once it is up.
fn counting_box(tree: &navkit::Tree) -> Option<(String, i64)> {
    use crate::widgets::file_ops::write_win::WriteWin;
    let window = tree.find::<WriteWin>(tree.modal()?)?;
    Some((
        window.notice.get_untracked(),
        window.position.get_untracked(),
    ))
}

#[test]
fn the_box_shows_the_bytes_so_far_and_esc_leaves_the_rest_uncounted() {
    let (_directory, root) = place();
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    slow_small(&flag);
    let mut app = navigator(&root);
    let seen = Seen::default();
    let shown = Arc::new(Mutex::new(None));
    let keep = shown.clone();
    run_app(
        &mut app,
        vec![
            pause(),
            to("big"),
            tag_small(),
            alt_g(),
            Action::until(|context| counting_box(&context.tree).is_some()),
            Action::call(move |context| *keep.lock().unwrap() = counting_box(&context.tree)),
            KeyEvent::new("escape").into(),
            pause(),
            release(&flag),
            pause(),
            pause(),
            look(&seen),
        ],
    )
    .unwrap();
    let shown = shown.lock().unwrap().clone().unwrap();
    assert_eq!(shown, ("Counting directory length".to_string(), 3024));
    let (left, _, _) = seen.lock().unwrap()[0].clone();
    assert_eq!(left["big"], "3024");
    assert_eq!(left["small"], "DIR");
}

#[test]
fn a_re_read_during_the_count_drops_it() {
    let (_directory, root) = place();
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    slow_small(&flag);
    let mut app = navigator(&root);
    let seen = Seen::default();
    run_app(
        &mut app,
        vec![
            pause(),
            to("small"),
            alt_g(),
            Action::until(|context| counting_box(&context.tree).is_some()),
            Action::call(|context| {
                let panel = context
                    .tree
                    .get::<Panel>(the_manager(&context.tree).left)
                    .unwrap();
                panel.reload();
            }),
            pause(),
            release(&flag),
            Action::until(|context| counting_box(&context.tree).is_none()),
            pause(),
            look(&seen),
        ],
    )
    .unwrap();
    let (left, _, _) = seen.lock().unwrap()[0].clone();
    assert_eq!(left["small"], "DIR");
}

#[test]
fn only_directories_are_counted() {
    let (_directory, root) = place();
    let mut app = navigator(&root);
    let seen = Seen::default();
    let tag = Action::call(|context| {
        let panel = context
            .tree
            .get::<Panel>(the_manager(&context.tree).left)
            .unwrap();
        panel
            .marked
            .set(["small".to_string(), "file.txt".to_string()].into());
    });
    run_app(
        &mut app,
        vec![
            pause(),
            to("file.txt"),
            tag,
            alt_g(),
            pause(),
            pause(),
            look(&seen),
        ],
    )
    .unwrap();
    let (left, _, _) = seen.lock().unwrap()[0].clone();
    assert_eq!(left["small"], "7");
    // Neither as the cursor's entry nor as a tagged one.
    assert_eq!(left["file.txt"], "5");
}

#[test]
fn panel_count_directory_length_runs_the_command() {
    use navml::widgets::menu::sub_menu::{Anchor, item_for};
    let (_directory, root) = place();
    let app = navigator(&root);
    let tree = &app.context.tree;
    let menu = the_manager(tree).panel_menu;
    let item = item_for(
        tree,
        menu,
        &Anchor::kind::<crate::widgets::manager::commands::CountLength>(),
    );
    assert!(item.is_some());
}
