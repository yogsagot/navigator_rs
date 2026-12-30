//! What the screen used to wait on, read on a thread: the viewer, the quick
//! view, the tree's counts and probes, Alt+E's survey, the bookmarks box, the
//! file dialog -- Python's `test_background_reads.py`.
//!
//! Python's `held` monkeypatches the function that waits; here each place
//! has a thread-local stand-in that runs on the worker first.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use navkit::application::{AppContext, Application};
use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree, WidgetId};
use navml::widgets::desktop::Desktop;
use navml::widgets::dialog::file_dialog::FileDialog;
use navml::widgets::dialog::file_dialog::file_dialog::hooks as dialog_hooks;
use navml::widgets::dialog::file_list::file_list::FileItem;
use navml::widgets::dialog::tree_view::TreeRow;
use tempfile::TempDir;

use super::quiet_navigator;
use crate::Navigator;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::loading::hooks as loading_hooks;
use crate::widgets::file_ops::attr_dialog::AttrDialog;
use crate::widgets::file_ops::write_win::WriteWin;
use crate::widgets::manager::panel::Panel;
use crate::widgets::tree::directory_tree::DirectoryTree;
use crate::widgets::tree::directory_tree::directory_tree::hooks as tree_hooks;
use crate::widgets::viewer::file_viewer::FileViewer;
use crate::widgets::viewer::file_window::FileWindow;
use crate::widgets::viewer::quick_viewer::QuickViewer;
use crate::widgets::{Manager, Shell};

fn files() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("alpha")).unwrap();
    fs::write(root.join("alpha").join("inner.txt"), "12345").unwrap();
    fs::write(root.join("one.txt"), "one\n").unwrap();
    fs::write(root.join("two.txt"), "two\n").unwrap();
    (directory, root)
}

fn navigator(path: &Path) -> Application<Navigator> {
    quiet_navigator(path)
}

/// A switch a held work waits on, five seconds at most.
#[derive(Clone, Default)]
struct Release(Arc<AtomicBool>);

