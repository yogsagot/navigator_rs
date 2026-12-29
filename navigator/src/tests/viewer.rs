//! F3: the file viewer -- the model in `crate::viewer` and the window around
//! it.  Python's `tests/test_viewer.py`.
//!
//! A child of `tests.rs` (Python's `test_nav.py`), so it shares that file's
//! helpers rather than repeating them.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use navkit::application::{AppContext, Application};
use navkit::testing::{Action, run_app, run_app_settling};
use navkit::{KeyEvent, WidgetId};
use navkit::{Surface, Widget};
use navml::widgets::desktop::Desktop;
use navml::widgets::dialog::control::parse_shortcut;
use navml::widgets::menu::menu_bar::MenuBar;
use navml::widgets::menu::sub_menu;
use navml::widgets::progress_bar::ProgressBar;
use tempfile::TempDir;

use super::{Captions, desktop, key_bar, manager, quiet_navigator, row_of, typed};
use crate::Navigator;
use crate::viewer::{
    CHUNK, LINE_LIMIT, SearchJob, ViewSearch, ViewSource, compile_search, cp437, dump_row,
    dump_row_bytes, group_digits, hex_row, hex_row_bytes, last_search, set_last_search,
    slow_searches,
};
use crate::widgets::viewer::commands::{SetViewFilter, SetViewMode, Unwrap};
use crate::widgets::viewer::file_viewer::{FileViewer, ViewMode};
use crate::widgets::viewer::file_window::FileWindow;
use crate::widgets::viewer::search_progress::search_progress::SearchProgress;
use crate::widgets::viewer::viewer_find_dialog::ViewerFindDialog;
use crate::widgets::{Manager, Shell};

/// `data` in a file of its own, opened.
fn make(files: &TempDir, data: &[u8]) -> ViewSource {
    let path = files.path().join("f");
    fs::write(&path, data).expect("written");
    ViewSource::new(path).expect("opened")
}

/// Every row from the top: its start and what it shows.
fn texts(source: &ViewSource, width: Option<usize>, filter: u8) -> Vec<(i64, String)> {
    let (mut rows, mut offset) = (Vec::new(), 0);
    while let Some(row) = source.line(offset, width, filter, None) {
        rows.push((offset, row.text()));
        offset = row.next;
    }
    rows
}

fn rows(list: &[(i64, &str)]) -> Vec<(i64, String)> {
    list.iter()
        .map(|(at, text)| (*at, text.to_string()))
        .collect()
}

// -- lines ----------------------------------------------------------------

#[test]
fn lines_end_at_lf_crlf_and_a_bare_cr() {
    let files = TempDir::new().unwrap();
    let source = make(&files, b"abc\r\nde\rf\n\ng");
    assert_eq!(
        texts(&source, None, 0),
        rows(&[(0, "abc"), (5, "de"), (8, "f"), (10, ""), (11, "g")])
    );
}

#[test]
fn going_up_finds_every_line_start_coming_down_found() {
    let files = TempDir::new().unwrap();
    let source = make(&files, b"abc\r\nde\rf\n\n\r\n\tg\nlast");
    let starts: Vec<i64> = texts(&source, None, 0).iter().map(|r| r.0).collect();
    for pair in starts.windows(2) {
        assert_eq!(source.prev_line_start(pair[1], None), pair[0]);
    }
    assert_eq!(source.prev_line_start(starts[0], None), 0);
    assert_eq!(
        source.prev_line_start(source.size, None),
        *starts.last().unwrap()
    );
}

#[test]
fn wrapped_rows_are_found_again_going_up() {
    let files = TempDir::new().unwrap();
    let source = make(&files, b"0123456789abcdefghij\nxy");
    let found = texts(&source, Some(6), 0);
    assert_eq!(
        found,
        rows(&[
            (0, "012345"),
            (6, "6789ab"),
            (12, "cdefgh"),
            (18, "ij"),
            (21, "xy")
        ])
    );
    let starts: Vec<i64> = found.iter().map(|r| r.0).collect();
    for pair in starts.windows(2) {
        assert_eq!(source.prev_line_start(pair[1], Some(6)), pair[0]);
    }
}

#[test]
fn a_row_that_fills_the_width_exactly_does_not_leave_an_empty_one() {
    let files = TempDir::new().unwrap();
    assert_eq!(
        texts(&make(&files, b"abcdef\ng"), Some(6), 0),
        rows(&[(0, "abcdef"), (7, "g")])
    );
}

