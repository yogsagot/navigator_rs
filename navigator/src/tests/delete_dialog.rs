//! F8 and Del: the Delete dialog, its questions, its progress box, and the
//! command end to end.  Python's `tests/test_delete_dialog.py`.
//!
//! Python's autouse fixture resets the dialog's session memory; here it is
//! the thread's, and every test has its own thread.  Its monkeypatched
//! `fileerase.run` is `fileerase::hooks::RUN`, which the loop -- on the
//! test's thread -- reads before it starts the worker.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use navkit::testing::{Action, run_app_settling, settle};
use navkit::{Frame, KeyEvent, Tree, Widget, WidgetId};
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::Dialog;
use tempfile::TempDir;

use super::copy_dialog::{
    SETTLE, cursor_on, entry, file, left_of, manager_of, modal_is, navigator_on, record,
    screen_text,
};
use crate::commands::{Delete, DeleteSingle};
use crate::fileerase::{self, ERASING_FILE, EraseJob, EraseQuestion, EraseRequest};
use crate::widgets::Shell;
use crate::widgets::file_ops::delete_dialog::DeleteDialog;
use crate::widgets::file_ops::delete_dialog::delete_dialog::{
    NAME_WIDTH, RECURSIVE, cut, prompt_for,
};
use crate::widgets::file_ops::delete_progress::DeleteProgress;
use crate::widgets::file_ops::delete_progress::delete_progress::count;
use crate::widgets::file_ops::erase_query::EraseQuery;
use crate::widgets::shell::command_line::CommandLine;
use crate::widgets::shell::main_menu::MainMenu;

// -- the dialogs --------------------------------------------------------------

#[test]
fn the_prompt_says_what_is_being_deleted() {
    assert_eq!(prompt_for(&[file("f.txt")]), "file ~f.txt~?");
    assert_eq!(prompt_for(&[entry("src", true)]), "directory ~src~?");
    assert_eq!(
        prompt_for(&[file("a"), file("b"), file("c")]),
        "these ~3 files~?"
    );
    assert_eq!(prompt_for(&[file("a~b")]), "file ~a~~b~?");
}

#[test]
fn a_long_name_loses_its_middle() {
    let name = format!("{}{}", "a".repeat(30), "b".repeat(30));
    let cut = cut(&name, NAME_WIDTH);
    assert_eq!(cut.chars().count(), 40);
    assert!(cut.starts_with(&"a".repeat(18)) && cut.ends_with(&"b".repeat(19)));
}

/// A Delete dialog in a tree of its own, laid out.
fn dialog(entries: &[crate::widgets::manager::panel::DirEntry], here: &Path) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = DeleteDialog::insert_for(&mut tree, Frame::default(), entries, here);
    tree.set_root(Some(id));
    tree.layout(id, 80, 24);
    settle();
    (tree, id)
}

fn options_value(tree: &Tree, id: WidgetId) -> &navkit::reactive::Reactive<i64> {
    let options = tree.get::<DeleteDialog>(id).unwrap().options;
    &tree.find::<CheckBoxes>(options).unwrap().value
}

fn text_of(tree: &Tree, button: WidgetId) -> String {
    tree.get::<Button>(button).unwrap().text.get()
}

#[test]
fn yes_answers_a_request_and_recursive_is_remembered() {
    let directory = TempDir::new().unwrap();
    let here = directory.path();
    let (tree, id) = dialog(&[file("f.txt"), entry("d", true)], here);
    let base = tree.find::<Dialog>(id).unwrap();
    assert_eq!(base.modal().title.get(), "Delete");
    assert_eq!(text_of(&tree, base.ok), "~Y~es");
    assert_eq!(text_of(&tree, base.cancel), "~N~o");
    assert_eq!(options_value(&tree, id).get(), 0);
    let found = tree.get::<DeleteDialog>(id).unwrap();
    assert_eq!(
        found.accept(),
        Some(EraseRequest {
            sources: vec![here.join("f.txt"), here.join("d")],
            recursive: false,
        })
    );
    options_value(&tree, id).set(RECURSIVE);
    assert!(found.accept().unwrap().recursive);
    let (again, id) = dialog(&[file("f.txt")], here);
    assert_eq!(options_value(&again, id).get(), RECURSIVE);
}

