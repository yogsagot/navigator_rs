//! F4: the editor -- the model in `crate::editor` and the window around it.
//! Python's `tests/test_editor.py`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use navkit::application::{AppContext, Application};
use navkit::events::{Event, MouseAction, MouseButton, MouseClickEvent, PasteEvent};
use navkit::testing::{Action, run_app, run_app_settling};
use navkit::{KeyEvent, WidgetId};
use navml::widgets::desktop::Desktop;
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::control::parse_shortcut;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::file_dialog::FileDialog;
use navml::widgets::menu::menu_bar::MenuBar;
use navml::widgets::menu::menu_box::MenuBox;
use navml::widgets::menu::sub_menu::{self, Anchor};
use tempfile::TempDir;

use super::{desktop, quiet_navigator, row_of, typed};
use crate::Navigator;
use crate::models::edit_record::EditRecord;
use crate::models::file_record::FileRecord;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::edit_window::edit_window::BLOCK_FILE_HISTORY;
use crate::widgets::editor::file_editor::FileEditor;
use crate::widgets::manager::panel::Panel;
use crate::widgets::shell::command_line::CommandLine;
use crate::widgets::{Manager, Shell};

use crate::editor::buffer::{EditBuffer, Merge};
use crate::editor::columns::{self, TAB};
use crate::editor::document::{Document, Ending, Pos, text};
use crate::editor::save::{write_chunks, write_file, write_file_backed};

// -- the document ------------------------------------------------------------

#[test]
fn a_document_round_trips_byte_for_byte() {
    let cases: [&[u8]; 7] = [
        b"",
        b"one",
        b"one\n",
        b"one\r\ntwo\nthree\rfour",
        b"\n\n\r\n",
        b"tab\there\n  trailing   \n",
        b"caf\xc3\xa9 \xff\xfe broken \xe2\x82 utf-8\n",
    ];
    for data in cases {
        assert_eq!(Document::from_bytes(data).encode(), data, "{data:?}");
    }
}

/// Python draws from `random.Random(4)`; any fixed sequence over the same
/// alphabet tests the same thing.
#[test]
fn random_bytes_round_trip() {
    let alphabet = b"ab \t\r\n\x00\x80\xc3\xa9\xff";
    let mut state: u64 = 4;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    for _ in 0..200 {
        let length = next() % 61;
        let data: Vec<u8> = (0..length)
            .map(|_| alphabet[next() % alphabet.len()])
            .collect();
        assert_eq!(Document::from_bytes(&data).encode(), data, "{data:?}");
    }
}

#[test]
fn new_lines_take_the_ending_the_file_uses_most() {
    assert_eq!(
        Document::from_bytes(b"a\r\nb\r\nc\n").newline,
        Ending::CarriageReturnLineFeed
    );
    assert_eq!(Document::from_bytes(b"no break").newline, Ending::LineFeed);
}

#[test]
fn insert_and_delete_keep_each_lines_ending() {
    let mut document = Document::from_bytes(b"ab\r\ncd\n");
    let end = document.insert(Pos::new(0, 1), &text("X\nY"));
    assert_eq!(end, Pos::new(1, 1));
    assert_eq!(document.encode(), b"aX\nYb\r\ncd\n");
    let removed = document.delete(Pos::new(0, 1), Pos::new(1, 1));
    assert_eq!(removed, text("X\nY"));
    assert_eq!(document.encode(), b"ab\r\ncd\n");
}

#[test]
fn a_directory_is_refused() {
    let directory = TempDir::new().unwrap();
    assert!(Document::load(directory.path()).is_err());
}

// -- columns -----------------------------------------------------------------

#[test]
fn a_tab_runs_to_the_next_stop_and_its_columns_are_the_tab() {
    let line = text("a\tb");
    assert_eq!(columns::width(&line, TAB), 9);
    assert_eq!(columns::column_of(&line, 2, TAB), 8);
    assert_eq!(columns::index_at(&line, 4, TAB), (1, 0));
    assert_eq!(columns::index_at(&line, 8, TAB), (2, 0));
    assert_eq!(columns::index_at(&line, 12, TAB), (3, 3));
}

#[test]
fn a_wide_character_takes_two_columns() {
    let line = text("日本");
    assert_eq!(columns::width(&line, TAB), 4);
    assert_eq!(columns::index_at(&line, 1, TAB), (0, 0));
    assert_eq!(
        columns::cells(&line, TAB, None),
        [(Some('日'), 0), (None, 0), (Some('本'), 1), (None, 1)]
    );
}

#[test]
fn a_byte_that_was_not_utf8_is_its_cp437_glyph() {
    let line = &Document::from_bytes(b"\xff\x01").lines[0];
    let shown: Vec<Option<char>> = columns::cells(line, TAB, None)
        .into_iter()
        .map(|(char, _)| char)
        .collect();
    // CP437's 0xFF is a no-break space, drawn as one.
    assert_eq!(shown, [Some('\u{a0}'), Some('☺')]);
}

// -- undo --------------------------------------------------------------------

#[test]
fn typing_merges_into_one_undo_and_the_save_point_clears_modified() {
    let mut buffer = EditBuffer::new(Document::from_bytes(b"x"));
    assert!(!buffer.modified());
    for (index, char) in "abc".chars().enumerate() {
        buffer.begin((0, index), Some(Merge::Type));
        buffer.insert(Pos::new(0, index), &text(&char.to_string()));
        buffer.end();
    }
    assert_eq!(buffer.document.encode(), b"abcx");
    assert!(buffer.modified());
    assert_eq!(buffer.undo(), Some((0, 0)));
    assert_eq!(buffer.document.encode(), b"x");
    assert!(!buffer.modified());
}

#[test]
fn undoing_past_the_save_point_and_editing_leaves_it_modified() {
    let mut buffer = EditBuffer::new(Document::from_bytes(b""));
    buffer.begin((0, 0), None);
    buffer.insert(Pos::new(0, 0), &text("a"));
    buffer.end();
    buffer.mark_saved();
    buffer.undo();
    assert!(buffer.modified());
    buffer.begin((0, 0), None);
    buffer.insert(Pos::new(0, 0), &text("b"));
    buffer.end();
    assert!(buffer.modified());
}

#[test]
fn a_multi_line_delete_undoes_to_the_same_bytes() {
    let data = b"one\r\ntwo\nthree";
    let mut buffer = EditBuffer::new(Document::from_bytes(data));
    buffer.begin((0, 0), None);
    buffer.delete(Pos::new(0, 1), Pos::new(2, 2));
    buffer.end();
    buffer.undo();
    assert_eq!(buffer.document.encode(), data);
}

// -- saving ------------------------------------------------------------------

#[test]
fn saving_keeps_the_mode_and_writes_through_a_symlink() {
    let directory = TempDir::new().unwrap();
    let target = directory.path().join("real.txt");
    fs::write(&target, b"old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    let link = directory.path().join("link.txt");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    write_file(&link, b"new").unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[test]
fn a_hard_linked_file_is_written_in_place() {
    let directory = TempDir::new().unwrap();
    let first = directory.path().join("a");
    fs::write(&first, b"old").unwrap();
    let second = directory.path().join("b");
    fs::hard_link(&first, &second).unwrap();
    write_file(&first, b"new").unwrap();
    assert_eq!(fs::read(&second).unwrap(), b"new");
}

#[test]
fn a_backup_is_the_old_file_under_name_bak() {
    let directory = TempDir::new().unwrap();
    let target = directory.path().join("foo.c");
    fs::write(&target, b"old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    fs::write(directory.path().join("foo.c.bak"), b"older").unwrap();
    write_file_backed(&target, b"new", true).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    let backup = directory.path().join("foo.c.bak");
    assert_eq!(fs::read(&backup).unwrap(), b"old");
    assert_eq!(
        fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert!(!directory.path().join("foo.bak").exists());
}

/// The names in `directory`, sorted.
fn names_in(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn without_backup_or_an_old_file_none_is_made() {
    let directory = TempDir::new().unwrap();
    let target = directory.path().join("a.txt");
    fs::write(&target, b"old").unwrap();
    write_file(&target, b"new").unwrap();
    write_file_backed(&directory.path().join("b.txt"), b"new", true).unwrap();
    assert_eq!(names_in(directory.path()), ["a.txt", "b.txt"]);
}

#[test]
fn a_stopped_write_leaves_the_old_backup() {
    let directory = TempDir::new().unwrap();
    let target = directory.path().join("a.txt");
    fs::write(&target, b"old").unwrap();
    fs::write(directory.path().join("a.txt.bak"), b"older").unwrap();
    let job = crate::job::FileJob::new();
    job.stop();
    let result = write_chunks(&target, [b"new".to_vec()], Some(&job), true);
    assert!(matches!(result, Err(crate::job::FileError::Stopped)));
    assert_eq!(
        fs::read(directory.path().join("a.txt.bak")).unwrap(),
        b"older"
    );
    assert_eq!(fs::read(&target).unwrap(), b"old");
}

#[test]
fn a_file_written_in_place_is_backed_up_by_a_copy() {
    let directory = TempDir::new().unwrap();
    let first = directory.path().join("a");
    fs::write(&first, b"old").unwrap();
    fs::hard_link(&first, directory.path().join("b")).unwrap();
    write_file_backed(&first, b"new", true).unwrap();
    assert_eq!(fs::read(directory.path().join("b")).unwrap(), b"new");
    assert_eq!(fs::read(directory.path().join("a.bak")).unwrap(), b"old");
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn a_file_written_in_place_gets_no_backup_unasked() {
    let directory = TempDir::new().unwrap();
    let first = directory.path().join("a");
    fs::write(&first, b"old").unwrap();
    fs::hard_link(&first, directory.path().join("b")).unwrap();
    write_file(&first, b"new").unwrap();
    assert_eq!(names_in(directory.path()), ["a", "b"]);
}

#[test]
fn a_backup_copy_keeps_the_old_file_s_time() {
    let directory = TempDir::new().unwrap();
    let first = directory.path().join("a");
    fs::write(&first, b"old").unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(&first)
        .unwrap()
        .set_modified(old)
        .unwrap();
    fs::hard_link(&first, directory.path().join("b")).unwrap();
    write_file_backed(&first, b"new", true).unwrap();
    let backup = fs::metadata(directory.path().join("a.bak")).unwrap();
    assert_eq!(backup.modified().unwrap(), old);
}

#[test]
fn a_backup_that_cannot_be_made_does_not_stop_the_save() {
    let directory = TempDir::new().unwrap();
    let target = directory.path().join("a.txt");
    fs::write(&target, b"old").unwrap();
    fs::create_dir(directory.path().join("a.txt.bak")).unwrap();
    write_file_backed(&target, b"new", true).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
}

/// Not Python's: a new file is made with the umask's mode, and the rename
/// leaves no temporary behind.
#[test]
fn a_new_file_is_made_and_nothing_is_left_beside_it() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("new.txt");
    write_file(&path, b"fresh").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"fresh");
    let names: Vec<_> = fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["new.txt"]);
}

// -- the window --------------------------------------------------------------

/// Python's `files` fixture: a directory, and two lines in CRLF with a tab.
fn files() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    fs::write(root.join("text.txt"), b"first line\r\nsecond\tline\r\n").unwrap();
    (directory, root)
}

const ORIGINAL: &[u8] = b"first line\r\nsecond\tline\r\n";

fn navigator(path: &Path) -> Application<Navigator> {
    quiet_navigator(path)
}

fn with(name: &str, ctrl: bool, alt: bool) -> Action {
    KeyEvent {
        ctrl,
        alt,
        ..KeyEvent::new(name)
    }
    .into()
}

fn press(name: &str) -> Action {
    with(name, false, false)
}

/// A turn of the loop with nothing in it: Python's `lambda a: None`.
fn pause() -> Action {
    Action::call(|_| {})
}

/// End, F4: the text file, in an editor -- read on a thread, so waited for.
fn edit_text() -> Vec<Action> {
    vec![
        press("end"),
        press("f4"),
        Action::until(|context| editor_window(&context.tree).is_some()),
        pause(),
    ]
}

fn shell_in(tree: &navkit::Tree) -> &Shell {
    tree.get::<Shell>(tree.root().unwrap()).unwrap()
}

/// The active window, if it is an editor.
fn editor_window(tree: &navkit::Tree) -> Option<WidgetId> {
    let desktop = shell_in(tree).desktop;
    let window = tree
        .get::<Desktop>(desktop)?
        .active_window
        .get_untracked()?;
    tree.get::<EditWindow>(window).map(|_| window)
}

fn editor(tree: &navkit::Tree) -> &FileEditor {
    let window = editor_window(tree).expect("an editor window");
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    tree.get::<FileEditor>(editor).unwrap()
}

/// Read something on the loop into `seen`.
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

#[test]
fn f4_opens_the_file_under_the_cursor_zoomed() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    run_app(&mut app, edit_text()).unwrap();
    let tree = &app.context.tree;
    let window = editor_window(tree).expect("an editor window");
    let on = tree.find::<navml::widgets::window::Window>(window).unwrap();
    assert!(on.zoomed.get());
    let path = root.join("text.txt");
    assert_eq!(on.title.get(), format!("Edit - {}", path.display()));
    assert_eq!(
        tree.focused(),
        Some(tree.get::<EditWindow>(window).unwrap().editor)
    );
    let buffer = desktop(&mut app);
    assert!(
        row_of(&buffer, 2).contains("first line"),
        "{}",
        row_of(&buffer, 2)
    );
    assert!(
        row_of(&buffer, 3).contains("second  line"),
        "{}",
        row_of(&buffer, 3)
    );
    let info = row_of(&buffer, 21);
    assert!(
        info.contains("═══1:1 [102] (↔)") || info.contains("===1:1 [102]"),
        "{info}"
    );
}

#[test]
fn f4_on_a_directory_opens_nothing() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    run_app(&mut app, vec![press("down"), press("f4"), pause()]).unwrap();
    assert!(editor_window(&app.context.tree).is_none());
}

#[test]
fn typing_edits_and_f2_writes_the_bytes_back() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.push(press("end"));
    actions.extend(typed("!"));
    actions.extend([press("down"), press("end"), press("enter")]);
    actions.extend(typed("x"));
    actions.extend([pause(), press("f2"), pause(), settled()]);
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    assert_eq!(
        fs::read(root.join("text.txt")).unwrap(),
        b"first line!\r\nsecond\tline\r\nx\r\n"
    );
    assert!(!editor(&app.context.tree).modified.get());
}

#[test]
fn the_info_line_marks_a_changed_text() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend(typed("z"));
    actions.push(record(&seen, |context| {
        editor(&context.tree).info_text.get()
    }));
    run_app(&mut app, actions).unwrap();
    let info = seen.lock().unwrap()[0].clone();
    assert!(
        info.starts_with("☼══1:2") || info.starts_with("*==1:2"),
        "{info}"
    );
}

#[test]
fn escape_on_a_changed_text_asks_and_cancel_keeps_it_open() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend(typed("z"));
    actions.extend([
        press("escape"),
        pause(),
        pause(),
        record(&seen, |context| {
            let tree = &context.tree;
            tree.modal()
                .and_then(|modal| tree.get::<Dialog>(modal))
                .map(|dialog| dialog.prompt.get())
        }),
        press("escape"),
        pause(),
        pause(),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    let prompt = seen.lock().unwrap()[0].clone().expect("a dialog");
    assert!(prompt.contains("was modified. Save?"), "{prompt}");
    assert!(editor_window(&app.context.tree).is_some());
    assert!(app.context.tree.modal().is_none());
}

#[test]
fn no_closes_without_saving() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend(typed("z"));
    actions.extend([
        press("escape"),
        pause(),
        pause(),
        with("n", false, true),
        pause(),
        pause(),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    assert!(editor_window(&app.context.tree).is_none());
    assert_eq!(fs::read(root.join("text.txt")).unwrap(), ORIGINAL);
}

#[test]
fn yes_saves_and_closes() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend(typed("z"));
    actions.extend([
        press("escape"),
        pause(),
        box_shown(),
        with("y", false, true),
        pause(),
        settled(),
        pause(),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    assert!(editor_window(&app.context.tree).is_none());
    assert_eq!(
        fs::read(root.join("text.txt")).unwrap(),
        b"zfirst line\r\nsecond\tline\r\n"
    );
}

#[test]
fn an_unchanged_text_closes_at_once() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.push(press("escape"));
    run_app(&mut app, actions).unwrap();
    assert!(editor_window(&app.context.tree).is_none());
}

/// The window used to take the keyboard as it was mounted, before the desktop
/// had saved which panel the file manager had, so closing it handed the
/// keyboard to the left one.
#[test]
fn closing_it_gives_the_keyboard_back_to_the_right_panel() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = vec![press("tab")];
    actions.extend(edit_text());
    actions.extend([press("escape"), pause()]);
    run_app(&mut app, actions).unwrap();
    let tree = &app.context.tree;
    assert!(editor_window(tree).is_none());
    let manager = tree.get::<Manager>(shell_in(tree).manager).unwrap();
    assert_eq!(tree.focused(), Some(manager.right));
}

#[test]
fn undo_takes_back_a_word_typed() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend(typed("abc"));
    actions.push(with("backspace", false, true));
    run_app(&mut app, actions).unwrap();
    let editor = editor(&app.context.tree);
    assert_eq!(editor.encode(), ORIGINAL);
    assert!(!editor.modified.get());
}

#[test]
fn enter_home_and_end_stay_the_editors_with_text_on_the_command_line() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend([
        Action::call(|context| {
            let line = shell_in(&context.tree).command_line;
            context
                .tree
                .get::<CommandLine>(line)
                .unwrap()
                .type_text("ls");
        }),
        press("end"),
        press("enter"),
        pause(),
    ]);
    run_app(&mut app, actions).unwrap();
    let tree = &app.context.tree;
    assert_eq!(editor(tree).line.get(), 1);
    let line = shell_in(tree).command_line;
    assert_eq!(tree.get::<CommandLine>(line).unwrap().value(), "ls");
}

#[test]
fn a_paste_brings_its_lines_in_the_files_own_breaks() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.push(Action::from(Event::Paste(PasteEvent {
        text: "a\nb\n".to_string(),
    })));
    run_app(&mut app, actions).unwrap();
    assert!(
        editor(&app.context.tree)
            .encode()
            .starts_with(b"a\r\nb\r\nfirst line")
    );
}

#[test]
fn saving_re_reads_the_panel_showing_the_directory() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend(typed("z"));
    let new = root.join("new.txt");
    actions.extend([
        Action::call(move |_| fs::write(&new, "").unwrap()),
        press("f2"),
        pause(),
        settled(),
        pause(),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    let tree = &app.context.tree;
    let manager = tree.get::<Manager>(shell_in(tree).manager).unwrap();
    let names: Vec<String> = tree
        .get::<Panel>(manager.left)
        .unwrap()
        .entries()
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    assert!(names.contains(&"new.txt".to_string()), "{names:?}");
}

#[test]
fn the_cursor_steps_over_a_tab_whole() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.push(press("down"));
    actions.extend((0..7).map(|_| press("right")));
    run_app(&mut app, actions).unwrap();
    // Six letters of "second", then the tab to its stop.
    assert_eq!(editor(&app.context.tree).col.get(), 8);
}

// -- the Editor menu -----------------------------------------------------------

/// What the main menu bar shows, a window's menus spliced in.
fn bar_captions(tree: &navkit::Tree) -> Vec<String> {
    MenuBar::entries(tree, shell_in(tree).menu)
        .into_iter()
        .map(|entry| parse_shortcut(&sub_menu::text_of(tree, entry)).0)
        .collect()
}

fn letter(name: char) -> Action {
    KeyEvent {
        char: Some(name),
        ..KeyEvent::new(name.to_string())
    }
    .into()
}

fn alt_letter(name: char) -> Action {
    KeyEvent {
        char: Some(name),
        alt: true,
        ..KeyEvent::new(name.to_string())
    }
    .into()
}

#[test]
fn the_editor_menu_is_on_the_bar_after_file_only_while_the_editor_is_active() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<_>>>| {
        record(seen, |context| {
            vec![
                bar_captions(&context.tree)
                    .contains(&"Editor".to_string())
                    .to_string(),
            ]
        })
    };
    let mut actions = vec![look(&seen)];
    actions.extend(edit_text());
    actions.extend([
        record(&seen, |context| bar_captions(&context.tree)[..4].to_vec()),
        press("f9"),
        look(&seen),
        press("f9"),
        look(&seen),
        press("escape"),
        look(&seen),
    ]);
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    let flags: Vec<&str> = seen
        .iter()
        .filter(|row| row.len() == 1)
        .map(|row| row[0].as_str())
        .collect();
    assert_eq!(flags, ["false", "false", "true", "false"]);
    assert_eq!(seen[1], ["≡", "File", "Editor", "Disk"]);
}

#[test]
fn editor_file_save_writes_and_edit_undo_undoes() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend(typed("!"));
    actions.extend([
        pause(),
        alt_letter('e'),
        letter('f'),
        letter('s'),
        pause(),
        pause(),
    ]);
    actions.extend(typed("?"));
    actions.extend([pause(), alt_letter('e'), letter('e'), letter('u'), pause()]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    actions.push(record(&seen, |context| {
        let tree = &context.tree;
        let open = tree.find::<MenuBar>(shell_in(tree).menu).unwrap().is_open();
        (editor(tree).modified.get(), open)
    }));
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    assert_eq!(
        fs::read(root.join("text.txt")).unwrap(),
        b"!first line\r\nsecond\tline\r\n"
    );
    // Undo took the "?" back off, which returns the text to its save point.
    assert_eq!(seen.lock().unwrap()[0], (false, false));
}

#[test]
fn an_editor_feature_still_to_come_is_greyed() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(record(&seen, |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let menu = tree.get::<EditWindow>(window).unwrap().edit_menu;
        let enabled = |submenu: &str, item: &str| {
            let submenu = sub_menu::entry(tree, menu, &Anchor::Caption(submenu)).unwrap();
            let item = sub_menu::entry(tree, submenu, &Anchor::Caption(item)).unwrap();
            MenuBox::enabled(tree, item, tree.focused())
        };
        (enabled("Paragraph", "Justify"), enabled("File", "Save"))
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], (false, true));
}

/// Beyond Python's: DOS's end-of-file mark `^Z` is a character like any
/// other now, so Ctrl+Right goes past it as part of the word.
#[test]
fn ctrl_right_does_not_stop_at_a_control_z() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"ab\x1acd ef\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(with("right", true, false));
    actions.push(record(&seen, |context| editor(&context.tree).col.get()));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [6]);
}

// -- Backspace unindents --------------------------------------------------------

/// `text` in an editor, the cursor put on `line`/`col`, Backspace `times`:
/// the text after, and the cursor's column.
fn backspaced(text: &str, line: usize, col: usize, times: usize) -> (String, usize) {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), text).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(Action::call(move |context| {
        let editor = editor(&context.tree);
        editor.line.set(line);
        editor.col.set(col);
    }));
    actions.extend((0..times).map(|_| press("backspace")));
    actions.push(record(&seen, |context| {
        let editor = editor(&context.tree);
        (
            String::from_utf8(editor.encode()).unwrap(),
            editor.col.get(),
        )
    }));
    run_app(&mut app, actions).unwrap();
    seen.lock().unwrap().remove(0)
}

fn unindented(text: &str, col: usize) -> (String, usize) {
    (text.to_string(), col)
}

#[test]
fn backspace_in_the_indent_goes_back_to_a_shallower_line_above() {
    let text = "a\n    b\n        c\n        d\n";
    assert_eq!(
        backspaced(text, 3, 8, 1),
        unindented("a\n    b\n        c\n    d\n", 4)
    );
    assert_eq!(
        backspaced(text, 3, 8, 2),
        unindented("a\n    b\n        c\nd\n", 0)
    );
}

#[test]
fn backspace_on_the_text_is_still_one_character() {
    assert_eq!(
        backspaced("a\n    bc\n", 1, 5, 1),
        unindented("a\n    c\n", 4)
    );
}

#[test]
fn a_tab_that_overshoots_is_made_up_with_spaces() {
    // A tab to column 8 under a line indented 2: the tab goes, two spaces
    // stay.
    assert_eq!(
        backspaced("  a\n\tb\n", 1, 8, 1),
        unindented("  a\n  b\n", 2)
    );
}

#[test]
fn past_the_end_of_a_blank_line_the_cursor_only_moves() {
    assert_eq!(backspaced("    a\n\n", 1, 8, 1), unindented("    a\n\n", 4));
}

#[test]
fn undo_takes_an_unindent_back_whole() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), "a\n        b\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(Action::call(|context| {
        let editor = editor(&context.tree);
        editor.line.set(1);
        editor.col.set(8);
    }));
    actions.push(press("backspace"));
    actions.push(with("backspace", false, true));
    actions.push(record(&seen, |context| editor(&context.tree).encode()));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], b"a\n        b\n");
}

