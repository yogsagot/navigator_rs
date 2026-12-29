//! File View History and File Edit History: a file opens again as it was
//! left.  Python's `tests/test_file_history.py`.
//!
//! `crate::file_history`, the `ViewRecord`/`EditRecord` models, the windows'
//! `remember_history`/`recall_history` and the Alt+PgDn / Alt+PgUp dialog --
//! DOS Navigator's `HISTRIES.PAS`.  Each test has its own thread, so its own
//! empty database and default settings, where Python's conftest resets both.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::application::{AppContext, Application};
use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, WidgetId};
use navml::widgets::desktop::Desktop;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::window::Window;
use tempfile::TempDir;

use super::quiet_navigator;
use crate::Navigator;
use crate::file_history::{Placement, scaled};
use crate::models::edit_record::EditRecord;
use crate::models::file_record::FileRecord;
use crate::models::view_record::ViewRecord;
use crate::widgets::Shell;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::file_editor::FileEditor;
use crate::widgets::manager::commands::ViewAsText;
use crate::widgets::shell::file_history_dialog::FileHistoryDialog;
use crate::widgets::shell::file_record_list::FileRecordList;
use crate::widgets::viewer::file_viewer::{FileViewer, ViewMode};
use crate::widgets::viewer::file_window::FileWindow;

/// A directory and a 200-line text file.
fn files() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    let lines: String = (0..200).map(|n| format!("line {n:03}\n")).collect();
    fs::write(root.join("text.txt"), lines).unwrap();
    (directory, root)
}

fn navigator(path: &Path) -> Application<Navigator> {
    quiet_navigator(path)
}

fn press(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn alt(name: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(name)
    }
    .into()
}

/// A turn of the loop with nothing in it: Python's `lambda a: None`.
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

fn shell_in(context: &AppContext) -> &Shell {
    let root = context.tree.root().unwrap();
    context.tree.get::<Shell>(root).unwrap()
}

/// The desktop's active window.
fn active(context: &AppContext) -> WidgetId {
    let desktop = shell_in(context).desktop;
    context
        .tree
        .get::<Desktop>(desktop)
        .unwrap()
        .active_window
        .get_untracked()
        .expect("an active window")
}

/// Waits for the file F3 or F4 opened: it is read on a thread first.
fn opened() -> Action {
    Action::until(|context| {
        let tree = &context.tree;
        let desktop = tree.get::<Shell>(tree.root().unwrap()).unwrap().desktop;
        tree.modal().is_none()
            && tree
                .get::<Desktop>(desktop)
                .and_then(|desktop| desktop.active_window.get_untracked())
                .is_some_and(|window| {
                    tree.get::<FileWindow>(window).is_some()
                        || tree.get::<EditWindow>(window).is_some()
                })
    })
}

fn viewer(context: &AppContext) -> &FileViewer {
    let window = context.tree.get::<FileWindow>(active(context)).unwrap();
    context.tree.get::<FileViewer>(window.viewer).unwrap()
}

fn editor(context: &AppContext) -> &FileEditor {
    let window = context.tree.get::<EditWindow>(active(context)).unwrap();
    context.tree.get::<FileEditor>(window.editor).unwrap()
}

/// The active window's rectangle, and whether it is zoomed.
fn rectangle(context: &AppContext) -> (bool, i32, i32, i32, i32) {
    let window = context.tree.find::<Window>(active(context)).unwrap();
    let geometry = window.geometry;
    (
        window.zoomed.get(),
        geometry.x.get(),
        geometry.y.get(),
        geometry.width.get(),
        geometry.height.get(),
    )
}

