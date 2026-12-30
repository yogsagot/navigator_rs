//! Reading a file for the editor on a thread: *Reading file*, Cancel, and too
//! large -- Python's `test_editor_loading.py`.
//!
//! DN's `ReadBlock` (MICROED.PAS): the file read a block at a time behind
//! `WriteMsg(dlReadingFile)`, Esc between blocks, and `OutOfMemory` for a file
//! the memory left would not hold.  Python's monkeypatched `read_document`,
//! `write_file` and `SLOW_PROGRESS_DELAY` are `loading::hooks`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use navkit::application::{AppContext, Application};
use navkit::glyphs::{GLYPHS_ASCII, GLYPHS_NERD, GLYPHS_UNICODE, spinner};
use navkit::testing::{Action, run_app, run_app_settling};
use navkit::{KeyEvent, Tree, WidgetId};
use navml::widgets::desktop::Desktop;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::progress_bar::ProgressBar;
use navml::widgets::spinner::Spinner;
use tempfile::TempDir;

use super::{quiet_navigator, typed};
use crate::Navigator;
use crate::editor::buffer::EditBuffer;
use crate::editor::document::{
    Document, Ending, LineReader, Pos, decode, encode_lines, read_document, read_text, text,
};
use crate::job::{FileError, FileJob};
use crate::memory::{self, NOT_ENOUGH_MEMORY, parse_meminfo};
use crate::widgets::Shell;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::file_editor::FileEditor;
use crate::widgets::editor::loading::hooks;
use crate::widgets::file_ops::write_win::WriteWin;

// -- the reader -------------------------------------------------------------------------

/// `Document.from_bytes` as it was before the reader: the oracle.
fn old_from_bytes(data: &[u8]) -> Document {
    let (mut lines, mut endings) = (Vec::new(), Vec::new());
    let (mut start, mut index) = (0, 0);
    while index < data.len() {
        let ending = match (data[index], data.get(index + 1)) {
            (b'\r', Some(b'\n')) => Some((Ending::CarriageReturnLineFeed, 2)),
            (b'\r', _) => Some((Ending::CarriageReturn, 1)),
            (b'\n', _) => Some((Ending::LineFeed, 1)),
            _ => None,
        };
        match ending {
            Some((ending, length)) => {
                lines.push(decode(&data[start..index]));
                endings.push(ending);
                index += length;
                start = index;
            }
            None => index += 1,
        }
    }
    lines.push(decode(&data[start..]));
    endings.push(Ending::Nothing);
    // The most common ending, the first met winning a tie; LF with none.
    let mut counts: Vec<(Ending, usize)> = Vec::new();
    for &ending in endings.iter().filter(|&&ending| ending != Ending::Nothing) {
        match counts.iter_mut().find(|(seen, _)| *seen == ending) {
            Some((_, count)) => *count += 1,
            None => counts.push((ending, 1)),
        }
    }
    let mut newline = Ending::LineFeed;
    let mut best = 0;
    for (ending, count) in counts {
        if count > best {
            (newline, best) = (ending, count);
        }
    }
    Document {
        lines,
        endings,
        newline,
    }
}

/// `data` fed to a reader in pieces of `sizes`, then the rest.
fn fed(data: &[u8], sizes: &[usize]) -> Document {
    let mut reader = LineReader::new();
    let mut position = 0;
    for &size in sizes {
        let end = (position + size).min(data.len());
        reader.feed(&data[position..end]);
        position = end;
    }
    reader.feed(&data[position..]);
    reader.finish()
}

/// A small generator of its own, so the run is the same every time: no
/// allowed crate draws random numbers.
struct Draw(u64);