#[test]
fn without_backspace_unindents_one_blank_goes() {
    crate::settings::shared()
        .editor
        .backspace_unindents
        .set(false);
    assert_eq!(
        backspaced("a\n    b\n", 1, 4, 1),
        unindented("a\n   b\n", 3)
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn backspace_at_the_margin_still_joins_the_lines() {
    assert_eq!(backspaced("a\nb\n", 1, 0, 1), unindented("ab\n", 1));
}

#[test]
fn backspace_inside_a_tab_takes_the_tab_as_ever() {
    assert_eq!(backspaced("a\n\tb\n", 1, 3, 1), unindented("a\nb\n", 0));
}

#[test]
fn a_blank_line_above_says_nothing_of_the_indent() {
    assert_eq!(
        backspaced("    a\n  \n        b\n", 2, 8, 1),
        unindented("    a\n  \n    b\n", 4)
    );
}

#[test]
fn unindenting_a_blank_line_empties_it_and_waits_at_the_indent() {
    // Since Python's `b3c199afa` a blank line's blanks go and the cursor
    // waits at the indent above, as Enter leaves a new line.
    let seen = text_editor(
        b"    a\n        \n",
        then(vec![
            vec![press("down")],
            rights(8),
            vec![press("backspace")],
        ]),
    );
    assert_eq!(seen.text, b"    a\n\n");
    assert_eq!(seen.cursor, (1, 4));
}

#[test]
fn one_undo_takes_back_a_run_of_unindents() {
    let (_directory, root) = files();
    let original = "a\n    b\n        c\n        d\n";
    fs::write(root.join("text.txt"), original).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(Action::call(|context| {
        let editor = editor(&context.tree);
        editor.line.set(3);
        editor.col.set(8);
    }));
    actions.push(press("backspace"));
    actions.push(press("backspace"));
    actions.push(with("backspace", false, true));
    actions.push(record(&seen, |context| editor(&context.tree).encode()));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], original.as_bytes());
}

// -- Line divisor -----------------------------------------------------------------

/// A bare editor on `path`, opened with `new`: the newline its text took.
fn opened_newline(path: &Path, new: bool) -> Ending {
    let mut tree = navkit::Tree::new();
    let id = FileEditor::insert(&mut tree, navkit::Frame::default());
    let editor = tree.get::<FileEditor>(id).unwrap();
    editor.open(path, new).unwrap();
    editor.newline()
}

#[test]
fn a_new_file_breaks_lines_as_line_divisor_says() {
    let directory = TempDir::new().unwrap();
    for (divisor, newline) in [
        ("lf", Ending::LineFeed),
        ("crlf", Ending::CarriageReturnLineFeed),
        ("cr", Ending::CarriageReturn),
    ] {
        crate::settings::shared()
            .editor
            .line_divisor
            .set(divisor.to_string());
        let path = directory.path().join("new.txt");
        assert_eq!(opened_newline(&path, true), newline, "{divisor}");
    }
}

#[test]
fn enter_in_an_empty_file_types_the_line_divisor() {
    crate::settings::shared()
        .editor
        .line_divisor
        .set("crlf".to_string());
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend(typed("a"));
    actions.push(press("enter"));
    actions.extend(typed("b"));
    actions.push(record(&seen, |context| editor(&context.tree).encode()));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], b"a\r\nb");
}

#[test]
fn a_file_with_breaks_keeps_its_own() {
    crate::settings::shared()
        .editor
        .line_divisor
        .set("crlf".to_string());
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("unix.txt");
    fs::write(&path, b"one\ntwo\n").unwrap();
    assert_eq!(opened_newline(&path, false), Ending::LineFeed);
}

// Beyond Python's: a single line with no break is a text with none yet too.
#[test]
fn a_single_line_takes_the_line_divisor() {
    crate::settings::shared()
        .editor
        .line_divisor
        .set("cr".to_string());
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("one.txt");
    fs::write(&path, b"one line").unwrap();
    assert_eq!(opened_newline(&path, false), Ending::CarriageReturn);
}

// -- Shift+F4: Edit new file ------------------------------------------------------

/// What Shift+F4 left after `name`, Enter and `after`: the editor window's
/// path and text, and the title of the modal up.
struct EditedNamed {
    path: Option<PathBuf>,
    text: Option<Vec<u8>>,
    modal: Option<String>,
    prompt: Option<String>,
    ran: Vec<String>,
}

fn console(tree: &navkit::Tree) -> &crate::widgets::shell::console::Console {
    tree.get(shell_in(tree).console).unwrap()
}

fn edit_named(root: &Path, name: &str, after: Vec<Action>) -> EditedNamed {
    let mut app = navigator(root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![
        Action::call(|context| *console(&context.tree).ran.borrow_mut() = Some(Vec::new())),
        KeyEvent {
            shift: true,
            ..KeyEvent::new("f4")
        }
        .into(),
        pause(),
    ];
    actions.extend(typed(name));
    // The file is read on a thread: an editor, or a box saying why not.
    actions.extend([press("enter"), pause(), settled()]);
    actions.extend(after);
    actions.push(pause());
    actions.push(record(&seen, |context| {
        let tree = &context.tree;
        let window = editor_window(tree);
        let dialog = tree.modal().and_then(|modal| tree.get::<Dialog>(modal));
        let ran = console(tree).ran.borrow().clone().unwrap_or_default();
        EditedNamed {
            path: window.and_then(|_| editor(tree).path.get_untracked()),
            text: window.map(|_| editor(tree).encode()),
            modal: dialog.map(|dialog| dialog.modal().title.get_untracked()),
            prompt: dialog.map(|dialog| dialog.prompt.get_untracked()),
            ran: ran.into_iter().map(|(command, _)| command).collect(),
        }
    }));
    run_app(&mut app, actions).unwrap();
    seen.lock().unwrap().remove(0)
}

#[test]
fn shift_f4_edits_a_new_file_that_saving_creates() {
    let (_directory, root) = files();
    let mut after = typed("hi");
    after.extend([press("f2"), pause(), settled()]);
    let seen = edit_named(&root, "fresh.txt", after);
    assert_eq!(seen.path, Some(root.join("fresh.txt")));
    assert_eq!(fs::read(root.join("fresh.txt")).unwrap(), b"hi");
}

#[test]
fn shift_f4_on_an_existing_name_edits_that_file() {
    let (_directory, root) = files();
    let seen = edit_named(&root, "text.txt", Vec::new());
    assert_eq!(seen.text.as_deref(), Some(ORIGINAL));
}

#[test]
fn shift_f4_takes_a_name_under_a_directory_and_refuses_a_missing_one() {
    let (_directory, root) = files();
    let seen = edit_named(&root, "dir/inner.txt", Vec::new());
    assert_eq!(seen.path, Some(root.join("dir").join("inner.txt")));
    let seen = edit_named(&root, "nowhere/inner.txt", Vec::new());
    assert_eq!(seen.path, None);
    assert_eq!(seen.modal.as_deref(), Some("Cannot edit file"));
    assert!(!root.join("nowhere").exists());
}

#[test]
fn shift_f4_on_a_directory_is_refused() {
    let (_directory, root) = files();
    let seen = edit_named(&root, "dir", Vec::new());
    assert_eq!(seen.path, None);
    assert_eq!(seen.modal.as_deref(), Some("Cannot edit file"));
    // Beyond Python's: said up front, not left to the load.
    assert_eq!(seen.prompt.as_deref(), Some("dir: Is a directory"));
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn shift_f4_reads_a_name_as_a_path_does() {
    let (_directory, root) = files();
    let mut after = typed("x");
    after.extend([press("f2"), pause(), settled()]);
    let seen = edit_named(&root, "./dir/inner.txt/", after);
    assert_eq!(seen.path, Some(root.join("dir").join("inner.txt")));
    assert_eq!(fs::read(root.join("dir").join("inner.txt")).unwrap(), b"x");
}

#[test]
fn shift_f4_expands_the_home_directory() {
    // Opened, never saved: nothing is written there.
    let (_directory, root) = files();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let seen = edit_named(&root, "~/navigator-never-saved.txt", Vec::new());
    assert_eq!(seen.path, Some(home.join("navigator-never-saved.txt")));
    assert!(!home.join("navigator-never-saved.txt").exists());
}

#[test]
fn without_the_internal_editor_shift_f4_runs_the_editor() {
    crate::settings::shared().system.internal_editor.set(false);
    let (_directory, root) = files();
    let seen = edit_named(&root, "fresh.txt", Vec::new());
    assert_eq!(seen.path, None);
    assert_eq!(seen.ran.len(), 1, "{:?}", seen.ran);
    assert!(seen.ran[0].ends_with("/fresh.txt"), "{:?}", seen.ran);
}

// -- blocks and the clipboard -----------------------------------------------------

#[test]
fn a_place_shifts_with_an_insert_or_delete_around_it() {
    use crate::editor::document::{EditKind, shifted};
    let (insert, delete) = (EditKind::Insert, EditKind::Delete);
    let at = Pos::new(1, 4);
    let p = Pos::new;
    // A line above, no break; earlier on its line; a break before it.
    assert_eq!(shifted(at, insert, p(0, 2), p(0, 5), false), at);
    assert_eq!(shifted(at, insert, p(1, 1), p(1, 3), false), p(1, 6));
    assert_eq!(shifted(at, insert, p(1, 1), p(2, 0), false), p(2, 3));
    // Right at it: goes before, unless it stays.
    assert_eq!(shifted(at, insert, p(1, 4), p(1, 6), false), p(1, 6));
    assert_eq!(shifted(at, insert, p(1, 4), p(1, 6), true), at);
    assert_eq!(shifted(at, delete, p(1, 0), p(1, 2), false), p(1, 2));
    // Inside: closes up.
    assert_eq!(shifted(at, delete, p(0, 3), p(1, 6), false), p(0, 3));
    assert_eq!(shifted(at, delete, p(0, 3), p(1, 1), false), p(0, 6));
}

#[test]
fn the_buffer_tells_its_listeners_of_undone_edits_too() {
    use crate::editor::document::EditKind;
    use std::cell::RefCell;
    use std::rc::Rc;
    let mut buffer = EditBuffer::new(Document::from_bytes(b"abc"));
    let heard = Rc::new(RefCell::new(Vec::new()));
    let ear = heard.clone();
    buffer.listeners.push(Box::new(move |kind, start, end| {
        ear.borrow_mut().push((kind, start, end))
    }));
    buffer.begin((0, 0), None);
    buffer.insert(Pos::new(0, 1), &text("XY"));
    buffer.end();
    buffer.undo();
    assert_eq!(
        *heard.borrow(),
        [
            (EditKind::Insert, Pos::new(0, 1), Pos::new(0, 3)),
            (EditKind::Delete, Pos::new(0, 1), Pos::new(0, 3)),
        ]
    );
}

/// A key with its modifiers.
fn chord(name: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    KeyEvent {
        shift,
        ctrl,
        alt,
        ..KeyEvent::new(name)
    }
    .into()
}

fn shifted_key(name: &str) -> Action {
    chord(name, true, false, false)
}

/// What the editor on text.txt holds after `keys`.
#[derive(Debug)]
struct Marked {
    block: Option<(Pos, Pos)>,
    block_text: String,
    text: Vec<u8>,
    cursor: (usize, usize),
    clipboard: Vec<(String, bool)>,
    /// The column block's rectangle, if one is marked.
    rectangle: Option<(usize, usize, usize, usize)>,
    /// Whether a block is marked and shown: `has_block`.
    shown: bool,
    /// Whether the text differs from what was saved.
    modified: bool,
}

/// The editor on text.txt after `keys`: Shift+movements mark, the rest act.
fn marked(keys: Vec<Action>) -> Marked {
    marked_with(None, keys)
}

/// [`marked`], `text.txt` holding `text` if given.
fn marked_with(text: Option<&[u8]>, keys: Vec<Action>) -> Marked {
    let (_directory, root) = files();
    marked_in(&root, text, keys)
}

/// [`marked_with`] in the fixture at `root`, which outlives it.
fn marked_in(root: &Path, text: Option<&[u8]>, keys: Vec<Action>) -> Marked {
    if let Some(text) = text {
        std::fs::write(root.join("text.txt"), text).unwrap();
    }
    let terminal = navkit::testing::FakeTerminal::new(80, 24);
    let mut app = quiet_navigator(root).with_terminal(terminal.clone());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend(keys);
    actions.push(record(&seen, |context| {
        let editor = editor(&context.tree);
        (
            editor.block.get_untracked(),
            editor.block_text(),
            editor.encode(),
            (editor.line.get_untracked(), editor.col.get_untracked()),
            navkit::reactive::untracked(|| editor.rectangle()),
            navkit::reactive::untracked(|| editor.has_block()),
            editor.modified.get_untracked(),
        )
    }));
    run_app(&mut app, actions).unwrap();
    let (block, block_text, text, cursor, rectangle, shown, modified) =
        seen.lock().unwrap().remove(0);
    let clipboard = terminal.state().clipboard.clone();
    Marked {
        block,
        block_text,
        text,
        cursor,
        clipboard,
        rectangle,
        shown,
        modified,
    }
}

fn rights(times: usize) -> Vec<Action> {
    (0..times).map(|_| press("right")).collect()
}

#[test]
fn shift_with_a_movement_marks_and_back_unmarks() {
    let seen = marked(vec![
        shifted_key("right"),
        shifted_key("right"),
        shifted_key("down"),
    ]);
    assert_eq!(seen.block, Some((Pos::new(0, 0), Pos::new(1, 2))));
    assert_eq!(seen.block_text, "first line\nse");
    let seen = marked(vec![shifted_key("right"), shifted_key("left")]);
    assert_eq!(seen.block, None);
}

#[test]
fn ctrl_insert_copies_the_block_with_plain_line_breaks() {
    let mut keys = rights(6);
    keys.extend([shifted_key("down"), chord("insert", false, true, false)]);
    let seen = marked(keys);
    assert_eq!(seen.clipboard, [("line\nsecond".to_string(), false)]);
    // A copy leaves it marked.
    assert_eq!(seen.block, Some((Pos::new(0, 6), Pos::new(1, 6))));
}

#[test]
fn shift_delete_cuts_and_undo_brings_it_back() {
    let mut keys = rights(6);
    keys.extend([shifted_key("down"), shifted_key("delete")]);
    let seen = marked(keys);
    assert_eq!(seen.clipboard, [("line\nsecond".to_string(), false)]);
    assert_eq!(seen.text, b"first \tline\r\n");
    assert_eq!(seen.block, None);
    assert_eq!(seen.cursor, (0, 6));
    let mut keys = rights(6);
    keys.extend([
        shifted_key("down"),
        shifted_key("delete"),
        chord("backspace", false, false, true),
    ]);
    assert_eq!(marked(keys).text, ORIGINAL);
}

#[test]
fn ctrl_delete_clears_without_touching_the_clipboard() {
    let seen = marked(vec![
        shifted_key("end"),
        chord("delete", false, true, false),
    ]);
    assert!(seen.clipboard.is_empty());
    assert_eq!(seen.text, b"\r\nsecond\tline\r\n");
}

#[test]
fn shift_insert_pastes_in_the_files_own_line_breaks() {
    // Navigator's own clipboard, which a test can read back.
    crate::settings::shared().system.system_clipboard.set(false);
    let mut keys = rights(6);
    keys.extend([
        shifted_key("down"),
        chord("insert", false, true, false),
        chord("pagedown", false, true, false),
        shifted_key("insert"),
        pause(),
    ]);
    assert_eq!(
        marked(keys).text,
        b"first line\r\nsecond\tline\r\nline\r\nsecond"
    );
}

#[test]
fn the_block_follows_text_typed_before_it_and_not_after() {
    let mut keys = rights(6);
    keys.extend([shifted_key("end"), press("home")]);
    keys.extend(typed("ab"));
    keys.push(press("end"));
    keys.extend(typed("z"));
    let seen = marked(keys);
    assert_eq!(seen.block, Some((Pos::new(0, 8), Pos::new(0, 12))));
    assert_eq!(seen.block_text, "line");
}

#[test]
fn the_block_is_painted_in_its_own_colour() {
    use navkit::Surface as _;
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.push(shifted_key("right"));
    run_app(&mut app, actions).unwrap();
    let buffer = desktop(&mut app);
    let tree = &app.context.tree;
    let window = editor_window(tree).unwrap();
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    let selected = tree.geometry(editor).part_style("selected", &[], &[]);
    let mut cells = Vec::new();
    for y in 0..buffer.height {
        for x in 0..buffer.width {
            let cell = buffer.get(x, y);
            cells.push((cell.text.to_string(), cell.style));
        }
    }
    assert_eq!(
        cells.iter().filter(|(_, style)| *style == selected).count(),
        1
    );
    assert!(cells.contains(&("f".to_string(), selected)));
}

#[test]
fn cut_copy_and_clear_wait_for_a_block() {
    use crate::widgets::editor::commands::{Clear, ClipboardCopy, ClipboardCut, ClipboardPaste};
    use navkit::Widget as _;
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(record(&seen, |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let id = tree.get::<EditWindow>(window).unwrap().editor;
        let editor = tree.get::<FileEditor>(id).unwrap();
        (
            editor.enables(id, tree, &ClipboardCut),
            editor.enables(id, tree, &ClipboardCopy),
            editor.enables(id, tree, &Clear),
            editor.enables(id, tree, &ClipboardPaste),
        )
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], (false, false, false, true));
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn text_typed_at_the_block_s_start_goes_before_it() {
    let mut keys = rights(6);
    keys.extend([shifted_key("end"), press("home")]);
    keys.extend(rights(6));
    keys.extend(typed("X"));
    let seen = marked(keys);
    assert_eq!(seen.block, Some((Pos::new(0, 7), Pos::new(0, 11))));
    assert_eq!(seen.block_text, "line");
}

#[test]
fn shift_left_then_shift_right_takes_back_from_the_start() {
    let mut keys = rights(3);
    keys.extend([
        shifted_key("left"),
        shifted_key("left"),
        shifted_key("right"),
    ]);
    let seen = marked(keys);
    assert_eq!(seen.block, Some((Pos::new(0, 2), Pos::new(0, 3))));
}

#[test]
fn an_undone_delete_before_the_block_moves_it_back() {
    let mut keys = rights(6);
    keys.extend([
        shifted_key("end"),
        press("home"),
        press("delete"),
        chord("backspace", false, false, true),
    ]);
    let seen = marked(keys);
    assert_eq!(seen.block, Some((Pos::new(0, 6), Pos::new(0, 10))));
    assert_eq!(seen.block_text, "line");
}

#[test]
fn a_line_break_in_the_block_is_painted_one_cell_past_the_line() {
    use navkit::Surface as _;
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.push(shifted_key("down"));
    run_app(&mut app, actions).unwrap();
    let buffer = desktop(&mut app);
    let tree = &app.context.tree;
    let window = editor_window(tree).unwrap();
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    let selected = tree.geometry(editor).part_style("selected", &[], &[]);
    let count = (0..buffer.height)
        .flat_map(|y| (0..buffer.width).map(move |x| (x, y)))
        .filter(|&(x, y)| buffer.get(x, y).style == selected)
        .count();
    // "first line" and the cell its break stands for.
    assert_eq!(count, 11);
}

#[test]
fn the_edit_menu_runs_cut_copy_paste_and_clear() {
    use crate::widgets::editor::commands::{Clear, ClipboardCopy, ClipboardCut, ClipboardPaste};
    use navkit::commands::{Command, same_command};
    use navml::widgets::menu::menu_item::MenuItem;
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(record(&seen, |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let menu = tree.get::<EditWindow>(window).unwrap().edit_menu;
        let edit = sub_menu::entry(tree, menu, &Anchor::Caption("Edit")).unwrap();
        let wanted: [(&str, &dyn Command); 4] = [
            ("Cut", &ClipboardCut),
            ("Copy", &ClipboardCopy),
            ("Paste", &ClipboardPaste),
            ("Clear", &Clear),
        ];
        wanted
            .iter()
            .map(|(caption, command)| {
                let item = sub_menu::entry(tree, edit, &Anchor::Caption(caption)).unwrap();
                let item = tree.get::<MenuItem>(item).unwrap();
                item.command
                    .get()
                    .is_some_and(|got| same_command(got, *command))
            })
            .collect::<Vec<_>>()
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], [true; 4]);
}

// -- marking with the mouse -------------------------------------------------------

/// What reaches the editor: a press, move or release, or a double click.
#[derive(Clone, Copy)]
enum Pointer {
    Mouse(
        navkit::events::MouseAction,
        navkit::events::MouseButton,
        bool,
    ),
    Double,
}

/// `event`'s future, which the editor's handlers answer at once.
fn answered(mut future: navkit::Handled<'_>) -> bool {
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(answer) => answer,
        std::task::Poll::Pending => panic!("the editor's mouse handlers do not wait"),
    }
}

fn left(action: navkit::events::MouseAction) -> Pointer {
    Pointer::Mouse(action, navkit::events::MouseButton::Left, false)
}

/// text.txt in an editor, then each `(x, y, pointer)` handed to it in turn,
/// in its own coordinates: the editor after, and the terminal's clipboard
/// and queries.
fn mouse(events: Vec<(i32, i32, Pointer)>) -> (Marked, Vec<bool>) {
    let (marked, queries, _) = mouse_on(None, Vec::new(), events);
    (marked, queries)
}

/// [`mouse`] on `text` (else the fixture's), with `before` run first; also
/// what each event answered, the top line, the focus and the mouse's holder
/// after the last.
fn mouse_on(
    text: Option<&str>,
    before: Vec<Action>,
    events: Vec<(i32, i32, Pointer)>,
) -> (Marked, Vec<bool>, Probe) {
    mouse_then(text, before, events, Vec::new())
}

/// [`mouse_on`], then `after`.
fn mouse_then(
    text: Option<&str>,
    before: Vec<Action>,
    events: Vec<(i32, i32, Pointer)>,
    after: Vec<Action>,
) -> (Marked, Vec<bool>, Probe) {
    use navkit::Widget as _;
    use navkit::events::{DoubleClickEvent, MouseAction, MouseButton, MouseClickEvent};
    let (_directory, root) = files();
    if let Some(text) = text {
        fs::write(root.join("text.txt"), text).unwrap();
    }
    let answers = Arc::new(Mutex::new(Vec::new()));
    let terminal = navkit::testing::FakeTerminal::new(80, 24);
    let mut app = quiet_navigator(&root).with_terminal(terminal.clone());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend(before);
    for (x, y, pointer) in events {
        let answers = answers.clone();
        actions.push(Action::call(move |context| {
            let tree = &mut context.tree;
            let window = editor_window(tree).unwrap();
            let id = tree.get::<EditWindow>(window).unwrap().editor;
            let mut editor = tree.get::<FileEditor>(id).unwrap().clone();
            let press = |action, button, shift| MouseClickEvent {
                x,
                y,
                button,
                action,
                ctrl: false,
                alt: false,
                shift,
            };
            let answer = match pointer {
                Pointer::Mouse(action, button, shift) => {
                    answered(editor.on_mouse_click(id, tree, &press(action, button, shift)))
                }
                Pointer::Double => {
                    let event =
                        DoubleClickEvent(press(MouseAction::Press, MouseButton::Left, false));
                    answered(editor.on_double_click(id, tree, &event))
                }
            };
            answers.lock().unwrap().push(answer);
        }));
    }
    actions.extend(after);
    let probe = Arc::new(Mutex::new(None));
    let look = probe.clone();
    actions.push(Action::call(move |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let id = tree.get::<EditWindow>(window).unwrap().editor;
        *look.lock().unwrap() = Some(Probe {
            answers: Vec::new(),
            top: editor(tree).top.get_untracked(),
            height: tree.geometry(id).height.get_untracked(),
            is_focused: tree.focused() == Some(id),
            is_holding: tree.mouse_capture() == Some(id),
        });
    }));
    actions.push(pause());
    actions.push(record(&seen, |context| {
        let editor = editor(&context.tree);
        (
            editor.block.get_untracked(),
            editor.block_text(),
            editor.encode(),
            (editor.line.get_untracked(), editor.col.get_untracked()),
            navkit::reactive::untracked(|| editor.rectangle()),
            navkit::reactive::untracked(|| editor.has_block()),
            editor.modified.get_untracked(),
        )
    }));
    run_app(&mut app, actions).unwrap();
    let (block, block_text, text, cursor, rectangle, shown, modified) =
        seen.lock().unwrap().remove(0);
    let state = terminal.state();
    let marked = Marked {
        block,
        block_text,
        text,
        cursor,
        clipboard: state.clipboard.clone(),
        rectangle,
        shown,
        modified,
    };
    let mut probe = probe.lock().unwrap().take().unwrap();
    probe.answers = answers.lock().unwrap().clone();
    (marked, state.clipboard_queries.clone(), probe)
}

/// What [`mouse_on`] saw besides the editor's text.
#[derive(Debug)]
struct Probe {
    answers: Vec<bool>,
    top: usize,
    height: i32,
    is_focused: bool,
    is_holding: bool,
}

#[test]
fn a_drag_marks_and_the_release_makes_it_the_primary_selection() {
    use navkit::events::MouseAction::{Move, Press, Release};
    let (seen, _) = mouse(vec![
        (2, 0, left(Press)),
        (3, 1, left(Move)),
        (3, 1, left(Release)),
    ]);
    assert_eq!(seen.block, Some((Pos::new(0, 2), Pos::new(1, 3))));
    assert_eq!(seen.clipboard, [("rst line\nsec".to_string(), true)]);
}

#[test]
fn a_click_unmarks_and_a_shift_click_extends() {
    use navkit::events::MouseAction::{Move, Press, Release};
    use navkit::events::MouseButton;
    let shifted_press = Pointer::Mouse(Press, MouseButton::Left, true);
    let (seen, _) = mouse(vec![
        (0, 0, left(Press)),
        (4, 0, left(Move)),
        (4, 0, left(Release)),
        (8, 0, shifted_press),
        (8, 0, left(Release)),
    ]);
    assert_eq!(seen.block, Some((Pos::new(0, 0), Pos::new(0, 8))));
    let (seen, _) = mouse(vec![
        (0, 0, left(Press)),
        (4, 0, left(Move)),
        (4, 0, left(Release)),
        (6, 1, left(Press)),
        (6, 1, left(Release)),
    ]);
    assert_eq!(seen.block, None);
    assert_eq!(seen.cursor, (1, 6));
}

#[test]
fn a_double_click_marks_the_word() {
    let (seen, _) = mouse(vec![(8, 0, Pointer::Double)]);
    assert_eq!(seen.block_text, "line");
    assert_eq!(seen.clipboard, [("line".to_string(), true)]);
}

#[test]
fn a_middle_click_asks_for_the_primary_selection() {
    use navkit::events::{MouseAction, MouseButton};
    let middle = Pointer::Mouse(MouseAction::Press, MouseButton::Middle, false);
    let (_, queries) = mouse(vec![(0, 0, middle)]);
    assert_eq!(queries, [true]);
}

// Beyond Python's: mutations showed these uncaught.

fn numbered_lines() -> String {
    (0..60).map(|number| format!("line {number}\n")).collect()
}

#[test]
fn a_press_focuses_the_editor_and_holds_the_mouse() {
    use navkit::events::MouseAction::Press;
    let unfocus = Action::call(|context| context.tree.set_focused(None));
    let (_, _, probe) = mouse_on(None, vec![unfocus], vec![(2, 0, left(Press))]);
    assert!(probe.is_focused);
    assert!(probe.is_holding);
}

#[test]
fn a_shift_click_back_inside_the_block_keeps_its_start() {
    use navkit::events::MouseAction::{Move, Press, Release};
    use navkit::events::MouseButton;
    let (seen, _) = mouse(vec![
        (0, 0, left(Press)),
        (4, 0, left(Move)),
        (4, 0, left(Release)),
        (2, 0, Pointer::Mouse(Press, MouseButton::Left, true)),
        (6, 0, left(Move)),
        (6, 0, left(Release)),
    ]);
    assert_eq!(seen.block, Some((Pos::new(0, 0), Pos::new(0, 6))));
}

#[test]
fn a_drag_above_the_top_row_scrolls_up_a_line() {
    use navkit::events::MouseAction::{Move, Press};
    let scrolled = Action::call(|context| editor(&context.tree).top.set(5));
    let text = numbered_lines();
    let (seen, _, probe) = mouse_on(
        Some(&text),
        vec![scrolled],
        vec![(0, 0, left(Press)), (0, -1, left(Move))],
    );
    assert_eq!(probe.top, 4);
    assert_eq!(seen.block, Some((Pos::new(4, 0), Pos::new(5, 0))));
}

#[test]
fn a_drag_below_the_bottom_row_scrolls_down_a_line() {
    use navkit::events::MouseAction::{Move, Press};
    let text = numbered_lines();
    let (_, _, probe) = mouse_on(Some(&text), Vec::new(), Vec::new());
    let height = probe.height;
    let (seen, _, probe) = mouse_on(
        Some(&text),
        Vec::new(),
        vec![(0, 0, left(Press)), (0, height, left(Move))],
    );
    assert_eq!(probe.top, 1);
    let last = height as usize;
    assert_eq!(seen.block, Some((Pos::new(0, 0), Pos::new(last, 0))));
}

#[test]
fn a_move_after_the_release_marks_nothing_more() {
    use navkit::events::MouseAction::{Move, Press, Release};
    let (seen, _, probe) = mouse_on(
        None,
        Vec::new(),
        vec![
            (0, 0, left(Press)),
            (4, 0, left(Move)),
            (4, 0, left(Release)),
            (8, 0, left(Move)),
            (8, 0, left(Release)),
        ],
    );
    assert_eq!(seen.block, Some((Pos::new(0, 0), Pos::new(0, 4))));
    assert_eq!(probe.answers, [true, true, true, false, false]);
    assert_eq!(seen.clipboard.len(), 1);
}

#[test]
fn a_double_click_on_a_blank_marks_nothing() {
    let (seen, _) = mouse(vec![(5, 0, Pointer::Double)]);
    assert_eq!(seen.block, None);
    assert!(seen.clipboard.is_empty());
}

#[test]
fn a_double_click_leaves_the_cursor_after_the_word_and_ends_a_drag() {
    use navkit::events::MouseAction::{Move, Press};
    let (seen, _) = mouse(vec![
        (0, 0, left(Press)),
        (8, 0, Pointer::Double),
        (2, 0, left(Move)),
    ]);
    assert_eq!(seen.cursor, (0, 10));
    assert_eq!(seen.block_text, "line");
}

// -- Persistent blocks ------------------------------------------------------------

fn without_persistent_blocks() {
    crate::settings::shared()
        .editor
        .persistent_blocks
        .set(false);
}

fn shifted_rights(times: usize) -> Vec<Action> {
    (0..times).map(|_| shifted_key("right")).collect()
}

#[test]
fn persistent_blocks_stay_through_movement_and_typing() {
    let mut keys = shifted_rights(2);
    keys.push(press("end"));
    keys.extend(typed("x"));
    let seen = marked(keys);
    assert_eq!(seen.block_text, "fi");
    assert!(seen.text.starts_with(b"first linex\r\n"));
}

#[test]
fn without_persistent_blocks_a_movement_unmarks() {
    without_persistent_blocks();
    let seen = marked(vec![shifted_key("right"), press("right")]);
    assert_eq!(seen.block, None);
}

/// "ab" typed, Home, seven Shift+Right over "abfirst", then "X".
fn replacing() -> Vec<Action> {
    let mut keys = typed("ab");
    keys.push(press("home"));
    keys.extend(shifted_rights(7));
    keys.extend(typed("X"));
    keys
}

/// *Persistent blocks* off and *Overwrite blocks* on: DN's `(ebfPbl +
/// ebfObl) = ebfObl`, the one pair under which an edit takes the block.
fn overwriting_blocks() {
    without_persistent_blocks();
    crate::settings::shared().editor.overwrite_blocks.set(true);
}

#[test]
fn without_persistent_blocks_typing_only_unmarks() {
    without_persistent_blocks();
    let mut keys = shifted_rights(5);
    keys.extend(typed("X"));
    let seen = marked(keys);
    assert!(seen.text.starts_with(b"firstX line\r\n"));
    assert_eq!(seen.block, None);
}

#[test]
fn with_overwrite_blocks_typing_replaces_the_block() {
    overwriting_blocks();
    let seen = marked(replacing());
    assert!(seen.text.starts_with(b"X line\r\n"));
    assert_eq!(seen.block, None);
    assert_eq!(seen.cursor, (0, 1));
}

#[test]
fn overwrite_blocks_does_nothing_while_blocks_persist() {
    crate::settings::shared().editor.overwrite_blocks.set(true);
    let mut keys = shifted_rights(5);
    keys.extend(typed("X"));
    let seen = marked(keys);
    assert!(seen.text.starts_with(b"firstX line\r\n"));
    assert_eq!(seen.block_text, "first");
}

#[test]
fn one_undo_takes_the_replacement_back() {
    overwriting_blocks();
    let mut keys = replacing();
    keys.push(chord("backspace", false, false, true));
    // The replacement went as one, leaving the typing before the block alone.
    assert!(marked(keys).text.starts_with(b"abfirst line\r\n"));
}

#[test]
fn with_overwrite_blocks_del_takes_the_block() {
    overwriting_blocks();
    let mut keys = vec![press("right")];
    keys.extend(shifted_rights(4));
    keys.push(press("delete"));
    assert!(marked(keys).text.starts_with(b"f line\r\n"));
}

#[test]
fn backspace_never_takes_the_block_and_unmarks_without_persistence() {
    overwriting_blocks();
    let mut keys = vec![press("right")];
    keys.extend(shifted_rights(4));
    keys.push(press("backspace"));
    // `BlockOff; MakeBack`: the block goes, one character before the cursor
    // with it.
    let seen = marked(keys);
    assert!(seen.text.starts_with(b"firs line\r\n"));
    assert_eq!(seen.block, None);
}

#[test]
fn without_overwrite_blocks_del_unmarks_and_deletes_a_character() {
    without_persistent_blocks();
    let mut keys = shifted_rights(2);
    keys.push(press("delete"));
    let seen = marked(keys);
    assert!(seen.text.starts_with(b"fist line\r\n"));
    assert_eq!(seen.block, None);
}

#[test]
fn with_overwrite_blocks_a_paste_replaces_the_block() {
    overwriting_blocks();
    let paste = Action::from(Event::Paste(PasteEvent {
        text: "new".to_string(),
    }));
    let seen = marked(vec![shifted_key("end"), paste]);
    assert!(seen.text.starts_with(b"new\r\nsecond"), "{:?}", seen.text);
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn enter_and_tab_never_take_the_block() {
    overwriting_blocks();
    let mut keys = shifted_rights(5);
    keys.push(press("enter"));
    // `BlockOff`, then the line split at the cursor (autoindent drops the
    // blank the moved part began with).
    let seen = marked(keys);
    assert!(
        seen.text.starts_with(b"first\r\nline\r\n"),
        "{:?}",
        seen.text
    );
    assert_eq!(seen.block, None);
    overwriting_blocks();
    let mut keys = shifted_rights(5);
    keys.push(press("tab"));
    // Blanks to the next stop, the block left as it was.
    let seen = marked(keys);
    assert!(seen.text.starts_with(b"first    line\r\n"));
    assert_eq!(seen.block_text, "first");
}

#[test]
fn with_overwrite_blocks_and_no_block_typing_is_one_run() {
    overwriting_blocks();
    let mut keys = typed("ab");
    keys.push(chord("backspace", false, false, true));
    // Nothing to take, so nothing ends the typing run: one undo takes both.
    assert!(marked(keys).text.starts_with(b"first line\r\n"));
}

#[test]
fn with_overwrite_blocks_and_no_block_del_deletes_a_character() {
    overwriting_blocks();
    assert!(
        marked(vec![press("delete")])
            .text
            .starts_with(b"irst line\r\n")
    );
}

#[test]
fn a_replacement_is_not_part_of_the_typing_before() {
    // A double click marks without ending the typing run, as a key would.
    overwriting_blocks();
    let before = typed("ab");
    let (seen, _, _) = mouse_then(None, before, vec![(9, 0, Pointer::Double)], {
        let mut after = typed("X");
        after.push(chord("backspace", false, false, true));
        after
    });
    assert!(
        seen.text.starts_with(b"abfirst line\r\n"),
        "{:?}",
        seen.text
    );
}

// -- column blocks ----------------------------------------------------------------

/// `text` in an editor with column blocks in force, then `keys`.
fn columns_editor(text: &[u8], keys: Vec<Action>) -> Marked {
    crate::settings::shared().editor.vertical_blocks.set(true);
    marked_with(Some(text), keys)
}

fn shifted_times(name: &str, times: usize) -> Vec<Action> {
    (0..times).map(|_| shifted_key(name)).collect()
}

/// Two Right, three Shift+Right, two Shift+Down.
fn over_three_lines() -> Vec<Action> {
    let mut keys = rights(2);
    keys.extend(shifted_times("right", 3));
    keys.extend(shifted_times("down", 2));
    keys
}

#[test]
fn shift_movement_marks_a_rectangle_across_short_lines() {
    let seen = columns_editor(b"abcdef\nab\nabcdef\n", over_three_lines());
    assert_eq!(seen.rectangle, Some((0, 2, 2, 5)));
    assert_eq!(seen.block, None);
    assert_eq!(seen.block_text, "cde\n\ncde");
}

#[test]
fn cutting_a_rectangle_takes_each_lines_columns_and_undo_restores() {
    let mut keys = over_three_lines();
    keys.push(shifted_key("delete"));
    let seen = columns_editor(b"abcdef\nab\nabcdef\n", keys);
    assert_eq!(seen.text, b"abf\nab\nabf\n");
    assert_eq!((seen.rectangle, seen.cursor), (None, (0, 2)));
    assert_eq!(seen.clipboard, [("cde\n\ncde".to_string(), false)]);
}

#[test]
fn a_copied_rectangle_pastes_back_as_one() {
    crate::settings::shared().system.system_clipboard.set(false);
    let mut keys = shifted_times("right", 2);
    keys.extend([
        shifted_key("down"),
        chord("insert", false, true, false),
        press("up"),
        press("end"),
        shifted_key("insert"),
        pause(),
    ]);
    let seen = columns_editor(b"abcd\nefgh\n", keys);
    assert_eq!(seen.text, b"abcdab\nefghef\n");
}

#[test]
fn a_rectangle_pasted_past_short_lines_and_the_end_pads_and_adds() {
    crate::settings::shared().system.system_clipboard.set(false);
    let mut keys = shifted_times("right", 2);
    keys.extend([
        shifted_key("down"),
        chord("insert", false, true, false),
        press("down"),
    ]);
    keys.extend(rights(4));
    keys.extend([shifted_key("insert"), pause()]);
    let seen = columns_editor(b"abcd\nefgh", keys);
    assert_eq!(seen.text, b"abcd\nefgh  ab\n      ef");
}

#[test]
fn a_tab_belongs_to_the_column_it_starts_in() {
    // Columns 2 to 9: on "a\tbc" the tab starts at 1, outside; "b" at 8 is
    // in, "c" at 9 is not.
    let mut keys = rights(2);
    keys.extend(shifted_times("right", 7));
    keys.extend([shifted_key("down"), shifted_key("delete")]);
    let seen = columns_editor(b"abcdefghij\na\tbc\n", keys);
    assert_eq!(seen.clipboard, [("cdefghi\nb".to_string(), false)]);
    assert_eq!(seen.text, b"abj\na\tc\n");
}

#[test]
fn the_rectangle_moves_down_with_a_line_break_above_it() {
    let mut keys = vec![press("down")];
    keys.extend(shifted_times("right", 2));
    keys.extend([press("up"), press("home"), press("enter")]);
    let seen = columns_editor(b"top\nabcd\nefgh\n", keys);
    assert_eq!(seen.rectangle, Some((2, 0, 2, 2)));
    assert_eq!(seen.block_text, "ab");
}

#[test]
fn ctrl_b_v_switches_column_blocks_keeping_the_block_and_is_ticked() {
    let (_directory, root) = files();
    std::fs::write(root.join("text.txt"), b"abcdef\nghijkl\n").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<_>>>| {
        record(seen, |context| {
            let window = editor_window(&context.tree).unwrap();
            let id = context.tree.get::<EditWindow>(window).unwrap().editor;
            let editor = editor(&context.tree);
            let command = crate::widgets::editor::commands::SwitchBlock;
            (
                editor.vertical_blocks.get_untracked(),
                context.tree.command_checked_from(&command, Some(id)),
                editor.block.get_untracked(),
                navkit::reactive::untracked(|| editor.rectangle()),
            )
        })
    };
    let mut actions = edit_text();
    actions.push(press("right"));
    actions.extend(shifted_times("right", 2));
    actions.push(shifted_key("down"));
    actions.push(ctrl("b"));
    actions.extend(typed("v"));
    actions.push(look(&seen));
    actions.extend([ctrl("b"), ctrl("v"), look(&seen)]);
    run_app(&mut app, actions).unwrap();
    // The stream (0,1)-(1,3) is the rectangle with those corners, and back.
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (true, Some(true), None, Some((0, 1, 1, 3))),
            (
                false,
                Some(false),
                Some((Pos::new(0, 1), Pos::new(1, 3))),
                None
            ),
        ]
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn a_rectangle_no_column_wide_marks_nothing() {
    let seen = columns_editor(b"abcd\nefgh\n", vec![shifted_key("down")]);
    assert_eq!(seen.rectangle, None);
}

#[test]
fn a_rectangle_keeps_a_short_lines_padding_when_pasted_before_text() {
    // Columns 2 to 5 of "ab" are all padding: pasted at column 0 of "zw",
    // they push it along.
    crate::settings::shared().system.system_clipboard.set(false);
    let mut keys = over_three_lines();
    keys.extend([
        chord("insert", false, true, false),
        press("up"),
        press("up"),
        press("home"),
        shifted_key("insert"),
        pause(),
    ]);
    let seen = columns_editor(b"abcdef\nab\nabcdef\n", keys);
    assert_eq!(seen.text, b"cdeabcdef\n   ab\ncdeabcdef\n");
}

#[test]
fn padding_with_nothing_after_it_is_left_off() {
    // "ef" is short of columns 2 to 4: pasted at the end of "abcd", its
    // piece is padding alone and goes nowhere, exactly at the end or past it.
    crate::settings::shared().system.system_clipboard.set(false);
    let mut keys = rights(2);
    keys.extend(shifted_times("right", 2));
    keys.extend([
        shifted_key("down"),
        chord("insert", false, true, false),
        press("up"),
        press("end"),
        shifted_key("insert"),
        pause(),
    ]);
    let seen = columns_editor(b"abcd\nef\n", keys);
    assert_eq!(seen.text, b"abcdcd\nef\n");
    assert_eq!(seen.cursor, (0, 4));
}

#[test]
fn a_tab_straddling_the_left_edge_is_never_cut() {
    // Columns 2 to 8: on "a\tbc" the tab starts at 1 and "b" at 8, so
    // nothing of it is in.
    let mut keys = rights(2);
    keys.extend(shifted_times("right", 6));
    keys.extend([shifted_key("down"), shifted_key("delete")]);
    let seen = columns_editor(b"abcdefghij\na\tbc\n", keys);
    assert_eq!(seen.text, b"abij\na\tbc\n");
}

#[test]
fn only_the_rectangles_lines_are_painted() {
    use navkit::Surface as _;
    let (_directory, root) = files();
    crate::settings::shared().editor.vertical_blocks.set(true);
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend(shifted_times("right", 2));
    run_app(&mut app, actions).unwrap();
    let buffer = desktop(&mut app);
    let tree = &app.context.tree;
    let window = editor_window(tree).unwrap();
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    let selected = tree.geometry(editor).part_style("selected", &[], &[]);
    let count = (0..buffer.height)
        .flat_map(|y| (0..buffer.width).map(move |x| (x, y)))
        .filter(|&(x, y)| buffer.get(x, y).style == selected)
        .count();
    assert_eq!(count, 2);
}

#[test]
fn without_persistent_blocks_a_movement_unmarks_a_rectangle() {
    without_persistent_blocks();
    let seen = columns_editor(
        b"abcd\nefgh\n",
        vec![shifted_key("right"), shifted_key("down"), press("right")],
    );
    assert_eq!(seen.rectangle, None);
}

#[test]
fn a_click_unmarks_a_rectangle() {
    use navkit::events::MouseAction::{Press, Release};
    crate::settings::shared().editor.vertical_blocks.set(true);
    let (seen, _, _) = mouse_on(
        None,
        shifted_times("right", 2),
        vec![(3, 1, left(Press)), (3, 1, left(Release))],
    );
    assert_eq!(seen.rectangle, None);
}

#[test]
fn a_double_click_marks_the_word_as_a_rectangle_and_copies_it() {
    crate::settings::shared().editor.vertical_blocks.set(true);
    let (seen, _) = mouse(vec![(8, 0, Pointer::Double)]);
    assert_eq!((seen.rectangle, seen.block), (Some((0, 6, 0, 10)), None));
    assert_eq!(seen.clipboard, [("line".to_string(), true)]);
}

// -- Ctrl+K and Ctrl+Q ------------------------------------------------------------

fn ctrl(letter: &str) -> Action {
    with(letter, true, false)
}

/// Ctrl+K then each of `keys`, typed as plain letters.
fn ctrl_k(keys: &str) -> Vec<Action> {
    let mut actions = vec![ctrl("k")];
    actions.extend(typed(keys));
    actions
}

/// `text` in an editor, then `keys`.
fn text_editor(text: &[u8], keys: Vec<Action>) -> Marked {
    marked_with(Some(text), keys)
}

/// `actions` one after another.
fn then(groups: Vec<Vec<Action>>) -> Vec<Action> {
    groups.into_iter().flatten().collect()
}

#[test]
fn ctrl_k_b_and_k_mark_with_the_letter_plain_or_with_ctrl() {
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            vec![press("right")],
            ctrl_k("b"),
            rights(3),
            vec![ctrl("k"), ctrl("k")],
        ]),
    );
    assert_eq!(seen.block_text, "bcd");
    // The end first, then the start.
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            rights(4),
            ctrl_k("k"),
            vec![press("home")],
            ctrl_k("b"),
        ]),
    );
    assert_eq!(seen.block_text, "abcd");
}

