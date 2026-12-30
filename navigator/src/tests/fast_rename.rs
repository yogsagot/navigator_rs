//! Alt+F6: `CM_RenameSingle`, the name at the cursor edited where it stands
//! -- Python's `test_fast_rename.py`.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree};
use navml::widgets::dialog::dialog::Dialog;
use tempfile::TempDir;

use super::{quiet_navigator, the_manager};
use crate::widgets::manager::fast_rename::FastRenameLine;
use crate::widgets::manager::panel::Panel;

fn place() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(root.join(name), name).unwrap();
    }
    (directory, root)
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn press(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn alt_f6() -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new("f6")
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

fn left(tree: &Tree) -> &Panel {
    tree.get::<Panel>(the_manager(tree).left).unwrap()
}

fn right(tree: &Tree) -> &Panel {
    tree.get::<Panel>(the_manager(tree).right).unwrap()
}

/// The left panel's cursor on `name`.
fn to(name: &'static str) -> Action {
    Action::call(move |context| {
        let panel = left(&context.tree);
        let at = panel
            .entries()
            .iter()
            .position(|entry| entry.name == name)
            .unwrap();
        panel.cursor.set(at as i32);
    })
}

/// The line, up.
fn line(tree: &Tree) -> Option<&FastRenameLine> {
    tree.modal().and_then(|id| tree.get::<FastRenameLine>(id))
}

fn editing() -> Action {
    Action::until(|context| line(&context.tree).is_some())
}

#[test]
fn the_line_lies_over_the_name_with_it_all_selected() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    run_app(
        &mut app,
        vec![
            to("b.txt"),
            alt_f6(),
            editing(),
            Action::call(move |context| {
                let tree = &context.tree;
                let id = tree.modal().unwrap();
                let shown = line(tree).unwrap();
                let frame = tree.frame(id);
                let panel_id = the_manager(tree).left;
                let (x, y, width) = left(tree).name_cell().unwrap();
                let (ox, oy) = tree.offset(panel_id);
                let at = tree.frame(panel_id);
                look.lock().unwrap().push((
                    shown.base.value.get_untracked(),
                    shown.base.selected_text(),
                    (frame.x + 1, frame.y, frame.width - 1),
                    (ox + at.x + x, oy + at.y + y, width),
                ));
            }),
            press("escape"),
        ],
    )
    .unwrap();
    let (value, selected, at, cell) = seen.lock().unwrap()[0].clone();
    assert_eq!((value.as_str(), selected.as_str()), ("b.txt", "b.txt"));
    assert_eq!(at, cell);
}

