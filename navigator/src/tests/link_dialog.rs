//! Shift+F5: the Create symlink dialog, the links it makes, and the command
//! end to end.  Python's `tests/test_link_dialog.py`.
//!
//! Python's autouse fixture resets the dialog's session memory; here it is
//! the thread's, and every test has its own thread.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::testing::{Action, run_app_settling, settle};
use navkit::{Frame, KeyEvent, Tree, Widget, WidgetId};
use navml::history;
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::control::parse_shortcut;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::input_line::InputLine;
use tempfile::TempDir;

use super::copy_dialog::{
    SETTLE, cursor_on, entry, file, left_of, manager_of, modal_is, navigator_on, record, right_of,
    screen_text, two,
};
use crate::filelink::{LinkRequest, absolute, link_path, make_link, relative_path};
use crate::widgets::Shell;
use crate::widgets::file_ops::link_dialog::LinkDialog;
use crate::widgets::file_ops::link_dialog::link_dialog::{RELATIVE, prompt_for};
use crate::widgets::manager::commands::MakeLink;
use crate::widgets::manager::panel::DirEntry;
use crate::widgets::shell::main_menu::MainMenu;
use crate::widgets::tree::change_dir_dialog::ChangeDirDialog;

// -- the dialog ---------------------------------------------------------------

#[test]
fn the_prompt_says_what_is_being_linked() {
    assert_eq!(
        prompt_for(&[file("f.txt")]),
        "Create ~s~ymlink to file ~f.txt~ in"
    );
    assert_eq!(
        prompt_for(&[entry("src", true)]),
        "Create ~s~ymlink to Directory ~src~ in"
    );
    assert_eq!(
        prompt_for(&[file("a"), file("b"), file("c")]),
        "Create ~s~ymlink to ~3 files~ in"
    );
    assert_eq!(
        prompt_for(&[file("a~b")]),
        "Create ~s~ymlink to file ~a~~b~ in"
    );
}

/// A Create symlink dialog in a tree of its own, not shown.
fn dialog(entries: &[DirEntry], here: &Path, other: &Path) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = LinkDialog::insert_for(
        &mut tree,
        Frame::default(),
        entries,
        here,
        Some(other),
        true,
    );
    settle();
    (tree, id)
}

fn target_value(tree: &Tree, id: WidgetId) -> String {
    let dialog = tree.get::<LinkDialog>(id).unwrap();
    tree.get::<Field>(dialog.target).unwrap().value.get()
}

fn options_value(tree: &Tree, id: WidgetId) -> &navkit::reactive::Reactive<i64> {
    let dialog = tree.get::<LinkDialog>(id).unwrap();
    &tree.find::<CheckBoxes>(dialog.options).unwrap().value
}

#[test]
fn the_dialog_opens_on_the_other_panel() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let (tree, id) = dialog(&[file("f.txt")], &root.join("a"), &root.join("b"));
    assert_eq!(
        tree.find::<Dialog>(id).unwrap().modal().title.get(),
        "Create symlink"
    );
    let b = root.join("b");
    assert_eq!(target_value(&tree, id), format!("{}/f.txt", b.display()));
    let line = tree
        .get::<Field>(tree.get::<LinkDialog>(id).unwrap().target)
        .unwrap()
        .entry;
    assert_eq!(
        tree.find::<InputLine>(line).unwrap().selected_text(),
        target_value(&tree, id)
    );
    assert_eq!(options_value(&tree, id).get(), 0);
    assert!(
        history::shared()
            .borrow()
            .entries("link")
            .contains(&format!("{}/", b.display()))
    );
}

#[test]
fn ok_answers_a_request_and_relative_is_remembered() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let (tree, id) = dialog(&[file("f.txt"), file("g")], root, &root.join("b"));
    options_value(&tree, id).set(RELATIVE);
    assert_eq!(
        tree.get::<LinkDialog>(id).unwrap().accept(),
        Some(LinkRequest {
            sources: vec![root.join("f.txt"), root.join("g")],
            target: format!("{}/", root.join("b").display()),
            relative: true,
        })
    );
    let (again, id) = dialog(&[file("f.txt")], root, &root.join("b"));
    assert_eq!(options_value(&again, id).get(), RELATIVE);
}