impl Release {
    fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    fn wait(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.0.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A stand-in that waits for calls `when` says, and lets the rest by.
    fn held(
        &self,
        when: impl Fn(&Path) -> bool + Send + Sync + 'static,
    ) -> Arc<dyn Fn(&Path) + Send + Sync> {
        let release = self.clone();
        Arc::new(move |path: &Path| {
            if when(path) {
                release.wait();
            }
        })
    }

    fn setter(&self) -> Action {
        let release = self.clone();
        Action::call(move |_| release.set())
    }
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn until(predicate: impl Fn(&Tree) -> bool + Send + Sync + 'static) -> Action {
    Action::until(move |context| predicate(&context.tree))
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

fn shell(tree: &Tree) -> &Shell {
    tree.get::<Shell>(tree.root().unwrap()).unwrap()
}

fn manager(tree: &Tree) -> &Manager {
    tree.get::<Manager>(shell(tree).manager).unwrap()
}

/// The active panel's cursor on `name`.
fn go_to(name: &'static str) -> Action {
    Action::call(move |context| {
        let tree = &context.tree;
        let panel = tree
            .get::<Panel>(manager(tree).active_panel.get_untracked())
            .unwrap();
        let index = panel
            .items
            .get_untracked()
            .iter()
            .position(|item| item.to_string() == name)
            .unwrap();
        panel.cursor.set(index as i32);
    })
}

fn is_write_win(tree: &Tree) -> bool {
    tree.modal()
        .is_some_and(|modal| tree.get::<WriteWin>(modal).is_some())
}

fn notice(tree: &Tree) -> String {
    tree.get::<WriteWin>(tree.modal().unwrap())
        .unwrap()
        .notice
        .get_untracked()
}

fn slow_box() {
    loading_hooks::DELAY.with(|delay| delay.set(Some(Duration::from_millis(50))));
}

// -- F3 ---------------------------------------------------------------------------------

#[test]
fn a_slow_viewer_open_shows_the_box_and_cancel_opens_nothing() {
    let (_directory, root) = files();
    let release = Release::default();
    crate::viewer::slow_openings(release.held(|_| true));
    slow_box();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let windows = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            go_to("one.txt"),
            KeyEvent::new("f3").into(),
            until(is_write_win),
            record(&seen, |context| notice(&context.tree)),
            KeyEvent::new("escape").into(),
            until(|tree| tree.modal().is_none()),
            release.setter(),
            pause(),
            record(&windows, |context| {
                let tree = &context.tree;
                Desktop::windows(tree, shell(tree).desktop)
                    .into_iter()
                    .filter(|&window| tree.get::<FileWindow>(window).is_some())
                    .count()
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), ["Reading file"]);
    assert_eq!(*windows.lock().unwrap(), [0]);
}

#[test]
fn a_quick_viewer_open_is_not_waited_for() {
    let (_directory, root) = files();
    let release = Release::default();
    crate::viewer::slow_openings(release.held(|path| path.ends_with("one.txt")));
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            go_to("one.txt"),
            KeyEvent {
                ctrl: true,
                ..KeyEvent::new("q")
            }
            .into(),
            pause(),
            // The opening waits; the loop does not.
            record(&seen, |context| quick_path(&context.tree)),
            release.setter(),
            until(|tree| quick_path(tree).is_some()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [None]);
}

// -- the quick view ---------------------------------------------------------------------

fn quick_path(tree: &Tree) -> Option<PathBuf> {
    let quick = tree.get::<QuickViewer>(manager(tree).quick).unwrap();
    tree.get::<FileViewer>(quick.viewer)
        .unwrap()
        .path
        .get_untracked()
}

#[test]
fn the_quick_view_shows_only_the_file_the_cursor_ended_on() {
    let (_directory, root) = files();
    let release = Release::default();
    crate::viewer::slow_openings(release.held(|path| path.ends_with("one.txt")));
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let two = root.join("two.txt");
    let wanted = two.clone();
    run_app(
        &mut app,
        vec![
            go_to("two.txt"),
            KeyEvent {
                ctrl: true,
                ..KeyEvent::new("q")
            }
            .into(),
            pause(),
            // one.txt hangs ...
            go_to("one.txt"),
            pause(),
            // ... and the cursor moves on.
            go_to("two.txt"),
            until(move |tree| quick_path(tree).as_deref() == Some(wanted.as_path())),
            release.setter(),
            pause(),
            pause(),
            record(&seen, |context| quick_path(&context.tree)),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some(two)]);
}

// -- the tree ---------------------------------------------------------------------------

fn directory_tree(tree: &Tree) -> &DirectoryTree {
    tree.get::<DirectoryTree>(manager(tree).directory_tree)
        .unwrap()
}

fn ctrl_t() -> Action {
    KeyEvent {
        ctrl: true,
        ..KeyEvent::new("t")
    }
    .into()
}

fn selected_count(tree: &Tree) -> Option<(u64, u64)> {
    let view = directory_tree(tree);
    view.count_of(&view.selected_path.get_untracked()?)
}

#[test]
fn a_slow_count_leaves_the_line_blank_and_the_tree_moving() {
    let (_directory, root) = files();
    let release = Release::default();
    tree_hooks::BEFORE_COUNT.with(|hook| *hook.borrow_mut() = Some(release.held(|_| true)));
    let mut app = navigator(&root);
    let counted = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            ctrl_t(),
            pause(),
            pause(),
            record(&counted, |context| selected_count(&context.tree)),
            release.setter(),
            until(|tree| selected_count(tree).is_some()),
            record(&after, |context| selected_count(&context.tree)),
        ],
    )
    .unwrap();
    // Nothing counted while the count waited.
    assert_eq!(*counted.lock().unwrap(), [None]);
    assert_eq!(*after.lock().unwrap(), [Some((2, 8))]);
}

/// The tree's row for `alpha`.
fn alpha(tree: &Tree) -> TreeRow {
    directory_tree(tree)
        .list
        .items
        .get_untracked()
        .iter()
        .filter_map(|item| item.get::<TreeRow>().cloned())
        .find(|row| row.node.name() == "alpha")
        .unwrap()
}

fn branch_end(tree: &Tree) -> String {
    let branch = directory_tree(tree).branch(&alpha(tree));
    let chars: Vec<char> = branch.chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

#[test]
fn a_slow_probe_shows_a_branch_until_it_answers() {
    let (_directory, root) = files();
    let release = Release::default();
    tree_hooks::BEFORE_PROBE
        .with(|hook| *hook.borrow_mut() = Some(release.held(|path| path.ends_with("alpha"))));
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            ctrl_t(),
            pause(),
            Action::call(|context| {
                let view = directory_tree(&context.tree);
                let node = view.selected_node.get_untracked().unwrap();
                view.cells().expand(&node);
            }),
            pause(),
            record(&seen, |context| branch_end(&context.tree)),
            release.setter(),
            until(|tree| alpha(tree).node.known_children().is_some()),
            pause(),
            record(&seen, |context| branch_end(&context.tree)),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    // `[+]` while the probe waits -- alpha holds no directory, so then none.
    assert_eq!(seen[0], "[+] ");
    assert!(!seen[1].contains('['), "{:?}", seen[1]);
}

// -- Alt+E ------------------------------------------------------------------------------

#[test]
fn a_slow_attributes_survey_shows_the_box() {
    let (_directory, root) = files();
    let release = Release::default();
    let held = release.clone();
    crate::widgets::file_ops::attr_dialog::attr_dialog::hooks::BEFORE_GATHER
        .with(|hook| *hook.borrow_mut() = Some(Arc::new(move || held.wait())));
    slow_box();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            go_to("one.txt"),
            KeyEvent {
                alt: true,
                ..KeyEvent::new("e")
            }
            .into(),
            until(is_write_win),
            record(&seen, |context| notice(&context.tree)),
            release.setter(),
            until(|tree| tree.modal().is_some() && !is_write_win(tree)),
            record(&seen, |context| {
                let tree = &context.tree;
                let kind = if tree.get::<AttrDialog>(tree.modal().unwrap()).is_some() {
                    "AttrDialog"
                } else {
                    "something else"
                };
                kind.to_string()
            }),
            KeyEvent::new("escape").into(),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        ["Reading file attributes", "AttrDialog"]
    );
}

#[test]
fn a_stopped_attributes_survey_opens_no_dialog() {
    let (_directory, root) = files();
    let release = Release::default();
    let held = release.clone();
    crate::widgets::file_ops::attr_dialog::attr_dialog::hooks::BEFORE_GATHER
        .with(|hook| *hook.borrow_mut() = Some(Arc::new(move || held.wait())));
    slow_box();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            go_to("one.txt"),
            KeyEvent {
                alt: true,
                ..KeyEvent::new("e")
            }
            .into(),
            until(is_write_win),
            KeyEvent::new("escape").into(),
            until(|tree| tree.modal().is_none()),
            release.setter(),
            pause(),
            pause(),
            record(&seen, |context| context.tree.modal().is_some()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [false]);
}

// -- the bookmarks box ------------------------------------------------------------------

#[test]
fn a_bookmark_whose_directory_is_gone_is_greyed() {
    use crate::bookmarks::{add_bookmark, hooks};

    let (_directory, root) = files();
    hooks::MOUNTED.with(|mounted| *mounted.borrow_mut() = Some(Vec::new()));
    add_bookmark(&root.join("alpha")).unwrap();
    add_bookmark(&root.join("gone")).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            KeyEvent {
                alt: true,
                ..KeyEvent::new("f1")
            }
            .into(),
            until(|tree| tree.modal().is_some()),
            record(&seen, |context| {
                use navml::widgets::menu::menu_box::MenuBox;
                use navml::widgets::menu::popup_menu::PopupMenu;
                let tree = &context.tree;
                let popup = tree.get::<PopupMenu>(tree.modal().unwrap()).unwrap();
                let menu_box = tree.find::<MenuBox>(popup.menu_box.unwrap()).unwrap();
                menu_box
                    .entries(tree)
                    .into_iter()
                    .take(2)
                    .map(|entry| tree.geometry(entry).disabled.get_untracked())
                    .collect::<Vec<_>>()
            }),
            KeyEvent::new("escape").into(),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [vec![false, true]]);
}