/// The paths the history dialog up lists.
fn listed(context: &AppContext) -> Vec<String> {
    let modal = context.tree.modal().expect("a dialog");
    let records = context
        .tree
        .get::<FileHistoryDialog>(modal)
        .unwrap()
        .records;
    let list = context.tree.get::<FileRecordList>(records).unwrap();
    list.rows().into_iter().map(|row| row.path).collect()
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

fn store(path: &Path) {
    ViewRecord::store(path, &[]).unwrap();
}

// -- the viewer ---------------------------------------------------------------

#[test]
fn a_viewer_opens_again_where_and_how_it_was_left() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let unzoom = Action::call(|context| {
        let window = active(context);
        Window::with(&mut context.tree, window, |window, _| {
            window.toggle_zoom();
            window.locate(3, 2, 50, 15);
        });
    });
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f3"),
            opened(),
            press("pagedown"),
            press("pagedown"),
            press("f6"),
            unzoom,
            record(&seen, |context| viewer(context).top.get()),
            press("escape"),
            pause(),
            press("f3"),
            opened(),
            record(&seen, |context| viewer(context).top.get()),
            record(&seen, |context| i64::from(viewer(context).filter.get())),
            record(&seen, |context| {
                let (zoomed, x, y, width, height) = rectangle(context);
                if zoomed {
                    -1
                } else {
                    i64::from(x + y * 100 + width * 10_000 + height * 1_000_000)
                }
            }),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0] > 0);
    assert_eq!(seen[1], seen[0]);
    assert_eq!(seen[2], 1);
    assert_eq!(seen[3], 3 + 2 * 100 + 50 * 10_000 + 15 * 1_000_000);
    let record = ViewRecord::find(&root.join("text.txt")).unwrap().unwrap();
    assert_eq!(record.filter, 1);
}

#[test]
fn the_mode_comes_back_unless_as_text_asks_for_one() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let modes = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f3"),
            opened(),
            press("f4"),
            press("escape"),
            pause(),
            press("f3"),
            opened(),
            record(&modes, |context| viewer(context).mode.get()),
            press("escape"),
            pause(),
            // File > View > As Text, from the manager.
            Action::call(|context| {
                let origin = context.tree.origin();
                context.tree.emit_soon(origin.unwrap(), ViewAsText);
            }),
            pause(),
            pause(),
            record(&modes, |context| viewer(context).mode.get()),
        ],
    )
    .unwrap();
    // File > View > As Text passes its mode, which wins over the record's.
    assert_eq!(*modes.lock().unwrap(), [ViewMode::Hex, ViewMode::Text]);
}

#[test]
fn a_file_that_shrank_is_shown_from_its_start() {
    let (_directory, root) = files();
    ViewRecord::store(
        &root.join("text.txt"),
        &[("top", 1_000_000.into()), ("cursor", 1_000_000.into())],
    )
    .unwrap();
    let mut app = navigator(&root);
    let tops = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f3"),
            opened(),
            record(&tops, |context| viewer(context).top.get()),
        ],
    )
    .unwrap();
    assert_eq!(*tops.lock().unwrap(), [0]);
}

#[test]
fn leaving_navigator_records_the_viewers_still_open() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![press("end"), press("f3"), opened(), press("f2")],
    )
    .unwrap();
    let record = ViewRecord::find(&root.join("text.txt")).unwrap().unwrap();
    assert!(record.wrap);
}

#[test]
fn with_tracking_off_nothing_is_recorded_or_restored() {
    let (_directory, root) = files();
    crate::settings::shared().interface.track_viewing.set(false);
    ViewRecord::store(&root.join("text.txt"), &[("mode", "hex".into())]).unwrap();
    let mut app = navigator(&root);
    let modes = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f3"),
            opened(),
            press("f2"),
            record(&modes, |context| viewer(context).mode.get()),
        ],
    )
    .unwrap();
    assert_eq!(*modes.lock().unwrap(), [ViewMode::Text]);
    let record = ViewRecord::find(&root.join("text.txt")).unwrap().unwrap();
    assert!(!record.wrap);
}

#[test]
fn without_store_viewer_position_only_the_mode_comes_back() {
    let (_directory, root) = files();
    crate::settings::shared()
        .interface
        .store_viewer_position
        .set(false);
    ViewRecord::store(
        &root.join("text.txt"),
        &[
            ("x", 3.into()),
            ("y", 2.into()),
            ("width", 50.into()),
            ("height", 15.into()),
            ("desk_width", 80.into()),
            ("desk_height", 22.into()),
            ("zoomed", false.into()),
            ("mode", "hex".into()),
            ("top", 512.into()),
            ("cursor", 600.into()),
        ],
    )
    .unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f3"),
            opened(),
            record(&seen, |context| {
                let viewer = viewer(context);
                (
                    viewer.mode.get(),
                    viewer.top.get(),
                    viewer.cursor.get(),
                    rectangle(context),
                )
            }),
        ],
    )
    .unwrap();
    let (mode, top, cursor, (zoomed, x, y, width, height)) = seen.lock().unwrap()[0];
    assert_eq!(mode, ViewMode::Hex);
    assert_eq!((top, cursor), (0, 0));
    assert_ne!((x, y, width, height), (3, 2, 50, 15));
    // Beyond Python's: not the record's rectangle scaled either, but the one
    // a window with no record opens in.
    assert!(zoomed);
}