impl Draw {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

#[test]
fn the_reader_splits_as_from_bytes_did_however_the_bytes_are_cut() {
    let mut draw = Draw(1987);
    let alphabet: [&[u8]; 8] = [
        b"a",
        b"\r",
        b"\n",
        b"\xc3",
        b"\xa9",
        b"\xff",
        b"\xe2\x82",
        b"\xe2\x82\xac",
    ];
    for _ in 0..3000 {
        let length = draw.below(40);
        let data: Vec<u8> = (0..length)
            .flat_map(|_| alphabet[draw.below(alphabet.len())].iter().copied())
            .collect();
        let want = old_from_bytes(&data);
        assert_eq!(Document::from_bytes(&data), want, "{data:?}");
        let sizes: Vec<usize> = (0..data.len()).map(|_| 1 + draw.below(9)).collect();
        assert_eq!(fed(&data, &sizes), want, "{data:?} {sizes:?}");
    }
}

#[test]
fn the_reader_at_the_edges() {
    let cases: [(&[u8], &[usize]); 7] = [
        // CR ends one chunk, LF starts the next: one CRLF.
        (b"a\r\nb", &[2]),
        // A CR at the very end is a break of its own.
        (b"a\r", &[2]),
        (b"\r\r\n", &[1, 1]),
        (b"", &[]),
        // A tie goes to the ending met first.
        (b"x\r\ny\nz\r\nw\n", &[3]),
        (b"\r", &[1]),
        (b"no break at all", &[4, 4]),
    ];
    for (data, sizes) in cases {
        assert_eq!(fed(data, sizes), old_from_bytes(data), "{data:?}");
    }
}

#[test]
fn a_file_read_in_small_chunks_round_trips() {
    let directory = TempDir::new().unwrap();
    let cases: [&[u8]; 5] = [
        b"",
        b"one",
        b"one\r\ntwo\nthree\rfour",
        b"\n\n\r\n",
        b"tab\there\r\n\xff\xfe broken \xc3\n",
    ];
    for (index, data) in cases.into_iter().enumerate() {
        let path = directory.path().join(format!("f{index}"));
        fs::write(&path, data).unwrap();
        assert_eq!(read_document(&path, None, 3, None).unwrap().encode(), data);
        assert_eq!(read_text(&path, None, 2, None).unwrap(), decode(data));
    }
}

#[test]
fn a_stopped_read_says_it_was_stopped() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("f");
    fs::write(&path, b"line\n".repeat(100)).unwrap();
    let job = FileJob::new();
    job.stop();
    assert!(matches!(
        read_document(&path, Some(&job), 8, None),
        Err(FileError::Stopped)
    ));
}

#[test]
fn a_read_says_how_far_it_has_got() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("f");
    fs::write(&path, b"line\n".repeat(100)).unwrap();
    let job = FileJob::new();
    read_document(&path, Some(&job), 8, None).unwrap();
    assert_eq!((job.position(), job.total()), (500, 500));
}

#[test]
fn a_fifo_and_a_directory_are_refused_without_being_opened() {
    let directory = TempDir::new().unwrap();
    let fifo = directory.path().join("pipe");
    let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    for path in [fifo.as_path(), directory.path()] {
        match read_document(path, None, 8, None) {
            Err(FileError::Io(error)) => {
                assert!(error.to_string().contains("Not a regular file"), "{error}")
            }
            other => panic!("{path:?}: {other:?}"),
        }
    }
}

// -- too large for memory ---------------------------------------------------------------

#[test]
fn a_file_larger_than_the_budget_is_refused_before_it_is_opened() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("big");
    fs::write(&path, b"x".repeat(1000)).unwrap();
    // Unreadable: had it been opened, the answer would be that.  Python
    // watches `open` instead.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let read = read_document(&path, None, 8, Some(999));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(read, Err(FileError::NotEnoughMemory)), "{read:?}");
    // And the same file under the budget is read.
    assert!(read_document(&path, None, 8, Some(1_000_000)).is_ok());
}

#[test]
fn short_lines_trip_the_budget_after_the_first_chunk() {
    // 2000 bytes, but a thousand lines cost far more than their characters.
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("short");
    fs::write(&path, b"x\n".repeat(1000)).unwrap();
    let job = FileJob::new();
    assert!(matches!(
        read_document(&path, Some(&job), 100, Some(10_000)),
        Err(FileError::NotEnoughMemory)
    ));
    // Projected from the first chunk, not read to the end.
    assert_eq!(job.position(), 100);
}

#[test]
fn meminfo_is_read_in_kilobytes() {
    let text = "MemTotal:       32694140 kB\nMemFree:  100 kB\nMemAvailable:   19563572 kB\n";
    assert_eq!(parse_meminfo(text), Some(19563572 * 1024));
    assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), None);
}

