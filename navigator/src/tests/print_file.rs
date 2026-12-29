//! Ctrl+F9 in the file manager: DN's `CM_Print` -> `PrintFiles` (FLTOOLS.PAS,
//! GAUGES.PAS).  Python's `tests/test_print_file.py`.
//!
//! Python monkeypatches `printing.shutil.which` and `printing.subprocess.run`;
//! here [`spooler`] puts a stand-in in `printing::hooks::SPOOLER`, which a
//! `Spooler` takes when the loop's thread makes one.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use navkit::KeyEvent;
use navkit::testing::{Action, run_app};
use tempfile::TempDir;

use super::copy_dialog::{cursor_on, left_of, navigator_on, record};
use crate::printing::hooks::SPOOLER;

/// What the stand-in for `lp` was given, each job its arguments and input.
pub(super) type Jobs = Arc<Mutex<Vec<(Vec<String>, Option<Vec<u8>>)>>>;

/// What the stand-in answers: an exit status and its standard error.
pub(super) type Answer = Arc<Mutex<(i32, Vec<u8>)>>;

/// `lp` stood in for on this thread: what it was given, and what it answers.
pub(super) fn spooler() -> (Jobs, Answer) {
    let jobs: Jobs = Arc::default();
    let answer: Answer = Arc::new(Mutex::new((0, Vec::new())));
    let (given, answered) = (jobs.clone(), answer.clone());
    SPOOLER.with(|hook| {
        *hook.borrow_mut() = Some((
            Arc::new(|_: &str| true),
            Arc::new(move |argv: &[String], input: Option<&[u8]>| {
                given
                    .lock()
                    .unwrap()
                    .push((argv.to_vec(), input.map(<[u8]>::to_vec)));
                Ok(answered.lock().unwrap().clone())
            }),
        ));
    });
    (jobs, answer)
}

/// A directory `sub` and the files `a.txt` and `b.txt`.
fn tree() -> TempDir {
    let directory = TempDir::new().unwrap();
    std::fs::create_dir(directory.path().join("sub")).unwrap();
    std::fs::write(directory.path().join("a.txt"), "a").unwrap();
    std::fs::write(directory.path().join("b.txt"), "b").unwrap();
    directory
}

fn ctrl_f9() -> Action {
    KeyEvent {
        ctrl: true,
        ..KeyEvent::new("f9")
    }
    .into()
}

fn alt(letter: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(letter)
    }
    .into()
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn tag(names: &'static [&'static str]) -> Action {
    Action::call(move |context| {
        let marked: BTreeSet<String> = names.iter().map(|name| name.to_string()).collect();
        left_of(&context.tree).marked.set(marked);
    })
}

fn prompt(seen: &Arc<Mutex<Vec<Option<String>>>>) -> Action {
    record(seen, |context| {
        let tree = &context.tree;
        tree.modal()
            .and_then(|modal| tree.find::<navml::widgets::dialog::dialog::Dialog>(modal))
            .map(|dialog| dialog.prompt.get_untracked())
    })
}

/// Ctrl+F9 after `before`, answered `answer`: what was asked, and the left
/// panel's tags after.
fn press_ctrl_f9(
    root: &Path,
    before: Vec<Action>,
    answer: &str,
) -> (Vec<Option<String>>, BTreeSet<String>) {
    let mut app = navigator_on(root, root);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let tags = Arc::new(Mutex::new(Vec::new()));
    let mut actions = before;
    actions.extend([
        ctrl_f9(),
        pause(),
        prompt(&asked),
        alt(answer),
        pause(),
        pause(),
    ]);
    actions.push(record(&tags, |context| {
        left_of(&context.tree).marked.get_untracked()
    }));
    run_app(&mut app, actions).unwrap();
    let asked = asked.lock().unwrap().clone();
    let tags = tags.lock().unwrap().remove(0);
    (asked, tags)
}

