//! Alt+L: `MakeListFile`, the tagged files written to a list file --
//! Python's `test_make_list.py`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree, WidgetId};
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::field::Field;
use tempfile::TempDir;

use super::{quiet_navigator, the_manager};
use crate::makelist::{AUTO_PATHS, STORE_PATHS, make_lines, templates};
use crate::widgets::manager::make_list_dialog::MakeListDialog;
use crate::widgets::manager::panel::Panel;
use crate::widgets::manager::select_dialog::SelectDialog;

fn files() -> Vec<PathBuf> {
    vec![PathBuf::from("/w/a b.txt"), PathBuf::from("/w/README")]
}

#[test]
fn a_plain_list_is_the_names_as_they_are_or_the_paths() {
    let w = Path::new("/w");
    assert_eq!(make_lines(&files(), "", w, 0), ["a b.txt", "README"]);
    assert_eq!(
        make_lines(&files(), "", w, STORE_PATHS),
        ["/w/a b.txt", "/w/README"]
    );
    assert_eq!(
        make_lines(&files(), "", w, AUTO_PATHS),
        ["a b.txt", "README"]
    );
    assert_eq!(
        make_lines(&files(), "", Path::new("/x"), AUTO_PATHS),
        ["/w/a b.txt", "/w/README"]
    );
}

#[test]
fn an_action_without_macros_is_followed_by_the_quoted_file() {
    assert_eq!(
        make_lines(&files(), "cp ", Path::new("/w"), 0),
        ["cp 'a b.txt'", "cp README"]
    );
}

#[test]
fn each_template_is_a_line_and_autodetermine_puts_the_directory_in() {
    assert_eq!(templates("a;b;;c"), ["a", "b;c"]);
    let lines = make_lines(&files(), "cp !.! /bk;rm !.!", Path::new("/x"), AUTO_PATHS);
    assert_eq!(
        lines,
        [
            "cp /w/'a b'.txt /bk",
            "rm /w/'a b'.txt",
            "cp /w/README /bk",
            "rm /w/README"
        ]
    );
    assert_eq!(
        make_lines(&files()[1..], "echo !! !/ !\\ [!:]", Path::new("/w"), 0),
        ["echo ! /w /w/ []"]
    );
}

fn place() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for name in ["a.txt", "b.txt", "c.c"] {
        fs::write(root.join(name), name).unwrap();
    }
    (directory, root)
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn alt(name: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(name)
    }
    .into()
}

fn press(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn left(tree: &Tree) -> &Panel {
    tree.get::<Panel>(the_manager(tree).left).unwrap()
}

fn tag(names: &'static [&'static str]) -> Action {
    Action::call(move |context| {
        left(&context.tree)
            .marked
            .set(names.iter().map(|name| name.to_string()).collect());
    })
}

/// *Make List File*, up.
fn make_list(tree: &Tree) -> Option<&MakeListDialog> {
    tree.modal().and_then(|id| tree.get::<MakeListDialog>(id))
}

fn value(tree: &Tree, field: WidgetId) -> navkit::reactive::Reactive<String> {
    tree.get::<Field>(field).unwrap().value
}

/// The action emptied, so the list holds the names alone.
fn no_action() -> Action {
    Action::call(|context| {
        let tree = &context.tree;
        let action = make_list(tree).unwrap().action;
        value(tree, action).set(String::new());
    })
}

fn listed(path: PathBuf, text: &'static str) -> Action {
    Action::until(move |_| fs::read_to_string(&path).is_ok_and(|read| read == text))
}

#[test]
fn alt_l_writes_the_tagged_names_untags_them_and_the_panel_shows_the_list() {
    let (_directory, root) = place();
    navml::history::shared().borrow().add("command", "ls -l");
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let shown = seen.clone();
    let list = root.join("dnlist.txt");
    run_app(
        &mut app,
        vec![
            tag(&["a.txt", "c.c"]),
            alt("l"),
            pause(),
            Action::call(move |context| {
                let tree = &context.tree;
                let id = tree.modal().unwrap();
                let dialog = make_list(tree).unwrap();
                let title = tree
                    .find::<Dialog>(id)
                    .unwrap()
                    .modal()
                    .title
                    .get_untracked();
                look.lock().unwrap().push(vec![
                    title,
                    value(tree, dialog.file_name).get_untracked(),
                    value(tree, dialog.action).get_untracked(),
                ]);
            }),
            no_action(),
            press("enter"),
            listed(list.clone(), "a.txt\nc.c\n"),
            Action::until(|context| left(&context.tree).marked.get_untracked().is_empty()),
            Action::until(|context| {
                left(&context.tree)
                    .entries()
                    .iter()
                    .any(|entry| entry.name == "dnlist.txt")
            }),
            Action::call(move |context| {
                let names = left(&context.tree)
                    .entries()
                    .into_iter()
                    .map(|entry| entry.name)
                    .collect();
                shown.lock().unwrap().push(names);
            }),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], ["Make List File", "dnlist.txt", "ls -l"]);
    assert!(seen[1].contains(&"dnlist.txt".to_string()));
    assert_eq!(fs::read_to_string(list).unwrap(), "a.txt\nc.c\n");
}