#[test]
fn an_unwrapped_line_is_cut_at_the_limit_and_the_pieces_are_found_going_up() {
    let files = TempDir::new().unwrap();
    let mut data = vec![b'a'; (LINE_LIMIT * 2 + 10) as usize];
    data.extend_from_slice(b"\nz");
    let source = make(&files, &data);
    let starts: Vec<i64> = texts(&source, None, 0).iter().map(|r| r.0).collect();
    assert_eq!(starts, [0, LINE_LIMIT, 2 * LINE_LIMIT, 2 * LINE_LIMIT + 11]);
    assert_eq!(source.prev_line_start(starts[3], None), starts[2]);
    assert_eq!(source.prev_line_start(starts[2], None), starts[1]);
}

#[test]
fn line_start_snaps_an_offset_to_its_row() {
    let files = TempDir::new().unwrap();
    let source = make(&files, b"one\ntwo\r\nthree");
    let found: Vec<i64> = [0, 2, 3, 4, 7, 8, 9, 12]
        .iter()
        .map(|&offset| source.line_start(offset, None))
        .collect();
    assert_eq!(found, [0, 0, 0, 4, 4, 4, 9, 9]);
}

#[test]
fn the_last_page_puts_the_last_row_at_the_bottom() {
    let files = TempDir::new().unwrap();
    let source = make(&files, b"1\n2\n3\n4\n5\n");
    assert_eq!(source.last_page_top(2, None), 6);
    assert_eq!(source.last_page_top(10, None), 0);
}

#[test]
fn a_read_spanning_chunks_is_whole() {
    let files = TempDir::new().unwrap();
    let data: Vec<u8> = (0..=255u8)
        .cycle()
        .take(256 * (CHUNK as usize / 128))
        .collect();
    let source = make(&files, &data);
    let chunk = CHUNK as usize;
    assert_eq!(source.read(CHUNK - 3, 10), data[chunk - 3..chunk + 7]);
    assert_eq!(
        source.read(data.len() as i64 - 2, 10),
        data[data.len() - 2..]
    );
}

#[test]
fn a_directory_is_refused() {
    let files = TempDir::new().unwrap();
    assert!(ViewSource::new(files.path()).is_err());
}

// -- cells ----------------------------------------------------------------

#[test]
fn tabs_stop_every_eight_columns() {
    let files = TempDir::new().unwrap();
    assert_eq!(
        texts(&make(&files, b"a\tb\t\tc"), None, 0),
        rows(&[(0, "a       b               c")])
    );
}

#[test]
fn utf8_decodes_and_a_wide_character_takes_two_columns() {
    let files = TempDir::new().unwrap();
    let row = make(&files, "ä漢x".as_bytes())
        .line(0, None, 0, None)
        .unwrap();
    let chars: Vec<Option<char>> = row.cells.iter().map(|c| c.0).collect();
    assert_eq!(chars, [Some('ä'), Some('漢'), None, Some('x')]);
    let offsets: Vec<i64> = row.cells.iter().map(|c| c.1).collect();
    assert_eq!(offsets, [0, 2, 2, 5]);
}

#[test]
fn a_byte_that_is_not_utf8_is_its_cp437_glyph() {
    let files = TempDir::new().unwrap();
    assert_eq!(
        texts(&make(&files, b"\x01\xb0\xff\x7f"), None, 0),
        rows(&[(0, "☺░\u{a0}⌂")])
    );
    assert_eq!(cp437(0), ' ');
    assert_eq!(cp437(0xC4), '─');
}

#[test]
fn the_three_filters() {
    let files = TempDir::new().unwrap();
    let mut data = "a\x01ä".as_bytes().to_vec();
    data.push(0x90);
    let source = make(&files, &data);
    assert_eq!(texts(&source, None, 0), rows(&[(0, "a☺äÉ")]));
    assert_eq!(texts(&source, None, 1), rows(&[(0, "a···")]));
    assert_eq!(texts(&source, None, 2), rows(&[(0, "a·äÉ")]));
}

// -- hex and dump ---------------------------------------------------------

#[test]
fn hex_and_dump_rows_are_dos_navigators() {
    assert_eq!(hex_row_bytes(80), 17);
    assert_eq!(hex_row_bytes(12), 1);
    assert_eq!(dump_row_bytes(80), 64);
    assert_eq!(dump_row_bytes(10), 16);
    assert_eq!(
        hex_row(b"OZ\x00\x90", 0x1F0, 5, 0),
        "000001F0: 4F 5A 00 90    │ OZ.É"
    );
    assert_eq!(hex_row(b"\x01\x90", 0, 2, 1), "00000000: 01 90 │ ··");
    assert_eq!(dump_row(b"ab\x00", 0x10, 0), "00000010 ab ");
}