#[test]
fn ctrl_f9_prints_the_file_under_the_cursor() {
    let (jobs, _) = spooler();
    let directory = tree();
    let root = directory.path();
    let (asked, _) = press_ctrl_f9(root, vec![cursor_on("a.txt")], "y");
    assert_eq!(asked, [Some("Print file a.txt?".to_string())]);
    let path = root.join("a.txt").display().to_string();
    assert_eq!(
        *jobs.lock().unwrap(),
        [(vec!["lp".to_string(), path], None)]
    );
}

#[test]
fn ctrl_f9_prints_the_tagged_files_skipping_directories_and_untags_them() {
    let (jobs, _) = spooler();
    let directory = tree();
    let root = directory.path();
    let (asked, tags) = press_ctrl_f9(root, vec![tag(&["a.txt", "b.txt", "sub"])], "y");
    // DN counted the directory too.
    assert_eq!(asked, [Some("Print 3 files?".to_string())]);
    let argv = |name: &str| vec!["lp".to_string(), root.join(name).display().to_string()];
    assert_eq!(
        *jobs.lock().unwrap(),
        [(argv("a.txt"), None), (argv("b.txt"), None)]
    );
    assert_eq!(tags, BTreeSet::from(["sub".to_string()]));
}

#[test]
fn no_prints_nothing() {
    let (jobs, _) = spooler();
    let directory = tree();
    press_ctrl_f9(directory.path(), vec![cursor_on("a.txt")], "n");
    assert!(jobs.lock().unwrap().is_empty());
}

#[test]
fn a_directory_alone_prints_nothing_and_asks_nothing() {
    let (jobs, _) = spooler();
    let directory = tree();
    let (asked, _) = press_ctrl_f9(directory.path(), vec![cursor_on("sub")], "y");
    assert_eq!(asked, [None]);
    assert!(jobs.lock().unwrap().is_empty());
}

#[test]
fn a_refusing_spooler_stops_and_keeps_the_rest_tagged() {
    let (jobs, answer) = spooler();
    *answer.lock().unwrap() = (1, b"lp: Error - No default destination.".to_vec());
    let directory = tree();
    let mut app = navigator_on(directory.path(), directory.path());
    let said = Arc::new(Mutex::new(Vec::new()));
    let tags = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            tag(&["a.txt", "b.txt"]),
            ctrl_f9(),
            pause(),
            alt("y"),
            pause(),
            pause(),
            prompt(&said),
            // The error put away: the run does not go on to b.txt.
            KeyEvent::new("enter").into(),
            pause(),
            pause(),
            record(&tags, |context| {
                left_of(&context.tree).marked.get_untracked()
            }),
        ],
    )
    .unwrap();
    assert_eq!(
        *said.lock().unwrap(),
        [Some(
            "Cannot print a.txt: lp: Error - No default destination.".to_string()
        )]
    );
    assert_eq!(jobs.lock().unwrap().len(), 1);
    assert_eq!(
        tags.lock().unwrap()[0],
        BTreeSet::from(["a.txt".to_string(), "b.txt".to_string()])
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn the_question_counts_what_was_selected_not_what_is_printed() {
    let (jobs, _) = spooler();
    let directory = tree();
    let (asked, _) = press_ctrl_f9(directory.path(), vec![tag(&["a.txt", "sub"])], "y");
    assert_eq!(asked, [Some("Print 2 files?".to_string())]);
    assert_eq!(jobs.lock().unwrap().len(), 1);
}

#[test]
fn ctrl_f9_waits_for_a_selection() {
    use crate::commands::PrintFile;

    let directory = tree();
    let mut app = navigator_on(directory.path(), directory.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let enabled = |seen: &Arc<Mutex<Vec<bool>>>| {
        record(seen, |context| context.tree.command_enabled(&PrintFile))
    };
    run_app(
        &mut app,
        vec![
            cursor_on(".."),
            enabled(&seen),
            cursor_on("a.txt"),
            enabled(&seen),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [false, true]);
}
