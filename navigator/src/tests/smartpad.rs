//! SmartPad: DOS Navigator's notepad, Alt+Q (`OpenSmartpad`, `InsertInfo`;
//! `MICROED.PAS`).  Python's `tests/test_smartpad.py`.
//!
//! Python's fixture sets `$SMARTPAD` and fixes the clock; here
//! `settings::hooks::SMARTPAD` and `datetime::set_clock`, both the thread's.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::KeyEvent;
use navkit::Tree;
use navkit::testing::{Action, run_app};
use navkit::widget::WidgetId;
use navml::datetime::{Date, TimeOfDay, set_clock};
use navml::widgets::desktop::Desktop;
use tempfile::TempDir;

use crate::models::edit_record::EditRecord;
use crate::models::file_record::FileRecord;
use crate::widgets::Shell;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::file_editor::FileEditor;

fn stamp() -> String {
    format!("──────< 04-10-2026 09:05:07 >{}", "─".repeat(36))
}

/// A directory for the file manager, SmartPad's beside it (`notes`), the
/// clock fixed: the directory and the pad's file.
fn pad() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let notes = directory.path().join("notes");
    crate::settings::hooks::SMARTPAD.with(|cell| *cell.borrow_mut() = Some(notes.clone().into()));
    set_clock(Some((
        Date::new(2026, 10, 4).unwrap(),
        TimeOfDay::new(9, 5, 7).unwrap(),
    )));
    (directory, notes.join("SmartPad.DN"))
}

fn alt_q() -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new("q")
    }
    .into()
}

fn typed(text: &str) -> Vec<Action> {
    text.chars()
        .map(|char| {
            KeyEvent {
                char: Some(char),
                ..KeyEvent::new(char.to_string())
            }
            .into()
        })
        .collect()
}

fn key(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn shell_in(tree: &Tree) -> &Shell {
    tree.get::<Shell>(tree.root().unwrap()).unwrap()
}

fn front(tree: &Tree) -> WidgetId {
    let desktop = shell_in(tree).desktop;
    tree.get::<Desktop>(desktop)
        .unwrap()
        .active_window
        .get_untracked()
        .unwrap()
}

fn editor_of(tree: &Tree, window: WidgetId) -> &FileEditor {
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    tree.get::<FileEditor>(editor).unwrap()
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

fn run(root: &Path, mut actions: Vec<Action>) {
    let mut app = super::quiet_navigator(root);
    actions.push(pause());
    run_app(&mut app, actions).unwrap();
}

#[test]
fn alt_q_opens_the_pad_stamped_with_the_cursor_under_the_stamp() {
    let (directory, path) = pad();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        directory.path(),
        vec![
            alt_q(),
            pause(),
            record(&seen, |tree| {
                let window = front(tree);
                let title = tree
                    .get::<EditWindow>(window)
                    .unwrap()
                    .base
                    .title
                    .get_untracked();
                let frame = tree.frame(window);
                let desktop = tree.frame(shell_in(tree).desktop);
                let editor = editor_of(tree, window);
                (
                    title,
                    (frame.x, frame.y, frame.width, frame.height),
                    (desktop.width, desktop.height),
                    editor.encode(),
                    (editor.line.get_untracked(), editor.col.get_untracked()),
                    editor.modified.get_untracked(),
                )
            }),
        ],
    );
    let (title, frame, (width, height), text, at, modified) = seen.lock().unwrap().remove(0);
    assert_eq!(title, format!("SmartPad(TM) - {}", path.display()));
    assert_eq!(frame, (2, 2, width - 4, height - 4));
    assert_eq!(text, format!("{}\n", stamp()).into_bytes());
    assert_eq!(at, (1, 0));
    // The stamp alone is no change.
    assert!(!modified);
}

#[test]
fn what_is_typed_is_saved_on_closing_without_a_question() {
    let (directory, path) = pad();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt_q(), pause()];
    actions.extend(typed("hi"));
    actions.extend([key("escape"), pause()]);
    actions.push(record(&asked, |tree| tree.modal().is_some()));
    run(directory.path(), actions);
    assert_eq!(*asked.lock().unwrap(), [false]);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{}\nhi", stamp())
    );
}

#[test]
fn a_pad_opened_and_closed_untouched_writes_nothing() {
    let (directory, path) = pad();
    run(
        directory.path(),
        vec![alt_q(), pause(), key("escape"), pause()],
    );
    assert!(!path.exists());
}

#[test]
fn old_notes_stay_and_the_stamp_goes_under_them() {
    let (directory, path) = pad();
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "old note\n").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        directory.path(),
        vec![
            alt_q(),
            pause(),
            record(&seen, |tree| editor_of(tree, front(tree)).encode()),
        ],
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [format!("old note\n{}\n", stamp()).into_bytes()]
    );
}