// -- the editor ---------------------------------------------------------------

#[test]
fn an_editor_opens_again_with_its_cursor_and_insert_mode() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let at = |context: &mut AppContext| {
        let editor = editor(context);
        (
            editor.line.get(),
            editor.col.get(),
            editor.top.get(),
            editor.overwrite.get(),
        )
    };
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f4"),
            opened(),
            press("pagedown"),
            press("pagedown"),
            press("right"),
            press("insert"),
            record(&seen, at),
            press("escape"),
            pause(),
            press("f4"),
            opened(),
            record(&seen, at),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].0 > 0);
    assert_eq!(seen[1], seen[0]);
    assert!(seen[1].3);
    let record = EditRecord::find(&root.join("text.txt")).unwrap().unwrap();
    assert!(record.overwrite);
}

#[test]
fn without_store_editor_position_the_cursor_starts_at_the_top() {
    let (_directory, root) = files();
    crate::settings::shared()
        .interface
        .store_editor_position
        .set(false);
    EditRecord::store(
        &root.join("text.txt"),
        &[
            ("line", 120.into()),
            ("col", 3.into()),
            ("top", 110.into()),
            ("overwrite", true.into()),
            ("x", 3.into()),
            ("y", 2.into()),
            ("width", 50.into()),
            ("height", 15.into()),
            ("desk_width", 80.into()),
            ("desk_height", 22.into()),
            ("zoomed", false.into()),
        ],
    )
    .unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f4"),
            opened(),
            record(&seen, |context| {
                let editor = editor(context);
                (
                    editor.line.get(),
                    editor.col.get(),
                    editor.top.get(),
                    editor.overwrite.get(),
                    rectangle(context).0,
                )
            }),
        ],
    )
    .unwrap();
    // Beyond Python's: the window a file with no record opens in (zoomed),
    // not the record's.
    assert_eq!(seen.lock().unwrap()[0], (0, 0, 0, true, true));
}

// -- the records ----------------------------------------------------------------

#[test]
fn a_record_stored_again_moves_to_the_front_and_keeps_its_pin() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    for name in ["a", "b", "c"] {
        store(&root.join(name));
    }
    ViewRecord::toggle_pin(&text(&root.join("a"))).unwrap();
    ViewRecord::store(&root.join("a"), &[("top", 5.into())]).unwrap();
    let records = ViewRecord::ordered().unwrap();
    let paths: Vec<&str> = records.iter().map(|record| record.path.as_str()).collect();
    let expected: Vec<String> = ["a", "c", "b"].map(|name| text(&root.join(name))).into();
    assert_eq!(paths, expected);
    assert!(records[0].pinned);
    assert_eq!(records[0].top, 5);
}

#[test]
fn past_the_history_size_the_oldest_unpinned_records_go() {
    let size = crate::settings::shared().interface.history_size;
    assert_eq!(size.get(), 50);
    size.set(5);
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    store(&root.join("keep"));
    ViewRecord::toggle_pin(&text(&root.join("keep"))).unwrap();
    for n in 0..8 {
        store(&root.join(format!("f{n}")));
    }
    let paths: Vec<String> = ViewRecord::ordered()
        .unwrap()
        .into_iter()
        .map(|record| record.path)
        .collect();
    assert!(paths.contains(&text(&root.join("keep"))));
    assert!(!paths.contains(&text(&root.join("f2"))));
    assert_eq!(paths.len(), 5 + 1);
}

#[test]
fn a_pinned_record_cannot_be_deleted() {
    let directory = TempDir::new().unwrap();
    let path = text(&directory.path().join("a"));
    store(Path::new(&path));
    ViewRecord::toggle_pin(&path).unwrap();
    assert!(!ViewRecord::forget(&path).unwrap());
    ViewRecord::toggle_pin(&path).unwrap();
    assert!(ViewRecord::forget(&path).unwrap());
}