#[test]
fn the_dialog_opens_with_the_focus_on_yes() {
    let directory = TempDir::new().unwrap();
    let (tree, id) = dialog(&[file("f.txt")], directory.path());
    let order = tree.focusable(id);
    assert_eq!(order.first(), Some(&tree.find::<Dialog>(id).unwrap().ok));
    // The box after the buttons.
    assert_eq!(
        order.last(),
        Some(&tree.get::<DeleteDialog>(id).unwrap().options)
    );
}

fn query(question: &EraseQuestion) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = EraseQuery::insert_for(&mut tree, Frame::default(), question);
    tree.set_root(Some(id));
    tree.layout(id, 80, 24);
    settle();
    (tree, id)
}

#[test]
fn the_query_orders_its_buttons_by_kind() {
    let directory = TempDir::new().unwrap();
    let (tree, id) = query(&EraseQuestion::NotEmpty {
        path: directory.path().join("d"),
    });
    let found = tree.get::<EraseQuery>(id).unwrap();
    assert_eq!(
        found.buttons_row(),
        [found.refuse, found.agree, found.every, found.abandon]
    );
    assert_eq!(Dialog::default_button(&tree, id), Some(found.refuse));
    assert_eq!(tree.focusable(id), found.buttons_row());
    let details = tree
        .get::<navml::widgets::dialog::static_text::StaticText>(found.details)
        .unwrap()
        .text
        .get();
    assert!(details.contains("Directory d\nis not empty."));

    let (tree, id) = query(&EraseQuestion::ReadOnly {
        path: directory.path().join("f"),
    });
    let found = tree.get::<EraseQuery>(id).unwrap();
    assert_eq!(found.kind.get(), "read-only");
    assert_eq!(
        found.buttons_row(),
        [found.agree, found.refuse, found.every]
    );
    assert_eq!(Dialog::default_button(&tree, id), Some(found.agree));
    assert_eq!(tree.focusable(id), found.buttons_row());
    assert!(!tree.geometry(found.abandon).visible.get());
    let details = tree
        .get::<navml::widgets::dialog::static_text::StaticText>(found.details)
        .unwrap()
        .text
        .get();
    assert!(details.contains("is marked as Read-Only."));
    // The three are centred: Yes first, at the first slot.
    let x = |button: WidgetId| tree.frame(button).x;
    assert_eq!(
        (x(found.agree), x(found.refuse), x(found.every)),
        (8, 21, 34)
    );
}

#[test]
fn the_progress_box_counts_and_cancels() {
    let mut tree = Tree::new();
    let id = DeleteProgress::insert(&mut tree, Frame::default());
    let base = tree.find::<Dialog>(id).unwrap();
    assert_eq!(base.modal().title.get(), "Erase");
    assert_eq!(text_of(&tree, base.ok), "~C~ancel");
    assert_eq!(count(1234, 5000, 24), "1,234 of 5,000 (24%)");
    assert_eq!(count(0, 0, 0), "");
    assert!(base.accept().get::<EraseRequest>().is_none() && base.accept().get::<bool>().is_none());
}

// -- end to end ---------------------------------------------------------------

/// `a` holding `one.txt`, `two.txt` and `full/x`; `b` empty.
fn two() -> (TempDir, PathBuf, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir_all(a.join("full")).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(a.join("one.txt"), "one").unwrap();
    fs::write(a.join("two.txt"), "two").unwrap();
    fs::write(a.join("full/x"), "x").unwrap();
    (directory, a, b)
}

fn tag(names: &'static [&'static str]) -> Action {
    Action::call(move |context| {
        left_of(&context.tree)
            .marked
            .set(names.iter().map(|name| name.to_string()).collect());
    })
}

fn pause() -> Action {
    Action::call(|_| {})
}