#[test]
fn an_empty_line_answers_nothing() {
    let directory = TempDir::new().unwrap();
    let (tree, id) = dialog(&[file("f.txt")], directory.path(), directory.path());
    assert_eq!(tree.get::<LinkDialog>(id).unwrap().accept(), None);
}

/// Rust only: Copy's row of buttons, and the line first.
#[test]
fn the_buttons_are_copys() {
    let directory = TempDir::new().unwrap();
    let (mut tree, id) = dialog(&[file("f.txt")], directory.path(), directory.path());
    tree.set_root(Some(id));
    tree.layout(id, 80, 24);
    settle();
    let found = tree.get::<LinkDialog>(id).unwrap();
    let captions: Vec<(String, i32)> = found
        .buttons_row()
        .iter()
        .map(|&button| {
            let text = parse_shortcut(&tree.get::<Button>(button).unwrap().text.get()).0;
            (text, tree.frame(button).x)
        })
        .collect();
    assert_eq!(
        captions,
        [
            ("OK".to_string(), 5),
            ("Cancel".to_string(), 18),
            ("Tree".to_string(), 31),
            ("Help".to_string(), 44)
        ]
    );
    let line = tree.get::<Field>(found.target).unwrap().entry;
    assert_eq!(tree.focusable(id).first(), Some(&line));
}

// -- the model ----------------------------------------------------------------

#[test]
fn a_link_holds_an_absolute_or_a_relative_path() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let (source, dest) = (root.join("a/f.txt"), root.join("b/c/f.txt"));
    assert_eq!(link_path(&source, &dest, false), source);
    assert_eq!(
        link_path(&source, &dest, true),
        PathBuf::from("../../a/f.txt")
    );
}

#[test]
fn make_link_links_and_refuses_what_exists() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    fs::write(root.join("f.txt"), "x").unwrap();
    make_link(&root.join("f.txt"), &root.join("l"), true).unwrap();
    assert_eq!(
        fs::read_link(root.join("l")).unwrap(),
        PathBuf::from("f.txt")
    );
    assert_eq!(fs::read_to_string(root.join("l")).unwrap(), "x");
    // A dangling link is still in the way.
    symlink("nowhere", root.join("dangling")).unwrap();
    let error = make_link(&root.join("f.txt"), &root.join("dangling"), false).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
}

#[test]
fn a_link_to_nothing_is_made() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    make_link(&root.join("missing"), &root.join("l"), false).unwrap();
    assert_eq!(fs::read_link(root.join("l")).unwrap(), root.join("missing"));
}

/// Rust only: Python's `os.path.abspath` and `relpath`, which std lacks,
/// fold a path by its spelling and follow no link.
#[test]
fn paths_are_folded_by_their_spelling() {
    assert_eq!(
        absolute(Path::new("/a/./b//c/../d")),
        PathBuf::from("/a/b/d")
    );
    assert_eq!(absolute(Path::new("/../x")), PathBuf::from("/x"));
    assert_eq!(
        absolute(Path::new("rel")),
        std::env::current_dir().unwrap().join("rel")
    );
    assert_eq!(
        relative_path(Path::new("/a/b"), Path::new("/a/b")),
        PathBuf::from(".")
    );
    assert_eq!(
        relative_path(Path::new("/a/b"), Path::new("/a")),
        PathBuf::from("b")
    );
    assert_eq!(
        relative_path(Path::new("/a"), Path::new("/a/b/c")),
        PathBuf::from("../..")
    );
    assert_eq!(
        relative_path(Path::new("/x/y"), Path::new("/a/b")),
        PathBuf::from("../../x/y")
    );
}

