//! F8's model: `crate::fileerase`, DOS Navigator's `ERASER.PAS`, with no
//! widgets.  Python's `tests/test_fileerase.py`.
//!
//! An [`EraseJob`] given an asker answers its questions in the worker's own
//! call, so the rules run on a temporary directory without a loop.  Python's
//! monkeypatched `os.unlink` is `fileerase::hooks::AFTER_UNLINK`.

use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tempfile::TempDir;

use crate::fileerase::{EraseJob, EraseQuestion, EraseReply, EraseRequest, hooks, run};

/// Root can write anything, so the read-only and failure tests say nothing
/// there, as Python's skip.
fn as_root() -> bool {
    // SAFETY: `geteuid` only reads the process's id.
    unsafe { libc::geteuid() == 0 }
}

/// Run the eraser on this thread; `answers` are taken in order, and an
/// unexpected question stops it.
fn erase(
    sources: &[PathBuf],
    recursive: bool,
    answers: &[EraseReply],
) -> (Vec<PathBuf>, Vec<EraseQuestion>, EraseJob) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let mut queue: VecDeque<EraseReply> = answers.iter().copied().collect();
    let job = EraseJob::with_asker(Box::new(move |question| {
        seen.lock().unwrap().push(question.clone());
        queue.pop_front().unwrap_or(EraseReply::Stop)
    }));
    let request = EraseRequest {
        sources: sources.to_vec(),
        recursive,
    };
    let done = run(&request, &job);
    let asked = asked.lock().unwrap().clone();
    (done, asked, job)
}

/// `f.txt`, an empty `hollow/`, and `full/` holding `a.txt` and `sub/b.txt`.
fn tree() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = directory.path().to_path_buf();
    fs::write(root.join("f.txt"), "f").unwrap();
    fs::create_dir(root.join("hollow")).unwrap();
    fs::create_dir_all(root.join("full/sub")).unwrap();
    fs::write(root.join("full/a.txt"), "a").unwrap();
    fs::write(root.join("full/sub/b.txt"), "b").unwrap();
    (directory, root)
}

fn not_empty(path: PathBuf) -> EraseQuestion {
    EraseQuestion::NotEmpty { path }
}

fn read_only(path: PathBuf) -> EraseQuestion {
    EraseQuestion::ReadOnly { path }
}

fn lexists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

#[test]
fn a_file_and_an_empty_directory_go_unasked() {
    let (_directory, tree) = tree();
    let (done, asked, job) = erase(&[tree.join("f.txt"), tree.join("hollow")], false, &[]);
    assert_eq!(done, [tree.join("f.txt"), tree.join("hollow")]);
    assert!(asked.is_empty());
    assert!(!tree.join("f.txt").exists() && !tree.join("hollow").exists());
    assert_eq!((job.done(), job.total()), (2, 2));
}

#[test]
fn a_link_to_a_directory_is_unlinked_and_not_entered() {
    let (_directory, tree) = tree();
    symlink(tree.join("full"), tree.join("link")).unwrap();
    let (done, asked, _) = erase(&[tree.join("link")], false, &[]);
    assert_eq!(done, [tree.join("link")]);
    assert!(asked.is_empty());
    assert!(!lexists(&tree.join("link")));
    assert!(tree.join("full/sub/b.txt").exists());
}

#[test]
fn a_dangling_link_goes() {
    let (_directory, tree) = tree();
    symlink(tree.join("nowhere"), tree.join("dangling")).unwrap();
    let (done, _, _) = erase(&[tree.join("dangling")], false, &[]);
    assert_eq!(done, [tree.join("dangling")]);
    assert!(!lexists(&tree.join("dangling")));
}

#[test]
fn a_non_empty_directory_asks_and_no_keeps_it() {
    let (_directory, tree) = tree();
    let (done, asked, job) = erase(
        &[tree.join("full"), tree.join("f.txt")],
        false,
        &[EraseReply::No],
    );
    assert_eq!(asked, [not_empty(tree.join("full"))]);
    assert_eq!(done, [tree.join("f.txt")]);
    assert!(tree.join("full/sub/b.txt").exists());
    // The gauge passed what No left, so it still reaches the end.
    assert_eq!((job.done(), job.total()), (5, 5));
}

#[test]
fn yes_deletes_the_whole_tree_without_asking_again() {
    let (_directory, tree) = tree();
    let (done, asked, _) = erase(&[tree.join("full")], false, &[EraseReply::Yes]);
    assert_eq!(asked, [not_empty(tree.join("full"))]);
    assert_eq!(done, [tree.join("full")]);
    assert!(!tree.join("full").exists());
}

#[test]
fn yes_asks_again_of_the_next_directory_and_all_does_not() {
    let (_directory, tree) = tree();
    let other = tree.join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("x"), "x").unwrap();
    let (_, asked, _) = erase(
        &[tree.join("full"), other.clone()],
        false,
        &[EraseReply::Yes, EraseReply::No],
    );
    assert_eq!(
        asked,
        [not_empty(tree.join("full")), not_empty(other.clone())]
    );
    assert!(other.exists());

    fs::create_dir(tree.join("full")).unwrap();
    fs::write(tree.join("full/a.txt"), "a").unwrap();
    let (_, asked, _) = erase(
        &[tree.join("full"), other.clone()],
        false,
        &[EraseReply::All],
    );
    assert_eq!(asked, [not_empty(tree.join("full"))]);
    assert!(!other.exists());
}

