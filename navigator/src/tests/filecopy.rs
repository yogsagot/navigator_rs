//! The copy engine behind F5 and F6: `crate::filecopy`.  Python's
//! `tests/test_filecopy.py`.
//!
//! Driven on a thread-free path: a [`CopyJob`] given an asker answers its
//! questions in the worker's own call, so every rule can be exercised on a
//! temporary directory without a loop.  Python's monkeypatches are
//! `filecopy::hooks`, which a copy run on the test's own thread reads.

use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tempfile::TempDir;

use crate::filecopy::{
    APPEND, ASK, Action, CHECK_FREE, CopyJob, CopyRequest, FOLLOW_LINKS, MOVE, OVERWRITE,
    OverwriteAnswer, PRESERVE, Question, REFRESH, Reply, SKIP, apply_mask, hooks, resolve_target,
    run,
};

fn write(path: &Path, text: &str) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    path.to_path_buf()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// What the asker answers: a list consumed in order, else a fixed reply.
enum Answers {
    Queue(Vec<Reply>),
    Always(Reply),
}

/// Run a copy; answer `answers`, in order.
fn copy(
    sources: &[PathBuf],
    target: impl AsRef<str>,
    cwd: &Path,
    mode: i64,
    options: i64,
    answers: Answers,
) -> (Vec<PathBuf>, Vec<Question>, CopyJob) {
    copy_flushing(sources, target, cwd, mode, options, answers, false)
}

/// [`copy`] with System Setup's *Flush buffers* as `flush` says (Python's
/// `flush=` keyword).
fn copy_flushing(
    sources: &[PathBuf],
    target: impl AsRef<str>,
    cwd: &Path,
    mode: i64,
    options: i64,
    answers: Answers,
    flush: bool,
) -> (Vec<PathBuf>, Vec<Question>, CopyJob) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let mut queue: VecDeque<Reply> = match &answers {
        Answers::Queue(queue) => queue.iter().cloned().collect(),
        Answers::Always(_) => VecDeque::new(),
    };
    let always = match answers {
        Answers::Always(reply) => Some(reply),
        Answers::Queue(_) => None,
    };
    let job = CopyJob::with_asker(Box::new(move |question| {
        seen.lock().unwrap().push(question.clone());
        match &always {
            Some(reply) => reply.clone(),
            None => queue.pop_front().unwrap_or(Reply::Stop),
        }
    }));
    let request = CopyRequest {
        sources: sources.to_vec(),
        target: target.as_ref().to_string(),
        mode,
        options,
        flush,
    };
    let done = run(&request, &job, cwd);
    let asked = asked.lock().unwrap().clone();
    (done, asked, job)
}

fn none() -> Answers {
    Answers::Queue(Vec::new())
}

fn replies(list: &[Reply]) -> Answers {
    Answers::Queue(list.to_vec())
}

fn choice(action: Action, all: bool, name: &str) -> Reply {
    Reply::Choice(OverwriteAnswer {
        action,
        all,
        name: name.to_string(),
    })
}

/// `src` with `a.txt`, `b.txt` and `sub/c.txt`, and an empty `dst`.
fn tree() -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir(&dst).unwrap();
    write(&src.join("a.txt"), "alpha");
    write(&src.join("b.txt"), "beta");
    write(&src.join("sub").join("c.txt"), "gamma");
    (directory, root, src, dst)
}

/// [`tree`], with an older `dst/a.txt` in the way.
fn clash() -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let made = tree();
    write(&made.3.join("a.txt"), "old");
    made
}

fn names(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn set_mtime(path: &Path, seconds: i64) {
    let time = std::time::UNIX_EPOCH + Duration::from_secs(seconds as u64);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_accessed(time).set_modified(time))
        .unwrap();
}

// -- the target ---------------------------------------------------------------

#[test]
fn mask_renames_part_by_part() {
    assert_eq!(apply_mask("report.txt", "*.bak"), "report.bak");
    assert_eq!(apply_mask("readme", "*.bak"), "readme.bak");
    assert_eq!(apply_mask("abc.txt", "x?*.*"), "xbc.txt");
    assert_eq!(apply_mask("abc.txt", "*"), "abc.txt");
    assert_eq!(apply_mask("a.tar.gz", "*.*"), "a.tar.gz");
}