#[test]
fn the_rectangle_is_scaled_to_a_desktop_that_changed_size() {
    let record = Placement {
        zoomed: false,
        x: 10,
        y: 4,
        width: 40,
        height: 10,
        desk_width: 80,
        desk_height: 20,
    };
    assert_eq!(scaled(&record, 80, 20), Some((10, 4, 40, 10)));
    assert_eq!(scaled(&record, 160, 40), Some((20, 8, 80, 20)));
    // Shrunk below a window's minimum: DN took the whole desktop.
    assert_eq!(scaled(&record, 20, 6), None);
}

// -- the dialogs ----------------------------------------------------------------

#[test]
fn alt_pgdn_lists_the_files_viewed_and_opens_the_one_chosen() {
    let (_directory, root) = files();
    ViewRecord::store(&root.join("text.txt"), &[("mode", "dump".into())]).unwrap();
    store(&root.join("other.txt"));
    let mut app = navigator(&root);
    let rows = Arc::new(Mutex::new(Vec::new()));
    let opened = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("pagedown"),
            pause(),
            record(&rows, |context| listed(context)),
            press("down"),
            press("space"),
            press("enter"),
            pause(),
            record(&opened, |context| {
                let viewer = viewer(context);
                (viewer.path.get(), viewer.mode.get())
            }),
        ],
    )
    .unwrap();
    assert_eq!(
        rows.lock().unwrap()[0],
        [text(&root.join("other.txt")), text(&root.join("text.txt"))]
    );
    assert_eq!(
        opened.lock().unwrap()[0],
        (Some(root.join("text.txt")), ViewMode::Dump)
    );
    let record = ViewRecord::find(&root.join("text.txt")).unwrap().unwrap();
    assert!(record.pinned);
}

#[test]
fn delete_refuses_a_pinned_record_and_takes_an_unpinned_one() {
    let (_directory, root) = files();
    store(&root.join("a"));
    store(&root.join("b"));
    ViewRecord::toggle_pin(&text(&root.join("b"))).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("pagedown"),
            pause(),
            press("delete"),
            record(&seen, |context| listed(context).len()),
            press("space"),
            press("delete"),
            pause(),
            record(&seen, |context| usize::from(context.tree.modal().is_some())),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [2, 1]);
    let records = ViewRecord::ordered().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].path, text(&root.join("a")));
}

#[test]
fn with_tracking_off_the_list_says_to_turn_it_on() {
    let (_directory, root) = files();
    crate::settings::shared().interface.track_editing.set(false);
    let mut app = navigator(&root);
    let prompts = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("pageup"),
            pause(),
            record(&prompts, |context| {
                let modal = context.tree.modal().expect("a dialog");
                context.tree.get::<Dialog>(modal).unwrap().prompt.get()
            }),
        ],
    )
    .unwrap();
    let prompt = &prompts.lock().unwrap()[0];
    assert!(
        prompt.contains("\"Track editing history\" ON first"),
        "{prompt}"
    );
}

#[test]
fn an_empty_history_shows_nothing() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("pagedown"),
            pause(),
            record(&seen, |context| context.tree.modal().is_none()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn the_list_comes_first_then_its_three_buttons_and_open_answers_the_path() {
    // Beyond Python's tests: the tab order, and what Open answers.
    let (_directory, root) = files();
    store(&root.join("text.txt"));
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("pagedown"),
            pause(),
            record(&seen, |context| {
                let modal = context.tree.modal().expect("a dialog");
                let dialog = context.tree.get::<FileHistoryDialog>(modal).unwrap();
                let mut expected = vec![dialog.records];
                expected.extend(dialog.buttons_row());
                let order = context.tree.focusable(modal);
                (order.starts_with(&expected), dialog.accept())
            }),
        ],
    )
    .unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (true, Some(text(&root.join("text.txt"))))
    );
}

// -- beyond Python's tests: what mutations showed uncaught ----------------------