// -- searching ------------------------------------------------------------

#[test]
fn search_ignores_case_beyond_ascii() {
    let files = TempDir::new().unwrap();
    let (pattern, span) = compile_search("äB", false, false);
    let source = make(&files, "xxÄb yy äB".as_bytes());
    assert_eq!(source.find(&pattern, 0, false, span, None), Some((2, 3)));
    assert_eq!(source.find(&pattern, 3, false, span, None), Some((9, 3)));
    assert_eq!(
        source.find(&pattern, source.size, true, span, None),
        Some((9, 3))
    );
    assert_eq!(source.find(&pattern, 9, true, span, None), Some((2, 3)));
}

#[test]
fn case_sensitive_and_whole_words() {
    let files = TempDir::new().unwrap();
    let source = make(&files, b"Cab cab ab");
    let (pattern, span) = compile_search("cab", true, false);
    assert_eq!(source.find(&pattern, 0, false, span, None), Some((4, 3)));
    let (pattern, span) = compile_search("ab", false, true);
    assert_eq!(source.find(&pattern, 0, false, span, None), Some((8, 2)));
}

#[test]
fn a_hit_across_a_window_boundary_is_found() {
    let files = TempDir::new().unwrap();
    let window = 1024 * 1024;
    let mut data = vec![b'.'; window - 2];
    data.extend_from_slice(b"needle");
    data.extend_from_slice(&[b'.'; 10]);
    let source = make(&files, &data);
    let (pattern, span) = compile_search("needle", false, false);
    let hit = Some((window as i64 - 2, 6));
    assert_eq!(source.find(&pattern, 0, false, span, None), hit);
    assert_eq!(
        source.find(&pattern, data.len() as i64, true, span, None),
        hit
    );
}

#[test]
fn nothing_found_is_none() {
    let files = TempDir::new().unwrap();
    let (pattern, span) = compile_search("zz", false, false);
    assert_eq!(
        make(&files, b"abc").find(&pattern, 0, false, span, None),
        None
    );
}

#[test]
fn a_stopped_job_ends_the_search() {
    let files = TempDir::new().unwrap();
    let job = SearchJob::new();
    job.stop();
    let (pattern, span) = compile_search("a", false, false);
    assert_eq!(
        make(&files, b"aaa").find(&pattern, 0, false, span, Some(&job)),
        None
    );
}

/// Not Python's: what the hand-written matcher has to agree with `re`
/// on, which a regex engine would have given for free.
#[test]
fn going_backward_takes_matches_that_do_not_overlap() {
    let (pattern, _) = compile_search("aa", false, false);
    let found: Vec<(usize, usize)> = pattern.find_iter(b"aaaaa", 0).collect();
    assert_eq!(found, [(0, 2), (2, 2)]);
    let (pattern, _) = compile_search("ſ", false, false);
    assert_eq!(pattern.search(b"xs", 0), Some((1, 1)));
    assert_eq!(group_digits(1234567), "1,234,567");
    assert_eq!(group_digits(900), "900");
}

// -- the window ----------------------------------------------------------------

/// Python's `files` fixture: a directory, and a hundred lines of nine bytes.
fn files() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    let lines: String = (0..100).map(|n| format!("line {n:03}\n")).collect();
    fs::write(root.join("text.txt"), lines).unwrap();
    (directory, root)
}

/// A Navigator on `path` whose console starts no shell.
fn navigator(path: &Path) -> Application<Navigator> {
    quiet_navigator(path)
}