#[test]
fn a_chords_second_key_never_types() {
    let seen = text_editor(b"abc\n", then(vec![ctrl_k("z"), typed("x")]));
    assert_eq!(seen.text, b"xabc\n");
}

#[test]
fn the_info_line_shows_a_chord_waiting() {
    let (_directory, root) = files();
    std::fs::write(root.join("text.txt"), b"abc\n").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(ctrl("k"));
    actions.push(record(&seen, |context| {
        editor(&context.tree).info_text.get_untracked()
    }));
    actions.extend(typed("h"));
    actions.push(record(&seen, |context| {
        editor(&context.tree).info_text.get_untracked()
    }));
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].ends_with(" ^K"), "{}", seen[0]);
    assert!(!seen[1].ends_with("^K"), "{}", seen[1]);
}

#[test]
fn ctrl_k_t_and_l_mark_a_word_and_a_line() {
    let seen = text_editor(b"one two\nthree\n", then(vec![rights(5), ctrl_k("t")]));
    assert_eq!(seen.block_text, "two");
    let seen = text_editor(b"one two\nthree\n", ctrl_k("l"));
    assert_eq!(seen.block_text, "one two\n");
}

#[test]
fn ctrl_k_h_and_alt_h_hide_the_block_and_show_it_again() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<_>>>| {
        record(seen, |context| {
            let editor = editor(&context.tree);
            navkit::reactive::untracked(|| {
                (
                    editor.has_block(),
                    editor.marked(),
                    editor.painted_columns(0),
                )
            })
        })
    };
    text_editor(
        b"abcdef\n",
        then(vec![
            shifted_times("right", 2),
            vec![look(&seen)],
            ctrl_k("h"),
            vec![look(&seen), chord("h", false, false, true), look(&seen)],
        ]),
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (true, true, Some((0, 2))),
            (false, true, None),
            (true, true, Some((0, 2)))
        ]
    );
}

#[test]
fn a_hidden_block_waits_out_the_block_commands_and_follows_edits() {
    use crate::widgets::editor::commands::{Clear, CopyBlock};

    let enabled = Arc::new(Mutex::new(Vec::new()));
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            vec![press("right")],
            shifted_times("right", 2),
            vec![chord("h", false, false, true), press("home")],
            typed("xy"),
            vec![record(&enabled, |context| {
                let tree = &context.tree;
                (
                    tree.command_enabled(&Clear),
                    tree.command_enabled(&CopyBlock),
                )
            })],
        ]),
    );
    assert_eq!(enabled.lock().unwrap()[0], (false, false));
    // Moved with the text typed before it.
    assert_eq!(seen.block, Some((Pos::new(0, 3), Pos::new(0, 5))));
}

#[test]
fn marking_anew_shows_a_hidden_block() {
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            shifted_times("right", 2),
            vec![chord("h", false, false, true), press("end")],
            ctrl_k("k"),
        ]),
    );
    assert_eq!(seen.block_text, "abcdef");
    assert!(seen.shown);
}

/// Two Shift+Right, Down, End: "ab" marked and the cursor at the end of
/// line 1.
fn ab_then_end_of_line_one() -> Vec<Action> {
    let mut keys = shifted_times("right", 2);
    keys.extend([press("down"), press("end")]);
    keys
}

#[test]
fn ctrl_k_c_copies_the_block_to_the_cursor_and_marks_the_copy() {
    let seen = text_editor(
        b"abc\nxyz\n",
        then(vec![ab_then_end_of_line_one(), ctrl_k("c")]),
    );
    assert_eq!(seen.text, b"abc\nxyzab\n");
    assert_eq!(seen.block, Some((Pos::new(1, 3), Pos::new(1, 5))));
}

#[test]
fn ctrl_k_v_moves_the_block_and_one_undo_puts_it_back() {
    let seen = text_editor(
        b"abc\nxyz\n",
        then(vec![ab_then_end_of_line_one(), ctrl_k("v")]),
    );
    assert_eq!(seen.text, b"c\nxyzab\n");
    assert_eq!(seen.block_text, "ab");
    let seen = text_editor(
        b"abc\nxyz\n",
        then(vec![
            ab_then_end_of_line_one(),
            ctrl_k("v"),
            vec![chord("backspace", false, false, true)],
        ]),
    );
    assert_eq!(seen.text, b"abc\nxyz\n");
}

#[test]
fn ctrl_k_v_inside_the_block_does_nothing() {
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            shifted_times("right", 4),
            vec![press("left"), press("left")],
            ctrl_k("v"),
        ]),
    );
    assert_eq!(seen.text, b"abcdef\n");
}

#[test]
fn ctrl_k_y_deletes_the_block() {
    let seen = text_editor(
        b"abcdef\n",
        then(vec![shifted_times("right", 2), ctrl_k("y")]),
    );
    assert_eq!(seen.text, b"cdef\n");
}

#[test]
fn ctrl_k_i_and_u_indent_and_unindent_the_blocks_lines() {
    let seen = text_editor(
        b"a\n b\nc\n",
        then(vec![shifted_times("down", 2), ctrl_k("i")]),
    );
    // The block ends at the start of line 2, which it does not touch.
    assert_eq!(seen.text, b" a\n  b\nc\n");
    assert_eq!(seen.block.unwrap().0, Pos::new(0, 0));
    let seen = text_editor(
        b"\ta\n b\nc\n",
        then(vec![shifted_times("down", 2), ctrl_k("u")]),
    );
    assert_eq!(seen.text, b"       a\nb\nc\n");
}