#[test]
fn without_proc_the_free_pages_are_asked() {
    memory::hooks::MEMINFO.with(|meminfo| *meminfo.borrow_mut() = Some(None));
    memory::hooks::SYSCONF.with(|sysconf| *sysconf.borrow_mut() = Some((10, 4096)));
    assert_eq!(memory::available_memory(), Some(40960));
}

#[test]
fn the_budget_is_three_quarters_of_what_is_available() {
    memory::hooks::MEMINFO
        .with(|meminfo| *meminfo.borrow_mut() = Some(Some(b"MemAvailable: 4 kB\n".to_vec())));
    assert_eq!(memory::edit_budget(), Some(3072));
}

// -- in the application -----------------------------------------------------------------

/// A directory holding `text.txt` alone: End, F4 edits it.
fn files() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("text.txt"), b"first line\nsecond line\n").unwrap();
    (directory, root)
}

/// What a slowed work saw: its jobs, and the switch that lets it go on.
#[derive(Clone, Default)]
struct Slowed {
    release: Arc<AtomicBool>,
    jobs: Arc<Mutex<Vec<FileJob>>>,
}

impl Slowed {
    fn set(&self) {
        self.release.store(true, Ordering::SeqCst);
    }

    fn clear(&self) {
        self.release.store(false, Ordering::SeqCst);
    }

    fn job(&self, index: usize) -> FileJob {
        self.jobs.lock().unwrap()[index].clone()
    }
}

/// Reads that stop half way until released, so *Reading file* comes up at
/// once.
fn slow_read() -> Slowed {
    let slowed = Slowed::default();
    let held = slowed.clone();
    hooks::BEFORE_READ.with(|hook| {
        *hook.borrow_mut() = Some(Arc::new(move |job: &FileJob| {
            held.jobs.lock().unwrap().push(job.clone());
            job.set_total(200);
            while !(held.release.load(Ordering::SeqCst) || job.is_stopped()) {
                job.set_position(100);
                std::thread::sleep(Duration::from_millis(10));
            }
            if job.is_stopped() {
                return Err(FileError::Stopped);
            }
            Ok(())
        }))
    });
    hooks::DELAY.with(|delay| delay.set(Some(Duration::from_millis(50))));
    slowed
}

/// Saves that wait before their first byte until released -- or stopped.
fn slow_write() -> Slowed {
    let slowed = Slowed::default();
    let held = slowed.clone();
    hooks::BEFORE_WRITE.with(|hook| {
        *hook.borrow_mut() = Some(Arc::new(move |job: &FileJob| {
            held.jobs.lock().unwrap().push(job.clone());
            let deadline = Instant::now() + Duration::from_secs(5);
            while !(held.release.load(Ordering::SeqCst) || job.is_stopped())
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
        }))
    });
    hooks::DELAY.with(|delay| delay.set(Some(Duration::from_millis(50))));
    slowed
}

/// No box at all: keys reach the text while the work goes on.
fn no_box() {
    hooks::DELAY.with(|delay| delay.set(Some(Duration::from_secs(10))));
}

fn navigator(path: &Path) -> Application<Navigator> {
    quiet_navigator(path)
}