#[test]
fn enter_renames_and_the_cursor_and_the_tag_go_with_the_file() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let renamed = root.join("z.txt");
    let mut actions = vec![
        Action::call(|context| {
            left(&context.tree)
                .marked
                .set(["b.txt".to_string()].into_iter().collect());
        }),
        to("b.txt"),
        alt_f6(),
        editing(),
    ];
    actions.extend(typed("z.txt"));
    actions.extend([
        press("enter"),
        Action::until(move |_| renamed.exists()),
        Action::until(|context| {
            left(&context.tree)
                .selected_entry()
                .is_some_and(|entry| entry.name == "z.txt")
        }),
        Action::until(|context| {
            right(&context.tree)
                .entries()
                .iter()
                .any(|entry| entry.name == "z.txt")
        }),
        Action::call(move |context| {
            let panel = left(&context.tree);
            look.lock().unwrap().push((
                panel.selected_entry().unwrap().name,
                panel.marked.get_untracked(),
            ));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert!(!root.join("b.txt").exists());
    assert_eq!(fs::read_to_string(root.join("z.txt")).unwrap(), "b.txt");
    let (at, marked) = seen.lock().unwrap()[0].clone();
    assert_eq!(at, "z.txt");
    assert_eq!(marked, ["z.txt".to_string()].into_iter().collect());
}

#[test]
fn down_renames_and_then_moves_the_cursor() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let renamed = root.join("x.txt");
    let mut actions = vec![to("a.txt"), alt_f6(), editing()];
    actions.extend(typed("x.txt"));
    actions.extend([
        press("down"),
        Action::until(move |context| renamed.exists() && line(&context.tree).is_none()),
        pause(),
        pause(),
        Action::call(move |context| {
            let entry = left(&context.tree).selected_entry().unwrap();
            look.lock().unwrap().push(entry.name);
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    // x.txt sorts last; Down from it stays there, on the last row.
    let mut names: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["b.txt", "c.txt", "x.txt"]);
    assert_eq!(seen.lock().unwrap()[0], "x.txt");
}

#[test]
fn escape_renames_nothing_and_a_taken_name_is_refused() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let mut actions = vec![to("a.txt"), alt_f6(), editing()];
    actions.extend(typed("q"));
    actions.extend([press("escape"), pause(), to("a.txt"), alt_f6(), editing()]);
    actions.extend(typed("c.txt"));
    actions.extend([
        press("enter"),
        Action::until(|context| context.tree.modal().is_some() && line(&context.tree).is_none()),
        Action::call(move |context| {
            let tree = &context.tree;
            let id = tree.modal().unwrap();
            let prompt = tree.find::<Dialog>(id).unwrap().prompt.get_untracked();
            look.lock().unwrap().push(prompt);
        }),
        press("enter"),
    ]);
    run_app(&mut app, actions).unwrap();
    let mut names: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["a.txt", "b.txt", "c.txt"]);
    assert!(
        seen.lock().unwrap()[0].starts_with("Could not rename a.txt\nto c.txt"),
        "{:?}",
        seen.lock().unwrap()
    );
    assert_eq!(fs::read_to_string(root.join("c.txt")).unwrap(), "c.txt");
}

#[test]
fn up_dir_is_never_renamed() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    run_app(
        &mut app,
        vec![
            to(".."),
            alt_f6(),
            pause(),
            Action::call(move |context| {
                look.lock().unwrap().push(context.tree.modal().is_none());
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn a_slash_cannot_be_typed() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let mut actions = vec![to("a.txt"), alt_f6(), editing(), press("end")];
    actions.extend(typed("/x"));
    actions.extend([
        Action::call(move |context| {
            let value = line(&context.tree).unwrap().base.value.get_untracked();
            look.lock().unwrap().push(value);
        }),
        press("escape"),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], "a.txtx");
}

// -- beyond Python's ----------------------------------------------------------

#[test]
fn an_emptied_name_renames_nothing_and_says_nothing() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    run_app(
        &mut app,
        vec![
            to("a.txt"),
            alt_f6(),
            editing(),
            press("delete"),
            press("enter"),
            pause(),
            pause(),
            Action::call(move |context| {
                look.lock().unwrap().push(context.tree.modal().is_none());
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
    assert!(root.join("a.txt").exists());
}

#[test]
fn left_at_the_start_and_right_at_the_end_end_the_line_and_a_click_away_cancels() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (first, second, third) = (seen.clone(), seen.clone(), seen.clone());
    let gone = |seen: Arc<Mutex<Vec<bool>>>| {
        Action::call(move |context| {
            seen.lock().unwrap().push(line(&context.tree).is_none());
        })
    };
    let mut actions = vec![to("a.txt"), alt_f6(), editing(), press("home")];
    // Home drops the selection: Left at the start ends the line.
    actions.extend([press("left"), pause(), gone(first)]);
    actions.extend([to("a.txt"), alt_f6(), editing(), press("end")]);
    actions.extend([press("right"), pause(), gone(second)]);
    actions.extend([to("a.txt"), alt_f6(), editing()]);
    actions.extend(typed("q"));
    actions.extend([
        navkit::Event::MouseClick(navkit::events::MouseClickEvent {
            x: 70,
            y: 20,
            button: navkit::events::MouseButton::Left,
            action: navkit::events::MouseAction::Press,
            ctrl: false,
            alt: false,
            shift: false,
        })
        .into(),
        pause(),
        gone(third),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [true, true, true]);
    assert!(root.join("a.txt").exists() && !root.join("q").exists());
}

#[test]
fn a_name_that_is_the_same_file_is_not_taken() {
    use crate::widgets::manager::manager::manager::rename_unless_taken;
    let (_directory, root) = place();
    fs::hard_link(root.join("a.txt"), root.join("h.txt")).unwrap();
    // POSIX's rename between two links to one file does nothing, and says so.
    rename_unless_taken(&root.join("a.txt"), &root.join("h.txt")).unwrap();
    let error = rename_unless_taken(&root.join("a.txt"), &root.join("b.txt")).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
}

#[test]
fn down_with_the_name_unchanged_is_the_panel_s() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    run_app(
        &mut app,
        vec![
            to("a.txt"),
            alt_f6(),
            editing(),
            press("down"),
            pause(),
            pause(),
            Action::call(move |context| {
                look.lock()
                    .unwrap()
                    .push(left(&context.tree).selected_entry().unwrap().name);
            }),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], "b.txt");
}