fn with(name: &str, ctrl: bool, shift: bool) -> Action {
    KeyEvent {
        ctrl,
        shift,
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

/// The shell of the tree `context` runs.
fn shell_in(context: &AppContext) -> &Shell {
    let root = context.tree.root().unwrap();
    context.tree.get::<Shell>(root).unwrap()
}

/// The active window, if it is a viewer.
fn opened(context: &AppContext) -> Option<WidgetId> {
    let desktop = shell_in(context).desktop;
    let window = context
        .tree
        .get::<Desktop>(desktop)?
        .active_window
        .get_untracked()?;
    context.tree.get::<FileWindow>(window).map(|_| window)
}

/// The viewer inside the active viewer window.
fn viewer(context: &AppContext) -> &FileViewer {
    let window = opened(context).expect("a viewer window");
    let viewer = context.tree.get::<FileWindow>(window).unwrap().viewer;
    context.tree.get::<FileViewer>(viewer).unwrap()
}

/// The manager in `context`'s shell.
fn manager_in(context: &AppContext) -> &Manager {
    context
        .tree
        .get::<Manager>(shell_in(context).manager)
        .unwrap()
}

/// End, F3: the text file, in a viewer.
fn view_text() -> Vec<Action> {
    vec![press("end"), press("f3"), pause()]
}

#[test]
fn f3_opens_the_file_under_the_cursor_zoomed() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.push(record(&seen, |context| {
        let window = opened(context).expect("a viewer window");
        let tree = &context.tree;
        let on = tree.find::<navml::widgets::window::Window>(window).unwrap();
        (
            on.zoomed.get(),
            on.title.get(),
            navml::widgets::window::Window::list_name(tree, window),
            tree.holds(window, tree.focused()),
        )
    }));
    run_app(&mut app, actions).unwrap();
    let path = root.join("text.txt").display().to_string();
    assert_eq!(
        seen.lock().unwrap()[0],
        (true, path.clone(), format!("View - {path}"), true)
    );
    let buffer = desktop(&mut app);
    assert!(
        row_of(&buffer, 2).contains("line 000"),
        "{}",
        row_of(&buffer, 2)
    );
    assert!(
        row_of(&buffer, 21).contains("[<=>]["),
        "{}",
        row_of(&buffer, 21)
    );
}

#[test]
fn f3_on_a_directory_opens_nothing() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("down"),
            press("f3"),
            pause(),
            record(&seen, |context| opened(context).is_none()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn the_key_bar_is_the_viewers_while_it_has_the_keyboard() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let shown: Captions = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.push(key_bar(shown.clone()));
    run_app(&mut app, actions).unwrap();
    let shown = shown.lock().unwrap();
    // `StatusDef hcView` was 81 columns wide, so at 80 F10 Menu fell off the
    // end in DOS Navigator; *Hex/Text/Dump* is one column shorter than its
    // *Hex/ASCII/Dump*, so it fits here.
    let titles: Vec<&str> = shown.iter().map(|(title, _)| title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Help",
            "(Un)Wrap",
            "Hex/Text/Dump",
            "Goto",
            "Filter",
            "Search",
            "Menu"
        ]
    );
    // Goto is hex and dump only, as DN disabled cmGotoCell in text.
    assert!(shown.iter().any(|(title, on)| title == "Goto" && !on));
}

#[test]
fn keys_move_the_view_and_f4_cycles_the_modes() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let place = Arc::new(Mutex::new(Vec::new()));
    let modes = Arc::new(Mutex::new(Vec::new()));
    let where_ = |context: &mut AppContext| {
        let viewer = viewer(context);
        (viewer.top.get(), viewer.info_text.get())
    };
    let mode = |context: &mut AppContext| viewer(context).mode.get();
    let mut actions = view_text();
    actions.extend([
        press("down"),
        press("down"),
        press("pagedown"),
        record(&place, where_),
        with("pagedown", true, false),
        record(&place, where_),
        press("f4"),
        record(&modes, mode),
        press("f4"),
        record(&modes, mode),
        press("f4"),
        record(&modes, mode),
    ]);
    run_app(&mut app, actions).unwrap();
    // Each line is nine bytes; the viewer is 19 rows, so a page is 18.
    assert_eq!(
        *place.lock().unwrap(),
        [
            (9 * 20, "[<=>][20% of 900 Bytes]".to_string()),
            (9 * 81, "[<=>][100% of 900 Bytes]".to_string()),
        ]
    );
    assert_eq!(
        *modes.lock().unwrap(),
        [ViewMode::Hex, ViewMode::Dump, ViewMode::Text]
    );
}

#[test]
fn f6_filters_and_the_info_line_says_so() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let info = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.extend([
        press("f6"),
        record(&info, |context| viewer(context).info_text.get()),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*info.lock().unwrap(), ["[<=>][0% of 900 Bytes]{ASCII}"]);
}

#[test]
fn escape_closes_it_and_the_panel_has_the_keyboard_again() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = view_text();
    actions.extend([press("escape"), pause()]);
    run_app(&mut app, actions).unwrap();
    let tree = &app.context.tree;
    assert!(
        Desktop::windows(tree, shell_of_app(&app).desktop)
            .iter()
            .all(|window| tree.get::<FileWindow>(*window).is_none())
    );
    assert_eq!(tree.focused(), Some(manager(&app).active_panel.get()));
}