/// Each row's path, its painted text, and the cursor.
fn list_state(context: &AppContext) -> (Vec<String>, Vec<String>, i32) {
    let modal = context.tree.modal().expect("a dialog");
    let records = context
        .tree
        .get::<FileHistoryDialog>(modal)
        .unwrap()
        .records;
    let list = context.tree.get::<FileRecordList>(records).unwrap();
    let rows = list.rows();
    (
        rows.iter().map(|row| row.path.clone()).collect(),
        rows.iter().map(|row| list.row_text_of(row)).collect(),
        list.cursor.get(),
    )
}

#[test]
fn shift_up_and_down_move_a_record_and_the_cursor_with_it() {
    let (_directory, root) = files();
    for name in ["a", "b", "c"] {
        store(&root.join(name));
    }
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let shifted = |name: &str| -> Action {
        KeyEvent {
            shift: true,
            ..KeyEvent::new(name)
        }
        .into()
    };
    let state = |context: &mut AppContext| {
        let (paths, _, cursor) = list_state(context);
        let names: String = paths
            .iter()
            .map(|path| path.rsplit('/').next().unwrap().to_string())
            .collect();
        (names, cursor)
    };
    run_app(
        &mut app,
        vec![
            alt("pagedown"),
            pause(),
            shifted("down"),
            record(&seen, state),
            shifted("down"),
            // Already the last: nothing moves.
            shifted("down"),
            record(&seen, state),
            shifted("up"),
            record(&seen, state),
        ],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("bca".to_string(), 1),
            ("bac".to_string(), 2),
            ("bca".to_string(), 1),
        ]
    );
    let names: Vec<String> = ViewRecord::ordered()
        .unwrap()
        .into_iter()
        .map(|record| record.path.rsplit('/').next().unwrap().to_string())
        .collect();
    assert_eq!(names, ["b", "c", "a"]);
}

#[test]
fn left_and_right_jump_between_pinned_records_and_the_flag_is_painted() {
    let (_directory, root) = files();
    for name in ["a", "b", "c", "d"] {
        store(&root.join(name));
    }
    ViewRecord::toggle_pin(&text(&root.join("a"))).unwrap();
    ViewRecord::toggle_pin(&text(&root.join("c"))).unwrap();
    let mut app = navigator(&root);
    let cursors = Arc::new(Mutex::new(Vec::new()));
    let painted = Arc::new(Mutex::new(Vec::new()));
    let cursor = |context: &mut AppContext| list_state(context).2;
    run_app(
        &mut app,
        vec![
            alt("pagedown"),
            pause(),
            record(&painted, |context| list_state(context).1),
            press("right"),
            record(&cursors, cursor),
            press("right"),
            record(&cursors, cursor),
            press("right"),
            record(&cursors, cursor),
            press("left"),
            record(&cursors, cursor),
        ],
    )
    .unwrap();
    assert_eq!(*cursors.lock().unwrap(), [1, 3, 3, 1]);
    let marks: Vec<char> = painted.lock().unwrap()[0]
        .iter()
        .map(|row| row.chars().next().unwrap())
        .collect();
    assert_eq!(marks, [' ', '■', ' ', '■']);
}

#[test]
fn an_inert_list_pins_nothing() {
    let (_directory, root) = files();
    store(&root.join("a"));
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            alt("pagedown"),
            pause(),
            Action::call(|context| {
                let modal = context.tree.modal().unwrap();
                let records = context
                    .tree
                    .get::<FileHistoryDialog>(modal)
                    .unwrap()
                    .records;
                context.tree.geometry(records).disabled.set(true);
            }),
            press("space"),
            pause(),
        ],
    )
    .unwrap();
    assert!(!ViewRecord::ordered().unwrap()[0].pinned);
}

#[test]
fn deleting_the_last_record_ends_the_dialog() {
    let (_directory, root) = files();
    store(&root.join("a"));
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("pagedown"),
            pause(),
            alt("d"),
            pause(),
            record(&seen, |context| context.tree.modal().is_none()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
    assert_eq!(ViewRecord::ordered().unwrap().len(), 0);
}

#[test]
fn the_records_trade_places() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    store(&root.join("a"));
    store(&root.join("b"));
    ViewRecord::swap(&text(&root.join("a")), &text(&root.join("b"))).unwrap();
    let paths: Vec<String> = ViewRecord::ordered()
        .unwrap()
        .into_iter()
        .map(|record| record.path)
        .collect();
    assert_eq!(paths, [text(&root.join("a")), text(&root.join("b"))]);
}