#[test]
fn ctrl_k_brackets_change_the_case_of_the_block() {
    let seen = text_editor(
        b"hello world\n",
        then(vec![vec![shifted_key("end")], ctrl_k("[")]),
    );
    assert_eq!(seen.text, b"HELLO WORLD\n");
    let seen = text_editor(
        b"HELLO WORLD\n",
        then(vec![vec![shifted_key("end")], ctrl_k("]")]),
    );
    assert_eq!(seen.text, b"hello world\n");
    let seen = text_editor(
        b"hELLO wORLD\n",
        then(vec![vec![shifted_key("end")], ctrl_k("\\")]),
    );
    assert_eq!(seen.text, b"Hello World\n");
    assert_eq!(seen.block_text, "Hello World");
}

#[test]
fn ctrl_q_b_and_k_go_to_the_blocks_ends() {
    let marking = || then(vec![vec![press("right")], shifted_times("right", 3)]);
    let start = then(vec![marking(), vec![ctrl("q")], typed("b")]);
    assert_eq!(text_editor(b"abcdef\n", start).cursor, (0, 1));
    let end = then(vec![marking(), vec![press("home"), ctrl("q"), ctrl("k")]]);
    assert_eq!(text_editor(b"abcdef\n", end).cursor, (0, 4));
}

#[test]
fn ctrl_q_y_deletes_to_the_end_of_the_line() {
    let mut keys = rights(2);
    keys.push(ctrl("q"));
    keys.extend(typed("y"));
    assert_eq!(text_editor(b"abcdef\n", keys).text, b"ab\n");
}

#[test]
fn column_blocks_take_the_k_commands_too() {
    crate::settings::shared().editor.vertical_blocks.set(true);
    let seen = text_editor(
        b"abcd\nefgh\n",
        then(vec![
            vec![press("right")],
            ctrl_k("b"),
            vec![press("down"), press("right"), press("right")],
            ctrl_k("k"),
            ctrl_k("["),
        ]),
    );
    assert_eq!(seen.rectangle, Some((0, 1, 1, 3)));
    assert_eq!(seen.text, b"aBCd\neFGh\n");
    let seen = text_editor(
        b"abcd\nefgh\n",
        then(vec![
            vec![
                press("right"),
                shifted_key("right"),
                shifted_key("down"),
                press("end"),
            ],
            ctrl_k("v"),
        ]),
    );
    // "b"/"f" out of columns 1-2, in again at the end of line 1: its column
    // 4, less the one column the block took out of it.  The text has no
    // line 2, so one is added.
    assert_eq!(seen.text, b"acd\neghb\n   f");
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn an_edit_drops_a_half_made_mark() {
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            vec![press("right")],
            ctrl_k("b"),
            typed("x"),
            rights(2),
            ctrl_k("k"),
        ]),
    );
    assert_eq!(seen.block, None);
}

#[test]
fn unmarking_drops_a_half_made_mark() {
    // ^K H only hides now; a movement without *Persistent blocks* unmarks.
    without_persistent_blocks();
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            vec![press("right")],
            ctrl_k("b"),
            rights(2),
            ctrl_k("k"),
        ]),
    );
    assert_eq!(seen.block, None);
}

#[test]
fn a_second_start_replaces_the_first() {
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            vec![press("right")],
            ctrl_k("b"),
            rights(2),
            ctrl_k("b"),
            vec![press("right")],
            ctrl_k("k"),
        ]),
    );
    assert_eq!(seen.block_text, "d");
}

#[test]
fn ends_the_wrong_way_round_mark_nothing() {
    // The end before the start, on one line.
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            vec![press("right")],
            ctrl_k("k"),
            rights(2),
            ctrl_k("b"),
        ]),
    );
    assert_eq!(seen.block, None);
    // A column block's start below its end, and one right of it.
    let seen = columns_editor(
        b"abcd\nefgh\n",
        then(vec![
            rights(3),
            ctrl_k("k"),
            vec![press("down"), press("home")],
            ctrl_k("b"),
        ]),
    );
    assert_eq!(seen.rectangle, None);
    let seen = columns_editor(
        b"abcd\nefgh\n",
        then(vec![
            rights(3),
            ctrl_k("b"),
            vec![press("down"), press("left"), press("left")],
            ctrl_k("k"),
        ]),
    );
    assert_eq!(seen.rectangle, None);
}

#[test]
fn ctrl_k_l_marks_nothing_on_an_empty_last_line_or_an_empty_rectangle() {
    let seen = text_editor(b"abc\n", then(vec![vec![press("down")], ctrl_k("l")]));
    assert_eq!(seen.block, None);
    let seen = text_editor(b"abc", ctrl_k("l"));
    assert_eq!(seen.block_text, "abc");
    let seen = columns_editor(b"\nabc\n", ctrl_k("l"));
    assert_eq!(seen.rectangle, None);
}

#[test]
fn ctrl_k_c_marks_a_copied_rectangle() {
    let seen = columns_editor(
        b"abcd\nefgh\n",
        then(vec![
            shifted_times("right", 2),
            vec![shifted_key("down"), press("end")],
            ctrl_k("c"),
        ]),
    );
    // At the end of line 1, the cursor's after Shift+Down; the empty last
    // line padded out to the column.
    assert_eq!(seen.text, b"abcd\nefghab\n    ef");
    assert_eq!(seen.rectangle, Some((1, 4, 2, 6)));
}

#[test]
fn ctrl_k_v_inside_the_block_leaves_the_cursor_too() {
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            shifted_times("right", 4),
            vec![press("left"), press("left")],
            ctrl_k("v"),
        ]),
    );
    assert_eq!(seen.cursor, (0, 2));
    let seen = columns_editor(
        b"abcd\nefgh\n",
        then(vec![
            shifted_times("right", 3),
            vec![shifted_key("down"), press("left")],
            ctrl_k("v"),
        ]),
    );
    assert_eq!(
        (seen.text.as_slice(), seen.cursor),
        (&b"abcd\nefgh\n"[..], (1, 2))
    );
}

#[test]
fn ctrl_k_v_later_on_the_blocks_own_line_lands_where_the_cursor_was() {
    let seen = text_editor(
        b"abcdef\n",
        then(vec![
            shifted_times("right", 2),
            vec![press("end")],
            ctrl_k("v"),
        ]),
    );
    assert_eq!(seen.text, b"cdefab\n");
    assert_eq!((seen.block_text.as_str(), seen.cursor), ("ab", (0, 4)));
}

#[test]
fn ctrl_k_i_leaves_an_empty_line_alone() {
    let seen = text_editor(
        b"a\n\nb\n",
        then(vec![shifted_times("down", 3), ctrl_k("i")]),
    );
    assert_eq!(seen.text, b" a\n\n b\n");
}

#[test]
fn a_disabled_chord_does_nothing_at_all() {
    // ^Q K with no block would still have ended the typing run.
    let seen = text_editor(
        b"\n",
        then(vec![
            typed("a"),
            vec![ctrl("q"), ctrl("k")],
            typed("b"),
            vec![chord("backspace", false, false, true)],
        ]),
    );
    assert_eq!(seen.text, b"\n");
}

#[test]
fn ctrl_k_t_on_no_word_unmarks() {
    let seen = text_editor(
        b"one two\n",
        then(vec![
            shifted_times("right", 2),
            vec![press("right")],
            ctrl_k("t"),
        ]),
    );
    assert_eq!(seen.block, None);
}

// -- ^Q D and ^Q T ----------------------------------------------------------------

/// The clock ^Q D and ^Q T read, pinned: Python's monkeypatched `_now`.
fn pinned_clock(hour: u32, minute: u32, second: u32) {
    use navml::datetime::{Date, TimeOfDay, set_clock};
    set_clock(Some((
        Date::new(2026, 10, 4).unwrap(),
        TimeOfDay::new(hour, minute, second).unwrap(),
    )));
}

#[test]
fn ctrl_q_d_and_t_insert_the_date_and_the_time() {
    pinned_clock(9, 5, 7);
    let seen = text_editor(
        b"ab\n",
        then(vec![
            vec![press("right"), ctrl("q")],
            typed("d"),
            typed(" "),
            vec![ctrl("q"), ctrl("t")],
        ]),
    );
    assert_eq!(seen.text, b"a04-10-2026 09:05:07b\n");
    assert_eq!(seen.cursor.1, 20);
}

#[test]
fn the_date_is_inserted_even_in_overwrite() {
    pinned_clock(0, 0, 0);
    let seen = text_editor(
        b"ab\n",
        then(vec![vec![press("insert"), ctrl("q")], typed("d")]),
    );
    assert_eq!(seen.text, b"04-10-2026ab\n");
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn the_date_never_takes_the_block() {
    pinned_clock(0, 0, 0);
    overwriting_blocks();
    let seen = text_editor(
        b"abcd\n",
        then(vec![shifted_times("right", 2), vec![ctrl("q")], typed("d")]),
    );
    assert_eq!(seen.text, b"ab04-10-2026cd\n");
}

#[test]
fn one_undo_takes_the_date_alone_back() {
    pinned_clock(0, 0, 0);
    let seen = text_editor(
        b"\n",
        then(vec![
            typed("x"),
            vec![ctrl("q")],
            typed("d"),
            vec![chord("backspace", false, false, true)],
        ]),
    );
    assert_eq!(seen.text, b"x\n");
}

// -- ^K R and ^K W, through DN's file dialog ------------------------------------------------

/// Type `name` in the file dialog's name line, and OK.
/// The file dialog ^K R or ^K W opens: `name` typed and Enter.
///
/// Waits for the dialog, and afterwards for the read or write on its thread
/// -- or a question it puts up -- where fixed pauses lost the race on a slow
/// runner.
fn named(name: &str) -> Vec<Action> {
    let mut actions = vec![file_dialog_up()];
    actions.extend(typed(name));
    actions.extend([press("enter"), pause(), settled(), pause()]);
    actions
}

/// The Editor setup's *Line divisor*.
fn divisor(name: &str) {
    crate::settings::shared()
        .editor
        .line_divisor
        .set(name.to_string());
}

/// The top modal's prompt, if it is a `Dialog`.
fn modal_prompt(seen: &Arc<Mutex<Vec<Option<String>>>>) -> Action {
    record(seen, |context| {
        let tree = &context.tree;
        tree.modal()
            .and_then(|modal| tree.find::<Dialog>(modal))
            .map(|dialog| dialog.prompt.get_untracked())
    })
}

#[test]
fn ctrl_k_w_writes_the_block_with_the_line_divisor() {
    divisor("crlf");
    let (_directory, root) = files();
    marked_in(
        &root,
        Some(b"one\ntwo\nthree\n"),
        then(vec![
            shifted_times("down", 2),
            ctrl_k("w"),
            named("part.txt"),
        ]),
    );
    // DN's BlockWrite: the Editor setup's divisor, none after the last line.
    assert_eq!(
        std::fs::read(root.join("part.txt")).unwrap(),
        b"one\r\ntwo\r\n"
    );
}

#[test]
fn ctrl_k_w_asks_overwrite_append_or_cancel() {
    divisor("lf");
    let (_directory, root) = files();
    std::fs::write(root.join("part.txt"), b"old").unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    marked_in(
        &root,
        Some(b"new\n"),
        then(vec![
            vec![shifted_key("end")],
            ctrl_k("w"),
            named("part.txt"),
            vec![
                record(&asked, |context| {
                    let tree = &context.tree;
                    let dialog = tree.modal().and_then(|modal| tree.find::<Dialog>(modal))?;
                    let no = tree.get::<Button>(dialog.no)?.text.get_untracked();
                    Some((dialog.prompt.get_untracked(), no))
                }),
                alt_letter('p'),
                pause(),
                pause(),
            ],
        ]),
    );
    let (prompt, no) = asked.lock().unwrap()[0].clone().expect("a question");
    assert!(prompt.contains("already exists"), "{prompt}");
    assert_eq!(no, "A~p~pend");
    assert_eq!(std::fs::read(root.join("part.txt")).unwrap(), b"oldnew");
}

#[test]
fn ctrl_k_w_overwrites_on_yes_and_keeps_a_read_only_file_read_only() {
    let (_directory, root) = files();
    let target = root.join("part.txt");
    std::fs::write(&target, b"old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).unwrap();
    marked_in(
        &root,
        Some(b"new\n"),
        then(vec![
            vec![shifted_key("end")],
            ctrl_k("w"),
            named("part.txt"),
            vec![alt_letter('y'), pause(), pause()],
            // "Modify it anyway?" -- OK.
            vec![press("enter"), pause(), pause()],
        ]),
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o444
    );
}

#[test]
fn ctrl_k_w_waits_for_a_block() {
    use crate::widgets::editor::commands::BlockWrite;

    let seen = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"abc\n",
        vec![record(&seen, |context| {
            context.tree.command_enabled(&BlockWrite)
        })],
    );
    assert!(!seen.lock().unwrap()[0]);
}

#[test]
fn ctrl_k_w_writes_a_column_block_line_by_line() {
    divisor("lf");
    crate::settings::shared().editor.vertical_blocks.set(true);
    let (_directory, root) = files();
    marked_in(
        &root,
        Some(b"abcd\nefgh\n"),
        then(vec![
            vec![press("right")],
            shifted_times("right", 2),
            vec![shifted_key("down")],
            ctrl_k("w"),
            named("cols.txt"),
        ]),
    );
    assert_eq!(std::fs::read(root.join("cols.txt")).unwrap(), b"bc\nfg");
}

#[test]
fn ctrl_k_r_reads_a_file_in_marks_it_and_ends_column_blocks() {
    crate::settings::shared().editor.vertical_blocks.set(true);
    let (_directory, root) = files();
    std::fs::write(root.join("piece.txt"), b"X\nY").unwrap();
    let vertical = Arc::new(Mutex::new(Vec::new()));
    let seen = marked_in(
        &root,
        Some(b"ab\r\n"),
        then(vec![
            vec![press("right")],
            ctrl_k("r"),
            named("piece.txt"),
            vec![record(&vertical, |context| {
                editor(&context.tree).vertical_blocks.get_untracked()
            })],
        ]),
    );
    assert_eq!(seen.text, b"aX\r\nYb\r\n");
    assert!(!vertical.lock().unwrap()[0]);
    assert_eq!(seen.block_text, "X\nY");
    assert_eq!(seen.cursor, (0, 1));
}

#[test]
fn ctrl_k_r_says_a_name_in_no_directory_is_invalid() {
    let (_directory, root) = files();
    let said = Arc::new(Mutex::new(Vec::new()));
    let seen = marked_in(
        &root,
        Some(b"ab\n"),
        then(vec![
            ctrl_k("r"),
            named("nowhere/x.txt"),
            vec![modal_prompt(&said)],
        ]),
    );
    assert_eq!(
        *said.lock().unwrap(),
        [Some("Invalid file name.".to_string())]
    );
    assert_eq!(seen.text, b"ab\n");
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn the_file_dialog_lists_the_active_panel_and_keeps_the_full_path() {
    let (_directory, root) = files();
    let seen = Arc::new(Mutex::new(Vec::new()));
    // The active panel moved into `dir` under the editor: the dialog lists
    // there, not the edited file's directory.
    let inner = root.join("dir");
    marked_in(
        &root,
        Some(b"ab\n"),
        then(vec![
            vec![Action::call(move |context| {
                let tree = &context.tree;
                let manager = tree.get::<Manager>(shell_in(tree).manager).unwrap();
                tree.get::<Panel>(manager.left).unwrap().path.set(inner);
            })],
            vec![shifted_key("end")],
            ctrl_k("w"),
            vec![
                pause(),
                pause(),
                record(&seen, |context| {
                    let tree = &context.tree;
                    let dialog = tree
                        .modal()
                        .and_then(|modal| tree.get::<FileDialog>(modal))?;
                    Some((
                        dialog.directory.clone(),
                        dialog.markup.base.modal().title.get_untracked(),
                        dialog.hidden,
                    ))
                }),
            ],
            named("part.txt"),
        ]),
    );
    let (directory, title, hidden) = seen.lock().unwrap()[0].clone().expect("the file dialog");
    assert_eq!(directory, root.join("dir"));
    assert_eq!(title, "Copy block to");
    assert!(hidden);
    let history = navml::history::shared();
    assert_eq!(
        history.borrow().entries(BLOCK_FILE_HISTORY),
        [root.join("dir").join("part.txt").display().to_string()]
    );
}

#[test]
fn ctrl_k_w_writes_a_short_line_unpadded() {
    divisor("lf");
    crate::settings::shared().editor.vertical_blocks.set(true);
    let (_directory, root) = files();
    marked_in(
        &root,
        Some(b"abcd\nef\n"),
        then(vec![
            vec![press("right")],
            shifted_times("right", 2),
            vec![shifted_key("down")],
            ctrl_k("w"),
            named("cols.txt"),
        ]),
    );
    assert_eq!(std::fs::read(root.join("cols.txt")).unwrap(), b"bc\nf");
}

#[test]
fn ctrl_k_w_re_reads_the_panel_showing_the_directory() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend(then(vec![
        vec![shifted_key("end")],
        ctrl_k("w"),
        named("part.txt"),
        vec![pause()],
    ]));
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    let tree = &app.context.tree;
    let manager = tree.get::<Manager>(shell_in(tree).manager).unwrap();
    let names: Vec<String> = tree
        .get::<Panel>(manager.left)
        .unwrap()
        .entries()
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    assert!(names.contains(&"part.txt".to_string()), "{names:?}");
}

#[test]
fn escape_on_the_overwrite_question_keeps_the_file() {
    let (_directory, root) = files();
    std::fs::write(root.join("part.txt"), b"old").unwrap();
    marked_in(
        &root,
        Some(b"new\n"),
        then(vec![
            vec![shifted_key("end")],
            ctrl_k("w"),
            named("part.txt"),
            vec![press("escape"), pause(), pause()],
        ]),
    );
    assert_eq!(std::fs::read(root.join("part.txt")).unwrap(), b"old");
}

#[test]
fn cancel_on_the_read_only_question_keeps_the_file() {
    let (_directory, root) = files();
    let target = root.join("part.txt");
    std::fs::write(&target, b"old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).unwrap();
    marked_in(
        &root,
        Some(b"new\n"),
        then(vec![
            vec![shifted_key("end")],
            ctrl_k("w"),
            named("part.txt"),
            vec![alt_letter('y'), pause(), pause()],
            vec![press("escape"), pause(), pause()],
        ]),
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
}

#[test]
fn ctrl_k_r_expands_the_home_directory() {
    let (_directory, root) = files();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let said = Arc::new(Mutex::new(Vec::new()));
    marked_in(
        &root,
        Some(b"ab\n"),
        then(vec![
            ctrl_k("r"),
            named("~/navigator-never-there.txt"),
            vec![modal_prompt(&said)],
        ]),
    );
    let said = said.lock().unwrap()[0].clone().expect("an error");
    let wanted = format!(
        "Cannot read {}",
        home.join("navigator-never-there.txt").display()
    );
    assert!(said.starts_with(&wanted), "{said}");
}

#[test]
fn ctrl_k_r_marks_nothing_for_an_empty_file() {
    let (_directory, root) = files();
    std::fs::write(root.join("empty.txt"), b"").unwrap();
    let seen = marked_in(
        &root,
        Some(b"ab\n"),
        then(vec![ctrl_k("r"), named("empty.txt")]),
    );
    assert_eq!((seen.text, seen.block), (b"ab\n".to_vec(), None));
}

#[test]
fn ctrl_k_r_never_takes_the_block() {
    overwriting_blocks();
    let (_directory, root) = files();
    std::fs::write(root.join("piece.txt"), b"XY").unwrap();
    let seen = marked_in(
        &root,
        Some(b"abcd\n"),
        then(vec![
            shifted_times("right", 2),
            ctrl_k("r"),
            named("piece.txt"),
        ]),
    );
    assert_eq!(seen.text, b"abXYcd\n");
    assert_eq!(seen.block_text, "XY");
}

#[test]
fn ctrl_k_r_unmarks_a_rectangle() {
    crate::settings::shared().editor.vertical_blocks.set(true);
    let (_directory, root) = files();
    std::fs::write(root.join("piece.txt"), b"XY").unwrap();
    let seen = marked_in(
        &root,
        Some(b"abcd\nefgh\n"),
        then(vec![
            shifted_times("right", 2),
            vec![shifted_key("down")],
            vec![press("end")],
            ctrl_k("r"),
            named("piece.txt"),
        ]),
    );
    assert_eq!(seen.rectangle, None);
    assert_eq!(seen.block_text, "XY");
}

// -- ^K1-9 and ^Q1-9: markers --------------------------------------------------------------------

/// `count` numbered lines.
fn numbered(count: usize) -> Vec<u8> {
    (0..count)
        .flat_map(|n| format!("line {n:03}\n").into_bytes())
        .collect()
}

/// Ctrl+Q then `key`, typed as a plain key.
fn ctrl_q(key: &str) -> Vec<Action> {
    let mut actions = vec![ctrl("q")];
    actions.extend(typed(key));
    actions
}

#[test]
fn ctrl_k_digit_places_a_marker_and_ctrl_q_digit_returns_to_it() {
    let seen = text_editor(
        &numbered(10),
        then(vec![
            vec![press("down"), press("down"), press("right")],
            ctrl_k("3"),
            vec![ctrl("pagedown")],
            ctrl_q("3"),
        ]),
    );
    assert_eq!(seen.cursor, (2, 1));
}

#[test]
fn going_to_a_marker_centres_it() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut keys: Vec<Action> = (0..4).map(|_| press("pagedown")).collect();
    keys.extend(ctrl_k("1"));
    keys.push(ctrl("pageup"));
    keys.extend(ctrl_q("1"));
    keys.push(record(&seen, |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let id = tree.get::<EditWindow>(window).unwrap().editor;
        let height = tree.frame(id).height as usize;
        let editor = editor(tree);
        (
            editor.top.get_untracked(),
            editor.line.get_untracked(),
            height,
        )
    }));
    text_editor(&numbered(200), keys);
    let (top, line, height) = seen.lock().unwrap()[0];
    assert_eq!(top, line.saturating_sub(height / 2));
    assert!(top > 0);
}

#[test]
fn an_unset_marker_goes_nowhere() {
    let seen = text_editor(&numbered(10), then(vec![vec![press("down")], ctrl_q("7")]));
    assert_eq!(seen.cursor, (1, 0));
}

#[test]
fn a_markers_digit_never_types() {
    let seen = text_editor(b"abc\n", then(vec![ctrl_k("5"), ctrl_q("5")]));
    assert_eq!(seen.text, b"abc\n");
}

#[test]
fn markers_come_back_with_the_edit_history() {
    let (_directory, root) = files();
    std::fs::write(root.join("text.txt"), numbered(10)).unwrap();
    // The markers come back regardless.
    crate::settings::shared()
        .interface
        .store_editor_position
        .set(false);
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend((0..4).map(|_| press("down")));
    actions.extend(ctrl_k("9"));
    actions.extend([press("escape"), pause()]);
    actions.extend([
        press("f4"),
        Action::until(|context| editor_window(&context.tree).is_some()),
        pause(),
    ]);
    actions.extend(ctrl_q("9"));
    actions.push(record(&seen, |context| {
        let editor = editor(&context.tree);
        (editor.line.get_untracked(), editor.col.get_untracked())
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], (4, 0));
    let record = EditRecord::find(&root.join("text.txt")).unwrap().unwrap();
    assert_eq!(record.marks, ",,,,,,,,4:0");
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn going_to_a_marker_centres_it_sideways_too() {
    let mut text = vec![b'x'; 200];
    text.push(b'\n');
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut keys: Vec<Action> = (0..150).map(|_| press("right")).collect();
    keys.extend(ctrl_k("2"));
    keys.push(press("home"));
    keys.extend(ctrl_q("2"));
    keys.push(record(&seen, |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let id = tree.get::<EditWindow>(window).unwrap().editor;
        let width = tree.frame(id).width as usize;
        (editor(tree).left.get_untracked(), width)
    }));
    text_editor(&text, keys);
    let (left, width) = seen.lock().unwrap()[0];
    assert_eq!(left, 150 - width / 2);
}

#[test]
fn going_to_a_marker_ends_the_typing_run() {
    // Typed "ab" from the marker, back to it, "c": one undo takes "c" alone.
    let seen = text_editor(
        b"\n",
        then(vec![
            ctrl_k("1"),
            typed("ab"),
            ctrl_q("1"),
            typed("c"),
            vec![chord("backspace", false, false, true)],
        ]),
    );
    assert_eq!(seen.text, b"ab\n");
}

#[test]
fn without_persistent_blocks_going_to_a_marker_unmarks() {
    without_persistent_blocks();
    let seen = text_editor(
        b"abcdef\n",
        then(vec![ctrl_k("1"), shifted_times("right", 2), ctrl_q("1")]),
    );
    assert_eq!(seen.block, None);
}

#[test]
fn a_marker_with_a_sign_is_unreadable() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"abc\n",
        vec![record(&seen, |context| {
            let editor = editor(&context.tree);
            editor.restore_markers("+1:2,3:4,x:1,5,6:7:8");
            editor.markers_text()
        })],
    );
    assert_eq!(seen.lock().unwrap()[0], ",3:4,,,,,,,");
}

// -- ^K S / Alt+T: sort block ----------------------------------------------------------------------

/// Keys marking a column block from (0, `left`), `width` wide, `down` lines
/// further.
fn column_marked(left: usize, width: usize, down: usize) -> Vec<Action> {
    then(vec![
        rights(left),
        shifted_times("right", width),
        shifted_times("down", down),
    ])
}