#[test]
fn target_directory_name_and_mask() {
    let (_directory, root, src, dst) = tree();
    let one = [src.join("a.txt")];
    let path = |target: &str, sources: &[PathBuf]| {
        resolve_target(target, sources, &root).path_for(&sources[0])
    };
    assert_eq!(path(dst.to_str().unwrap(), &one), dst.join("a.txt"));
    assert_eq!(path("dst", &one), dst.join("a.txt"));
    let renamed = resolve_target(dst.join("z.txt").to_str().unwrap(), &one, &root);
    assert_eq!(renamed.path_for(&one[0]), dst.join("z.txt"));
    assert!(!renamed.create);
    assert_eq!(
        path(dst.join("*.bak").to_str().unwrap(), &one),
        dst.join("a.bak")
    );
    let many = [src.join("a.txt"), src.join("b.txt")];
    let new = resolve_target(dst.join("new").to_str().unwrap(), &many, &root);
    assert!(new.create);
    assert_eq!(new.path_for(&many[0]), dst.join("new").join("a.txt"));
    let slash = format!("{}/", dst.join("slash").display());
    assert!(resolve_target(&slash, &one, &root).create);
}

// -- copying ------------------------------------------------------------------

#[test]
fn copies_files_and_directories() {
    let (_directory, root, src, dst) = tree();
    let sources = [src.join("a.txt"), src.join("sub")];
    let (done, asked, job) = copy(
        &sources,
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        none(),
    );
    assert_eq!(done, sources);
    assert!(asked.is_empty());
    assert_eq!(read(&dst.join("a.txt")), "alpha");
    assert_eq!(read(&dst.join("sub").join("c.txt")), "gamma");
    assert!(src.join("a.txt").exists());
    let bytes = ("alpha".len() + "gamma".len()) as u64;
    assert_eq!((job.total_bytes(), job.done_bytes()), (bytes, bytes));
}

#[test]
fn one_file_to_a_new_name() {
    let (_directory, root, src, dst) = tree();
    let target = dst.join("renamed.txt");
    copy(
        &[src.join("a.txt")],
        target.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        none(),
    );
    assert_eq!(read(&target), "alpha");
}

#[test]
fn several_files_to_a_new_directory_ask_first() {
    let (_directory, root, src, dst) = tree();
    let fresh = dst.join("fresh");
    let sources = [src.join("a.txt"), src.join("b.txt")];
    let (done, asked, _) = copy(
        &sources,
        fresh.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        replies(&[Reply::Yes]),
    );
    assert!(matches!(asked[0], Question::CreateDirectory { .. }));
    assert_eq!(names(&fresh), ["a.txt", "b.txt"]);
    assert_eq!(done.len(), 2);
}

#[test]
fn declining_the_new_directory_copies_nothing() {
    let (_directory, root, src, dst) = tree();
    let fresh = dst.join("fresh");
    let sources = [src.join("a.txt"), src.join("b.txt")];
    let (done, _, _) = copy(
        &sources,
        fresh.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        replies(&[Reply::Stop]),
    );
    assert!(done.is_empty());
    assert!(!fresh.exists());
}

#[test]
fn mask_target() {
    let (_directory, root, src, dst) = tree();
    let sources = [src.join("a.txt"), src.join("b.txt")];
    let target = format!("{}/*.bak", dst.display());
    copy(&sources, target, &root, ASK, PRESERVE, none());
    assert_eq!(names(&dst), ["a.bak", "b.bak"]);
}

// -- the five modes -----------------------------------------------------------

#[test]
fn overwrite_mode() {
    let (_directory, root, src, dst) = clash();
    copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        OVERWRITE,
        PRESERVE,
        none(),
    );
    assert_eq!(read(&dst.join("a.txt")), "alpha");
}

#[test]
fn append_mode() {
    let (_directory, root, src, dst) = clash();
    copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        APPEND,
        PRESERVE,
        none(),
    );
    assert_eq!(read(&dst.join("a.txt")), "oldalpha");
}

#[test]
fn skip_mode() {
    let (_directory, root, src, dst) = clash();
    let (done, asked, _) = copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        SKIP,
        PRESERVE,
        none(),
    );
    assert_eq!(read(&dst.join("a.txt")), "old");
    assert!(done.is_empty() && asked.is_empty());
}

#[test]
fn refresh_copies_only_over_older() {
    let (_directory, root, src, dst) = clash();
    set_mtime(&dst.join("a.txt"), 1);
    write(&dst.join("b.txt"), "newer");
    set_mtime(&src.join("b.txt"), 1);
    let sources = [src.join("a.txt"), src.join("b.txt")];
    copy(
        &sources,
        dst.to_str().unwrap(),
        &root,
        REFRESH,
        PRESERVE,
        none(),
    );
    assert_eq!(read(&dst.join("a.txt")), "alpha");
    assert_eq!(read(&dst.join("b.txt")), "newer");
}