#[test]
fn a_rectangle_smaller_than_a_window_is_not_used() {
    let record = Placement {
        x: 0,
        y: 0,
        width: 16,
        height: 6,
        desk_width: 80,
        desk_height: 24,
        ..Placement::default()
    };
    assert_eq!(scaled(&record, 80, 24), Some((0, 0, 16, 6)));
    let narrow = Placement {
        width: 15,
        ..record
    };
    assert_eq!(scaled(&narrow, 80, 24), None);
    let low = Placement {
        height: 5,
        ..record
    };
    assert_eq!(scaled(&low, 80, 24), None);
}

#[test]
fn a_viewer_left_zoomed_unzooms_to_where_it_stood() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f3"),
            opened(),
            Action::call(|context| {
                let window = active(context);
                Window::with(&mut context.tree, window, |window, _| {
                    window.toggle_zoom();
                    window.locate(3, 2, 50, 15);
                    window.toggle_zoom();
                });
            }),
            press("escape"),
            pause(),
            press("f3"),
            opened(),
            record(&seen, |context| rectangle(context)),
            Action::call(|context| {
                let window = active(context);
                Window::with(&mut context.tree, window, |window, _| window.toggle_zoom());
            }),
            record(&seen, |context| rectangle(context)),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].0);
    assert_eq!(seen[1], (false, 3, 2, 50, 15));
}

#[test]
fn a_rectangle_wider_than_the_desktop_is_cut_to_it() {
    let (_directory, root) = files();
    ViewRecord::store(
        &root.join("text.txt"),
        &[
            ("zoomed", false.into()),
            ("x", 0.into()),
            ("y", 2.into()),
            ("width", 100.into()),
            ("height", 10.into()),
        ],
    )
    .unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f3"),
            opened(),
            record(&seen, |context| rectangle(context)),
        ],
    )
    .unwrap();
    let (zoomed, x, _, width, _) = seen.lock().unwrap()[0];
    assert!(!zoomed);
    assert_eq!((x, width), (0, 80));
}

#[test]
fn leaving_navigator_records_the_editors_still_open() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![press("end"), press("f4"), opened(), press("insert")],
    )
    .unwrap();
    let record = EditRecord::find(&root.join("text.txt")).unwrap().unwrap();
    assert!(record.overwrite);
}

#[test]
fn an_editor_gets_back_its_vertical_blocks_and_its_sideways_scroll() {
    let (_directory, root) = files();
    EditRecord::store(
        &root.join("text.txt"),
        &[
            ("vertical_blocks", true.into()),
            ("line", 3.into()),
            ("col", 8.into()),
            ("left", 5.into()),
        ],
    )
    .unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f4"),
            opened(),
            record(&seen, |context| {
                let editor = editor(context);
                (
                    editor.vertical_blocks.get(),
                    editor.line.get(),
                    editor.col.get(),
                    editor.left.get(),
                )
            }),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], (true, 3, 8, 5));
}

#[test]
fn a_viewer_gets_back_only_what_still_makes_sense() {
    let (_directory, root) = files();
    let size = fs::metadata(root.join("text.txt")).unwrap().len() as i64;
    // Wrapped, a filter past the last, hex scrolled sideways, the cursor past
    // the end: wrap comes back, the rest is reset or clamped.
    ViewRecord::store(
        &root.join("text.txt"),
        &[
            ("mode", "hex".into()),
            ("wrap", true.into()),
            ("filter", 7.into()),
            ("x_delta", 5.into()),
            ("cursor", (size + 100).into()),
        ],
    )
    .unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f3"),
            opened(),
            record(&seen, |context| {
                let viewer = viewer(context);
                (
                    viewer.wrap.get(),
                    viewer.filter.get(),
                    viewer.x_delta.get(),
                    viewer.cursor.get(),
                )
            }),
        ],
    )
    .unwrap();
    let (wrap, filter, x_delta, cursor) = seen.lock().unwrap()[0];
    assert_eq!((wrap, filter, x_delta), (true, 0, 0));
    assert!(cursor < size, "{cursor}");
}