// -- the file dialog --------------------------------------------------------------------

fn dialog(tree: &Tree) -> Option<&FileDialog> {
    tree.get::<FileDialog>(tree.modal()?)
}

fn listed(tree: &Tree) -> Vec<String> {
    let Some(dialog) = dialog(tree) else {
        return Vec::new();
    };
    dialog
        .listed_files()
        .iter()
        .map(|item: &FileItem| item.name.clone())
        .collect()
}

/// The dialog taken to `directory`, as a press in its lists would.
fn change_to(directory: PathBuf) -> Action {
    Action::call(move |context| {
        let tree = &mut context.tree;
        let id: WidgetId = tree.modal().unwrap();
        let mut widget = tree.lift_widget(id).unwrap();
        navkit::widget::find_mut::<FileDialog>(widget.as_mut())
            .unwrap()
            .change_to(tree, directory, "*".to_string());
        tree.restore_widget(id, widget);
    })
}

#[test]
fn the_file_dialog_shows_the_directory_it_was_taken_to_last() {
    let (_directory, root) = files();
    fs::create_dir(root.join("slow")).unwrap();
    fs::write(root.join("slow").join("never.txt"), "").unwrap();
    let release = Release::default();
    dialog_hooks::BEFORE_SCAN
        .with(|hook| *hook.borrow_mut() = Some(release.held(|path| path.ends_with("slow"))));
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    // The editor's F3, *Open a File*, stands in for any file dialog.
    run_app(
        &mut app,
        vec![
            go_to("one.txt"),
            KeyEvent::new("f4").into(),
            until(|tree| {
                let shell = shell(tree);
                tree.get::<Desktop>(shell.desktop)
                    .and_then(|desktop| desktop.active_window.get_untracked())
                    .is_some_and(|window| tree.get::<EditWindow>(window).is_some())
            }),
            KeyEvent::new("f3").into(),
            until(|tree| dialog(tree).is_some()),
            change_to(root.join("slow")),
            pause(),
            change_to(root.join("alpha")),
            until(|tree| listed(tree) == ["inner.txt"]),
            release.setter(),
            pause(),
            pause(),
            record(&seen, |context| {
                let tree = &context.tree;
                (listed(tree), dialog(tree).unwrap().directory.clone())
            }),
            KeyEvent::new("escape").into(),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [(vec!["inner.txt".to_string()], root.join("alpha"))]
    );
}

#[test]
fn a_waiting_probe_is_asked_once_however_often_the_tree_paints() {
    let (_directory, root) = files();
    let release = Release::default();
    let asked = Arc::new(AtomicUsize::new(0));
    let (held, count) = (release.clone(), asked.clone());
    tree_hooks::BEFORE_PROBE.with(|hook| {
        *hook.borrow_mut() = Some(Arc::new(move |path: &Path| {
            if path.ends_with("alpha") {
                count.fetch_add(1, Ordering::SeqCst);
                held.wait();
            }
        }))
    });
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![
        ctrl_t(),
        pause(),
        Action::call(|context| {
            let view = directory_tree(&context.tree);
            let node = view.selected_node.get_untracked().unwrap();
            view.cells().expand(&node);
        }),
    ];
    // Painted frame after frame while the probe waits: each paint asks for
    // the row's branch, as `branch_end` does (no terminal paints here).
    actions.extend((0..6).map(|_| {
        Action::call(|context| {
            branch_end(&context.tree);
        })
    }));
    actions.push(release.setter());
    actions.push(until(|tree| alpha(tree).node.known_children().is_some()));
    actions.push(record(&seen, |_| ()));
    run_app(&mut app, actions).unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[test]
fn a_probe_that_cannot_read_the_directory_shows_no_branch() {
    let (_directory, root) = files();
    let alpha_path = root.join("alpha");
    fs::create_dir(alpha_path.join("inner")).unwrap();
    fs::set_permissions(&alpha_path, fs::Permissions::from_mode(0o000)).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let result = run_app(
        &mut app,
        vec![
            ctrl_t(),
            pause(),
            Action::call(|context| {
                let view = directory_tree(&context.tree);
                let node = view.selected_node.get_untracked().unwrap();
                view.cells().expand(&node);
            }),
            pause(),
            // Painting the row asks the probe.
            Action::call(|context| {
                branch_end(&context.tree);
            }),
            until(|tree| alpha(tree).node.known_children().is_some()),
            pause(),
            record(&seen, |context| branch_end(&context.tree)),
        ],
    );
    fs::set_permissions(&alpha_path, fs::Permissions::from_mode(0o755)).unwrap();
    result.unwrap();
    let seen = seen.lock().unwrap();
    assert!(!seen[0].contains('['), "{:?}", seen[0]);
}

#[test]
fn a_count_a_re_read_overtook_does_not_replace_the_new_one() {
    let (_directory, root) = files();
    let release = Release::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let (held, counted) = (release.clone(), calls.clone());
    tree_hooks::BEFORE_COUNT.with(|hook| {
        *hook.borrow_mut() = Some(Arc::new(move |_: &Path| {
            // Only the first count waits; the re-read's goes straight through.
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                held.wait();
            }
        }))
    });
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (added, gone) = (root.join("added.txt"), root.join("added.txt"));
    let mut actions = vec![ctrl_t(), pause()];
    // Painted frame after frame while the first count waits: counted once.
    for _ in 0..4 {
        actions.push(Action::call(|context| context.tree.invalidate()));
        actions.push(pause());
    }
    actions.extend([
        Action::call(move |context| {
            fs::write(&added, "+++").unwrap();
            directory_tree(&context.tree).reload();
        }),
        until(|tree| selected_count(tree).is_some()),
        record(&seen, |context| selected_count(&context.tree)),
        // The first count, let go now, would see the directory as it is then.
        Action::call(move |_| fs::remove_file(&gone).unwrap()),
        release.setter(),
        pause(),
        pause(),
        pause(),
        record(&seen, |context| selected_count(&context.tree)),
    ]);
    run_app(&mut app, actions).unwrap();
    // The re-read's count, with the added file, stays.
    assert_eq!(*seen.lock().unwrap(), [Some((3, 11)), Some((3, 11))]);
    // Once while it waited however often it painted, once for the re-read.
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