/// The window used to take the keyboard as it was mounted, before the desktop
/// had saved which panel the file manager had, so closing it handed the
/// keyboard to the left one.
#[test]
fn closing_it_gives_the_keyboard_back_to_the_right_panel() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let mut actions = vec![press("tab")];
    actions.extend(view_text());
    actions.extend([press("escape"), pause()]);
    run_app(&mut app, actions).unwrap();
    let tree = &app.context.tree;
    assert!(
        Desktop::windows(tree, shell_of_app(&app).desktop)
            .iter()
            .all(|window| tree.get::<FileWindow>(*window).is_none())
    );
    assert_eq!(tree.focused(), Some(manager(&app).right));
}

fn shell_of_app(app: &Application<Navigator>) -> &Shell {
    app.hooks.shell(&app.context.tree)
}

#[test]
fn f3_closes_it_again_as_midnight_commander_does() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let shown: Captions = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.extend([key_bar(shown.clone()), press("f3"), pause()]);
    run_app(&mut app, actions).unwrap();
    let tree = &app.context.tree;
    assert!(
        Desktop::windows(tree, shell_of_app(&app).desktop)
            .iter()
            .all(|window| tree.get::<FileWindow>(*window).is_none())
    );
    assert_eq!(tree.focused(), Some(manager(&app).active_panel.get()));
    // No caption: the status line stays `StatusDef hcView`.
    let shown = shown.lock().unwrap();
    assert!(shown.iter().all(|(title, _)| title != "Close"));
    assert_eq!(shown[1].0, "(Un)Wrap");
}