fn alt(name: &str) -> Action {
    chord(name, false, false, true)
}

#[test]
fn sort_orders_the_lines_by_the_blocks_columns() {
    let seen = columns_editor(
        b"x 3 c\ny 1 a\nz 2 b\nkeep\n",
        then(vec![column_marked(2, 1, 2), vec![alt("t")]]),
    );
    assert_eq!(seen.text, b"y 1 a\nz 2 b\nx 3 c\nkeep\n");
    assert_eq!(seen.rectangle, Some((0, 2, 2, 3)));
}

#[test]
fn sort_by_ctrl_k_s_keeps_each_places_line_ending_and_one_undo_restores() {
    let text = b"b\r\na\nc";
    let seen = columns_editor(text, then(vec![column_marked(0, 1, 2), ctrl_k("s")]));
    assert_eq!(seen.text, b"a\r\nb\nc");
    let seen = columns_editor(
        text,
        then(vec![
            column_marked(0, 1, 2),
            ctrl_k("s"),
            vec![alt("backspace")],
        ]),
    );
    assert_eq!(seen.text, text);
}

#[test]
fn sort_is_case_sensitive_and_stable() {
    let seen = columns_editor(
        b"b2\na1\nB3\nb4\n",
        then(vec![column_marked(0, 1, 3), vec![alt("t")]]),
    );
    assert_eq!(seen.text, b"B3\na1\nb2\nb4\n");
}

#[test]
fn sort_needs_a_column_block() {
    let said = Arc::new(Mutex::new(Vec::new()));
    let seen = text_editor(
        b"b\na\n",
        vec![shifted_key("down"), alt("t"), pause(), modal_prompt(&said)],
    );
    assert_eq!(
        *said.lock().unwrap(),
        [Some(FileEditor::VERTICAL_NEEDED.to_string())]
    );
    assert_eq!(
        FileEditor::VERTICAL_NEEDED,
        "Vertical blocks need for this operation"
    );
    assert_eq!(seen.text, b"b\na\n");
}

// -- Alt+Ins: calculate sum ------------------------------------------------------------------------

#[test]
fn alt_ins_puts_the_column_blocks_sum_on_the_clipboard() {
    let text = b"a  12.5 x\nb   0.1 y\nc  n/a  z\nd  -2   w\n";
    let seen = columns_editor(
        text,
        then(vec![column_marked(2, 5, 3), vec![alt("insert")]]),
    );
    assert_eq!(seen.clipboard, [("10.6".to_string(), false)]);
    // The text is left alone.
    assert_eq!(seen.text, text);
}

#[test]
fn the_sum_is_exact_and_written_without_trailing_zeros() {
    use crate::widgets::editor::file_editor::file_editor::block_sum;

    let sum =
        |pieces: &[&str]| block_sum(&pieces.iter().map(|p| p.to_string()).collect::<Vec<_>>());
    assert_eq!(sum(&["0.1", "0.2"]), "0.3");
    // Blanks removed, a word is nothing.
    assert_eq!(sum(&[" 1 000", "x", "-3"]), "997");
    assert_eq!(sum(&["1e2", "2.50"]), "102.5");
    assert_eq!(sum(&[]), "0");
}

#[test]
fn calculate_needs_a_column_block() {
    let said = Arc::new(Mutex::new(Vec::new()));
    let seen = text_editor(
        b"1\n2\n",
        vec![
            shifted_key("down"),
            alt("insert"),
            pause(),
            modal_prompt(&said),
        ],
    );
    assert_eq!(
        *said.lock().unwrap(),
        [Some(FileEditor::VERTICAL_NEEDED.to_string())]
    );
    assert!(seen.clipboard.is_empty());
}

#[test]
fn ctrl_k_u_stays_unindent() {
    use crate::widgets::editor::commands::UnindentBlock;

    let seen = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"a\n",
        vec![record(&seen, |context| {
            let table = navkit::commands::key_table(editor(&context.tree)).unwrap();
            let bound = table.get("ctrl+k u").expect("bound").clone();
            navkit::commands::same_command(bound.as_ref(), &UnindentBlock)
        })],
    );
    assert!(seen.lock().unwrap()[0]);
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn the_sum_refuses_what_is_not_a_number_and_rounds_as_python_s_decimal() {
    use crate::widgets::editor::file_editor::file_editor::block_sum;

    let sum =
        |pieces: &[&str]| block_sum(&pieces.iter().map(|p| p.to_string()).collect::<Vec<_>>());
    assert_eq!(sum(&["1e"]), "0");
    assert_eq!(sum(&["1.2.3"]), "0");
    assert_eq!(sum(&["0.05"]), "0.05");
    assert_eq!(sum(&["1", "-3"]), "-2");
    // 28 digits, half to even.
    assert_eq!(
        sum(&["10000000000000000000000000025"]),
        "10000000000000000000000000020"
    );
    assert_eq!(
        sum(&["10000000000000000000000000035"]),
        "10000000000000000000000000040"
    );
    assert_eq!(
        sum(&["100000000000000000000000000251"]),
        "100000000000000000000000000300"
    );
    assert_eq!(
        sum(&["9999999999999999999999999999", "0.5"]),
        "10000000000000000000000000000"
    );
    assert_eq!(
        sum(&["9999999999999999999999999999", "0.4"]),
        "9999999999999999999999999999"
    );
}

/// `text` in an editor whose block is hidden by Alt+H after Shift+Right
/// twice, then `keys`.
fn hidden_then(text: &[u8], keys: Vec<Action>) -> Marked {
    let mut actions = shifted_times("right", 2);
    actions.push(chord("h", false, false, true));
    actions.extend(keys);
    text_editor(text, actions)
}

#[test]
fn any_marking_shows_a_hidden_block() {
    // ^K L, Shift+Right, and a file read in.
    assert!(hidden_then(b"abcdef\n", ctrl_k("l")).shown);
    assert!(hidden_then(b"abcdef\n", vec![shifted_key("right")]).shown);
    let (_directory, root) = files();
    std::fs::write(root.join("piece.txt"), b"XY").unwrap();
    let seen = marked_in(
        &root,
        Some(b"abcdef\n"),
        then(vec![
            shifted_times("right", 2),
            vec![chord("h", false, false, true), press("end")],
            ctrl_k("r"),
            named("piece.txt"),
        ]),
    );
    assert!(seen.shown);
    assert_eq!(seen.block_text, "XY");
}

#[test]
fn hide_wants_a_block_and_sort_and_calculate_a_shown_one() {
    use crate::widgets::editor::commands::{CalcBlock, HideBlock, SortBlock};

    let enabled = |seen: &Arc<Mutex<Vec<_>>>| {
        record(seen, |context| {
            let tree = &context.tree;
            (
                tree.command_enabled(&HideBlock),
                tree.command_enabled(&SortBlock),
                tree.command_enabled(&CalcBlock),
            )
        })
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"abcdef\n",
        then(vec![
            vec![enabled(&seen)],
            shifted_times("right", 2),
            vec![
                enabled(&seen),
                chord("h", false, false, true),
                enabled(&seen),
            ],
        ]),
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (false, false, false),
            (true, true, true),
            (true, false, false)
        ]
    );
}

#[test]
fn switching_drops_a_block_that_would_enclose_nothing() {
    // A stream block down one line in the same column is no rectangle.
    let seen = text_editor(
        b"abc\ndef\n",
        then(vec![
            vec![press("right"), shifted_key("down")],
            vec![ctrl("b")],
            typed("v"),
        ]),
    );
    assert_eq!((seen.block, seen.rectangle), (None, None));
    // A rectangle past a short line's end is no stream.
    let hidden = Arc::new(Mutex::new(Vec::new()));
    let seen = columns_editor(
        b"ab\n",
        then(vec![
            rights(3),
            shifted_times("right", 2),
            vec![chord("h", false, false, true), ctrl("b")],
            typed("v"),
            vec![record(&hidden, |context| {
                editor(&context.tree).block_hidden.get_untracked()
            })],
        ]),
    );
    assert_eq!((seen.block, seen.rectangle), (None, None));
    // Nothing is left to hide.
    assert!(!hidden.lock().unwrap()[0]);
}

#[test]
fn sorting_sorted_lines_leaves_the_text_unmodified() {
    let modified = Arc::new(Mutex::new(Vec::new()));
    columns_editor(
        b"a\nb\nc\n",
        then(vec![
            column_marked(0, 1, 2),
            vec![
                alt("t"),
                record(&modified, |context| {
                    editor(&context.tree).modified.get_untracked()
                }),
            ],
        ]),
    );
    assert!(!modified.lock().unwrap()[0]);
}

#[test]
fn sorting_keeps_lines_with_equal_keys_in_order_however_many() {
    let lines: Vec<String> = (0..60)
        .map(|n| format!("{}{n:02}", if n % 3 == 0 { 'b' } else { 'a' }))
        .collect();
    let mut text = lines.join("\n").into_bytes();
    text.push(b'\n');
    let mut wanted: Vec<&String> = lines.iter().filter(|line| line.starts_with('a')).collect();
    wanted.extend(lines.iter().filter(|line| line.starts_with('b')));
    let mut expected = wanted
        .iter()
        .map(|line| line.as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes();
    expected.push(b'\n');
    let seen = columns_editor(&text, then(vec![column_marked(0, 1, 59), vec![alt("t")]]));
    assert_eq!(
        String::from_utf8(seen.text).unwrap(),
        String::from_utf8(expected).unwrap()
    );
}

// -- ^K P / Shift+F8: print block ------------------------------------------------------------------

#[test]
fn shift_f8_asks_and_prints_the_block() {
    let (jobs, _) = super::print_file::spooler();
    let asked = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"one\ntwo\nthree\n",
        vec![
            shifted_key("down"),
            shifted_key("end"),
            shifted_key("f8"),
            pause(),
            modal_prompt(&asked),
            alt("y"),
            pause(),
            pause(),
        ],
    );
    assert_eq!(*asked.lock().unwrap(), [Some("Print 2 lines?".to_string())]);
    assert_eq!(
        *jobs.lock().unwrap(),
        [(vec!["lp".to_string()], Some(b"one\ntwo\n".to_vec()))]
    );
}

#[test]
fn ctrl_k_p_prints_and_no_prints_nothing() {
    let (jobs, _) = super::print_file::spooler();
    text_editor(
        b"one\ntwo\n",
        then(vec![
            vec![shifted_key("end")],
            ctrl_k("p"),
            vec![pause(), alt("n"), pause()],
        ]),
    );
    assert!(jobs.lock().unwrap().is_empty());
}

#[test]
fn a_spooler_that_refuses_says_why() {
    let (_, answer) = super::print_file::spooler();
    *answer.lock().unwrap() = (1, b"lp: Error - No default destination.".to_vec());
    let said = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"one\n",
        vec![
            shifted_key("end"),
            shifted_key("f8"),
            pause(),
            alt("y"),
            pause(),
            pause(),
            modal_prompt(&said),
        ],
    );
    assert_eq!(
        *said.lock().unwrap(),
        [Some(
            "Cannot print: lp: Error - No default destination.".to_string()
        )]
    );
}

#[test]
fn print_block_waits_for_a_block() {
    use crate::widgets::editor::commands::PrintBlock;

    let seen = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"one\n",
        vec![record(&seen, |context| {
            context.tree.command_enabled(&PrintBlock)
        })],
    );
    assert!(!seen.lock().unwrap()[0]);
}

#[test]
fn f8_prints_the_whole_text_as_it_stands() {
    let (jobs, _) = super::print_file::spooler();
    let asked = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"one\r\ntwo\r\n",
        then(vec![
            vec![press("end")],
            typed("!"),
            vec![
                press("f8"),
                pause(),
                modal_prompt(&asked),
                alt("y"),
                pause(),
                pause(),
            ],
        ]),
    );
    // The unsaved edit is printed; the line break at the end makes no third
    // line.
    assert_eq!(*asked.lock().unwrap(), [Some("Print 2 lines?".to_string())]);
    assert_eq!(
        *jobs.lock().unwrap(),
        [(vec!["lp".to_string()], Some(b"one!\ntwo\n".to_vec()))]
    );
}

#[test]
fn print_file_is_the_one_command_the_manager_binds_too() {
    // The same type, re-exported: a `keys:` line naming either binds one.
    let _: crate::commands::PrintFile = crate::widgets::manager::commands::PrintFile;
    assert_eq!(
        std::any::TypeId::of::<crate::commands::PrintFile>(),
        std::any::TypeId::of::<crate::widgets::manager::commands::PrintFile>()
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn f8_on_an_empty_text_prints_its_one_line() {
    let (jobs, _) = super::print_file::spooler();
    let asked = Arc::new(Mutex::new(Vec::new()));
    text_editor(
        b"",
        vec![
            press("f8"),
            pause(),
            modal_prompt(&asked),
            alt("y"),
            pause(),
            pause(),
        ],
    );
    assert_eq!(*asked.lock().unwrap(), [Some("Print 1 line?".to_string())]);
    assert_eq!(
        *jobs.lock().unwrap(),
        [(vec!["lp".to_string()], Some(b"\n".to_vec()))]
    );
}

// -- Alt+Left/Right, ^Q[ / ^Q^]: the bracket pair --------------------------------------------------

#[test]
fn alt_right_on_an_opening_bracket_goes_to_its_close_across_lines() {
    let seen = text_editor(b"f(a, (b),\n  c) + x\n", vec![press("right"), alt("right")]);
    assert_eq!(seen.cursor, (1, 3));
}

#[test]
fn a_closing_bracket_goes_back_to_its_opener() {
    let seen = text_editor(
        b"f(a, (b),\n  c) + x\n",
        then(vec![vec![press("down")], rights(3), vec![alt("left")]]),
    );
    assert_eq!(seen.cursor, (0, 1));
}

#[test]
fn only_the_same_kind_of_bracket_counts() {
    let seen = text_editor(b"[ ( ] ) ]\n", ctrl_q("["));
    assert_eq!(seen.cursor, (0, 4));
}

#[test]
fn ctrl_q_ctrl_close_bracket_is_the_same_command() {
    let seen = text_editor(b"{x}\n", vec![ctrl("q"), ctrl("]")]);
    assert_eq!(seen.cursor, (0, 2));
}

#[test]
fn no_bracket_or_no_pair_stays_put() {
    let seen = text_editor(b"ab(c\n", vec![alt("right")]);
    assert_eq!(seen.cursor, (0, 0));
    let seen = text_editor(b"ab(c\n", then(vec![rights(2), vec![alt("right")]]));
    assert_eq!(seen.cursor, (0, 2));
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn the_pair_may_stand_at_either_end_of_another_line() {
    // Forward onto a line's first column, back onto a line's last.
    let seen = text_editor(b"(\n)x\n", vec![alt("right")]);
    assert_eq!(seen.cursor, (1, 0));
    let seen = text_editor(b"x(\n)\n", vec![press("down"), alt("left")]);
    assert_eq!(seen.cursor, (0, 1));
}

#[test]
fn going_to_the_pair_ends_the_typing_run() {
    // "a" typed, over to ")", "b": one undo takes "b" alone.
    let seen = text_editor(
        b"()\n",
        then(vec![
            typed("a"),
            vec![alt("right")],
            typed("b"),
            vec![chord("backspace", false, false, true)],
        ]),
    );
    assert_eq!(seen.text, b"a()\n");
}

// -- the info line's block indicator ---------------------------------------------------------------

/// A left click on the info line, `at(editor)` columns into it, through the
/// screen.
fn click_info(at: fn(&FileEditor) -> i32) -> Action {
    click_info_with(MouseButton::Left, at)
}

fn click_info_with(button: MouseButton, at: fn(&FileEditor) -> i32) -> Action {
    Action::call(move |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let found = tree.get::<EditWindow>(window).unwrap();
        let (info, editor) = (found.info, found.editor);
        let (ox, oy) = tree.offset(info);
        let geometry = tree.geometry(info);
        let x = ox + geometry.x.get_untracked() + at(tree.get::<FileEditor>(editor).unwrap());
        let y = oy + geometry.y.get_untracked();
        let waker = tree.waker().unwrap();
        for action in [MouseAction::Press, MouseAction::Release] {
            waker.post(Event::MouseClick(MouseClickEvent {
                x,
                y,
                button,
                action,
                ctrl: false,
                alt: false,
                shift: false,
            }));
        }
    })
}

#[test]
fn a_click_on_the_block_indicator_switches_column_blocks() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"abcdef\nghijkl\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([
        shifted_key("right"),
        shifted_key("down"),
        click_info(|editor| editor.block_indicator().0 as i32 + 1),
        pause(),
        record(&seen, |context| {
            let editor = editor(&context.tree);
            (editor.vertical_blocks.get_untracked(), editor.rectangle())
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    // The stream block, read as a rectangle.
    assert_eq!(*seen.lock().unwrap(), [(true, Some((0, 0, 1, 1)))]);
}

#[test]
fn a_click_elsewhere_on_the_info_line_does_nothing() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"abc\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([
        click_info(|_| 4),
        pause(),
        record(&seen, |context| {
            let window = editor_window(&context.tree).unwrap();
            let zoomed = context
                .tree
                .get::<EditWindow>(window)
                .unwrap()
                .zoomed
                .get_untracked();
            (
                editor(&context.tree).vertical_blocks.get_untracked(),
                zoomed,
            )
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(false, true)]);
}

#[test]
fn the_indicator_is_found_however_long_the_code_before_it() {
    let mut tree = navkit::Tree::new();
    let id = FileEditor::insert(&mut tree, navkit::Frame::default());
    let editor = tree.get::<FileEditor>(id).unwrap();
    editor.insert_text("中"); // a code past three digits
    editor.go_column(0, 0);
    navkit::testing::settle();
    let (start, end) = editor.block_indicator();
    let text: String = editor
        .info_text
        .get_untracked()
        .chars()
        .skip(start)
        .take(end - start)
        .collect();
    assert!(text == "(↔)" || text == "(-)", "{text}");
}

// Beyond Python's: mutations showed these uncaught.

/// The editor's block kind after `before` and a click on the info line.
fn vertical_after_click(before: Vec<Action>, click: Action) -> bool {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"abc\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend(before);
    actions.extend([
        click,
        pause(),
        record(&seen, |context| {
            editor(&context.tree).vertical_blocks.get_untracked()
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    seen.lock().unwrap()[0]
}

#[test]
fn a_right_click_on_the_indicator_does_nothing() {
    let click = click_info_with(MouseButton::Right, |editor| {
        editor.block_indicator().0 as i32 + 1
    });
    assert!(!vertical_after_click(Vec::new(), click));
}

#[test]
fn the_column_after_the_indicator_is_not_it() {
    // Ctrl+K waiting: ` ^K` follows the indicator, so the line goes on.
    let click = click_info(|editor| editor.block_indicator().1 as i32);
    assert!(!vertical_after_click(vec![with("k", true, false)], click));
    let click = click_info(|editor| editor.block_indicator().1 as i32 - 1);
    assert!(vertical_after_click(vec![with("k", true, false)], click));
}

// -- Alt+G: go to line ------------------------------------------------------------------------------

/// Alt+G, `text` typed, Enter.
fn go_to(text: &str) -> Vec<Action> {
    then(vec![
        vec![with("g", false, true), pause()],
        typed(text),
        vec![press("enter"), pause()],
    ])
}

#[test]
fn alt_g_goes_to_the_line_typed_keeping_the_column() {
    let seen = text_editor(&numbered(30), then(vec![rights(2), go_to("17")]));
    assert_eq!(seen.cursor, (16, 2));
}

#[test]
fn a_line_past_the_end_is_the_last_and_nonsense_goes_nowhere() {
    // Five lines and the empty one after the last break.
    let seen = text_editor(&numbered(5), go_to("999"));
    assert_eq!(seen.cursor.0, 5);
    for text in ["0", "-3", "x"] {
        let seen = text_editor(&numbered(5), then(vec![vec![press("down")], go_to(text)]));
        assert_eq!(seen.cursor.0, 1, "{text}");
    }
}

#[test]
fn goto_line_opens_with_the_number_last_typed() {
    use crate::widgets::editor::goto_line_dialog::GotoLineDialog;
    use crate::widgets::editor::goto_line_dialog::goto_line_dialog::LAST;

    LAST.with(|last| *last.borrow_mut() = "12".to_string());
    let mut tree = navkit::Tree::new();
    let id = GotoLineDialog::insert(&mut tree, navkit::Frame::default());
    let number = tree.get::<GotoLineDialog>(id).unwrap().number;
    let value = tree
        .get::<navml::widgets::dialog::field::Field>(number)
        .unwrap()
        .value
        .get_untracked();
    assert_eq!(value, "12");
}

#[test]
fn a_click_on_the_info_lines_place_asks_for_a_line() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), numbered(5)).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([
        click_info(|editor| editor.place_indicator().0 as i32),
        pause(),
        record(&seen, |context| {
            let tree = &context.tree;
            tree.modal().and_then(|modal| {
                tree.find::<navml::widgets::dialog::modal::Modal>(modal)
                    .map(|found| found.title.get_untracked())
            })
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some("Goto Line".to_string())]);
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn a_line_number_is_read_as_python_s_int_reads_it() {
    use crate::widgets::editor::goto_line_dialog::goto_line_dialog::line_number;

    assert_eq!(line_number(" 7 "), Some(7));
    assert_eq!(line_number("+5"), Some(5));
    assert_eq!(line_number("1_0"), Some(10));
    for text in ["_1", "1_", "1__0", "", "+", "-", "0x10", "1.5"] {
        assert_eq!(line_number(text), None, "{text:?}");
    }
    assert_eq!(line_number("99999999999999999999999"), Some(u64::MAX));
}

/// The modal's title, if a dialog is up.
fn modal_title(context: &mut AppContext) -> Option<String> {
    let tree = &context.tree;
    tree.modal().and_then(|modal| {
        tree.find::<navml::widgets::dialog::modal::Modal>(modal)
            .map(|found| found.title.get_untracked())
    })
}

/// What is up after a click on the info line `at(editor)` columns in, the
/// cursor on line 12, column 3.
fn asked_after_click(at: fn(&FileEditor) -> i32) -> Option<String> {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), numbered(20)).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend((0..11).map(|_| press("down")));
    actions.extend(rights(2));
    actions.extend([click_info(at), pause(), record(&seen, modal_title)]);
    run_app(&mut app, actions).unwrap();
    seen.lock().unwrap().remove(0)
}

#[test]
fn the_place_is_the_line_and_column_and_nothing_round_it() {
    let goto = Some("Goto Line".to_string());
    assert_eq!(
        asked_after_click(|editor| editor.place_indicator().0 as i32),
        goto
    );
    assert_eq!(
        asked_after_click(|editor| editor.place_indicator().1 as i32 - 1),
        goto
    );
    // `═══12:3 `: the column's 3 is column 6.
    assert_eq!(asked_after_click(|_| 6), goto);
    // The bar before it and the space after it; the character's code is
    // the chart's.
    assert_eq!(asked_after_click(|_| 2), None);
    assert_eq!(asked_after_click(|_| 7), None);
    assert_eq!(asked_after_click(|_| 9), Some("ASCII Chart".to_string()));
}

#[test]
fn going_to_a_line_ends_the_typing_run() {
    let seen = text_editor(
        &numbered(3),
        then(vec![
            typed("a"),
            go_to("1"),
            typed("b"),
            vec![chord("backspace", false, false, true)],
        ]),
    );
    assert_eq!(&seen.text[..9], b"aline 000");
}

#[test]
fn goto_line_remembers_what_was_typed() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), numbered(20)).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend(go_to("17"));
    actions.extend([with("g", false, true), pause()]);
    actions.push(record(&seen, |context| {
        let tree = &context.tree;
        let modal = tree.modal().unwrap();
        let dialog = tree
            .get::<crate::widgets::editor::goto_line_dialog::GotoLineDialog>(modal)
            .unwrap();
        let field = tree
            .get::<navml::widgets::dialog::field::Field>(dialog.number)
            .unwrap();
        let line = tree
            .find::<navml::widgets::dialog::input_line::InputLine>(field.entry)
            .unwrap();
        (field.value.get_untracked(), line.anchor.get_untracked())
    }));
    run_app(&mut app, actions).unwrap();
    // Opened on it, selected, so typing replaces it.
    assert_eq!(*seen.lock().unwrap(), [("17".to_string(), Some(0))]);
}

// -- Ctrl+P / the info line's code: the character table --------------------------------------------

/// The next *ASCII Chart* opens on `code`.
fn chart_on(code: u8) {
    crate::widgets::shell::ascii_chart::ascii_chart::LAST.with(|last| last.set(code));
}

#[test]
fn ctrl_p_types_the_character_picked() {
    chart_on(65);
    let seen = text_editor(
        b"xy\n",
        vec![
            press("right"),
            with("p", true, false),
            pause(),
            press("right"),
            press("enter"),
            pause(),
        ],
    );
    assert_eq!(seen.text, b"xBy\n");
}

#[test]
fn a_box_drawing_character_goes_in_as_unicode() {
    chart_on(0xB3);
    let seen = text_editor(
        b"a\n",
        vec![with("p", true, false), pause(), press("enter"), pause()],
    );
    assert_eq!(seen.text, "│a\n".as_bytes());
}

#[test]
fn a_click_on_the_info_lines_code_opens_the_chart() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"abc\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([
        click_info(|editor| editor.code_indicator().0 as i32 + 1),
        pause(),
        record(&seen, modal_title),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some("ASCII Chart".to_string())]);
}

