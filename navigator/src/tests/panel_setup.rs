//! Alt+S: *Panel Options*, one panel's order, display boxes and file mask --
//! Python's `test_panel_setup.py`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree, WidgetId};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::radio_buttons::RadioButtons;
use tempfile::TempDir;

use super::{quiet_navigator, the_manager};
use crate::filetypes::in_filter;
use crate::widgets::manager::panel::panel::{KindsFirst, read_directory};
use crate::widgets::manager::panel::{DirEntry, Panel};
use crate::widgets::manager::panel_setup_dialog::PanelSetupDialog;

#[test]
fn the_mask_is_dns_infilter_the_last_pattern_that_matches_decides() {
    assert!(in_filter("a.c", "*") && in_filter("a.c", "") && in_filter("a.c", " "));
    assert!(in_filter("a.c", "*.c;*.h") && !in_filter("a.py", "*.c;*.h"));
    assert!(in_filter("a.c", "*;-*.bak") && !in_filter("a.bak", "*;-*.bak"));
    assert!(in_filter("keep.bak", "*;-*.bak;keep.*"));
    // Only exclusions: nothing is let through.
    assert!(!in_filter("a.c", "-*.bak"));
    // Case counts, as Select group's does.
    assert!(!in_filter("A.C", "*.c"));
}

fn place() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("sub.txt")).unwrap();
    fs::write(root.join("keep.c"), "c").unwrap();
    fs::write(root.join("big.txt"), "x".repeat(100)).unwrap();
    fs::write(root.join("note.txt"), "n").unwrap();
    (directory, root)
}

fn names(entries: &[DirEntry]) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| entry.name != "..")
        .map(|entry| entry.name.clone())
        .collect()
}

fn scan(path: &Path, mask: &str) -> Vec<String> {
    names(&read_directory(path, true, "name", KindsFirst::default(), mask).0)
}

#[test]
fn a_mask_leaves_out_files_and_never_a_directory() {
    let (_directory, root) = place();
    assert_eq!(scan(&root, "*.c"), ["sub.txt", "keep.c"]);
    assert_eq!(scan(&root, "*;-*.txt"), ["sub.txt", "keep.c"]);
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn alt_s() -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new("s")
    }
    .into()
}

fn record<T: Send + 'static>(
    seen: &Arc<Mutex<Vec<T>>>,
    look: impl FnOnce(&Tree) -> T + Send + 'static,
) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let value = look(&context.tree);
        seen.lock().unwrap().push(value);
    })
}

/// The dialog up and its three values' cells.
fn dialog(tree: &Tree) -> (WidgetId, &PanelSetupDialog) {
    let id = tree.modal().unwrap();
    (id, tree.get::<PanelSetupDialog>(id).unwrap())
}

fn sort_value(tree: &Tree) -> navkit::reactive::Reactive<i64> {
    tree.find::<RadioButtons>(dialog(tree).1.sort_by)
        .unwrap()
        .value
}

fn display_value(tree: &Tree) -> navkit::reactive::Reactive<i64> {
    tree.find::<CheckBoxes>(dialog(tree).1.display)
        .unwrap()
        .value
}

fn mask_value(tree: &Tree) -> navkit::reactive::Reactive<String> {
    tree.get::<Field>(dialog(tree).1.mask).unwrap().value
}

fn panel(tree: &Tree, left: bool) -> &Panel {
    let manager = the_manager(tree);
    tree.get::<Panel>(if left { manager.left } else { manager.right })
        .unwrap()
}