#[test]
fn with_nothing_tagged_select_comes_first() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let list = root.join("dnlist.txt");
    run_app(
        &mut app,
        vec![
            alt("l"),
            pause(),
            Action::call(move |context| {
                let tree = &context.tree;
                let id = tree.modal().unwrap();
                let select = tree.get::<SelectDialog>(id).is_some();
                look.lock().unwrap().push(select);
                let mask = tree.get::<SelectDialog>(id).unwrap().mask;
                value(tree, mask).set("*.txt".to_string());
            }),
            press("enter"),
            Action::until(|context| make_list(&context.tree).is_some()),
            no_action(),
            press("enter"),
            listed(list, "a.txt\nb.txt\n"),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn a_list_already_there_can_be_appended_to() {
    let (_directory, root) = place();
    let list = root.join("dnlist.txt");
    fs::write(&list, "old\n").unwrap();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            tag(&["b.txt"]),
            alt("l"),
            pause(),
            no_action(),
            press("enter"),
            Action::until(|context| {
                context
                    .tree
                    .modal()
                    .is_some_and(|id| context.tree.get::<MakeListDialog>(id).is_none())
            }),
            alt("p"),
            listed(list.clone(), "old\nb.txt\n"),
        ],
    )
    .unwrap();
    assert_eq!(fs::read_to_string(list).unwrap(), "old\nb.txt\n");
}

// -- beyond Python's ----------------------------------------------------------

#[test]
fn a_dot_file_has_no_extension_and_a_file_at_the_root_one_slash() {
    let files = [PathBuf::from("/w/.bashrc"), PathBuf::from("/README")];
    assert_eq!(
        make_lines(&files, "echo [!][.!] !\\", Path::new("/w"), 0),
        ["echo [.bashrc][] /w/", "echo [README][] /"]
    );
}

#[test]
fn autodetermine_leaves_a_template_naming_the_directory_alone() {
    let files = [PathBuf::from("/w/a.c")];
    // `!/` already places the file; no `!\` is put in.
    assert_eq!(
        make_lines(&files, "cp !/x !", Path::new("/x"), AUTO_PATHS),
        ["cp /wx a"]
    );
    // No `.!`: the directory goes before the first `!`.
    assert_eq!(
        make_lines(&files, "cp ! /bk", Path::new("/x"), AUTO_PATHS),
        ["cp /w/a /bk"]
    );
    // `.!` with no `!` before it: nowhere to put it.
    assert_eq!(
        make_lines(&files, "cp x.! /bk", Path::new("/x"), AUTO_PATHS),
        ["cp x.c /bk"]
    );
}

#[test]
fn the_boxes_are_kept_for_the_session_and_a_blank_name_writes_nothing() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let options = |tree: &Tree| {
        let dialog = make_list(tree).unwrap();
        tree.find::<navml::widgets::dialog::check_boxes::CheckBoxes>(dialog.options)
            .unwrap()
            .value
    };
    let name = |text: &'static str| {
        Action::call(move |context| {
            let tree = &context.tree;
            let name = make_list(tree).unwrap().file_name;
            value(tree, name).set(text.to_string());
        })
    };
    let list = root.join("out.lst");
    let text = format!("{}\n", root.join("a.txt").display());
    run_app(
        &mut app,
        vec![
            tag(&["a.txt"]),
            alt("l"),
            pause(),
            no_action(),
            Action::call(move |context| options(&context.tree).set(STORE_PATHS)),
            name("out.lst"),
            press("enter"),
            Action::until(move |_| fs::read_to_string(&list).is_ok_and(|read| read == text)),
            tag(&["b.txt"]),
            alt("l"),
            pause(),
            Action::call(move |context| {
                let ticked = options(&context.tree).get_untracked();
                look.lock().unwrap().push(ticked);
            }),
            name("  "),
            press("enter"),
            pause(),
            pause(),
            Action::call({
                let seen = seen.clone();
                move |context| {
                    let quiet = context.tree.modal().is_none();
                    seen.lock().unwrap().push(i64::from(quiet));
                }
            }),
        ],
    )
    .unwrap();
    // *Store path names* still ticked the second time; the blank name made
    // nothing and said nothing.
    assert_eq!(*seen.lock().unwrap(), [STORE_PATHS, 1]);
    let mut names: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["a.txt", "b.txt", "c.c", "out.lst"]);
}

#[test]
fn a_template_with_no_macro_still_gets_its_path_and_blanks_are_no_action() {
    let files = [PathBuf::from("/w/a.c")];
    assert_eq!(
        make_lines(&files, "cat", Path::new("/x"), AUTO_PATHS),
        ["cat /w/a.c"]
    );
    assert_eq!(
        make_lines(&files, "cp ;rm", Path::new("/w"), 0),
        ["cp a.c", "rm a.c"]
    );
    assert_eq!(make_lines(&files, "   ", Path::new("/w"), 0), ["a.c"]);
}