#[test]
fn the_code_indicator_is_the_bracketed_code() {
    let mut tree = navkit::Tree::new();
    let id = FileEditor::insert(&mut tree, navkit::Frame::default());
    navkit::testing::settle();
    let editor = tree.get::<FileEditor>(id).unwrap();
    let (start, end) = editor.code_indicator();
    let text: String = editor
        .info_text
        .get_untracked()
        .chars()
        .skip(start)
        .take(end - start)
        .collect();
    assert_eq!(text, "[000]");
}

// Beyond Python's: mutations showed this uncaught.

#[test]
fn code_0_goes_in_as_a_nul() {
    chart_on(0);
    let seen = text_editor(
        b"a\n",
        vec![with("p", true, false), pause(), press("enter"), pause()],
    );
    assert_eq!(seen.text, b"\0a\n");
}

// -- F3 Open and Shift+F2 Save as --------------------------------------------------------------------

/// What an F3 or Shift+F2 test looks at afterwards.
#[derive(Debug)]
struct Opened {
    /// What the looks in the middle saw.
    seen: Vec<Option<(String, String)>>,
    path: Option<PathBuf>,
    text: Vec<u8>,
    modified: bool,
    title: String,
}

/// The modal's title and its prompt (a file dialog's: its OK caption).
fn modal_look(context: &mut AppContext) -> Option<(String, String)> {
    let tree = &context.tree;
    let modal = tree.modal()?;
    let title = tree
        .find::<navml::widgets::dialog::modal::Modal>(modal)?
        .title
        .get_untracked();
    if let Some(found) = tree.get::<navml::widgets::dialog::file_dialog::FileDialog>(modal) {
        let pick = tree
            .get::<navml::widgets::dialog::button::Button>(found.pick)
            .unwrap()
            .text
            .get_untracked();
        return Some((title, pick));
    }
    let prompt = tree
        .find::<navml::widgets::dialog::dialog::Dialog>(modal)?
        .prompt
        .get_untracked();
    Some((title, prompt))
}

/// The editor on text.txt holding `text`, then `actions`; a `None` in
/// `actions` is a look at the modal.
fn opened_after(root: &Path, text: &[u8], actions: Vec<Option<Action>>) -> Opened {
    fs::write(root.join("text.txt"), text).unwrap();
    let mut app = navigator(root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let end = Arc::new(Mutex::new(None));
    let mut all = edit_text();
    for action in actions {
        all.push(action.unwrap_or_else(|| record(&seen, modal_look)));
    }
    let last = end.clone();
    // A save or an open finishes on a thread, and its answer reaches the
    // window a frame or so later: what is recorded is what it left.
    all.push(settled());
    all.push(Action::call(move |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let title = tree
            .get::<EditWindow>(window)
            .unwrap()
            .base
            .title
            .get_untracked();
        let editor = editor(tree);
        *last.lock().unwrap() = Some((
            editor.path.get_untracked(),
            editor.encode(),
            editor.modified.get_untracked(),
            title,
        ));
    }));
    run_app(&mut app, all).unwrap();
    let (path, text, modified, title) = end.lock().unwrap().take().unwrap();
    let seen = seen.lock().unwrap().clone();
    Opened {
        seen,
        path,
        text,
        modified,
        title,
    }
}

/// Waits for the file dialog: after a save, or a question, it is the next
/// box up.
fn file_dialog_up() -> Action {
    Action::until(|context| {
        let tree = &context.tree;
        tree.modal()
            .is_some_and(|modal| tree.get::<FileDialog>(modal).is_some())
    })
}

/// Waits for a box to be up: one a save or an open puts up from its task,
/// once the work on its thread is done.
fn box_shown() -> Action {
    Action::until(|context| context.tree.modal().is_some())
}

/// Waits until every task spawned on the loop has finished -- a save, an
/// open -- or one is waiting on a box that is up.
fn settled() -> Action {
    Action::until(|context| context.tree.modal().is_some() || context.tree.tasks().is_empty())
}

fn some(actions: Vec<Action>) -> Vec<Option<Action>> {
    actions.into_iter().map(Some).collect()
}

#[test]
fn f3_opens_another_file_into_the_window() {
    let (_directory, root) = files();
    fs::write(root.join("other.txt"), b"other text\n").unwrap();
    let mut actions = some(vec![press("f3"), pause()]);
    actions.push(None);
    actions.extend(some(typed("other.txt")));
    actions.extend(some(vec![press("enter"), pause()]));
    let opened = opened_after(&root, b"first\n", actions);
    assert_eq!(
        opened.seen,
        [Some(("Open a File".to_string(), "~O~pen".to_string()))]
    );
    assert_eq!(opened.path, Some(root.join("other.txt")));
    assert_eq!(opened.text, b"other text\n");
    assert_eq!(
        opened.title,
        format!("Edit - {}", root.join("other.txt").display())
    );
}

#[test]
fn f3_on_a_changed_text_asks_first_and_cancel_keeps_it() {
    let (_directory, root) = files();
    let mut actions = some(typed("x"));
    actions.extend(some(vec![press("f3"), pause()]));
    actions.push(None);
    actions.extend(some(vec![press("escape"), pause()]));
    let opened = opened_after(&root, b"first\n", actions);
    assert_eq!(
        opened.seen,
        [Some((
            "Warning".to_string(),
            "File text.txt was modified. Save?".to_string()
        ))]
    );
    assert_eq!(opened.text, b"xfirst\n");
    assert_eq!(opened.path, Some(root.join("text.txt")));
}

#[test]
fn a_file_that_will_not_open_is_said_and_the_text_stays() {
    let (_directory, root) = files();
    let mut actions = some(vec![press("f3"), pause()]);
    actions.extend(some(typed("missing.txt")));
    actions.extend(some(vec![press("enter"), pause()]));
    actions.push(None);
    let opened = opened_after(&root, b"first\n", actions);
    let (title, prompt) = opened.seen[0].clone().unwrap();
    assert_eq!(title, "Error");
    assert!(prompt.starts_with("Cannot open"), "{prompt}");
    assert_eq!(opened.text, b"first\n");
}

#[test]
fn shift_f2_saves_under_a_new_name_and_the_window_takes_it() {
    let (_directory, root) = files();
    let mut actions = some(typed("x"));
    actions.extend(some(vec![shifted_key("f2"), pause()]));
    actions.push(None);
    actions.extend(some(typed("copy.txt")));
    actions.extend(some(vec![press("enter"), pause()]));
    let opened = opened_after(&root, b"first\n", actions);
    assert_eq!(opened.seen[0].as_ref().unwrap().0, "Save File As");
    assert_eq!(fs::read(root.join("copy.txt")).unwrap(), b"xfirst\n");
    // The old file untouched.
    assert_eq!(fs::read(root.join("text.txt")).unwrap(), b"first\n");
    assert_eq!(opened.path, Some(root.join("copy.txt")));
    assert!(!opened.modified);
    assert_eq!(
        opened.title,
        format!("Edit - {}", root.join("copy.txt").display())
    );
}

#[test]
fn save_as_over_a_file_asks_yes_or_cancel_without_append() {
    let (_directory, root) = files();
    fs::write(root.join("copy.txt"), b"old").unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut actions = some(vec![shifted_key("f2"), pause()]);
    actions.extend(some(typed("copy.txt")));
    actions.extend(some(vec![press("enter"), pause()]));
    actions.push(Some(record(&asked, |context| {
        let tree = &context.tree;
        let modal = tree.modal().unwrap();
        let dialog = tree
            .find::<navml::widgets::dialog::dialog::Dialog>(modal)
            .unwrap();
        let no = tree
            .get::<navml::widgets::dialog::button::Button>(dialog.no)
            .unwrap()
            .text
            .get_untracked();
        (dialog.prompt.get_untracked(), no)
    })));
    actions.extend(some(vec![press("escape"), pause()]));
    let opened = opened_after(&root, b"new\n", actions);
    assert_eq!(fs::read(root.join("copy.txt")).unwrap(), b"old");
    assert_eq!(opened.path, Some(root.join("text.txt")));
    let (prompt, no) = asked.lock().unwrap()[0].clone();
    assert!(prompt.contains("OK to overwrite it?"), "{prompt}");
    assert_eq!(no, "Cancel");
}

// Beyond Python's: mutations showed these uncaught.

/// Shift+F2 onto `name`.
fn save_as_to(name: &str) -> Vec<Option<Action>> {
    let mut actions = some(vec![shifted_key("f2"), pause()]);
    actions.extend(some(typed(name)));
    actions.extend(some(vec![press("enter"), pause()]));
    actions
}

#[test]
fn cancel_on_the_overwrite_question_writes_nothing() {
    let (_directory, root) = files();
    fs::write(root.join("copy.txt"), b"old").unwrap();
    let mut actions = save_as_to("copy.txt");
    // Tab to Cancel, which Enter then presses.
    actions.extend(some(vec![press("tab"), press("enter"), pause()]));
    actions.push(None);
    let opened = opened_after(&root, b"new\n", actions);
    assert_eq!(opened.seen, [None]);
    assert_eq!(fs::read(root.join("copy.txt")).unwrap(), b"old");
    assert_eq!(opened.path, Some(root.join("text.txt")));
}

#[test]
fn save_as_over_a_read_only_file_puts_its_mode_back() {
    use std::os::unix::fs::PermissionsExt;

    let (_directory, root) = files();
    let copy = root.join("copy.txt");
    fs::write(&copy, b"old").unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o444)).unwrap();
    let mut actions = save_as_to("copy.txt");
    // Yes, then OK to *Modify it anyway?*.
    actions.extend(some(vec![
        with("y", false, true),
        pause(),
        box_shown(),
        press("enter"),
        pause(),
    ]));
    let opened = opened_after(&root, b"new\n", actions);
    assert_eq!(fs::read(&copy).unwrap(), b"new\n");
    assert_eq!(
        fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
        0o444
    );
    assert_eq!(opened.path, Some(copy));
}

#[test]
fn a_save_as_that_fails_keeps_the_old_name() {
    use std::os::unix::fs::PermissionsExt;

    let (_directory, root) = files();
    let locked = root.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let mut actions = save_as_to("locked/copy.txt");
    actions.push(Some(box_shown()));
    actions.push(None);
    let opened = opened_after(&root, b"new\n", actions);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    let (title, prompt) = opened.seen[0].clone().unwrap();
    assert_eq!(title, "Error");
    assert!(prompt.starts_with("Cannot write"), "{prompt}");
    assert_eq!(opened.path, Some(root.join("text.txt")));
    assert!(opened.title.ends_with("text.txt"), "{}", opened.title);
}

#[test]
fn save_as_re_reads_the_panel_showing_the_directory() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"new\n").unwrap();
    let mut app = navigator(&root);
    let listed = Arc::new(Mutex::new(Vec::new()));
    let mut all = edit_text();
    for action in save_as_to("copy.txt") {
        all.push(action.unwrap());
    }
    all.push(settled());
    all.push(Action::until(|context| {
        let tree = &context.tree;
        let manager = tree
            .get::<crate::widgets::Manager>(shell_in(tree).manager)
            .unwrap();
        let left = tree.get::<crate::widgets::Panel>(manager.left).unwrap();
        !left.scanning.get_untracked()
    }));
    all.push(record(&listed, |context| {
        let tree = &context.tree;
        let shell = shell_in(tree);
        let manager = tree.get::<crate::widgets::Manager>(shell.manager).unwrap();
        let left = tree.get::<crate::widgets::Panel>(manager.left).unwrap();
        left.entries().iter().any(|entry| entry.name == "copy.txt")
    }));
    run_app(&mut app, all).unwrap();
    assert_eq!(*listed.lock().unwrap(), [true]);
}

#[test]
fn yes_saves_the_changed_text_before_another_opens() {
    let (_directory, root) = files();
    fs::write(root.join("other.txt"), b"other text\n").unwrap();
    let mut actions = some(typed("x"));
    actions.extend(some(vec![
        press("f3"),
        pause(),
        with("y", false, true),
        pause(),
        file_dialog_up(),
    ]));
    actions.extend(some(typed("other.txt")));
    actions.extend(some(vec![press("enter"), pause()]));
    let opened = opened_after(&root, b"first\n", actions);
    assert_eq!(fs::read(root.join("text.txt")).unwrap(), b"xfirst\n");
    assert_eq!(opened.path, Some(root.join("other.txt")));
}

#[test]
fn a_file_left_by_f3_comes_back_where_it_was_left() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), numbered(10)).unwrap();
    fs::write(root.join("other.txt"), b"other text\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut all = edit_text();
    all.extend((0..4).map(|_| press("down")));
    for name in ["other.txt", "text.txt"] {
        all.extend([press("f3"), pause()]);
        all.extend(typed(name));
        all.extend([press("enter"), pause()]);
    }
    all.push(record(&seen, |context| {
        let tree = &context.tree;
        let editor = editor(tree);
        let id = tree
            .get::<EditWindow>(editor_window(tree).unwrap())
            .unwrap()
            .editor;
        (editor.line.get_untracked(), tree.focused() == Some(id))
    }));
    run_app(&mut app, all).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(4, true)]);
}

// -- Ctrl+F2: save all ------------------------------------------------------------------------------

/// Opens an editor on `root/name` on the shell's desktop: the file is read
/// on a thread, so the actions are the opening and the wait for its window.
fn open_editor_on(root: &Path, name: &str) -> [Action; 2] {
    let path = root.join(name);
    let wanted = path.clone();
    [
        Action::call(move |context| {
            let desktop = shell_in(&context.tree).desktop;
            let waker = context.waker();
            context
                .spawn(async move {
                    crate::file_history::open_editor(&waker, desktop, &path, false)
                        .await
                        .unwrap();
                })
                .unwrap();
        }),
        Action::until(move |context| {
            let tree = &context.tree;
            editor_window(tree).is_some_and(|window| {
                let editor = tree.get::<EditWindow>(window).unwrap().editor;
                tree.get::<FileEditor>(editor).is_some_and(|editor| {
                    editor.path.get_untracked().as_deref() == Some(wanted.as_path())
                })
            })
        }),
    ]
}

#[test]
fn ctrl_f2_saves_every_changed_editor_and_leaves_the_rest() {
    let (_directory, root) = files();
    fs::write(root.join("one.txt"), b"one\n").unwrap();
    fs::write(root.join("two.txt"), b"two\n").unwrap();
    fs::write(root.join("three.txt"), b"three\n").unwrap();
    let stamp = fs::metadata(root.join("three.txt"))
        .unwrap()
        .modified()
        .unwrap();
    crate::settings::shared()
        .interface
        .store_editor_position
        .set(false);
    let mut app = navigator(&root);
    let mut actions = open_editor_on(&root, "one.txt")
        .into_iter()
        .collect::<Vec<_>>();
    actions.extend(typed("1"));
    actions.extend(open_editor_on(&root, "two.txt"));
    actions.extend(typed("2"));
    actions.extend(open_editor_on(&root, "three.txt"));
    actions.extend([with("f2", true, false), pause(), settled()]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(fs::read(root.join("one.txt")).unwrap(), b"1one\n");
    assert_eq!(fs::read(root.join("two.txt")).unwrap(), b"2two\n");
    // Unchanged, not rewritten.
    let now = fs::metadata(root.join("three.txt"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(now, stamp);
}

#[test]
fn ctrl_f2_in_an_editor_is_not_hide_right() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"abc\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend(typed("x"));
    actions.extend([with("f2", true, false), pause()]);
    actions.push(record(&seen, |context| {
        let tree = &context.tree;
        let manager = shell_in(tree).manager;
        tree.get::<crate::widgets::Manager>(manager)
            .unwrap()
            .hidden_side
            .get_untracked()
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [None]);
    assert_eq!(fs::read(root.join("text.txt")).unwrap(), b"xabc\n");
}

// Beyond Python's: a mutation showed this uncaught.

#[test]
fn ctrl_f2_says_each_failure_front_to_back_and_goes_on() {
    use std::os::unix::fs::PermissionsExt;

    let (_directory, root) = files();
    // Read-only files in read-only directories: no temporary to rename over
    // them, and no writing in place.
    for (directory, name) in [("a", "one.txt"), ("b", "two.txt")] {
        fs::create_dir(root.join(directory)).unwrap();
        let path = root.join(directory).join(name);
        fs::write(&path, b"text\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        fs::set_permissions(root.join(directory), fs::Permissions::from_mode(0o555)).unwrap();
    }
    fs::write(root.join("three.txt"), b"three\n").unwrap();
    crate::settings::shared()
        .interface
        .store_editor_position
        .set(false);
    let mut app = navigator(&root);
    let said = Arc::new(Mutex::new(Vec::new()));
    let mut actions = open_editor_on(&root, "a/one.txt")
        .into_iter()
        .collect::<Vec<_>>();
    actions.extend(typed("1"));
    actions.extend(open_editor_on(&root, "b/two.txt"));
    actions.extend(typed("2"));
    actions.extend(open_editor_on(&root, "three.txt"));
    actions.extend(typed("3"));
    actions.extend([with("f2", true, false), pause()]);
    for _ in 0..2 {
        actions.push(box_shown());
        actions.push(record(&said, |context| {
            modal_look(context).map(|(_, prompt)| prompt)
        }));
        actions.extend([press("enter"), pause()]);
    }
    run_app(&mut app, actions).unwrap();
    for directory in ["a", "b"] {
        fs::set_permissions(root.join(directory), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let said = said.lock().unwrap().clone();
    assert!(
        said[0]
            .as_ref()
            .unwrap()
            .ends_with("two.txt: Permission denied"),
        "{said:?}"
    );
    assert!(
        said[1]
            .as_ref()
            .unwrap()
            .ends_with("one.txt: Permission denied"),
        "{said:?}"
    );
    assert_eq!(fs::read(root.join("three.txt")).unwrap(), b"3three\n");
}

// -- F7 find, Ctrl+F7 replace, Shift+F7 again, Alt+F7 reversed ---------------------------------------
//
// Python's fixture gives each test a fresh search record; the record is the
// thread's here, so each test has one already.

const SEARCH_TEXT: &[u8] = b"one cat\ntwo Cat\ncat three\n";

/// The open *Find* or *Replace* dialog.
fn find_dialog(context: &AppContext) -> &crate::widgets::editor::find_dialog::FindDialog {
    let modal = context.tree.modal().expect("a dialog");
    context
        .tree
        .get::<crate::widgets::editor::find_dialog::FindDialog>(modal)
        .expect("a FindDialog")
}

/// Sets the open dialog's cluster `name` -- `options`, `direction`, `scope`
/// or `origin` -- to `value`.
fn set_dialog(name: &'static str, value: i64) -> Action {
    Action::call(move |context| {
        let dialog = find_dialog(context);
        let control = match name {
            "options" => dialog.options,
            "direction" => dialog.direction,
            "scope" => dialog.scope,
            _ => dialog.origin,
        };
        let cluster = context
            .tree
            .find::<navml::widgets::dialog::cluster::Cluster>(control)
            .unwrap();
        cluster.value.set(value);
        cluster.sel.set(value as i32);
    })
}

/// Fills *Replace* in: `cat` for `dog`, whatever the last one left there.
fn replace_cat_with_dog() -> Action {
    Action::call(|context| {
        let dialog = find_dialog(context);
        let (text, new) = (dialog.text, dialog.new);
        let field = |id| {
            context
                .tree
                .get::<navml::widgets::dialog::field::Field>(id)
                .unwrap()
        };
        field(text).value.set("cat".to_string());
        field(new).value.set("dog".to_string());
    })
}

#[test]
fn f7_finds_from_the_start_and_lights_the_match() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), SEARCH_TEXT).unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([press("down"), press("f7"), pause()]);
    actions.extend(typed("cat"));
    actions.extend([press("enter"), pause()]);
    actions.push(record(&seen, |context| {
        let editor = editor(&context.tree);
        let lines = editor.text_lines();
        (
            (editor.line.get_untracked(), editor.col.get_untracked()),
            editor.found_columns(&lines, 0),
        )
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [((0, 7), Some((4, 7)))]);
}

#[test]
fn the_find_dialog_opens_on_the_word_at_the_cursor() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), SEARCH_TEXT).unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([press("right"), press("f7"), pause()]);
    actions.push(record(&seen, |context| {
        let text = find_dialog(context).text;
        context
            .tree
            .get::<navml::widgets::dialog::field::Field>(text)
            .unwrap()
            .value
            .get_untracked()
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), ["one"]);
}

/// F7, `cat`, Enter: the search the following keys repeat.
fn find_cat() -> Vec<Action> {
    then(vec![
        vec![press("f7"), pause()],
        typed("cat"),
        vec![press("enter"), pause()],
    ])
}

#[test]
fn shift_f7_finds_the_next_and_alt_f7_the_one_before() {
    let seen = text_editor(
        SEARCH_TEXT,
        then(vec![
            find_cat(),
            vec![shifted_key("f7"), pause(), shifted_key("f7"), pause()],
        ]),
    );
    // "Cat" counted: no case.
    assert_eq!(seen.cursor, (2, 3));
    let seen = text_editor(
        SEARCH_TEXT,
        then(vec![
            find_cat(),
            vec![shifted_key("f7"), pause(), alt("f7"), pause()],
        ]),
    );
    assert_eq!(seen.cursor, (0, 4));
}

#[test]
fn case_and_whole_words_and_backward() {
    let seen = text_editor(
        SEARCH_TEXT,
        then(vec![
            vec![press("f7"), pause()],
            typed("Cat"),
            vec![set_dialog("options", 1), press("enter"), pause()],
        ]),
    );
    assert_eq!(seen.cursor, (1, 7));
    let seen = text_editor(
        SEARCH_TEXT,
        then(vec![
            vec![press("f7"), pause()],
            typed("cat"),
            vec![set_dialog("direction", 1), press("enter"), pause()],
        ]),
    );
    // From the end, backward: the last.
    assert_eq!(seen.cursor, (2, 0));
}

#[test]
fn nothing_found_says_so_and_the_cursor_stays() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), SEARCH_TEXT).unwrap();
    let mut app = quiet_navigator(&root);
    let said = Arc::new(Mutex::new(Vec::new()));
    let at = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([press("down"), press("f7"), pause()]);
    actions.extend(typed("dog"));
    actions.extend([press("enter"), pause(), box_shown()]);
    actions.push(modal_prompt(&said));
    actions.push(record(&at, |context| {
        let editor = editor(&context.tree);
        (editor.line.get_untracked(), editor.col.get_untracked())
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *said.lock().unwrap(),
        [Some("Search string not found".to_string())]
    );
    assert_eq!(*at.lock().unwrap(), [(1, 0)]);
}

#[test]
fn selected_text_searches_only_the_block() {
    let seen = text_editor(
        SEARCH_TEXT,
        then(vec![
            vec![
                press("down"),
                shifted_key("down"),
                shifted_key("down"),
                press("f7"),
                pause(),
            ],
            typed("cat"),
            vec![set_dialog("scope", 1), press("enter"), pause()],
        ]),
    );
    assert_eq!(seen.cursor, (1, 7));
}

#[test]
fn replace_asks_and_yes_replaces_the_first_only() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), SEARCH_TEXT).unwrap();
    let mut app = quiet_navigator(&root);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let text = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([with("f7", true, false), pause()]);
    actions.extend(typed("cat"));
    actions.push(press("tab"));
    actions.extend(typed("dog"));
    actions.extend([press("enter"), pause(), box_shown()]);
    actions.push(modal_prompt(&asked));
    actions.extend([alt("y"), pause(), settled()]);
    actions.push(record(&text, |context| editor(&context.tree).encode()));
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *asked.lock().unwrap(),
        [Some("Replace this occurence?".to_string())]
    );
    assert_eq!(
        *text.lock().unwrap(),
        [b"one dog\ntwo Cat\ncat three\n".to_vec()]
    );
}

#[test]
fn change_all_with_all_replaces_everything_and_one_undo_takes_one_back() {
    let change_all = || {
        vec![
            with("f7", true, false),
            pause(),
            replace_cat_with_dog(),
            // *Change all*.
            alt("a"),
            pause(),
            // *All* in the question.
            alt("a"),
            pause(),
            pause(),
        ]
    };
    let seen = text_editor(SEARCH_TEXT, change_all());
    assert_eq!(seen.text, b"one dog\ntwo dog\ndog three\n");
    let seen = text_editor(
        SEARCH_TEXT,
        then(vec![
            change_all(),
            // The count, made after All, unasked.
            vec![press("enter"), pause(), with("backspace", false, true)],
        ]),
    );
    assert_eq!(seen.text, b"one dog\ntwo dog\ncat three\n");
}

#[test]
fn change_all_without_prompting_counts_what_it_made() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), SEARCH_TEXT).unwrap();
    let mut app = quiet_navigator(&root);
    let said = Arc::new(Mutex::new(Vec::new()));
    let text = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([with("f7", true, false), pause()]);
    actions.extend(typed("cat"));
    actions.push(press("tab"));
    actions.extend(typed("dog"));
    // No prompt on replace, then *Change all*.
    actions.extend([set_dialog("options", 0), alt("a"), pause(), pause()]);
    actions.push(modal_prompt(&said));
    actions.push(record(&text, |context| editor(&context.tree).encode()));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*said.lock().unwrap(), [Some("3 replaces made".to_string())]);
    assert_eq!(
        *text.lock().unwrap(),
        [b"one dog\ntwo dog\ndog three\n".to_vec()]
    );
}