#[test]
fn alt_s_opens_on_the_panels_own_values() {
    let (_directory, root) = place();
    crate::settings::shared()
        .panel_defaults
        .files_highlight
        .set(false);
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt_s(),
            pause(),
            record(&seen, |tree| {
                let (id, _) = dialog(tree);
                let title = tree
                    .find::<Dialog>(id)
                    .unwrap()
                    .modal()
                    .title
                    .get_untracked();
                (
                    title,
                    sort_value(tree).get_untracked(),
                    display_value(tree).get_untracked(),
                    mask_value(tree).get_untracked(),
                )
            }),
            KeyEvent::new("escape").into(),
        ],
    )
    .unwrap();
    // Current file, Selected files, Free space, Executables and Archives first.
    assert_eq!(
        seen.lock().unwrap()[0],
        ("Panel Options".to_string(), 0, 0b1101_0110, "*".to_string())
    );
}

/// What a panel shows after Alt+S: its names, order, mask, highlight, and
/// whether it has boxes of its own.
type Shown = (Vec<String>, String, String, bool, bool);

fn shown(panel: &Panel) -> Shown {
    (
        names(&panel.entries()),
        panel.sort_mode.get_untracked(),
        panel.file_mask.get_untracked(),
        navkit::reactive::untracked(|| panel.shows("files_highlight")),
        panel.display.get_untracked().is_some(),
    )
}

#[test]
fn ok_gives_the_panel_its_own_order_boxes_and_mask_and_the_other_keeps_the_defaults() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt_s(),
            pause(),
            Action::call(|context| {
                let tree = &context.tree;
                // Size; Files highlight off; only text files.
                sort_value(tree).set(2);
                display_value(tree).update(|bits| bits & !(1 << 5));
                mask_value(tree).set("*.txt".to_string());
            }),
            KeyEvent::new("enter").into(),
            pause(),
            pause(),
            record(&seen, |tree| {
                (shown(panel(tree, true)), shown(panel(tree, false)))
            }),
        ],
    )
    .unwrap();
    let (left, right) = seen.lock().unwrap()[0].clone();
    assert_eq!(
        left,
        (
            vec!["sub.txt".to_string(), "big.txt".into(), "note.txt".into()],
            "size".to_string(),
            "*.txt".to_string(),
            false,
            true
        )
    );
    assert_eq!(right.0, ["sub.txt", "big.txt", "keep.c", "note.txt"]);
    assert!(right.3 && !right.4);
}

#[test]
fn a_panel_following_the_defaults_follows_them_live() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let current =
        |tree: &Tree| navkit::reactive::untracked(|| panel(tree, true).shows("current_file"));
    run_app(
        &mut app,
        vec![
            record(&seen, current),
            Action::call(|_| {
                crate::settings::shared()
                    .panel_defaults
                    .current_file
                    .set(false)
            }),
            record(&seen, current),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true, false]);
}

#[test]
fn an_empty_mask_is_every_file() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt_s(),
            pause(),
            Action::call(|context| mask_value(&context.tree).set("  ".to_string())),
            KeyEvent::new("enter").into(),
            pause(),
            pause(),
            record(&seen, |tree| {
                let left = panel(tree, true);
                (left.file_mask.get_untracked(), names(&left.entries()).len())
            }),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], ("*".to_string(), 4));
}

#[test]
fn blanks_anywhere_in_the_mask_are_dropped() {
    // DN's `DelSpace`: inside a pattern too, and a tab after the `-`.
    assert!(in_filter("a.c", "*. c"));
    assert!(!in_filter("a.bak", "*;-\t*.bak"));
}