#[test]
fn ask_is_asked_per_file() {
    let (_directory, root, src, dst) = clash();
    write(&dst.join("b.txt"), "old b");
    let sources = [src.join("a.txt"), src.join("b.txt")];
    let (done, asked, _) = copy(
        &sources,
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        replies(&[
            choice(Action::Overwrite, false, ""),
            choice(Action::Skip, false, ""),
        ]),
    );
    assert_eq!(asked.len(), 2);
    let Question::Overwrite(first) = &asked[0] else {
        panic!("{asked:?}");
    };
    assert!(matches!(asked[1], Question::Overwrite(_)));
    assert_eq!((first.source_size, first.dest_size), (5, 3));
    assert_eq!(read(&dst.join("a.txt")), "alpha");
    assert_eq!(read(&dst.join("b.txt")), "old b");
    assert_eq!(done, [src.join("a.txt")]);
}

#[test]
fn ask_for_all_stands_for_the_rest() {
    let (_directory, root, src, dst) = clash();
    write(&dst.join("b.txt"), "old b");
    let sources = [src.join("a.txt"), src.join("b.txt")];
    let (_, asked, _) = copy(
        &sources,
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        replies(&[choice(Action::Append, true, "")]),
    );
    assert_eq!(asked.len(), 1);
    assert_eq!(read(&dst.join("b.txt")), "old bbeta");
}

#[test]
fn ask_rename_retries_under_the_new_name() {
    let (_directory, root, src, dst) = clash();
    write(&dst.join("taken.txt"), "taken");
    let (_, asked, _) = copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        replies(&[
            choice(Action::Rename, true, "taken.txt"),
            choice(Action::Rename, false, "free.txt"),
        ]),
    );
    assert_eq!(asked.len(), 2);
    let Question::Overwrite(second) = &asked[1] else {
        panic!("{asked:?}");
    };
    assert_eq!(second.dest, dst.join("taken.txt"));
    assert_eq!(read(&dst.join("free.txt")), "alpha");
    assert_eq!(read(&dst.join("taken.txt")), "taken");
}

#[test]
fn cancel_stops_everything() {
    let (_directory, root, src, dst) = clash();
    let sources = [src.join("a.txt"), src.join("b.txt")];
    let (done, _, _) = copy(
        &sources,
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        replies(&[Reply::Stop]),
    );
    assert!(done.is_empty());
    assert!(!dst.join("b.txt").exists());
}

#[test]
fn a_directory_in_the_way_is_refused() {
    let (_directory, root, src, dst) = tree();
    fs::create_dir(dst.join("a.txt")).unwrap();
    let (done, asked, _) = copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        OVERWRITE,
        PRESERVE,
        replies(&[Reply::Yes]),
    );
    assert!(matches!(asked[0], Question::Failure { .. }));
    assert!(done.is_empty());
}

// -- refusals -----------------------------------------------------------------