#[test]
fn f8_deletes_what_is_tagged_and_untags_it() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        tag(&["one.txt", "two.txt"]),
        KeyEvent::new("f8").into(),
        record(&asked, |context| {
            let text = screen_text(context);
            (
                modal_is::<DeleteDialog>(context),
                text.contains("Do you wish to delete"),
                text.contains("these 2 files?"),
                text.contains("Recursive delete"),
            )
        }),
        KeyEvent::new("enter").into(),
        pause(),
        record(&after, |context| {
            (
                context.tree.modal().is_none(),
                left_of(&context.tree).marked.get().is_empty(),
            )
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*asked.lock().unwrap(), [(true, true, true, true)]);
    assert_eq!(*after.lock().unwrap(), [(true, true)]);
    assert!(!a.join("one.txt").exists() && !a.join("two.txt").exists());
}

#[test]
fn no_deletes_nothing() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        KeyEvent::new("f8").into(),
        KeyEvent {
            char: Some('n'),
            alt: true,
            ..KeyEvent::new("n")
        }
        .into(),
        record(&after, |context| context.tree.modal().is_none()),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*after.lock().unwrap(), [true]);
    assert!(a.join("one.txt").exists());
}

fn set_line(text: &'static str) -> Action {
    Action::call(move |context| {
        let root = context.tree.root().unwrap();
        let line = context.tree.get::<Shell>(root).unwrap().command_line;
        context
            .tree
            .get::<CommandLine>(line)
            .unwrap()
            .set_text(text);
    })
}

fn enables(
    context: &navkit::application::AppContext,
    command: &dyn navkit::commands::Command,
) -> bool {
    let tree = &context.tree;
    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
    manager_of(tree).enables(shell.manager, tree, command)
}

#[test]
fn del_deletes_with_the_line_empty_and_edits_it_otherwise() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let opened = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        set_line("abc"),
        record(&seen, |context| {
            (
                enables(context, &Delete { by_key: true }),
                enables(context, &Delete::default()),
                enables(context, &DeleteSingle { by_key: true }),
            )
        }),
        set_line(""),
        KeyEvent::new("delete").into(),
        record(&opened, |context| modal_is::<DeleteDialog>(context)),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(false, true, false)]);
    assert_eq!(*opened.lock().unwrap(), [true]);
}

#[test]
fn shift_f8_ignores_the_tags() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let painted = Arc::new(Mutex::new(Vec::new()));
    let marked = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        tag(&["two.txt"]),
        cursor_on("one.txt"),
        KeyEvent {
            shift: true,
            ..KeyEvent::new("f8")
        }
        .into(),
        record(&painted, |context| {
            screen_text(context).contains("file one.txt?")
        }),
        KeyEvent::new("enter").into(),
        pause(),
        record(&marked, |context| left_of(&context.tree).marked.get()),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*painted.lock().unwrap(), [true]);
    assert!(!a.join("one.txt").exists() && a.join("two.txt").exists());
    assert_eq!(
        marked.lock().unwrap()[0].iter().collect::<Vec<_>>(),
        ["two.txt"]
    );
}

#[test]
fn delete_is_disabled_on_dot_dot() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        record(&seen, |context| {
            let tree = &context.tree;
            let left = manager_of(tree).left;
            let bound = tree
                .bindings_from(Some(left))
                .get("f8")
                .is_some_and(|binding| (&**binding as &dyn std::any::Any).is::<Delete>());
            (bound, true)
        }),
        cursor_on("one.txt"),
        record(&seen, |context| {
            (
                enables(context, &Delete::default()),
                enables(context, &DeleteSingle::default()),
            )
        }),
        Action::call(|context| left_of(&context.tree).cursor.set(0)),
        record(&seen, |context| {
            (
                enables(context, &Delete::default()),
                enables(context, &DeleteSingle::default()),
            )
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [(true, true), (true, true), (false, false)]
    );
}

#[test]
fn a_non_empty_directory_asks_and_no_keeps_it() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("full"),
        KeyEvent::new("f8").into(),
        KeyEvent::new("enter").into(),
        pause(),
        pause(),
        record(&asked, |context| {
            (
                modal_is::<EraseQuery>(context),
                screen_text(context).contains("is not empty."),
            )
        }),
        KeyEvent::new("enter").into(),
        pause(),
        record(&after, |context| context.tree.modal().is_none()),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*asked.lock().unwrap(), [(true, true)]);
    assert_eq!(*after.lock().unwrap(), [true]);
    assert!(a.join("full/x").exists());
}