fn press(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn ctrl(name: &str) -> Action {
    KeyEvent {
        ctrl: true,
        ..KeyEvent::new(name)
    }
    .into()
}

fn alt(name: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(name)
    }
    .into()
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

fn desktop_of(tree: &Tree) -> WidgetId {
    tree.get::<Shell>(tree.root().unwrap()).unwrap().desktop
}

fn editor_windows(tree: &Tree) -> Vec<WidgetId> {
    Desktop::windows(tree, desktop_of(tree))
        .into_iter()
        .filter(|&window| tree.get::<EditWindow>(window).is_some())
        .collect()
}

fn editor_of(tree: &Tree, window: WidgetId) -> &FileEditor {
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    tree.get::<FileEditor>(editor).unwrap()
}

fn first_editor(tree: &Tree) -> &FileEditor {
    editor_of(tree, editor_windows(tree)[0])
}

fn write_win(tree: &Tree) -> Option<&WriteWin> {
    tree.get::<WriteWin>(tree.modal()?)
}

fn is_write_win(tree: &Tree) -> bool {
    write_win(tree).is_some()
}

fn opened_and_settled(tree: &Tree) -> bool {
    !editor_windows(tree).is_empty() && tree.modal().is_none()
}

fn modal_prompt(tree: &Tree) -> String {
    tree.get::<Dialog>(tree.modal().unwrap())
        .unwrap()
        .prompt
        .get_untracked()
}

fn percent(tree: &Tree) -> i64 {
    let bar = write_win(tree).unwrap().bar;
    tree.get::<ProgressBar>(bar)
        .unwrap()
        .percent
        .get_untracked()
}

fn spinner_frame(tree: &Tree) -> u64 {
    let id = write_win(tree).unwrap().spinner;
    tree.get::<Spinner>(id).unwrap().frame.get_untracked()
}

#[test]
fn a_slow_read_shows_reading_file_with_a_turning_spinner_then_opens() {
    let (_directory, root) = files();
    let slowed = slow_read();
    let mut app = navigator(&root);
    type Look = (String, i64, u64, usize);
    let seen: Arc<Mutex<Vec<Look>>> = Arc::default();
    let later = Arc::new(Mutex::new(Vec::new()));
    let release = slowed.clone();
    let actions = vec![
        press("end"),
        press("f4"),
        until(is_write_win),
        until(|tree| percent(tree) == 50),
        record(&seen, |context| {
            let tree = &context.tree;
            let notice = write_win(tree).unwrap().notice.get_untracked();
            (
                notice,
                percent(tree),
                spinner_frame(tree),
                editor_windows(tree).len(),
            )
        }),
        pause(),
        pause(),
        pause(),
        record(&later, move |context| {
            let frame = spinner_frame(&context.tree);
            release.set();
            frame
        }),
        until(opened_and_settled),
    ];
    run_app_settling(&mut app, actions, Duration::from_millis(50)).unwrap();
    let (notice, percent, frame, windows) = seen.lock().unwrap()[0].clone();
    assert_eq!(notice, "Reading file");
    assert_eq!(percent, 50);
    assert_eq!(windows, 0);
    assert!(later.lock().unwrap()[0] > frame);
    let tree = &app.context.tree;
    let editor = first_editor(tree);
    assert_eq!(editor.encode(), b"first line\nsecond line\n");
    assert!(
        tree.geometry(
            tree.get::<EditWindow>(editor_windows(tree)[0])
                .unwrap()
                .editor
        )
        .is_focused()
    );
}

#[test]
fn cancel_stops_the_read_and_opens_nothing() {
    let (_directory, root) = files();
    let slowed = slow_read();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f4"),
            until(is_write_win),
            press("enter"),
            until(|tree| tree.modal().is_none()),
            pause(),
        ],
    )
    .unwrap();
    assert!(editor_windows(&app.context.tree).is_empty());
    assert!(slowed.job(0).is_stopped());
}

#[test]
fn f4_twice_during_a_slow_read_opens_one_window() {
    let (_directory, root) = files();
    let slowed = slow_read();
    let mut app = navigator(&root);
    let path = root.join("text.txt");
    let release = slowed.clone();
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f4"),
            until(is_write_win),
            // A second F4 cannot reach the panel past the box: the edit is
            // asked for as the handler asks, as Python's test spawns it.
            Action::call(move |context| {
                let desktop = desktop_of(&context.tree);
                let waker = context.waker();
                context
                    .spawn(async move {
                        let _ =
                            crate::file_history::open_editor(&waker, desktop, &path, false).await;
                    })
                    .unwrap();
            }),
            pause(),
            Action::call(move |_| release.set()),
            until(opened_and_settled),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(editor_windows(&app.context.tree).len(), 1);
}

#[test]
fn a_file_too_large_is_refused_with_dns_message() {
    let (_directory, root) = files();
    memory::hooks::BUDGET.with(|budget| *budget.borrow_mut() = Some(Some(5)));
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            press("end"),
            press("f4"),
            until(|tree| tree.modal().is_some()),
            record(&seen, |context| modal_prompt(&context.tree)),
            press("enter"),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [NOT_ENOUGH_MEMORY]);
    assert!(editor_windows(&app.context.tree).is_empty());
}