fn failure_message(question: &Question) -> &str {
    match question {
        Question::Failure { message, .. } => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_onto_itself() {
    let (_directory, root, src, _dst) = tree();
    let (done, asked, _) = copy(
        &[src.join("a.txt")],
        src.to_str().unwrap(),
        &root,
        OVERWRITE,
        PRESERVE,
        replies(&[Reply::Yes]),
    );
    assert!(failure_message(&asked[0]).contains("itself"));
    assert!(done.is_empty());
    assert_eq!(read(&src.join("a.txt")), "alpha");
}

#[test]
fn a_directory_into_itself() {
    let (_directory, root, src, _dst) = tree();
    let (done, asked, _) = copy(
        std::slice::from_ref(&src),
        src.join("sub").to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        replies(&[Reply::Yes]),
    );
    assert!(failure_message(&asked[0]).contains("into itself"));
    assert!(done.is_empty());
}

// -- moving -------------------------------------------------------------------

#[test]
fn move_renames() {
    let (_directory, root, src, dst) = tree();
    let sources = [src.join("a.txt"), src.join("sub")];
    let (done, _, job) = copy(&sources, dst.to_str().unwrap(), &root, ASK, MOVE, none());
    assert_eq!(done.len(), 2);
    assert!(!src.join("a.txt").exists() && !src.join("sub").exists());
    assert_eq!(read(&dst.join("sub").join("c.txt")), "gamma");
    assert_eq!(job.done_bytes(), job.total_bytes());
}

#[test]
fn move_across_filesystems_copies_then_deletes() {
    let (_directory, root, src, dst) = tree();
    hooks::CROSS_DEVICE.with(|slot| slot.set(true));
    let sources = [src.join("a.txt"), src.join("sub")];
    let (done, asked, _) = copy(&sources, dst.to_str().unwrap(), &root, ASK, MOVE, none());
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(done.len(), 2);
    assert!(!src.join("a.txt").exists() && !src.join("sub").exists());
    assert_eq!(read(&dst.join("sub").join("c.txt")), "gamma");
}

/// The syncs counted from now, and the errno a sync answers instead.
fn syncs(error: Option<i32>) {
    hooks::SYNC.with(|slot| *slot.borrow_mut() = hooks::Sync { calls: 0, error });
}

fn synced() -> usize {
    hooks::SYNC.with(|slot| slot.borrow().calls)
}

#[test]
fn flush_syncs_each_file_written_and_only_when_asked() {
    let (_directory, root, src, dst) = tree();
    syncs(None);
    copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        none(),
    );
    assert_eq!(synced(), 0);
    let sources = [src.join("b.txt"), src.join("sub")];
    copy_flushing(
        &sources,
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        none(),
        true,
    );
    assert_eq!(synced(), 2);
}

#[test]
fn a_failed_sync_fails_the_file_and_a_move_keeps_its_source() {
    let (_directory, root, src, dst) = tree();
    hooks::CROSS_DEVICE.with(|slot| slot.set(true));
    syncs(Some(libc::EIO));
    let (done, asked, _) = copy_flushing(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        ASK,
        MOVE,
        Answers::Always(Reply::Yes),
        true,
    );
    assert!(done.is_empty());
    assert!(matches!(asked[0], Question::Failure { .. }));
    assert!(src.join("a.txt").exists() && !dst.join("a.txt").exists());
}

#[test]
fn a_file_system_that_cannot_sync_still_copies() {
    let (_directory, root, src, dst) = tree();
    for errno in [libc::EINVAL, libc::ENOTSUP] {
        syncs(Some(errno));
        let (done, asked, _) = copy_flushing(
            &[src.join("a.txt")],
            dst.to_str().unwrap(),
            &root,
            OVERWRITE,
            PRESERVE,
            none(),
            true,
        );
        assert_eq!(done, [src.join("a.txt")]);
        assert!(asked.is_empty(), "{asked:?}");
    }
}

#[test]
fn move_keeps_a_source_that_was_skipped() {
    let (_directory, root, src, dst) = clash();
    let (done, _, _) = copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        SKIP,
        MOVE,
        none(),
    );
    assert!(done.is_empty());
    assert!(src.join("a.txt").exists());
}

// -- links and attributes -----------------------------------------------------

#[test]
fn a_link_is_recreated() {
    let (_directory, root, src, dst) = tree();
    symlink("a.txt", src.join("link")).unwrap();
    copy(
        &[src.join("link")],
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        none(),
    );
    let link = dst.join("link");
    assert!(link.is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("a.txt"));
}

#[test]
fn a_link_is_followed() {
    let (_directory, root, src, dst) = tree();
    symlink(src.join("a.txt"), src.join("link")).unwrap();
    copy(
        &[src.join("link")],
        dst.to_str().unwrap(),
        &root,
        ASK,
        FOLLOW_LINKS,
        none(),
    );
    let link = dst.join("link");
    assert!(!link.is_symlink());
    assert_eq!(read(&link), "alpha");
}

#[test]
fn a_followed_loop_is_refused() {
    let (_directory, root, src, dst) = tree();
    symlink(&src, src.join("sub").join("back")).unwrap();
    let (_, asked, _) = copy(
        std::slice::from_ref(&src),
        dst.to_str().unwrap(),
        &root,
        ASK,
        FOLLOW_LINKS,
        Answers::Always(Reply::Yes),
    );
    assert!(asked.iter().any(|question| matches!(
        question, Question::Failure { message, .. } if message.contains("loops")
    )));
    assert!(dst.join("src").join("sub").join("c.txt").exists());
}