#[test]
fn a_search_again_finds_the_next_hit_and_marks_it() {
    let (_directory, root) = files();
    set_last_search(Some(ViewSearch::new("LINE 050")));
    let mut app = navigator(&root);
    let hits = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.extend([
        with("f7", false, true),
        // Python's two turns, and two more: the answer crosses between the
        // loop and the task several times before the hit is marked, which a
        // loaded machine can stretch past two.
        pause(),
        pause(),
        pause(),
        pause(),
        record(&hits, |context| {
            let viewer = viewer(context);
            (viewer.hit.get(), viewer.top.get())
        }),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    assert_eq!(*hits.lock().unwrap(), [(Some((9 * 50, 8)), 9 * 50)]);
}

#[test]
fn f7_asks_and_finds() {
    let (_directory, root) = files();
    set_last_search(None);
    let mut app = navigator(&root);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let hits = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.extend([
        press("f7"),
        pause(),
        record(&asked, |context| {
            let tree = &context.tree;
            tree.modal()
                .is_some_and(|modal| tree.get::<ViewerFindDialog>(modal).is_some())
        }),
    ]);
    actions.extend(typed("line 042"));
    actions.extend([
        press("enter"),
        // Python's two turns, and two more: the answer crosses between the
        // loop and the task several times before the hit is marked, which a
        // loaded machine can stretch past two.
        pause(),
        pause(),
        pause(),
        pause(),
        record(&hits, |context| viewer(context).hit.get()),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    assert_eq!(*asked.lock().unwrap(), [true]);
    assert_eq!(*hits.lock().unwrap(), [Some((9 * 42, 8))]);
    assert_eq!(last_search(), Some(ViewSearch::new("line 042")));
}

#[test]
fn f5_goes_to_a_hex_address() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.extend([press("f4"), press("f5"), pause()]);
    actions.extend(typed("1f"));
    actions.extend([
        press("enter"),
        // Python's two turns, and two more: the answer crosses between the
        // loop and the task several times before the hit is marked, which a
        // loaded machine can stretch past two.
        pause(),
        pause(),
        pause(),
        pause(),
        record(&seen, |context| {
            let viewer = viewer(context);
            let info: String = viewer.info_text.get().chars().take(10).collect();
            (viewer.cursor.get(), info)
        }),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(0x1F, "[0000001F ".to_string())]);
}

/// A search that takes long enough to put its progress up, until `release`.
fn slow_search() -> Arc<AtomicBool> {
    slow_search_seen().0
}

/// [`slow_search`], and the jobs it held.
fn slow_search_seen() -> (Arc<AtomicBool>, Arc<Mutex<Vec<SearchJob>>>) {
    let release = Arc::new(AtomicBool::new(false));
    let jobs: Arc<Mutex<Vec<SearchJob>>> = Arc::default();
    let (held, seen) = (release.clone(), jobs.clone());
    slow_searches(Arc::new(move |job: &SearchJob, size: i64| {
        seen.lock().unwrap().push(job.clone());
        // Bounded, so a search nobody stops fails a test instead of hanging
        // it.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !(held.load(Ordering::Relaxed) || job.is_stopped()) && Instant::now() < deadline {
            job.set_position(size / 2);
            std::thread::sleep(Duration::from_millis(10));
        }
    }));
    set_last_search(Some(ViewSearch::new("line 050")));
    (release, jobs)
}

#[test]
fn quitting_during_a_search_stops_its_thread() {
    // Never released: the search's task, dropped as the loop stops, stops
    // its job -- the thread does not search on.
    let (_directory, root) = files();
    let (_release, jobs) = slow_search_seen();
    let mut app = navigator(&root);
    let started = Instant::now();
    run_app_settling(
        &mut app,
        vec![
            KeyEvent::new("end").into(),
            KeyEvent::new("f3").into(),
            Action::call(|_| {}),
            with("f7", false, true),
            Action::call(|_| {}),
            Action::call(|_| {}),
        ],
        Duration::from_millis(100),
    )
    .unwrap();
    let jobs = jobs.lock().unwrap();
    assert!(!jobs.is_empty() && jobs[0].is_stopped(), "{jobs:?}");
    assert!(started.elapsed() < Duration::from_millis(2500));
}

/// The one row widget `id` paints at its own size.
pub(super) fn painted_row(tree: &navkit::Tree, id: WidgetId) -> String {
    let frame = tree.frame(id);
    let mut buffer = navkit::ScreenBuffer::new(frame.width, 1, navkit::style::DEFAULT_STYLE);
    tree.get::<ProgressBar>(id)
        .expect("a ProgressBar")
        .render(&frame, &mut buffer);
    (0..frame.width)
        .map(|x| buffer.get(x, 0).text.to_string())
        .collect()
}

#[test]
fn a_long_search_shows_its_progress_and_finds() {
    let (_directory, root) = files();
    let release = slow_search();
    let mut app = navigator(&root);
    let boxes = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.extend([with("f7", false, true), pause(), pause(), pause()]);
    actions.push(record(&boxes, move |context| {
        let tree = &context.tree;
        let shown = tree
            .modal()
            .and_then(|modal| tree.get::<SearchProgress>(modal))
            .map(|progress| {
                let bar = tree
                    .get::<ProgressBar>(progress.bar)
                    .expect("a ProgressBar");
                (
                    bar.percent.get(),
                    painted_row(tree, progress.bar).matches('█').count(),
                )
            });
        release.store(true, Ordering::Relaxed);
        shown
    }));
    actions.extend([
        pause(),
        pause(),
        record(&after, |context| {
            (context.tree.modal().is_none(), viewer(context).hit.get())
        }),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(100)).unwrap();
    assert_eq!(*boxes.lock().unwrap(), [Some((50, 15))]);
    assert_eq!(*after.lock().unwrap(), [(true, Some((9 * 50, 8)))]);
}

#[test]
fn stop_ends_a_search_and_says_nothing() {
    let (_directory, root) = files();
    let _release = slow_search();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.extend([
        with("f7", false, true),
        pause(),
        pause(),
        pause(),
        press("escape"),
        pause(),
        pause(),
        record(&seen, |context| {
            (context.tree.modal().is_none(), viewer(context).hit.get())
        }),
    ]);
    run_app_settling(&mut app, actions, Duration::from_millis(100)).unwrap();
    // Stopped, not "not found": no message, no hit.
    assert_eq!(*seen.lock().unwrap(), [(true, None)]);
}

// -- the quick view -------------------------------------------------------------

/// The quick view as `look` sees it: whether it stands for the right panel,
/// whether it and the right panel show, its file, and whether the left
/// panel has the keyboard.
type QuickLook = (bool, bool, bool, Option<PathBuf>, bool);

fn look(seen: &Arc<Mutex<Vec<QuickLook>>>) -> Action {
    record(seen, |context| {
        let manager = manager_in(context);
        let tree = &context.tree;
        let quick = tree
            .get::<crate::widgets::viewer::quick_viewer::QuickViewer>(manager.quick)
            .unwrap();
        (
            manager.replaced.get() == Some(manager.right),
            tree.geometry(manager.quick).visible.get(),
            tree.geometry(manager.right).visible.get(),
            tree.get::<FileViewer>(quick.viewer).unwrap().path.get(),
            tree.focused() == Some(manager.left),
        )
    })
}

#[test]
fn ctrl_q_shows_the_file_under_the_cursor_in_the_passive_panel() {
    let (_directory, root) = files();
    fs::write(root.join("zz.txt"), "second file\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("down"),
            press("down"),
            with("q", true, false),
            pause(),
            look(&seen),
            press("down"),
            pause(),
            look(&seen),
            press("up"),
            press("up"),
            pause(),
            look(&seen),
            with("q", true, false),
            pause(),
            record(&after, |context| {
                let manager = manager_in(context);
                let tree = &context.tree;
                (
                    manager.replaced.get(),
                    tree.geometry(manager.quick).visible.get(),
                    tree.geometry(manager.right).visible.get(),
                )
            }),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0],
        (true, true, false, Some(root.join("text.txt")), true)
    );
    // It follows the cursor, and shows nothing for a directory.
    assert_eq!(seen[1].3, Some(root.join("zz.txt")));
    assert_eq!(seen[2].3, None);
    assert_eq!(*after.lock().unwrap(), [(None, false, true)]);
}

#[test]
fn tab_takes_the_keyboard_into_the_quick_view_and_the_keys_scroll_it() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let inside = Arc::new(Mutex::new(Vec::new()));
    let back = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            with("q", true, false),
            pause(),
            press("tab"),
            press("pagedown"),
            pause(),
            record(&inside, |context| {
                let manager = manager_in(context);
                let tree = &context.tree;
                let quick = tree
                    .get::<crate::widgets::viewer::quick_viewer::QuickViewer>(manager.quick)
                    .unwrap();
                (
                    tree.focused() == Some(quick.viewer),
                    tree.get::<FileViewer>(quick.viewer).unwrap().top.get(),
                    tree.geometry(quick.bar).visible.get(),
                )
            }),
            press("tab"),
            pause(),
            record(&back, |context| {
                let manager = manager_in(context);
                let tree = &context.tree;
                let quick = tree
                    .get::<crate::widgets::viewer::quick_viewer::QuickViewer>(manager.quick)
                    .unwrap();
                (
                    tree.focused() == Some(manager.left),
                    tree.geometry(quick.bar).visible.get(),
                )
            }),
        ],
    )
    .unwrap();
    let (focused, top, bar) = inside.lock().unwrap()[0];
    assert!(focused && top > 0 && bar, "{focused} {top} {bar}");
    assert_eq!(*back.lock().unwrap(), [(true, false)]);
}