/// Python's `SETTINGS.interface.store_editor_position = False`.
fn forget_positions() {
    crate::settings::shared()
        .interface
        .store_editor_position
        .set(false);
}

#[test]
fn load_text_cancelled_keeps_the_text_and_the_title() {
    let (_directory, root) = files();
    forget_positions();
    fs::write(root.join("other.txt"), b"other\n").unwrap();
    let slowed = slow_read();
    // F4's own read goes through.
    slowed.set();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let hold = slowed.clone();
    let mut actions = vec![
        press("end"),
        press("f4"),
        until(|tree| !editor_windows(tree).is_empty()),
        Action::call(move |_| hold.clear()),
        press("f3"),
        pause(),
    ];
    actions.extend(typed("other.txt"));
    actions.extend([
        press("enter"),
        until(is_write_win),
        press("escape"),
        until(|tree| tree.modal().is_none()),
        record(&seen, |context| {
            let tree = &context.tree;
            let window = editor_windows(tree)[0];
            let title = tree
                .get::<EditWindow>(window)
                .unwrap()
                .base
                .title
                .get_untracked();
            (title, editor_of(tree, window).encode())
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (
            format!("Edit - {}", root.join("text.txt").display()),
            b"first line\nsecond line\n".to_vec()
        )
    );
}

#[test]
fn ctrl_k_r_cancelled_inserts_nothing() {
    let (_directory, root) = files();
    forget_positions();
    fs::write(root.join("piece.txt"), b"piece\n").unwrap();
    let slowed = slow_read();
    slowed.set();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let hold = slowed.clone();
    let mut actions = vec![
        press("end"),
        press("f4"),
        until(|tree| !editor_windows(tree).is_empty()),
        Action::call(move |_| hold.clear()),
        ctrl("k"),
    ];
    actions.extend(typed("r"));
    actions.push(pause());
    actions.extend(typed("piece.txt"));
    actions.extend([
        press("enter"),
        until(is_write_win),
        press("escape"),
        until(|tree| tree.modal().is_none()),
        record(&seen, |context| first_editor(&context.tree).encode()),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [b"first line\nsecond line\n".to_vec()]
    );
}

#[test]
fn alt_q_twice_during_a_slow_read_opens_one_pad() {
    let (_directory, root) = files();
    let notes = root.join("notes");
    crate::settings::hooks::SMARTPAD.with(|cell| *cell.borrow_mut() = Some(notes.into()));
    let slowed = slow_read();
    let mut app = navigator(&root);
    let release = slowed.clone();
    run_app(
        &mut app,
        vec![
            alt("q"),
            until(is_write_win),
            // A second Alt+Q cannot reach the shell past the box: the pad is
            // asked for as the handler asks.
            Action::call(|context| {
                let desktop = desktop_of(&context.tree);
                let waker = context.waker();
                context
                    .spawn(async move {
                        let _ = crate::smartpad::open_smartpad(&waker, desktop).await;
                    })
                    .unwrap();
            }),
            pause(),
            Action::call(move |_| release.set()),
            until(opened_and_settled),
            pause(),
        ],
    )
    .unwrap();
    let tree = &app.context.tree;
    let pads = editor_windows(tree)
        .into_iter()
        .filter(|&window| tree.get::<EditWindow>(window).unwrap().is_smartpad())
        .count();
    assert_eq!(pads, 1);
    assert!(!crate::smartpad::is_opening());
}

// -- the spinner ------------------------------------------------------------------------

#[test]
fn the_spinner_degrades_to_ascii() {
    assert_eq!(spinner("dos", GLYPHS_ASCII), "|/-\\");
    assert!(spinner("braille", GLYPHS_UNICODE).starts_with('⠋'));
    assert_eq!(
        spinner("nonsense", GLYPHS_UNICODE),
        spinner("dos", GLYPHS_UNICODE)
    );
}

#[test]
fn the_default_spinner_is_braille_with_a_nerd_font() {
    assert!(spinner("auto", GLYPHS_NERD).starts_with('⠋'));
    assert_eq!(spinner("auto", GLYPHS_UNICODE), "▌▀▐▄");
    assert_eq!(spinner("auto", GLYPHS_ASCII), "|/-\\");
    // Asked for by name, kept.
    assert_eq!(spinner("dos", GLYPHS_NERD), "▌▀▐▄");
}

// -- saving -----------------------------------------------------------------------------

#[test]
fn encode_lines_gives_the_documents_bytes_whatever_the_step() {
    let data = b"one\r\ntwo\nthree\rfour\n\xff";
    let document = Document::from_bytes(data);
    for step in [1, 2, 3, 100] {
        let encoded: Vec<u8> = encode_lines(&document.lines, &document.endings, None, step)
            .flatten()
            .collect();
        assert_eq!(encoded, data, "step {step}");
    }
}

#[test]
fn encode_lines_says_how_far_it_has_got() {
    let document = Document::from_bytes(b"a\nb\nc\n");
    let job = FileJob::new();
    let mut chunks = encode_lines(&document.lines, &document.endings, Some(&job), 2);
    chunks.next();
    assert_eq!(job.position(), 2);
    chunks.next();
    assert_eq!(job.position(), 4);
}

#[test]
fn a_save_point_undone_while_it_was_written_saves_nothing() {
    let mut buffer = EditBuffer::new(Document::from_bytes(b"abc"));
    buffer.insert(Pos::new(0, 0), &text("x"));
    let point = buffer.save_point();
    buffer.undo();
    buffer.mark_saved_at(point);
    assert!(buffer.modified());
    assert_eq!(buffer.document.encode(), b"abc");
}

#[test]
fn a_save_point_kept_marks_the_text_saved() {
    let mut buffer = EditBuffer::new(Document::from_bytes(b"abc"));
    buffer.insert(Pos::new(0, 0), &text("x"));
    let point = buffer.save_point();
    buffer.mark_saved_at(point);
    assert!(!buffer.modified());
}

fn disk(root: &Path) -> Vec<u8> {
    fs::read(root.join("text.txt")).unwrap()
}

#[test]
fn typing_during_a_save_is_not_saved_and_leaves_the_text_changed() {
    let (_directory, root) = files();
    let slowed = slow_write();
    no_box();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let release = slowed.clone();
    let watched = root.clone();
    let looked = root.clone();
    let mut actions = vec![
        press("end"),
        press("f4"),
        until(|tree| !editor_windows(tree).is_empty()),
    ];
    actions.extend(typed("a"));
    actions.extend([press("f2"), pause()]);
    actions.extend(typed("b"));
    actions.extend([
        Action::call(move |_| release.set()),
        until(move |_| disk(&watched).starts_with(b"a")),
        pause(),
        record(&seen, move |context| {
            (
                disk(&looked),
                first_editor(&context.tree).modified.get_untracked(),
            )
        }),
        press("f2"),
        until(|tree| !first_editor(tree).modified.get_untracked()),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (b"afirst line\nsecond line\n".to_vec(), true)
    );
    assert_eq!(disk(&root), b"abfirst line\nsecond line\n");
}

#[test]
fn cancel_on_writing_file_leaves_the_file_as_it_was() {
    let (_directory, root) = files();
    let slowed = slow_write();
    let mut app = navigator(&root);
    let notices = Arc::new(Mutex::new(Vec::new()));
    let modified = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![
        press("end"),
        press("f4"),
        until(|tree| !editor_windows(tree).is_empty()),
    ];
    actions.extend(typed("z"));
    actions.extend([
        press("f2"),
        until(is_write_win),
        record(&notices, |context| {
            write_win(&context.tree).unwrap().notice.get_untracked()
        }),
        press("escape"),
        until(|tree| tree.modal().is_none()),
        pause(),
        record(&modified, |context| {
            first_editor(&context.tree).modified.get_untracked()
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*notices.lock().unwrap(), ["Writing file"]);
    assert_eq!(*modified.lock().unwrap(), [true]);
    assert!(slowed.job(0).is_stopped());
    assert_eq!(disk(&root), b"first line\nsecond line\n");
    // No temporary left.
    let names: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["text.txt"]);
}

#[test]
fn a_file_written_in_place_cannot_be_cancelled() {
    let (_directory, root) = files();
    fs::hard_link(root.join("text.txt"), root.join("twin.txt")).unwrap();
    let slowed = slow_write();
    let mut app = navigator(&root);
    let looks = Arc::new(Mutex::new(Vec::new()));
    let still = Arc::new(Mutex::new(Vec::new()));
    let release = slowed.clone();
    let mut actions = vec![
        press("end"),
        press("f4"),
        until(|tree| !editor_windows(tree).is_empty()),
    ];
    actions.extend(typed("z"));
    actions.extend([
        press("f2"),
        until(is_write_win),
        until(|tree| !write_win(tree).unwrap().cancellable.get_untracked()),
        record(&looks, |context| {
            let tree = &context.tree;
            let window = write_win(tree).unwrap();
            let ok = window.base.ok;
            (
                window.cancellable.get_untracked(),
                tree.geometry(ok).visible.get_untracked(),
            )
        }),
        press("escape"),
        pause(),
        record(&still, |context| is_write_win(&context.tree)),
        Action::call(move |_| release.set()),
        until(|tree| tree.modal().is_none() && !first_editor(tree).modified.get_untracked()),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*looks.lock().unwrap(), [(false, false)]);
    assert_eq!(*still.lock().unwrap(), [true]);
    assert_eq!(
        fs::read(root.join("twin.txt")).unwrap(),
        b"zfirst line\nsecond line\n"
    );
}

#[test]
fn two_saves_at_once_write_one_after_the_other() {
    let (_directory, root) = files();
    let slowed = slow_write();
    no_box();
    let mut app = navigator(&root);
    let release = slowed.clone();
    let counted = slowed.clone();
    let mut actions = vec![
        press("end"),
        press("f4"),
        until(|tree| !editor_windows(tree).is_empty()),
    ];
    actions.extend(typed("z"));
    actions.extend([
        press("f2"),
        pause(),
        press("f2"),
        pause(),
        Action::call(move |_| release.set()),
        until(move |tree| {
            counted.jobs.lock().unwrap().len() == 2 && !first_editor(tree).modified.get_untracked()
        }),
        pause(),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(disk(&root), b"zfirst line\nsecond line\n");
    // Neither save said it failed.
    assert!(app.context.tree.modal().is_none());
}

#[test]
fn a_second_save_waits_for_the_first() {
    let (_directory, root) = files();
    let slowed = slow_write();
    no_box();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let counted = slowed.clone();
    let release = slowed.clone();
    let mut actions = vec![
        press("end"),
        press("f4"),
        until(|tree| !editor_windows(tree).is_empty()),
    ];
    actions.extend(typed("z"));
    actions.extend([press("f2"), pause(), press("f2"), pause(), pause()]);
    // Held: the second has not started writing.
    let held = seen.clone();
    actions.push(Action::call(move |_| {
        held.lock()
            .unwrap()
            .push(counted.jobs.lock().unwrap().len());
        release.set();
    }));
    let seen_after = Arc::clone(&slowed.jobs);
    actions.push(until(move |_| seen_after.lock().unwrap().len() == 2));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [1]);
    assert_eq!(slowed.jobs.lock().unwrap().len(), 2);
}

#[test]
fn closing_with_yes_during_a_save_waits_for_it_and_closes() {
    let (_directory, root) = files();
    let slowed = slow_write();
    no_box();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let release = slowed.clone();
    let mut actions = vec![
        press("end"),
        press("f4"),
        until(|tree| !editor_windows(tree).is_empty()),
    ];
    actions.extend(typed("z"));
    actions.extend([
        press("f2"),
        pause(),
        press("escape"),
        until(|tree| tree.modal().is_some()),
        record(&seen, |context| modal_prompt(&context.tree)),
        press("enter"),
        pause(),
        Action::call(move |_| release.set()),
        until(|tree| editor_windows(tree).is_empty()),
        pause(),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), ["File text.txt was modified. Save?"]);
    assert_eq!(disk(&root), b"zfirst line\nsecond line\n");
}