/// Alt+S answered `(sort, display, mask)` on the left panel, then `look`.
fn options_then<T: Send + 'static>(
    root: &Path,
    before: Vec<Action>,
    sort: &'static str,
    display: &'static [&'static str],
    mask: &'static str,
    look: impl FnOnce(&Tree) -> T + Send + 'static,
) -> T {
    let mut app = quiet_navigator(root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = before;
    actions.extend([
        Action::call(move |context| {
            let shown = display.iter().map(|name| name.to_string()).collect();
            panel(&context.tree, true).set_options(sort, shown, mask);
        }),
        pause(),
        pause(),
        record(&seen, look),
    ]);
    run_app(&mut app, actions).unwrap();
    seen.lock().unwrap().remove(0)
}

#[test]
fn the_panel_s_own_boxes_decide_its_info_line() {
    let (_directory, root) = place();
    let tag = || {
        Action::call(|context| {
            panel(&context.tree, true)
                .marked
                .set(["keep.c".to_string()].into_iter().collect())
        })
    };
    // Neither box: nothing, though the defaults show both.
    let footer = options_then(&root, vec![pause(), tag()], "name", &[], "*", |tree| {
        panel(tree, true).footer_text()
    });
    assert_eq!(footer, "");
    // Current file alone: a tag is not totalled.
    let footer = options_then(
        &root,
        vec![pause(), tag()],
        "name",
        &["current_file"],
        "*",
        |tree| panel(tree, true).footer_text(),
    );
    assert!(!footer.contains("selected"), "{footer:?}");
    assert!(!footer.is_empty());
    let footer = options_then(
        &root,
        vec![pause(), tag()],
        "name",
        &["selected_files"],
        "*",
        |tree| panel(tree, true).footer_text(),
    );
    assert_eq!(footer, " 1 bytes in 1 selected files ");
}

#[test]
fn the_panel_s_own_files_highlight_colours_its_rows() {
    use navml::widgets::dialog::list_viewer::ListPainter;

    let (_directory, root) = place();
    fs::write(root.join("pack.zip"), "z").unwrap();
    let plain_with = |display: &'static [&'static str]| {
        options_then(&root, vec![pause()], "name", display, "*", |tree| {
            let panel = panel(tree, true);
            let index = panel
                .entries()
                .iter()
                .position(|entry| entry.name == "pack.zip")
                .unwrap();
            let item = panel.items.get_untracked()[index].clone();
            ListPainter::row_style(panel, panel, index, &item)
                == panel.geometry.part_style("row", &[], &[])
        })
    };
    // The defaults have it on; the panel's own turns it off.
    assert!(plain_with(&[]));
    // The defaults have it off; the panel's own turns it on.
    crate::settings::shared()
        .panel_defaults
        .files_highlight
        .set(false);
    assert!(!plain_with(&["files_highlight"]));
}

#[test]
fn the_display_boxes_alone_re_read_the_panel() {
    use std::os::unix::fs::PermissionsExt;

    let (_directory, root) = place();
    let run = root.join("zz-run");
    fs::write(&run, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
    crate::settings::shared()
        .panel_defaults
        .executables_first
        .set(false);
    // The same order and mask: only *Executable first* changes.
    let names_seen = options_then(
        &root,
        vec![pause()],
        "name",
        &["executables_first"],
        "*",
        |tree| names(&panel(tree, true).entries()),
    );
    assert_eq!(names_seen[1], "zz-run", "{names_seen:?}");
}

#[test]
fn ok_keeps_the_cursor_on_its_entry() {
    let (_directory, root) = place();
    let to_note = Action::call(|context| {
        let panel = panel(&context.tree, true);
        let index = panel
            .entries()
            .iter()
            .position(|entry| entry.name == "note.txt")
            .unwrap();
        panel.cursor.set(index as i32);
    });
    let name = options_then(&root, vec![pause(), to_note], "size", &[], "*", |tree| {
        panel(tree, true).selected_entry().map(|entry| entry.name)
    });
    assert_eq!(name.as_deref(), Some("note.txt"));
}

#[test]
fn alt_s_opens_on_the_panel_s_own_mask() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            pause(),
            Action::call(|context| {
                panel(&context.tree, true).set_options("time", Default::default(), "*.c;-x*")
            }),
            pause(),
            alt_s(),
            pause(),
            record(&seen, |tree| {
                (
                    sort_value(tree).get_untracked(),
                    display_value(tree).get_untracked(),
                    mask_value(tree).get_untracked(),
                )
            }),
            KeyEvent::new("escape").into(),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], (3, 0, "*.c;-x*".to_string()));
}