#[test]
fn ctrl_t_swaps_the_quick_view_for_the_tree_in_the_same_place() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            with("q", true, false),
            pause(),
            with("t", true, false),
            pause(),
            record(&seen, |context| {
                let manager = manager_in(context);
                let tree = &context.tree;
                (
                    manager.replacement.get() == Some(manager.directory_tree),
                    manager.replaced.get() == Some(manager.right),
                    tree.geometry(manager.quick).visible.get(),
                    tree.geometry(manager.directory_tree).visible.get(),
                )
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, true, false, true)]);
}

/// Not Python's, whose bar takes any int: the `i32` units a scroll bar
/// counts in, an empty file included -- every manager builds its quick view
/// empty, so a zero there panicked at start.
#[test]
fn the_scroll_bar_counts_bytes_until_they_pass_an_i32() {
    use crate::widgets::viewer::file_viewer::file_viewer::{bar_offset, bar_units};
    assert_eq!(bar_units(0, 0), 0);
    assert_eq!(bar_units(900, 900), 900);
    let huge = 4 * i64::from(i32::MAX);
    assert_eq!(bar_units(huge, huge), i32::MAX);
    // Back to bytes, to within the unit: four bytes here.
    let back = bar_offset(bar_units(huge / 2, huge), huge);
    assert!((huge / 2 - 4..=huge / 2).contains(&back), "{back}");
}

/// An empty quick view with the keyboard paints its scroll bar: a size of 0
/// once divided by zero there.
#[test]
fn an_empty_quick_view_paints_its_scroll_bar() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            press("down"),
            with("q", true, false),
            pause(),
            press("tab"),
            pause(),
        ],
    )
    .unwrap();
    let buffer = desktop(&mut app);
    assert!(row_of(&buffer, 1).contains('┐') || row_of(&buffer, 1).contains('╗'));
}