#[test]
fn ctrl_q_f_and_a_open_find_and_replace() {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), SEARCH_TEXT).unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let title = |seen: &Arc<Mutex<Vec<Option<String>>>>| {
        record(seen, |context| modal_look(context).map(|(title, _)| title))
    };
    let mut actions = edit_text();
    actions.push(ctrl("q"));
    actions.extend(typed("f"));
    actions.push(pause());
    actions.push(title(&seen));
    actions.extend([press("escape"), pause(), ctrl("q"), ctrl("a"), pause()]);
    actions.push(title(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [Some("Find".to_string()), Some("Replace".to_string())]
    );
}

// Beyond Python's: mutations showed these uncaught.

/// The editor on [`SEARCH_TEXT`] after `actions`, then `look` at it.
fn searched<T: Send + 'static>(
    actions: Vec<Action>,
    look: impl FnOnce(&mut AppContext) -> T + Send + 'static,
) -> T {
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), SEARCH_TEXT).unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut all = edit_text();
    all.extend(actions);
    // A search is a task that goes back and forth with the loop: under a
    // loaded machine one pause may not see it through.
    all.extend([pause(), settled(), pause()]);
    all.push(record(&seen, look));
    run_app(&mut app, all).unwrap();
    seen.lock().unwrap().remove(0)
}

fn cursor_of(context: &mut AppContext) -> (usize, usize) {
    let editor = editor(&context.tree);
    (editor.line.get_untracked(), editor.col.get_untracked())
}

fn field_text(context: &AppContext, id: WidgetId) -> String {
    context
        .tree
        .get::<navml::widgets::dialog::field::Field>(id)
        .unwrap()
        .value
        .get_untracked()
}

#[test]
fn on_a_blank_the_find_dialog_opens_empty() {
    let text = searched(
        then(vec![rights(3), vec![press("f7"), pause()]]),
        |context| field_text(context, find_dialog(context).text),
    );
    assert_eq!(text, "");
}

#[test]
fn selected_text_in_a_column_block_searches_its_columns() {
    crate::settings::shared().editor.vertical_blocks.set(true);
    // Columns 0 to 3 of every line: one, two, cat.
    let mut keys = vec![
        shifted_key("down"),
        shifted_key("down"),
        shifted_key("right"),
        shifted_key("right"),
        shifted_key("right"),
        // Away from where the match ends; the block persists.
        press("end"),
        press("f7"),
        pause(),
    ];
    keys.extend(typed("cat"));
    keys.extend([set_dialog("scope", 1), press("enter"), pause()]);
    assert_eq!(searched(keys, cursor_of), (2, 3));
    // Columns 0 to 3 of the first two lines hold no cat, though the lines do.
    let mut keys = vec![
        shifted_key("down"),
        shifted_key("right"),
        shifted_key("right"),
        shifted_key("right"),
        press("f7"),
        pause(),
    ];
    keys.extend(typed("cat"));
    keys.extend([set_dialog("scope", 1), press("enter"), pause()]);
    let said = searched(keys, |context| {
        modal_look(context).map(|(_, prompt)| prompt)
    });
    assert_eq!(said, Some("Search string not found".to_string()));
}

/// A stream block from just after line 0's `c` to just after line 2's `ca`,
/// then F7 for `cat` in it, `direction` 0 or 1.
fn in_a_partial_block(direction: i64) -> Vec<Action> {
    let mut keys = rights(5);
    keys.extend([
        shifted_key("down"),
        shifted_key("down"),
        shifted_key("left"),
        shifted_key("left"),
        shifted_key("left"),
        press("f7"),
        pause(),
    ]);
    keys.extend(typed("cat"));
    keys.extend([
        set_dialog("scope", 1),
        set_dialog("direction", direction),
        press("enter"),
        pause(),
    ]);
    keys
}

#[test]
fn a_stream_block_searches_from_its_start_and_to_its_end() {
    // Forward: line 0's cat starts before the block.
    assert_eq!(searched(in_a_partial_block(0), cursor_of), (1, 7));
    // Backward: line 2's cat ends after it.
    assert_eq!(searched(in_a_partial_block(1), cursor_of), (1, 4));
}

#[test]
fn a_search_ends_the_typing_run() {
    let mut keys = typed("x");
    keys.extend(find_cat());
    keys.extend(typed("y"));
    keys.push(with("backspace", false, true));
    let text = searched(keys, |context| editor(&context.tree).encode());
    assert_eq!(text, b"xone cat\ntwo Cat\ncat three\n");
}

#[test]
fn a_moved_cursor_searches_from_where_it_is() {
    let mut keys = find_cat();
    // Off the lit match, down onto line 1's end.
    keys.extend([press("down"), alt("f7"), pause()]);
    assert_eq!(searched(keys, cursor_of), (1, 4));
}

#[test]
fn the_match_stays_lit_only_while_the_cursor_does() {
    let mut keys = find_cat();
    keys.push(press("left"));
    let lit = searched(keys, |context| {
        let editor = editor(&context.tree);
        editor.found_columns(&editor.text_lines(), 0)
    });
    assert_eq!(lit, None);
}

#[test]
fn the_match_is_painted_in_the_block_s_colour() {
    use navkit::Surface as _;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), SEARCH_TEXT).unwrap();
    let mut app = quiet_navigator(&root);
    let mut actions = edit_text();
    actions.extend(find_cat());
    run_app(&mut app, actions).unwrap();
    let buffer = desktop(&mut app);
    let tree = &app.context.tree;
    let window = editor_window(tree).unwrap();
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    let selected = tree.geometry(editor).part_style("selected", &[], &[]);
    let mut lit = String::new();
    for y in 0..buffer.height {
        for x in 0..buffer.width {
            let cell = buffer.get(x, y);
            if cell.style == selected {
                lit.push_str(&cell.text);
            }
        }
    }
    assert_eq!(lit, "cat");
}

#[test]
fn ok_in_replace_replaces_one_and_asks_no_more() {
    let mut keys = vec![with("f7", true, false), pause()];
    keys.extend(typed("cat"));
    keys.push(press("tab"));
    keys.extend(typed("dog"));
    keys.extend([press("enter"), pause(), box_shown(), alt("y"), pause()]);
    let (modal, text) = searched(keys, |context| {
        (
            context.tree.modal().is_some(),
            editor(&context.tree).encode(),
        )
    });
    assert!(!modal);
    assert_eq!(text, b"one dog\ntwo Cat\ncat three\n");
}

#[test]
fn selected_text_with_no_block_searches_nothing_and_says_nothing() {
    let mut keys = vec![press("f7"), pause()];
    keys.extend(typed("cat"));
    keys.extend([set_dialog("scope", 1), press("enter"), pause()]);
    let (modal, at) = searched(keys, |context| {
        (context.tree.modal().is_some(), cursor_of(context))
    });
    assert_eq!((modal, at), (false, (0, 0)));
}

#[test]
fn all_counts_the_one_it_answered() {
    let keys = vec![
        with("f7", true, false),
        pause(),
        replace_cat_with_dog(),
        alt("a"),
        pause(),
        alt("a"),
        pause(),
        pause(),
    ];
    let said = searched(keys, |context| {
        modal_look(context).map(|(_, prompt)| prompt)
    });
    assert_eq!(said, Some("3 replaces made".to_string()));
}

#[test]
fn nothing_found_puts_a_cursor_past_the_end_at_the_end() {
    let mut keys = vec![press("end"), press("right"), press("f7"), pause()];
    keys.extend(typed("dog"));
    keys.extend([press("enter"), pause(), press("enter"), pause()]);
    assert_eq!(searched(keys, cursor_of), (0, 7));
}

#[test]
fn replace_without_prompting_and_without_change_all_replaces_one() {
    let mut keys = vec![with("f7", true, false), pause(), replace_cat_with_dog()];
    keys.extend([set_dialog("options", 0), press("enter"), pause(), pause()]);
    let text = searched(keys, |context| editor(&context.tree).encode());
    assert_eq!(text, b"one dog\ntwo Cat\ncat three\n");
}

#[test]
fn no_passes_a_match_by_and_the_next_is_asked() {
    let keys = vec![
        with("f7", true, false),
        pause(),
        replace_cat_with_dog(),
        alt("a"),
        pause(),
        alt("n"),
        pause(),
        alt("y"),
        pause(),
        press("escape"),
        pause(),
    ];
    let text = searched(keys, |context| editor(&context.tree).encode());
    assert_eq!(text, b"one cat\ntwo dog\ncat three\n");
}

#[test]
fn from_cursor_searches_from_the_cursor() {
    let mut keys = vec![press("down"), press("f7"), pause()];
    keys.extend(typed("cat"));
    keys.extend([set_dialog("origin", 1), press("enter"), pause()]);
    assert_eq!(searched(keys, cursor_of), (1, 7));
}

#[test]
fn what_was_looked_for_joins_the_history() {
    searched(find_cat(), |_| ());
    // The thread's store, which the run above wrote to.
    let texts = navml::history::shared().borrow().entries("find_text");
    assert_eq!(texts.first().map(String::as_str), Some("cat"));
}

#[test]
fn the_dialogs_open_as_the_last_search_left_them() {
    let mut keys = vec![with("f7", true, false), pause(), replace_cat_with_dog()];
    keys.extend([
        set_dialog("direction", 1),
        press("escape"),
        pause(),
        with("f7", true, false),
        pause(),
        replace_cat_with_dog(),
        set_dialog("direction", 1),
        alt("k"),
        pause(),
        press("escape"),
        pause(),
        with("f7", true, false),
        pause(),
    ]);
    let (new, sel) = searched(keys, |context| {
        let dialog = find_dialog(context);
        let (new, direction) = (dialog.new, dialog.direction);
        let sel = context
            .tree
            .find::<navml::widgets::dialog::cluster::Cluster>(direction)
            .unwrap()
            .sel
            .get_untracked();
        (field_text(context, new), sel)
    });
    assert_eq!((new.as_str(), sel), ("dog", 1));
}

// -- Alt+J/R/L/C: paragraph formatting ----------------------------------------------------------

const PARAGRAPH: &[u8] = b"aaa bbb\nccc  ddd eee\nfff\nnext\n";

fn margins(left: i32, right: i32, paragraph: i32) {
    let editor = &crate::settings::shared().editor;
    editor.left_margin.set(left);
    editor.right_margin.set(right);
    editor.paragraph.set(paragraph);
}

fn three_lines_then(keys: Vec<Action>) -> Vec<Action> {
    let mut all = vec![
        shifted_key("down"),
        shifted_key("down"),
        shifted_key("down"),
    ];
    all.extend(keys);
    all
}

#[test]
fn alt_j_justifies_the_block_as_one_paragraph() {
    margins(0, 12, 2);
    let seen = text_editor(PARAGRAPH, three_lines_then(vec![alt("j")]));
    assert_eq!(seen.text, b"  aaa    bbb\nccc  ddd eee\nfff\nnext\n");
    assert_eq!(seen.block, Some((Pos::new(0, 0), Pos::new(3, 0))));
    assert_eq!(seen.cursor, (0, 0));
}

#[test]
fn formatting_is_one_undo_step() {
    margins(2, 40, 5);
    let seen = text_editor(PARAGRAPH, three_lines_then(vec![alt("l")]));
    assert_eq!(seen.text, b"  aaa bbb ccc ddd eee fff\nnext\n");
    let seen = text_editor(
        PARAGRAPH,
        three_lines_then(vec![alt("l"), with("backspace", false, true)]),
    );
    assert_eq!(seen.text, PARAGRAPH);
}

#[test]
fn ctrl_b_r_is_right() {
    margins(0, 10, 5);
    let mut keys = vec![shifted_key("end"), ctrl("b")];
    keys.extend(typed("r"));
    let seen = text_editor(b"ab cd\n", keys);
    assert_eq!(seen.text, b"     ab cd\n");
}

#[test]
fn a_column_block_formats_nothing() {
    use crate::widgets::editor::commands::FJustify;
    use navkit::Widget as _;
    crate::settings::shared().editor.vertical_blocks.set(true);
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), PARAGRAPH).unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([shifted_key("right"), shifted_key("down")]);
    actions.push(record(&seen, |context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let id = tree.get::<EditWindow>(window).unwrap().editor;
        let editor = tree.get::<FileEditor>(id).unwrap();
        (
            navkit::reactive::untracked(|| editor.rectangle()).is_some(),
            editor.enables(id, tree, &FJustify),
        )
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], (true, false));
}

/// Run `command` from wherever a key would, as Python spawns `run_command`.
fn run_command(command: impl navkit::commands::Command + Clone + Send + 'static) -> Action {
    Action::call(move |context| {
        let tree = &mut context.tree;
        let origin = tree.origin().unwrap();
        tree.emit_soon(origin, command.clone());
    })
}

/// The open *Format Margins*' three fields.
fn margins_fields(context: &AppContext) -> [WidgetId; 3] {
    let modal = context.tree.modal().expect("a dialog");
    let dialog = context
        .tree
        .get::<crate::widgets::editor::margins_dialog::MarginsDialog>(modal)
        .expect("a MarginsDialog");
    [dialog.left, dialog.right, dialog.indent]
}

/// Fills *Format Margins* in with `texts`.
fn fill_margins(texts: [&'static str; 3]) -> Action {
    Action::call(move |context| {
        for (field, text) in margins_fields(context).into_iter().zip(texts) {
            context
                .tree
                .get::<navml::widgets::dialog::field::Field>(field)
                .unwrap()
                .value
                .set(text.to_string());
        }
    })
}

/// *Format Margins* filled with `texts`, then `keys`: the dialog's title
/// and the editor's margins after.
fn set_margins_with(
    texts: [&'static str; 3],
    keys: Vec<Action>,
) -> (Option<String>, (i64, i64, i64)) {
    use crate::widgets::editor::commands::SetMargins;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), PARAGRAPH).unwrap();
    let mut app = quiet_navigator(&root);
    let titles = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([run_command(SetMargins), pause()]);
    actions.push(record(&titles, |context| {
        modal_look(context).map(|(title, _)| title)
    }));
    actions.push(fill_margins(texts));
    actions.extend(keys);
    actions.push(pause());
    actions.push(record(&after, |context| {
        editor(&context.tree).margins.get()
    }));
    run_app(&mut app, actions).unwrap();
    let title = titles.lock().unwrap().remove(0);
    let margins = after.lock().unwrap().remove(0);
    (title, margins)
}