#[test]
fn preserve_keeps_mode_and_time() {
    let (_directory, root, src, dst) = tree();
    fs::set_permissions(src.join("a.txt"), fs::Permissions::from_mode(0o640)).unwrap();
    set_mtime(&src.join("a.txt"), 1_000_000);
    copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        ASK,
        PRESERVE,
        none(),
    );
    let metadata = fs::metadata(dst.join("a.txt")).unwrap();
    assert_eq!(metadata.mtime(), 1_000_000);
    assert_eq!(metadata.mode() & 0o777, 0o640);
}

#[test]
fn without_preserve_the_time_is_now() {
    let (_directory, root, src, dst) = tree();
    set_mtime(&src.join("a.txt"), 1_000_000);
    copy(
        &[src.join("a.txt")],
        dst.to_str().unwrap(),
        &root,
        ASK,
        0,
        none(),
    );
    assert!(fs::metadata(dst.join("a.txt")).unwrap().mtime() > 1_000_000);
}

// -- free space, stopping, and the loop's side of a question ------------------

#[test]
fn not_enough_room_asks() {
    let (_directory, root, src, dst) = tree();
    hooks::FREE_SPACE.with(|slot| slot.set(Some(2)));
    let sources = [src.join("a.txt"), src.join("b.txt")];
    let (done, asked, _) = copy(
        &sources,
        dst.to_str().unwrap(),
        &root,
        ASK,
        CHECK_FREE,
        replies(&[Reply::Yes, Reply::Stop]),
    );
    assert_eq!(asked.len(), 2);
    assert!(
        asked
            .iter()
            .all(|question| matches!(question, Question::NoRoom { .. }))
    );
    assert!(done.is_empty());
    assert!(names(&dst).is_empty());
}

#[test]
fn stop_leaves_no_partial_file() {
    let (_directory, root, src, dst) = tree();
    write(&src.join("big"), &"x".repeat(64));
    hooks::CHUNK.with(|slot| slot.set(Some(8)));
    let job = CopyJob::new();
    let stopper = job.clone();
    let mut reads = 0;
    hooks::BEFORE_READ.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            reads += 1;
            if reads == 3 {
                stopper.stop();
            }
        }));
    });
    let request = CopyRequest {
        sources: vec![src.join("big"), src.join("a.txt")],
        target: dst.display().to_string(),
        mode: OVERWRITE,
        options: 0,
        flush: false,
    };
    let done = run(&request, &job, &root);
    assert!(done.is_empty());
    assert!(!dst.join("big").exists() && !dst.join("a.txt").exists());
}

/// Wait up to two seconds for `ready`.
fn wait_for(mut ready: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn a_question_crosses_to_the_loop() {
    let (_directory, root, src, dst) = clash();
    let job = CopyJob::new();
    let request = CopyRequest::new(vec![src.join("a.txt")], dst.display().to_string());
    let (worker_job, worker_root) = (job.clone(), root.clone());
    let worker = std::thread::spawn(move || run(&request, &worker_job, &worker_root));
    let mut pending = None;
    assert!(wait_for(|| {
        pending = job.take_question();
        pending.is_some()
    }));
    let pending = pending.unwrap();
    assert!(matches!(pending.question, Question::Overwrite(_)));
    pending.answer(choice(Action::Overwrite, false, ""));
    assert_eq!(worker.join().unwrap(), [src.join("a.txt")]);
    assert_eq!(read(&dst.join("a.txt")), "alpha");
}

#[test]
fn stopping_while_a_question_waits_ends_the_worker() {
    let (_directory, root, src, dst) = clash();
    let job = CopyJob::new();
    let request = CopyRequest::new(vec![src.join("a.txt")], dst.display().to_string());
    let (worker_job, worker_root) = (job.clone(), root.clone());
    let worker = std::thread::spawn(move || run(&request, &worker_job, &worker_root));
    assert!(wait_for(|| job.has_question()));
    job.stop();
    assert!(wait_for(|| worker.is_finished()));
}

#[test]
fn a_paused_job_holds_the_worker() {
    let (_directory, root, src, dst) = tree();
    let job = CopyJob::new();
    job.pause();
    let request = CopyRequest {
        sources: vec![src.join("a.txt")],
        target: dst.display().to_string(),
        mode: OVERWRITE,
        options: 0,
        flush: false,
    };
    let (worker_job, worker_root) = (job.clone(), root.clone());
    let worker = std::thread::spawn(move || run(&request, &worker_job, &worker_root));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!worker.is_finished());
    assert!(!dst.join("a.txt").exists());
    job.resume();
    assert_eq!(worker.join().unwrap(), [src.join("a.txt")]);
}