#[test]
fn as_root_the_quick_view_title_is_dark_red_while_it_has_the_keyboard() {
    let _root = super::effective_uid(0);
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<_>>>| {
        record(seen, |context| {
            let quick = manager_in(context).quick;
            let title = context.tree.geometry(quick).part_style("title", &[], &[]);
            (title.fg, title.bg)
        })
    };
    run_app(
        &mut app,
        vec![
            press("end"),
            with("q", true, false),
            pause(),
            look(&seen),
            press("tab"),
            pause(),
            look(&seen),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert_ne!(seen[0].1, super::ROOT_TITLE.1);
    assert_eq!(seen[1], super::ROOT_TITLE);
}

// -- the View menu -------------------------------------------------------------

/// What the main menu bar shows, a window's menus spliced in.
fn bar_captions(context: &AppContext) -> Vec<String> {
    let tree = &context.tree;
    MenuBar::entries(tree, shell_in(context).menu)
        .into_iter()
        .map(|entry| parse_shortcut(&sub_menu::text_of(tree, entry)).0)
        .collect()
}

#[test]
fn the_view_menu_is_on_the_bar_after_file_only_while_the_viewer_is_active() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<_>>>| {
        record(seen, |context| {
            vec![
                bar_captions(context)
                    .contains(&"View".to_string())
                    .to_string(),
            ]
        })
    };
    let mut actions = vec![look(&seen)];
    actions.extend(view_text());
    actions.extend([
        record(&seen, |context| bar_captions(context)[..4].to_vec()),
        press("f9"), // the file manager comes forward
        look(&seen),
        press("f9"), // and the viewer again
        look(&seen),
        with("o", true, false), // the windows put away
        look(&seen),
        with("o", true, false),
        look(&seen),
        press("escape"), // closed
        look(&seen),
    ]);
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    let flags: Vec<&str> = seen
        .iter()
        .filter(|row| row.len() == 1)
        .map(|row| row[0].as_str())
        .collect();
    assert_eq!(flags, ["false", "false", "true", "false", "true", "false"]);
    assert_eq!(seen[1], ["≡", "File", "View", "Disk"]);
}

#[test]
fn the_view_menu_switches_the_mode_and_ticks_the_one_in_force() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.extend([
        super::alt_letter('v').into(),
        record(&seen, |context| {
            let menu = shell_in(context).menu;
            let open = context.tree.find::<MenuBar>(menu).unwrap().is_open();
            (open, None, Vec::new(), [None, None], false)
        }),
        super::letter_key('h').into(),
        pause(),
        record(&seen, |context| {
            let tree = &context.tree;
            let ticks: Vec<Option<bool>> = [ViewMode::Text, ViewMode::Hex, ViewMode::Dump]
                .into_iter()
                .map(|mode| tree.command_checked(&SetViewMode(mode)))
                .collect();
            let menu = shell_in(context).menu;
            (
                tree.find::<MenuBar>(menu).unwrap().is_open(),
                Some(viewer(context).mode.get()),
                ticks,
                [0, 1].map(|filter| tree.command_checked(&SetViewFilter(filter))),
                tree.command_enabled(&Unwrap),
            )
        }),
        // Beyond Python's: Text from hex is not the next mode F4 would give.
        super::alt_letter('v').into(),
        super::letter_key('t').into(),
        pause(),
        record(&seen, |context| {
            (
                false,
                Some(viewer(context).mode.get()),
                Vec::new(),
                [None, None],
                false,
            )
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].0, "Alt+V drops the View menu");
    let (open, mode, ticks, filter, wrap) = &seen[1];
    assert_eq!(*mode, Some(ViewMode::Hex));
    assert_eq!(*ticks, [Some(false), Some(true), Some(false)]);
    // No filter is ticked, ASCII is not.
    assert_eq!(*filter, [Some(true), Some(false)]);
    // F2 wraps text only, so its entry is greyed in hex as its key is.
    assert!(!wrap);
    assert!(!open);
    assert_eq!(seen[2].1, Some(ViewMode::Text));
}

#[test]
fn set_mode_keeps_the_offset_on_top() {
    let (_directory, root) = files();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = view_text();
    actions.push(record(&seen, |context| {
        let viewer = viewer(context);
        viewer.top.set(90);
        viewer.set_mode(ViewMode::Hex);
        viewer.set_filter(2);
        (viewer.mode.get(), viewer.cursor.get(), viewer.filter.get())
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], (ViewMode::Hex, 90, 2));
}

/// Python's `ValueError` for a mode the viewer lacks is the type's: a
/// [`ViewMode`] has no fourth value.  A filter past the three panics.
#[test]
#[should_panic(expected = "3 is not a viewer filter; there are 3")]
fn set_filter_refuses_a_filter_it_lacks() {
    let mut tree = navkit::Tree::new();
    let id = FileViewer::insert(&mut tree, navkit::Frame::default());
    tree.get::<FileViewer>(id).unwrap().set_filter(3);
}