// -- end to end ---------------------------------------------------------------

fn shift_f5() -> Action {
    KeyEvent {
        shift: true,
        ..KeyEvent::new("f5")
    }
    .into()
}

#[test]
fn shift_f5_links_into_the_other_panel() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        shift_f5(),
        record(&opened, |context| {
            (
                modal_is::<LinkDialog>(context),
                screen_text(context).contains(" Create symlink "),
            )
        }),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        record(&after, |context| {
            let tree = &context.tree;
            let right: Vec<String> = right_of(tree)
                .entries()
                .into_iter()
                .map(|entry| entry.name)
                .collect();
            (tree.modal().is_none(), right)
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*opened.lock().unwrap(), [(true, true)]);
    let (closed, right) = after.lock().unwrap()[0].clone();
    assert!(closed);
    assert!(right.contains(&"one.txt".to_string()));
    assert_eq!(fs::read_link(b.join("one.txt")).unwrap(), a.join("one.txt"));
}

#[test]
fn tagged_entries_are_each_linked_relatively_and_untagged() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let marked = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        Action::call(|context| {
            left_of(&context.tree).marked.set(
                ["one.txt", "two.txt"]
                    .iter()
                    .map(|name| name.to_string())
                    .collect(),
            );
        }),
        shift_f5(),
        Action::call(|context| {
            let tree = &context.tree;
            let modal = tree.modal().unwrap();
            let options = tree.get::<LinkDialog>(modal).unwrap().options;
            tree.find::<CheckBoxes>(options)
                .unwrap()
                .value
                .set(RELATIVE);
        }),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        record(&marked, |context| left_of(&context.tree).marked.get()),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(
        fs::read_link(b.join("one.txt")).unwrap(),
        PathBuf::from("../a/one.txt")
    );
    assert_eq!(
        fs::read_link(b.join("two.txt")).unwrap(),
        PathBuf::from("../a/two.txt")
    );
    assert!(marked.lock().unwrap()[0].is_empty());
}

#[test]
fn a_link_in_the_way_asks_to_skip() {
    let (_directory, a, b) = two();
    fs::write(b.join("one.txt"), "old").unwrap();
    let mut app = navigator_on(&a, &b);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        shift_f5(),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        record(&asked, |context| {
            let tree = &context.tree;
            let title = tree
                .modal()
                .and_then(|modal| tree.find::<Dialog>(modal))
                .map(|dialog| dialog.modal().title.get());
            (title, screen_text(context).contains("exists"))
        }),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        record(&after, |context| context.tree.modal().is_none()),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*asked.lock().unwrap(), [(Some("Error".to_string()), true)]);
    assert_eq!(*after.lock().unwrap(), [true]);
    assert_eq!(fs::read_to_string(b.join("one.txt")).unwrap(), "old");
    assert!(!b.join("one.txt").symlink_metadata().unwrap().is_symlink());
}

#[test]
fn shift_f5_is_bound_and_disabled_on_dot_dot() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        record(&seen, |context| {
            let tree = &context.tree;
            let left = manager_of(tree).left;
            let bound = tree
                .bindings_from(Some(left))
                .get("shift+f5")
                .is_some_and(|binding| (&**binding as &dyn std::any::Any).is::<MakeLink>());
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let on_file = manager_of(tree).enables(shell.manager, tree, &MakeLink);
            (bound, on_file)
        }),
        Action::call(|context| left_of(&context.tree).cursor.set(0)),
        record(&seen, |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            (
                true,
                manager_of(tree).enables(shell.manager, tree, &MakeLink),
            )
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, true), (true, false)]);
}