#[test]
fn a_second_alt_q_brings_the_same_pad_up_stamped_again() {
    let (directory, _) = pad();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt_q(), pause()];
    actions.extend(typed("x"));
    // A new file manager in front.
    actions.extend([
        KeyEvent {
            ctrl: true,
            ..KeyEvent::new("f3")
        }
        .into(),
        pause(),
    ]);
    actions.extend([alt_q(), pause()]);
    actions.push(record(&seen, |tree| {
        let desktop = shell_in(tree).desktop;
        let pads: Vec<WidgetId> = Desktop::windows(tree, desktop)
            .into_iter()
            .filter(|&window| {
                tree.get::<EditWindow>(window)
                    .is_some_and(EditWindow::is_smartpad)
            })
            .collect();
        let text = String::from_utf8(editor_of(tree, pads[0]).encode()).unwrap();
        let front_is_pad = tree
            .get::<EditWindow>(front(tree))
            .is_some_and(EditWindow::is_smartpad);
        (pads.len(), text.matches(&stamp()).count(), front_is_pad)
    }));
    run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), [(1, 2, true)]);
}

#[test]
fn the_pad_keeps_no_edit_history() {
    let (directory, path) = pad();
    let mut actions = vec![alt_q(), pause()];
    actions.extend(typed("x"));
    actions.extend([key("escape"), pause()]);
    run(directory.path(), actions);
    assert!(path.exists());
    assert_eq!(EditRecord::find(&path).unwrap(), None);
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn notes_without_a_last_break_get_one_before_the_stamp() {
    let (directory, path) = pad();
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "old note").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        directory.path(),
        vec![
            alt_q(),
            pause(),
            record(&seen, |tree| editor_of(tree, front(tree)).encode()),
        ],
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [format!("old note\n{}\n", stamp()).into_bytes()]
    );
}

#[test]
fn a_changed_pad_stays_changed_when_stamped_again() {
    let (directory, _) = pad();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt_q(), pause()];
    actions.extend(typed("x"));
    actions.extend([alt_q(), pause()]);
    actions.push(record(&seen, |tree| {
        editor_of(tree, front(tree)).modified.get_untracked()
    }));
    run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn the_stamp_lands_on_the_bottom_row_even_when_scrolled_past() {
    let (directory, path) = pad();
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    let notes: String = (0..60).map(|number| format!("note {number}\n")).collect();
    std::fs::write(&path, notes).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt_q(), pause()];
    // Ctrl+Z scrolls the text up a line, the cursor staying: the end moves
    // up off the bottom row.
    for _ in 0..5 {
        actions.push(
            KeyEvent {
                ctrl: true,
                ..KeyEvent::new("z")
            }
            .into(),
        );
    }
    actions.extend([alt_q(), pause()]);
    actions.push(record(&seen, |tree| {
        let window = front(tree);
        let editor = editor_of(tree, window);
        let rows = tree
            .frame(tree.get::<EditWindow>(window).unwrap().editor)
            .height as usize;
        (
            editor.line.get_untracked(),
            editor.top.get_untracked(),
            rows,
        )
    }));
    run(directory.path(), actions);
    let (line, top, rows) = seen.lock().unwrap()[0];
    assert_eq!(top, line + 1 - rows);
}

#[test]
fn saving_the_pad_re_reads_no_panel() {
    let (directory, path) = pad();
    let notes = path.parent().unwrap().to_path_buf();
    std::fs::create_dir(&notes).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut app = super::quiet_navigator(&notes);
    let mut actions = vec![alt_q(), pause()];
    actions.extend(typed("x"));
    actions.extend([key("f2"), pause(), pause()]);
    actions.push(record(&seen, |tree| {
        let left = super::copy_dialog::left_of(tree);
        left.entries()
            .iter()
            .any(|entry| entry.name == "SmartPad.DN")
    }));
    run_app(&mut app, actions).unwrap();
    assert!(path.exists());
    // `FileChanged`, which SmartPad's own file never set off.
    assert_eq!(*seen.lock().unwrap(), [false]);
    drop(directory);
}

#[test]
fn the_window_list_names_the_pad() {
    let (directory, path) = pad();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        directory.path(),
        vec![
            alt_q(),
            pause(),
            record(&seen, |tree| {
                navml::widgets::window::Window::list_name(tree, front(tree))
            }),
        ],
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [format!("SmartPad(TM) - {}", path.display())]
    );
}

#[test]
fn a_second_alt_q_from_the_console_puts_it_away() {
    let (directory, _) = pad();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt_q(), pause()];
    actions.extend([
        KeyEvent {
            ctrl: true,
            ..KeyEvent::new("o")
        }
        .into(),
        pause(),
    ]);
    actions.push(record(&seen, |tree| {
        shell_in(tree).console_visible.get_untracked()
    }));
    actions.extend([alt_q(), pause()]);
    actions.push(record(&seen, |tree| {
        shell_in(tree).console_visible.get_untracked()
    }));
    run(directory.path(), actions);
    assert_eq!(*seen.lock().unwrap(), [true, false]);
}

#[test]
fn smartpad_names_a_directory_and_a_tilde_is_home() {
    let home = std::env::var("HOME").unwrap();
    assert_eq!(
        crate::settings::smartpad_path_from(Some(" ~/pads ".into())),
        PathBuf::from(home).join("pads").join("SmartPad.DN")
    );
    assert_eq!(
        crate::settings::smartpad_path_from(Some("/notes".into())),
        PathBuf::from("/notes/SmartPad.DN")
    );
}