#[test]
fn cancel_stops_everything() {
    let (_directory, tree) = tree();
    let (done, _, _) = erase(
        &[tree.join("full"), tree.join("f.txt")],
        false,
        &[EraseReply::Stop],
    );
    assert!(done.is_empty());
    assert!(tree.join("full").exists() && tree.join("f.txt").exists());
}

#[test]
fn recursive_asks_nothing() {
    let (_directory, tree) = tree();
    let (done, asked, job) = erase(&[tree.join("full"), tree.join("f.txt")], true, &[]);
    assert!(asked.is_empty());
    assert_eq!(done, [tree.join("full"), tree.join("f.txt")]);
    assert_eq!((job.done(), job.total()), (5, 5));
}

#[test]
fn a_read_only_file_asks_and_all_stops_every_question() {
    if as_root() {
        return;
    }
    let (_directory, tree) = tree();
    fs::set_permissions(tree.join("f.txt"), fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(tree.join("full/a.txt"), fs::Permissions::from_mode(0o444)).unwrap();
    let (done, asked, _) = erase(
        &[tree.join("f.txt"), tree.join("full")],
        false,
        &[EraseReply::No, EraseReply::All],
    );
    assert_eq!(
        asked,
        [read_only(tree.join("f.txt")), not_empty(tree.join("full"))]
    );
    assert_eq!(done, [tree.join("full")]);
    assert!(tree.join("f.txt").exists());
}

#[test]
fn a_read_only_file_inside_a_tree_is_asked_about() {
    if as_root() {
        return;
    }
    let (_directory, tree) = tree();
    let b = tree.join("full/sub/b.txt");
    fs::set_permissions(&b, fs::Permissions::from_mode(0o444)).unwrap();
    let (done, asked, _) = erase(&[tree.join("full")], true, &[EraseReply::No]);
    assert_eq!(asked, [read_only(b.clone())]);
    // What was kept keeps its directories, and says nothing more about them.
    assert!(done.is_empty());
    assert!(b.exists());
    assert!(!tree.join("full/a.txt").exists());
}

#[test]
fn a_failure_asks_and_skip_goes_on() {
    if as_root() {
        return;
    }
    let (_directory, tree) = tree();
    let locked = tree.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("x"), "x").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let (done, asked, _) = erase(
        &[locked.clone(), tree.join("f.txt")],
        true,
        &[EraseReply::Yes],
    );
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(asked.len(), 1);
    let EraseQuestion::Failure { path, .. } = &asked[0] else {
        panic!("a failure: {asked:?}");
    };
    assert_eq!(*path, locked.join("x"));
    assert_eq!(done, [tree.join("f.txt")]);
    assert!(locked.join("x").exists());
}

#[test]
fn stopping_mid_walk_keeps_what_is_left() {
    let (_directory, tree) = tree();
    let job = EraseJob::new();
    let stopper = job.clone();
    hooks::AFTER_UNLINK.with(|slot| *slot.borrow_mut() = Some(Box::new(move || stopper.stop())));
    let request = EraseRequest {
        sources: vec![tree.join("full"), tree.join("f.txt")],
        recursive: true,
    };
    let done = run(&request, &job);
    hooks::AFTER_UNLINK.with(|slot| *slot.borrow_mut() = None);
    assert!(done.is_empty());
    assert!(tree.join("full").exists() && tree.join("f.txt").exists());
}

#[test]
fn a_question_crosses_to_the_loop() {
    let (_directory, tree) = tree();
    let job = EraseJob::new();
    let worker_job = job.clone();
    let request = EraseRequest {
        sources: vec![tree.join("full")],
        recursive: false,
    };
    let worker = std::thread::spawn(move || run(&request, &worker_job));
    let mut pending = None;
    for _ in 0..200 {
        pending = job.take_question();
        if pending.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let pending = pending.expect("a question");
    assert_eq!(pending.question, not_empty(tree.join("full")));
    pending.answer(EraseReply::Yes);
    assert_eq!(worker.join().unwrap(), [tree.join("full")]);
    assert!(!tree.join("full").exists());
}

#[test]
fn a_paused_job_holds_the_worker() {
    let (_directory, tree) = tree();
    let job = EraseJob::new();
    job.pause();
    let worker_job = job.clone();
    let request = EraseRequest {
        sources: vec![tree.join("f.txt")],
        recursive: false,
    };
    let worker = std::thread::spawn(move || run(&request, &worker_job));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!worker.is_finished() && tree.join("f.txt").exists());
    job.resume();
    assert_eq!(worker.join().unwrap(), [tree.join("f.txt")]);
    assert!(!tree.join("f.txt").exists());
}