#[test]
fn escape_on_the_question_stops_the_whole_delete() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        tag(&["full", "one.txt"]),
        KeyEvent::new("f8").into(),
        KeyEvent::new("enter").into(),
        pause(),
        pause(),
        record(&asked, |context| modal_is::<EraseQuery>(context)),
        KeyEvent::new("escape").into(),
        pause(),
        record(&after, |context| context.tree.modal().is_none()),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*asked.lock().unwrap(), [true]);
    assert_eq!(*after.lock().unwrap(), [true]);
    // Cancel, not No: the file after the directory stays too.
    assert!(a.join("full/x").exists() && a.join("one.txt").exists());
}

#[test]
fn recursive_deletes_a_non_empty_directory_unasked() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("full"),
        KeyEvent::new("f8").into(),
        Action::call(|context| {
            let tree = &context.tree;
            let options = tree
                .get::<DeleteDialog>(tree.modal().unwrap())
                .unwrap()
                .options;
            tree.find::<CheckBoxes>(options)
                .unwrap()
                .value
                .set(RECURSIVE);
        }),
        KeyEvent::new("enter").into(),
        pause(),
        pause(),
        record(&after, |context| context.tree.modal().is_none()),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*after.lock().unwrap(), [true]);
    assert!(!a.join("full").exists());
}

/// A stand-in eraser that works until it is stopped, then leaves a mark
/// beside its first source.
fn slow(request: &EraseRequest, job: &EraseJob) -> Vec<PathBuf> {
    job.set_total(10);
    job.set_action(ERASING_FILE, &request.sources[0]);
    while !job.is_stopped() {
        job.wait_while_paused();
        std::thread::sleep(Duration::from_millis(10));
    }
    fs::write(request.sources[0].with_file_name("stopped"), "").unwrap();
    Vec::new()
}

#[test]
fn cancel_on_the_progress_box_asks_before_it_stops() {
    let (_directory, a, b) = two();
    fileerase::hooks::RUN.with(|slot| slot.set(Some(slow)));
    let mut app = navigator_on(&a, &b);
    let shown = Arc::new(Mutex::new(Vec::new()));
    let abort = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        KeyEvent::new("f8").into(),
        KeyEvent::new("enter").into(),
        pause(),
        pause(),
        record(&shown, |context| {
            let text = screen_text(context);
            (
                modal_is::<DeleteProgress>(context),
                text.contains("Erasing the file"),
                text.contains("Cancel"),
            )
        }),
        KeyEvent::new("escape").into(),
        pause(),
        record(&abort, |context| {
            let tree = &context.tree;
            tree.modal()
                .and_then(|modal| tree.find::<Dialog>(modal))
                .map(|dialog| dialog.prompt.get())
        }),
        KeyEvent::new("enter").into(),
        pause(),
        pause(),
        record(&after, |context| context.tree.modal().is_none()),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*shown.lock().unwrap(), [(true, true, true)]);
    assert_eq!(
        *abort.lock().unwrap(),
        [Some("Abort operation?".to_string())]
    );
    assert_eq!(*after.lock().unwrap(), [true]);
    assert!(a.join("stopped").exists());
    assert!(a.join("one.txt").exists());
}

#[test]
fn the_file_menu_has_both_entries() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![record(&seen, |context| {
        use navml::widgets::menu::menu_item::MenuItem;
        use navml::widgets::menu::sub_menu::{Anchor, item_for};
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let file = tree.get::<MainMenu>(shell.menu).unwrap().file;
        let read = |anchor: Anchor<'_>| {
            let item = item_for(tree, file, &anchor).unwrap();
            let item = tree.find::<MenuItem>(item).unwrap();
            (item.text.get(), item.key.get())
        };
        (
            read(Anchor::kind::<Delete>()),
            read(Anchor::kind::<DeleteSingle>()),
        )
    })];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [(
            ("~D~elete".to_string(), "F8".to_string()),
            ("Delete single file".to_string(), "Shift-Del".to_string())
        )]
    );
}