#[test]
fn the_file_menu_has_the_entry() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![record(&seen, |context| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let file = tree.get::<MainMenu>(shell.menu).unwrap().file;
        let item = navml::widgets::menu::sub_menu::item_for(
            tree,
            file,
            &navml::widgets::menu::sub_menu::Anchor::kind::<MakeLink>(),
        )
        .unwrap();
        let item = tree
            .find::<navml::widgets::menu::menu_item::MenuItem>(item)
            .unwrap();
        (item.text.get(), item.key.get())
    })];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [("Create ~s~ymlink...".to_string(), "Shift-F5".to_string())]
    );
}

/// Rust only: F10 opens *Choose Directory* on the panel's directory, and a
/// cancelled tree gives the keyboard back to the line -- the function Copy
/// and Create symlink share.
#[test]
fn f10_opens_the_tree_and_escape_comes_back_to_the_line() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        shift_f5(),
        KeyEvent::new("f10").into(),
        record(&seen, |context| {
            (modal_is::<ChangeDirDialog>(context), false)
        }),
        KeyEvent::new("escape").into(),
        record(&seen, |context| {
            let tree = &context.tree;
            let modal = tree.modal().unwrap();
            let target = tree.get::<LinkDialog>(modal).unwrap().target;
            let line = tree.get::<Field>(target).unwrap().entry;
            (
                modal_is::<LinkDialog>(context),
                tree.focused() == Some(line),
            )
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, false), (true, true)]);
}

/// Rust only: Cancel on the *Skip* box stops the rest; nothing after it is
/// linked or asked about.
#[test]
fn cancel_on_a_link_in_the_way_stops_the_rest() {
    let (_directory, a, b) = two();
    fs::write(b.join("one.txt"), "old").unwrap();
    let mut app = navigator_on(&a, &b);
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        Action::call(|context| {
            left_of(&context.tree).marked.set(
                ["one.txt", "two.txt"]
                    .iter()
                    .map(|name| name.to_string())
                    .collect(),
            );
        }),
        shift_f5(),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        KeyEvent::new("escape").into(),
        Action::call(|_| {}),
        record(&after, |context| {
            (
                context.tree.modal().is_none(),
                left_of(&context.tree).marked.get().len(),
            )
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*after.lock().unwrap(), [(true, 2)]);
    assert!(b.join("two.txt").symlink_metadata().is_err());
}

/// Rust only: a directory on the line that is not there yet is offered, as
/// Copy offers it -- with *Create non-existing dir* ticked -- and the link is
/// made inside it.
#[test]
fn a_new_directory_is_offered_and_linked_into() {
    let (_directory, a, b) = two();
    crate::settings::shared().confirmations.create_dir.set(true);
    let mut app = navigator_on(&a, &b);
    let new = b.join("new");
    let typed = format!("{}/", new.display());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        shift_f5(),
        Action::call(move |context| {
            let tree = &context.tree;
            let modal = tree.modal().unwrap();
            let target = tree.get::<LinkDialog>(modal).unwrap().target;
            tree.get::<Field>(target).unwrap().value.set(typed);
        }),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
        record(&asked, |context| {
            screen_text(context).contains("create directory")
        }),
        KeyEvent::new("enter").into(),
        Action::call(|_| {}),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*asked.lock().unwrap(), [true]);
    assert_eq!(
        fs::read_link(new.join("one.txt")).unwrap(),
        a.join("one.txt")
    );
}

/// Rust only: from the Tree button (Alt+T), where the keyboard was on the
/// button, a cancelled tree still sends it back to the line.
#[test]
fn the_tree_button_hands_the_keyboard_back_to_the_line() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        shift_f5(),
        KeyEvent {
            char: Some('t'),
            alt: true,
            ..KeyEvent::new("t")
        }
        .into(),
        record(&seen, |context| modal_is::<ChangeDirDialog>(context)),
        KeyEvent::new("escape").into(),
        record(&seen, |context| {
            let tree = &context.tree;
            let modal = tree.modal().unwrap();
            let target = tree.get::<LinkDialog>(modal).unwrap().target;
            tree.focused() == Some(tree.get::<Field>(target).unwrap().entry)
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*seen.lock().unwrap(), [true, true]);
}