#[test]
fn format_margins_sets_this_editors_margins() {
    let (title, margins) = set_margins_with(["4", "30", "x"], vec![press("enter")]);
    assert_eq!(title.as_deref(), Some("Format Margins"));
    // "x" left the indent as it was.
    let paragraph = i64::from(crate::settings::shared().editor.paragraph.get_untracked());
    assert_eq!(margins, (4, 30, paragraph));
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn a_block_ending_inside_a_line_takes_that_line() {
    margins(0, 40, 5);
    let seen = text_editor(
        PARAGRAPH,
        vec![
            shifted_key("down"),
            shifted_key("down"),
            shifted_key("right"),
            alt("l"),
        ],
    );
    assert_eq!(seen.text, b"aaa bbb ccc ddd eee fff\nnext\n");
}

#[test]
fn the_new_lines_break_as_the_text_does() {
    margins(0, 5, 0);
    let seen = text_editor(
        b"aaa bbb\r\nccc\r\nx\r\n",
        vec![shifted_key("down"), shifted_key("down"), alt("l")],
    );
    assert_eq!(seen.text, b"aaa\r\nbbb\r\nccc\r\nx\r\n");
}

#[test]
fn a_block_with_no_words_leaves_no_block() {
    margins(0, 40, 5);
    let seen = text_editor(
        b"   \n\nx\n",
        vec![shifted_key("down"), shifted_key("down"), alt("l")],
    );
    assert_eq!(seen.text, b"\nx\n");
    assert_eq!(seen.block, None);
}

#[test]
fn a_last_line_without_a_break_ends_the_block_at_the_text_s_end() {
    margins(0, 10, 5);
    let seen = text_editor(b"ab cd", vec![shifted_key("end"), alt("r")]);
    assert_eq!(seen.text, b"     ab cd");
    assert_eq!(seen.block, Some((Pos::new(0, 0), Pos::new(0, 10))));
}

#[test]
fn every_key_formats_its_own_way() {
    margins(0, 10, 2);
    let line = |keys: Vec<Action>| {
        let mut all = vec![shifted_key("end")];
        all.extend(keys);
        text_editor(b"ab cd\n", all).text
    };
    let ctrl_b = |letter: &str| {
        let mut keys = vec![ctrl("b")];
        keys.extend(typed(letter));
        keys
    };
    let (right, center, justify, left) = (
        b"     ab cd\n".to_vec(),
        b"  ab cd\n".to_vec(),
        b"  ab cd\n".to_vec(),
        b"ab cd\n".to_vec(),
    );
    assert_eq!(line(vec![alt("r")]), right);
    assert_eq!(line(vec![alt("c")]), center);
    assert_eq!(line(vec![alt("j")]), justify);
    assert_eq!(line(vec![alt("l")]), left);
    assert_eq!(line(ctrl_b("c")), center);
    assert_eq!(line(ctrl_b("j")), justify);
}

#[test]
fn a_hidden_block_is_not_formatted() {
    margins(0, 10, 5);
    let seen = text_editor(b"ab cd\n", vec![shifted_key("end"), alt("h"), alt("r")]);
    assert_eq!(seen.text, b"ab cd\n");
}

#[test]
fn format_margins_puts_impossible_margins_right_and_reads_a_sign() {
    let (_, margins) = set_margins_with(["30", "20", "-4"], vec![press("enter")]);
    assert_eq!(margins, (0, 20, 0));
}

#[test]
fn format_margins_opens_on_the_editor_s_with_the_left_selected() {
    use crate::widgets::editor::commands::SetMargins;
    margins(1, 30, 3);
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), PARAGRAPH).unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.extend([run_command(SetMargins), pause()]);
    actions.push(record(&seen, |context| {
        let modal = context.tree.modal().unwrap();
        let message = context
            .tree
            .get::<crate::widgets::editor::margins_dialog::MarginsDialog>(modal)
            .unwrap()
            .markup
            .base
            .message;
        let texts: Vec<String> = margins_fields(context)
            .into_iter()
            .map(|field| {
                context
                    .tree
                    .get::<navml::widgets::dialog::field::Field>(field)
                    .unwrap()
                    .value
                    .get_untracked()
            })
            .collect();
        (
            texts,
            context.tree.geometry(message).visible.get_untracked(),
        )
    }));
    actions.extend(typed("6"));
    actions.extend([press("enter"), pause()]);
    let after = Arc::new(Mutex::new(Vec::new()));
    actions.push(record(&after, |context| {
        editor(&context.tree).margins.get()
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (
            vec!["1".to_string(), "30".to_string(), "3".to_string()],
            false
        )
    );
    // Typing replaced the selected left margin.
    assert_eq!(after.lock().unwrap()[0], (6, 30, 3));
}

#[test]
fn formatting_is_disabled_while_the_block_is_hidden() {
    use crate::widgets::editor::commands::FLeft;
    use navkit::Widget as _;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"ab cd\n").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let enabled = |seen: &Arc<Mutex<Vec<bool>>>| {
        record(seen, |context| {
            let tree = &context.tree;
            let window = editor_window(tree).unwrap();
            let id = tree.get::<EditWindow>(window).unwrap().editor;
            tree.get::<FileEditor>(id)
                .unwrap()
                .enables(id, tree, &FLeft)
        })
    };
    let mut actions = edit_text();
    actions.push(enabled(&seen));
    actions.push(shifted_key("end"));
    actions.push(enabled(&seen));
    actions.push(alt("h"));
    actions.push(enabled(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [false, true, false]);
}

// -- Auto wrap and Justify on wrap --------------------------------------------------------------

const FOX: &[u8] = b"the quick brown fox\n";

fn wrapping(justify: bool) {
    let editor = &crate::settings::shared().editor;
    editor.autowrap.set(true);
    editor.justify_on_wrap.set(justify);
    margins(0, 20, 5);
}

fn at_the_end_typed(text: &str) -> Vec<Action> {
    let mut keys = vec![press("end")];
    keys.extend(typed(text));
    keys
}

#[test]
fn typing_past_the_margin_wraps_with_auto_wrap() {
    wrapping(false);
    let seen = text_editor(FOX, at_the_end_typed(" jumps"));
    assert_eq!(seen.text, b"the quick brown fox\njumps\n");
    assert_eq!(seen.cursor, (1, 5));
}

#[test]
fn without_auto_wrap_the_line_just_grows() {
    margins(0, 20, 5);
    let seen = text_editor(FOX, at_the_end_typed(" jumps"));
    assert_eq!(seen.text, b"the quick brown fox jumps\n");
}

#[test]
fn justify_on_wrap_widens_the_line_left_behind() {
    wrapping(true);
    let seen = text_editor(FOX, at_the_end_typed(" jumps"));
    assert_eq!(seen.text, b"the  quick brown fox\njumps\n");
}

#[test]
fn one_undo_takes_the_wrap_back_and_keeps_the_typing() {
    wrapping(false);
    let mut keys = at_the_end_typed(" j");
    keys.push(with("backspace", false, true));
    let seen = text_editor(FOX, keys);
    assert_eq!(seen.text, b"the quick brown fox j\n");
}

#[test]
fn editor_options_switch_and_tick_both() {
    use crate::widgets::editor::commands::{SwitchSave, SwitchWrap};
    use navkit::Widget as _;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"x\n").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    type Ticks = Arc<Mutex<Vec<(Option<bool>, Option<bool>)>>>;
    let look = |seen: &Ticks| {
        record(seen, |context| {
            let tree = &context.tree;
            let window = editor_window(tree).unwrap();
            let id = tree.get::<EditWindow>(window).unwrap().editor;
            let editor = tree.get::<FileEditor>(id).unwrap();
            (
                editor.checks(id, tree, &SwitchSave),
                editor.checks(id, tree, &SwitchWrap),
            )
        })
    };
    let mut actions = edit_text();
    actions.push(look(&seen));
    actions.extend([
        run_command(SwitchSave),
        pause(),
        run_command(SwitchWrap),
        pause(),
    ]);
    actions.push(look(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [(Some(false), Some(false)), (Some(true), Some(true))]
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn typing_before_the_margin_does_not_wrap_a_long_line() {
    wrapping(false);
    let mut keys = vec![press("home")];
    keys.extend(typed("x"));
    let seen = text_editor(b"the quick brown fox jumps\n", keys);
    assert_eq!(seen.text, b"xthe quick brown fox jumps\n");
}

#[test]
fn typing_inside_a_word_past_the_margin_keeps_the_cursor_in_it() {
    wrapping(false);
    let mut keys = vec![press("home")];
    keys.extend(rights(22));
    keys.extend(typed("x"));
    let seen = text_editor(b"the quick brown fox jumps over\n", keys);
    assert_eq!(seen.text, b"the quick brown fox\njuxmps over\n");
    assert_eq!(seen.cursor, (1, 3));
}

#[test]
fn a_wrap_breaks_the_line_as_the_text_does() {
    wrapping(false);
    let seen = text_editor(b"the quick brown fox\r\n", at_the_end_typed(" jumps"));
    assert_eq!(seen.text, b"the quick brown fox\r\njumps\r\n");
}

#[test]
fn a_wrap_can_leave_the_cursor_on_its_line() {
    // Three tabs put the cursor's column past the margin while its index is
    // still inside what stays.
    wrapping(false);
    let mut keys = vec![press("home")];
    keys.extend(rights(4));
    keys.extend(typed("z"));
    let line = format!("\t\t\taa {}\n", "b".repeat(25));
    let seen = text_editor(line.as_bytes(), keys);
    assert_eq!(
        seen.text,
        format!("\t\t\taza\n{}\n", "b".repeat(25)).into_bytes()
    );
    assert_eq!(seen.cursor.0, 0);
}

// -- AutoBrackets ---------------------------------------------------------------------------------

fn auto_brackets() {
    crate::settings::shared().editor.auto_brackets.set(true);
}

#[test]
fn auto_brackets_types_the_pair_with_the_cursor_between() {
    auto_brackets();
    let mut keys = vec![press("end")];
    keys.extend(typed("("));
    keys.extend(typed("x"));
    assert_eq!(text_editor(b"f\n", keys).text, b"f(x)\n");
    let mut keys = vec![press("right")];
    keys.extend(typed("["));
    keys.extend(typed("{"));
    // Before a blank, a pair; then before its own "]", which is no blank, "{"
    // alone -- DN's rule.
    assert_eq!(text_editor(b"a b\n", keys).text, b"a[{] b\n");
}

#[test]
fn before_a_word_or_in_overwrite_the_bracket_stays_single() {
    auto_brackets();
    assert_eq!(text_editor(b"word\n", typed("(")).text, b"(word\n");
    let mut keys = vec![press("insert")];
    keys.extend(typed("("));
    assert_eq!(text_editor(b"ab\n", keys).text, b"(b\n");
}

#[test]
fn without_auto_brackets_nothing_is_added() {
    let mut keys = vec![press("end")];
    keys.extend(typed("("));
    assert_eq!(text_editor(b"f\n", keys).text, b"f(\n");
}

#[test]
fn auto_brackets_switches_and_is_ticked() {
    use crate::widgets::editor::commands::SwitchBrackets;
    use navkit::Widget as _;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"x\n").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<Option<bool>>>>| {
        record(seen, |context| {
            let tree = &context.tree;
            let window = editor_window(tree).unwrap();
            let id = tree.get::<EditWindow>(window).unwrap().editor;
            tree.get::<FileEditor>(id)
                .unwrap()
                .checks(id, tree, &SwitchBrackets)
        })
    };
    let mut actions = edit_text();
    actions.push(look(&seen));
    actions.extend([run_command(SwitchBrackets), pause()]);
    actions.push(look(&seen));
    // Beyond Python's: a second switch turns it off again.
    actions.extend([run_command(SwitchBrackets), pause()]);
    actions.push(look(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [Some(false), Some(true), Some(false)]
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn overwrite_at_a_line_s_end_types_the_bracket_alone() {
    auto_brackets();
    let mut keys = vec![press("end"), press("insert")];
    keys.extend(typed("("));
    assert_eq!(text_editor(b"ab\n", keys).text, b"ab(\n");
}

#[test]
fn a_brace_is_paired_too() {
    auto_brackets();
    let mut keys = vec![press("end")];
    keys.extend(typed("{"));
    assert_eq!(text_editor(b"f\n", keys).text, b"f{}\n");
}

// -- DN's MakeEnter and MakeBack: the rest of autoindent --------------------------------------------

/// Keys putting the cursor on `line`, `col` from the top-left.
fn at(line: usize, col: usize) -> Vec<Action> {
    let mut keys: Vec<Action> = (0..line).map(|_| press("down")).collect();
    keys.extend(rights(col));
    keys
}

/// `at` then `keys`.
fn at_then(line: usize, col: usize, keys: &[&str]) -> Vec<Action> {
    let mut all = at(line, col);
    all.extend(keys.iter().map(|key| press(key)));
    all
}

#[test]
fn enter_inside_the_indent_gives_the_whole_lines_indent() {
    let seen = text_editor(b"    foo\n", at_then(0, 2, &["enter"]));
    assert_eq!(seen.text, b"\n    foo\n");
    assert_eq!(seen.cursor, (1, 4));
}

#[test]
fn enter_drops_the_moved_parts_blanks_and_the_lines_trailing_ones() {
    let seen = text_editor(b"    a   b   \n", at_then(0, 5, &["enter"]));
    assert_eq!(seen.text, b"    a\n    b\n");
    assert_eq!(seen.cursor, (1, 4));
}

#[test]
fn without_autoindent_the_moved_part_keeps_its_blanks_and_the_cursor_starts_the_line() {
    crate::settings::shared().editor.auto_indent.set(false);
    let seen = text_editor(b"  a  b\n", at_then(0, 3, &["enter"]));
    assert_eq!(seen.text, b"  a\n  b\n");
    assert_eq!(seen.cursor, (1, 0));
}

#[test]
fn enter_in_overwrite_goes_to_the_next_line_and_adds_one_at_the_end() {
    let seen = text_editor(
        b"ab\ncd",
        vec![press("insert"), press("right"), press("enter")],
    );
    assert_eq!(seen.text, b"ab\ncd");
    assert_eq!(seen.cursor, (1, 0));
    let seen = text_editor(
        b"ab\ncd",
        vec![press("insert"), press("down"), press("enter")],
    );
    assert_eq!(seen.text, b"ab\ncd\n");
    assert_eq!(seen.cursor, (2, 0));
}

#[test]
fn backspace_mid_indent_deletes_one_blank() {
    let seen = text_editor(b"a\n    b\n", at_then(1, 2, &["backspace"]));
    assert_eq!(seen.text, b"a\n   b\n");
    assert_eq!(seen.cursor.1, 1);
}

#[test]
fn backspace_with_no_shallower_line_above_or_on_the_first_line_is_plain() {
    let seen = text_editor(b"    a\n    b\n", at_then(1, 4, &["backspace"]));
    assert_eq!(seen.text, b"    a\n   b\n");
    let seen = text_editor(b"    a\n", at_then(0, 4, &["backspace"]));
    assert_eq!(seen.text, b"   a\n");
}

#[test]
fn the_indent_backspace_leaves_is_written_in_spaces() {
    let seen = text_editor(
        b"  x\n\t\tb\n",
        vec![
            press("down"),
            press("end"),
            press("home"),
            press("right"),
            press("right"),
            press("backspace"),
        ],
    );
    assert_eq!(seen.text, b"  x\n  b\n");
    assert_eq!(seen.cursor.1, 2);
}

#[test]
fn autoindent_and_backspace_indents_switch_and_are_ticked() {
    use crate::widgets::editor::commands::{SwitchBack, SwitchIndent};
    use navkit::Widget as _;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"x\n").unwrap();
    let mut app = quiet_navigator(&root);
    type Ticks = Arc<Mutex<Vec<(Option<bool>, Option<bool>)>>>;
    let seen: Ticks = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Ticks| {
        record(seen, |context| {
            let tree = &context.tree;
            let window = editor_window(tree).unwrap();
            let id = tree.get::<EditWindow>(window).unwrap().editor;
            let editor = tree.get::<FileEditor>(id).unwrap();
            (
                editor.checks(id, tree, &SwitchIndent),
                editor.checks(id, tree, &SwitchBack),
            )
        })
    };
    let mut actions = edit_text();
    actions.push(look(&seen));
    actions.extend([
        run_command(SwitchIndent),
        pause(),
        run_command(SwitchBack),
        pause(),
    ]);
    actions.push(look(&seen));
    // Beyond Python's: a second switch turns them on again.
    actions.extend([
        run_command(SwitchIndent),
        pause(),
        run_command(SwitchBack),
        pause(),
    ]);
    actions.push(look(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (Some(true), Some(true)),
            (Some(false), Some(false)),
            (Some(true), Some(true))
        ]
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn enter_keeps_a_tab_before_the_cursor() {
    // Only trailing spaces go, as DN's `DelSpaces`; a tab stays.
    let seen = text_editor(b"a\tb\n", at_then(0, 2, &["enter"]));
    assert_eq!(seen.text, b"a\t\nb\n");
}

#[test]
fn a_moved_part_of_a_tab_alone_leaves_the_new_line_empty() {
    let seen = text_editor(b"    a\t\n", at_then(0, 5, &["enter"]));
    assert_eq!(seen.text, b"    a\n\n");
    assert_eq!(seen.cursor, (1, 4));
}

#[test]
fn enter_at_an_indented_line_s_end_waits_at_the_indent() {
    let seen = text_editor(b"    a\n", at_then(0, 5, &["enter"]));
    assert_eq!(seen.text, b"    a\n\n");
    assert_eq!(seen.cursor, (1, 4));
}

#[test]
fn backspace_inside_a_tab_of_a_blank_line_is_the_plain_one() {
    // Inside the first tab: the plain Backspace takes it, where the indent's
    // would have gone back to column 0 and deleted nothing.
    let keys = vec![
        Action::call(|context| {
            let editor = editor(&context.tree);
            editor.line.set(1);
            editor.col.set(2);
        }),
        press("backspace"),
    ];
    let seen = text_editor(b"a\n\t\t\n", keys);
    assert_eq!(seen.text, b"a\n\t\n");
}

// -- F6: duplicate line -------------------------------------------------------

#[test]
fn f6_puts_a_copy_of_the_line_under_it_and_the_cursor_stays() {
    let seen = text_editor(b"one\r\ntwo\r\n", vec![press("right"), press("f6")]);
    assert_eq!(seen.text, b"one\r\none\r\ntwo\r\n");
    assert_eq!(seen.cursor, (0, 1));
}

#[test]
fn the_last_line_without_an_ending_is_copied_too_and_undo_takes_it_back() {
    let seen = text_editor(b"a\nlast", vec![press("down"), press("f6")]);
    assert_eq!(seen.text, b"a\nlast\nlast");
    let seen = text_editor(
        b"a\nlast",
        vec![press("down"), press("f6"), with("backspace", false, true)],
    );
    assert_eq!(seen.text, b"a\nlast");
}

// Beyond Python's: what mutations showed uncaught.

#[test]
fn the_line_keeps_its_ending_and_the_copy_takes_the_files_usual_one() {
    let seen = text_editor(b"a\r\nb\nc\n", vec![press("f6")]);
    assert_eq!(seen.text, b"a\na\r\nb\nc\n");
}

#[test]
fn f6_ends_the_typing_run_before_it() {
    let seen = text_editor(
        b"a\n",
        vec![letter('x'), press("f6"), with("backspace", false, true)],
    );
    assert_eq!(seen.text, b"xa\n");
}

// -- the word's and the line's case -------------------------------------------

#[test]
fn ctrl_bracket_keys_change_the_case_of_the_word_at_the_cursor() {
    let seen = text_editor(
        b"one two.three\n",
        then(vec![at(0, 5), vec![with("[", true, false)]]),
    );
    assert_eq!(seen.text, b"one TWO.three\n");
    assert_eq!(seen.cursor, (0, 5));
    let seen = text_editor(b"ONE TWO\n", vec![with("]", true, false)]);
    assert_eq!(seen.text, b"one TWO\n");
    let seen = text_editor(b"oNE two\n", vec![with("\\", true, false)]);
    assert_eq!(seen.text, b"One two\n");
}

#[test]
fn the_word_just_behind_the_cursor_counts() {
    let seen = text_editor(
        b"abc def\n",
        then(vec![at(0, 3), vec![with("/", false, true)]]),
    );
    assert_eq!(seen.text, b"Abc def\n");
}

#[test]
fn with_shift_or_the_line_command_the_whole_line_changes_and_loses_its_trailing_blanks() {
    let seen = text_editor(b"abc def  \n", vec![chord("[", true, true, false)]);
    assert_eq!(seen.text, b"ABC DEF\n");
}

#[test]
fn a_blank_line_or_no_word_changes_nothing() {
    let seen = text_editor(b"   \n", vec![with("[", true, false)]);
    assert_eq!(seen.text, b"   \n");
    assert!(!seen.modified);
    let seen = text_editor(b"(x)\n", vec![with("[", true, false)]);
    assert_eq!(seen.text, b"(x)\n");
}

#[test]
fn one_undo_takes_the_change_back() {
    let seen = text_editor(
        b"abc\n",
        vec![with("[", true, false), with("backspace", false, true)],
    );
    assert_eq!(seen.text, b"abc\n");
}

// Beyond Python's: what mutations showed uncaught.

#[test]
fn the_other_line_keys_lower_and_capitalize_the_whole_line() {
    let seen = text_editor(b"ABC DEF  \n", vec![chord("]", true, true, false)]);
    assert_eq!(seen.text, b"abc def\n");
    let seen = text_editor(b"aBC dEF\n", vec![chord("\\", true, true, false)]);
    assert_eq!(seen.text, b"Abc Def\n");
}

#[test]
fn a_cursor_in_the_trailing_blanks_takes_the_word_before_them() {
    let seen = text_editor(
        b"one abc   \n",
        then(vec![at(0, 8), vec![with("[", true, false)]]),
    );
    assert_eq!(seen.text, b"one ABC\n");
}

#[test]
fn a_word_already_in_that_case_leaves_the_text_unmodified() {
    let seen = text_editor(b"ABC\n", vec![with("[", true, false)]);
    assert_eq!(seen.text, b"ABC\n");
    assert!(!seen.modified);
    let seen = text_editor(b"(x)\n", vec![with("[", true, false)]);
    assert!(!seen.modified);
}

// -- Optimal fill -------------------------------------------------------------

fn optimal_fill_on() {
    crate::settings::shared().editor.optimal_fill.set(true);
}

fn filled(line: &str) -> String {
    columns::optimal_fill(&text(line), TAB)
        .iter()
        .filter_map(|code| code.char())
        .collect()
}

#[test]
fn optimal_fill_makes_blanks_reaching_a_tab_stop_tabs() {
    assert_eq!(filled("        x"), "\tx");
    assert_eq!(filled("  a     b"), "  a\tb");
    // One blank ending a chunk stays.
    assert_eq!(filled("abc d   e"), "abc d\te");
    // A chunk the line ends inside stays.
    assert_eq!(filled("   "), "   ");
    assert_eq!(filled("a\t  b        c"), "a\t  b\t   c");
}

/// End, `!`, F2: text.txt holding `text` as written, and the editor after.
fn saved_after_typing(text: &[u8]) -> (Vec<u8>, Marked) {
    let (_directory, root) = files();
    let mut keys = vec![press("end")];
    keys.extend(typed("!"));
    keys.extend([pause(), press("f2"), pause(), settled()]);
    let seen = marked_in(&root, Some(text), keys);
    (fs::read(root.join("text.txt")).unwrap(), seen)
}

#[test]
fn f2_with_optimal_fill_writes_tabs_and_the_text_keeps_its_blanks() {
    optimal_fill_on();
    let (written, seen) = saved_after_typing(b"        x\n");
    assert_eq!(written, b"\tx!\n");
    assert_eq!(seen.text, b"        x!\n");
    assert!(!seen.modified);
}

#[test]
fn f2_with_create_backup_keeps_the_old_file_and_save_as_does_not() {
    crate::settings::shared().editor.create_backup.set(true);
    let (_directory, root) = files();
    fs::write(root.join("copy.txt"), b"old copy").unwrap();
    let mut actions = some(typed("x"));
    actions.extend(some(vec![press("f2"), pause(), settled()]));
    actions.extend(save_as_to("copy.txt"));
    actions.extend(some(vec![alt_letter('y'), pause(), settled()]));
    opened_after(&root, b"first\n", actions);
    assert_eq!(fs::read(root.join("text.txt.bak")).unwrap(), b"first\n");
    assert_eq!(fs::read(root.join("text.txt")).unwrap(), b"xfirst\n");
    assert_eq!(fs::read(root.join("copy.txt")).unwrap(), b"xfirst\n");
    assert!(!root.join("copy.txt.bak").exists());
}

#[test]
fn f2_without_create_backup_makes_none() {
    let (_directory, root) = files();
    let mut actions = some(typed("x"));
    actions.extend(some(vec![press("f2"), pause(), settled()]));
    opened_after(&root, b"first\n", actions);
    assert_eq!(fs::read(root.join("text.txt")).unwrap(), b"xfirst\n");
    assert!(!root.join("text.txt.bak").exists());
}

#[test]
fn without_optimal_fill_the_blanks_are_written_as_they_are() {
    let (written, _) = saved_after_typing(b"        x\n");
    assert_eq!(written, b"        x!\n");
}

#[test]
fn ctrl_k_w_writes_the_block_filled_too() {
    optimal_fill_on();
    let (_directory, root) = files();
    marked_in(
        &root,
        Some(b"        a\n"),
        then(vec![
            vec![shifted_key("end")],
            ctrl_k("w"),
            named("part.txt"),
        ]),
    );
    assert_eq!(std::fs::read(root.join("part.txt")).unwrap(), b"\ta");
}

#[test]
fn optimal_fill_switches_and_is_ticked() {
    use crate::widgets::editor::commands::SwitchFill;
    use navkit::Widget as _;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"x\n").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<Option<bool>>>>| {
        record(seen, |context| {
            let tree = &context.tree;
            let window = editor_window(tree).unwrap();
            let id = tree.get::<EditWindow>(window).unwrap().editor;
            tree.get::<FileEditor>(id)
                .unwrap()
                .checks(id, tree, &SwitchFill)
        })
    };
    let mut actions = edit_text();
    actions.push(look(&seen));
    actions.extend([run_command(SwitchFill), pause()]);
    actions.push(look(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some(false), Some(true)]);
}

// Beyond Python's: what mutations showed uncaught.

#[test]
fn a_lone_blank_ending_a_chunk_stays_and_two_become_a_tab() {
    assert_eq!(filled("abcdefg x"), "abcdefg x");
    assert_eq!(filled("abcdef  x"), "abcdef\tx");
}

#[test]
fn optimal_fill_stops_at_the_editors_own_tab_size() {
    optimal_fill_on();
    crate::settings::shared().editor.tab_size.set(4);
    let (written, _) = saved_after_typing(b"    x\n");
    assert_eq!(written, b"\tx!\n");
}

// -- Current line and column highlight ----------------------------------------

/// What [`editor_cells`] painted: each cell of the editor's own rows as
/// `(text, style)`, and the styles to compare with.
struct Painted {
    cells: Vec<Vec<(String, navkit::Style)>>,
    normal: navkit::Style,
    line: navkit::Style,
    line_selected: navkit::Style,
    column: navkit::Style,
}

impl Painted {
    fn at(&self, row: usize, col: usize) -> (&str, navkit::Style) {
        let (text, style) = &self.cells[row][col];
        (text.as_str(), *style)
    }
}

/// text.txt holding `text` in an editor, then `keys`: what the editor painted.
fn editor_cells(text: &[u8], keys: Vec<Action>) -> Painted {
    use navkit::Surface as _;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), text).unwrap();
    crate::settings::shared()
        .interface
        .store_editor_position
        .set(false);
    let mut app = navigator(&root);
    let mut actions = edit_text();
    actions.extend(keys);
    actions.push(pause());
    run_app(&mut app, actions).unwrap();
    let buffer = desktop(&mut app);
    let tree = &app.context.tree;
    let window = editor_window(tree).unwrap();
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    let geometry = tree.geometry(editor);
    let (ox, oy) = tree.offset(editor);
    let (x0, y0) = (ox + geometry.x.get(), oy + geometry.y.get());
    let cells = (0..geometry.height.get())
        .map(|row| {
            (0..geometry.width.get())
                .map(|col| {
                    let cell = buffer.get(x0 + col, y0 + row);
                    (cell.text.to_string(), cell.style)
                })
                .collect()
        })
        .collect();
    Painted {
        cells,
        normal: geometry.style.get(),
        line: geometry.part_style("current_line", &[], &[]),
        line_selected: geometry.part_style("current_line_selected", &[], &[]),
        column: geometry.part_style("current_column", &[], &[]),
    }
}

#[test]
fn the_current_line_is_painted_in_its_own_colour() {
    crate::settings::shared().editor.highlight_line.set(true);
    let painted = editor_cells(b"one\ntwo\n", vec![press("down")]);
    assert_eq!(painted.at(1, 0), ("t", painted.line));
    // Past the text too.
    assert_eq!(painted.at(1, 10).1, painted.line);
    assert_eq!(painted.at(0, 0), ("o", painted.normal));
}

#[test]
fn a_block_on_the_current_line_takes_current_line_selected() {
    crate::settings::shared().editor.highlight_line.set(true);
    let painted = editor_cells(b"one\n", vec![shifted_key("right")]);
    assert_eq!(painted.at(0, 0).1, painted.line_selected);
}

#[test]
fn the_current_column_is_lit_on_every_row() {
    crate::settings::shared().editor.highlight_column.set(true);
    let painted = editor_cells(b"one\ntwo\n", vec![press("right")]);
    assert_eq!(painted.at(0, 1), ("n", painted.column));
    assert_eq!(painted.at(1, 1), ("w", painted.column));
    // A row past the text.
    assert_eq!(painted.at(5, 1).1, painted.column);
    assert_eq!(painted.at(0, 0).1, painted.normal);
}

#[test]
fn neither_is_lit_by_default() {
    let painted = editor_cells(b"one\n", Vec::new());
    assert_eq!(painted.at(0, 0).1, painted.normal);
}

#[test]
fn both_highlights_switch_and_are_ticked() {
    use crate::widgets::editor::commands::{SwitchHiColumn, SwitchHiLine};
    use navkit::Widget as _;
    let (_directory, root) = files();
    fs::write(root.join("text.txt"), b"x\n").unwrap();
    let mut app = quiet_navigator(&root);
    type Ticks = Arc<Mutex<Vec<(Option<bool>, Option<bool>)>>>;
    let seen: Ticks = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Ticks| {
        record(seen, |context| {
            let tree = &context.tree;
            let window = editor_window(tree).unwrap();
            let id = tree.get::<EditWindow>(window).unwrap().editor;
            let editor = tree.get::<FileEditor>(id).unwrap();
            (
                editor.checks(id, tree, &SwitchHiLine),
                editor.checks(id, tree, &SwitchHiColumn),
            )
        })
    };
    let mut actions = edit_text();
    actions.push(look(&seen));
    actions.extend([
        run_command(SwitchHiLine),
        pause(),
        run_command(SwitchHiColumn),
        pause(),
    ]);
    actions.push(look(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [(Some(false), Some(false)), (Some(true), Some(true))]
    );
}

// Beyond Python's: in the default theme *Current line selected* is
// *Selected*'s colours, so a sheet of the test's own tells them apart.
#[test]
fn a_block_on_the_current_line_is_not_painted_selected() {
    crate::settings::shared().editor.highlight_line.set(true);
    let own_sheet = Action::call(|context| {
        let tree = &context.tree;
        let window = editor_window(tree).unwrap();
        let editor = tree.get::<EditWindow>(window).unwrap().editor;
        tree.geometry(editor).set_stylesheet(super::with_theme(
            "FileEditor::current_line_selected { fg: red; bg: green }",
        ));
    });
    let painted = editor_cells(b"one\n", vec![own_sheet, shifted_key("right")]);
    assert_ne!(painted.line_selected.bg, painted.normal.bg);
    assert_eq!(painted.at(0, 0).1, painted.line_selected);
}

// -- Lock edited files --------------------------------------------------------

/// Another program's lock on `path`, as a descriptor of its own: let go
/// when dropped.
fn hold_lock(path: &Path) -> fs::File {
    use std::os::fd::AsRawFd;
    let file = fs::File::open(path).unwrap();
    // SAFETY: the descriptor is open for as long as `file` lives.
    assert_eq!(unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) }, 0);
    file
}

/// Whether another program could take `path`'s lock now.
fn lockable(path: &Path) -> bool {
    use std::os::fd::AsRawFd;
    let file = fs::File::open(path).unwrap();
    // SAFETY: as in `hold_lock`.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

#[test]
fn a_lock_is_shared_within_the_program_and_the_last_release_frees_it() {
    use crate::editor::lock;
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("a.txt");
    fs::write(&path, b"x").unwrap();
    let (first, second) = (lock::take(&path), lock::take(&path));
    assert!(first.is_some());
    assert_eq!(first, second);
    assert!(!lockable(&path));
    // Ours: a write of our own goes ahead.
    assert!(!lock::locked_elsewhere(&path));
    lock::release(first);
    assert!(!lockable(&path));
    lock::release(second);
    assert!(lockable(&path));
    assert_eq!(lock::take(&directory.path().join("missing")), None);
}

#[test]
fn a_file_another_program_holds_is_not_written() {
    use crate::editor::lock;
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("a.txt");
    fs::write(&path, b"old").unwrap();
    let _held = hold_lock(&path);
    assert_eq!(lock::take(&path), None);
    assert!(lock::locked_elsewhere(&path));
    let error = write_file(&path, b"new").unwrap_err();
    assert!(
        error.to_string().contains("locked by another program"),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), b"old");
}

#[test]
fn with_lock_file_the_editor_holds_its_file_across_saves_until_closed() {
    crate::settings::shared().editor.lock_file.set(true);
    let (_directory, root) = files();
    let path = root.join("text.txt");
    fs::write(&path, b"first\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<bool>>>| {
        let path = path.clone();
        record(seen, move |_| lockable(&path))
    };
    let mut actions = edit_text();
    actions.push(look(&seen));
    actions.extend(typed("x"));
    actions.extend([press("f2"), pause(), settled()]);
    actions.push(look(&seen));
    actions.extend([press("escape"), pause(), pause()]);
    actions.push(look(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"xfirst\n");
    assert_eq!(*seen.lock().unwrap(), [false, false, true]);
}

#[test]
fn without_lock_file_the_editor_holds_nothing() {
    let (_directory, root) = files();
    let path = root.join("text.txt");
    fs::write(&path, b"first\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = edit_text();
    actions.push(record(&seen, move |_| lockable(&path)));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn f2_on_a_file_another_program_holds_says_so_and_keeps_the_text_changed() {
    let (_directory, root) = files();
    let path = root.join("text.txt");
    fs::write(&path, b"first\n").unwrap();
    let _held = hold_lock(&path);
    let said = Arc::new(Mutex::new(Vec::new()));
    let mut keys = typed("x");
    keys.extend([press("f2"), pause(), settled(), modal_prompt(&said)]);
    let seen = marked_in(&root, Some(b"first\n"), keys);
    let said = said.lock().unwrap()[0].clone().unwrap_or_default();
    assert!(said.contains("locked by another program"), "{said}");
    assert_eq!(fs::read(&path).unwrap(), b"first\n");
    assert!(seen.modified);
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn ctrl_k_w_appending_to_a_file_another_program_holds_writes_nothing() {
    divisor("lf");
    let (_directory, root) = files();
    let part = root.join("part.txt");
    std::fs::write(&part, b"old").unwrap();
    let _held = hold_lock(&part);
    let said = Arc::new(Mutex::new(Vec::new()));
    marked_in(
        &root,
        Some(b"new\n"),
        then(vec![
            vec![shifted_key("end")],
            ctrl_k("w"),
            named("part.txt"),
            vec![alt_letter('p'), pause(), settled(), modal_prompt(&said)],
        ]),
    );
    assert_eq!(std::fs::read(&part).unwrap(), b"old");
    let said = said.lock().unwrap()[0].clone().unwrap_or_default();
    assert!(said.contains("locked by another program"), "{said}");
}

#[test]
fn save_as_with_lock_file_holds_the_new_name() {
    crate::settings::shared().editor.lock_file.set(true);
    let (_directory, root) = files();
    let copy = root.join("copy.txt");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = save_as_to("copy.txt");
    actions.push(Some(settled()));
    let (text, copied) = (root.join("text.txt"), copy.clone());
    actions.push(Some(record(&seen, move |_| {
        (lockable(&copied), lockable(&text))
    })));
    opened_after(&root, b"first\n", actions);
    // The new name held, the old one let go.
    assert_eq!(*seen.lock().unwrap(), [(false, true)]);
}
