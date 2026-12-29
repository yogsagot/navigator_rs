//! DOS Navigator's file dialog: `TFileDialog`, `TFileList`, `TFileInfoPane`
//! (`DNSTDDLG.PAS`).  Python's `tests/test_file_dialog.py`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::testing::{Action, FakeTerminal, key, run_app};
use navkit::{AppContext, Application, Frame, Hooks, KeyEvent, Surface, Widget, WidgetId};
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::file_dialog::{FileDialog, FileDialogSetup};
use navml::widgets::dialog::file_list::{FileInfoPane, FileItem, FileList, scan};
use navml::widgets::dialog::label::Label;
use tempfile::TempDir;

/// The fixture: three files, a dot-file, a directory with a file in it and
/// a dot-directory.
fn fixture() -> (TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    std::fs::write(root.join("beta.txt"), "bb").unwrap();
    std::fs::write(root.join("Alpha.md"), "a").unwrap();
    std::fs::write(root.join("gamma.txt"), "g").unwrap();
    std::fs::write(root.join(".hidden"), "h").unwrap();
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::write(root.join("sub").join("inner.txt"), "i").unwrap();
    std::fs::create_dir(root.join(".dotdir")).unwrap();
    (directory, root)
}

fn names(items: &[FileItem]) -> Vec<String> {
    items.iter().map(|item| item.name.clone()).collect()
}

// -- reading a directory ----------------------------------------------------------------

#[test]
fn files_match_the_wildcard_and_directories_list_dot_dot_first() {
    let (_directory, root) = fixture();
    let (files, dirs) = scan(&root, "*", false);
    assert_eq!(names(&files), ["Alpha.md", "beta.txt", "gamma.txt"]);
    assert_eq!(names(&dirs), ["..", "sub"]);
    let (files, _) = scan(&root, "*.txt", false);
    assert_eq!(names(&files), ["beta.txt", "gamma.txt"]);
}

#[test]
fn dot_files_and_directories_show_only_when_hidden_ones_do() {
    let (_directory, root) = fixture();
    let (files, dirs) = scan(&root, "*", true);
    assert!(names(&files).contains(&".hidden".to_string()));
    assert!(names(&dirs).contains(&".dotdir".to_string()));
}

#[test]
fn the_root_has_no_parent_to_list() {
    let (_, dirs) = scan(Path::new("/"), "*", false);
    assert!(!names(&dirs).contains(&"..".to_string()));
}

// -- the dialog -------------------------------------------------------------------------

/// A root that paints dots.
struct Root;

impl Widget for Root {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, '.', frame.style);
    }
}

struct Plain;

impl Hooks for Plain {}

/// Where the dialog is, once it is up.
type Shown = Arc<Mutex<Option<WidgetId>>>;

/// A look at the dialog while it is up.
type Look = Box<dyn FnOnce(&mut AppContext, WidgetId) + Send>;

/// A step of a run: an action, or a look at the dialog.
enum Step {
    Do(Action),
    Look(Look),
}

impl From<KeyEvent> for Step {
    fn from(event: KeyEvent) -> Step {
        Step::Do(event.into())
    }
}

/// A `FileDialog` over `directory` as `setup` says, then `steps`: what it
/// answered (`"open"` if it was still up when the application stopped).
fn run(directory: &Path, setup: FileDialogSetup, steps: Vec<Step>) -> String {
    let mut app = Application::new(Plain).with_terminal(FakeTerminal::new(80, 25));
    let root = app.context.tree.insert(Root, Frame::default());
    app.set_root(Some(root));
    let answer: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let shown: Shown = Arc::new(Mutex::new(None));
    let (slot, at) = (answer.clone(), shown.clone());
    let setup = FileDialogSetup {
        directory: Some(directory.to_path_buf()),
        ..setup
    };
    let mut actions = vec![
        Action::call(move |context| {
            let waker = context.tree.waker().expect("a running application");
            let job = async move {
                let made = Dialog::execute(&waker, move |tree| {
                    let id = FileDialog::insert_with(tree, Frame::default(), setup);
                    *at.lock().unwrap() = Some(id);
                    id
                });
                let answer = made.await.expect("shown");
                *slot.lock().unwrap() = Some(
                    answer
                        .get::<String>()
                        .cloned()
                        .unwrap_or_else(|| "none".into()),
                );
            };
            context.tree.spawn(job).expect("spawned");
        }),
        Action::call(|_| {}),
    ];
    for step in steps {
        actions.push(match step {
            Step::Do(action) => action,
            Step::Look(look) => {
                let at = shown.clone();
                Action::call(move |context| {
                    let id = at.lock().unwrap().expect("the dialog is up");
                    look(context, id);
                })
            }
        });
    }
    actions.push(Action::call(|_| {}));
    run_app(&mut app, actions).unwrap();
    answer
        .lock()
        .unwrap()
        .take()
        .unwrap_or_else(|| "open".into())
}

/// A look recording `read` of the dialog in `seen`.
fn look<T: Send + 'static>(
    seen: &Arc<Mutex<Vec<T>>>,
    read: impl FnOnce(&mut AppContext, WidgetId) -> T + Send + 'static,
) -> Step {
    let seen = seen.clone();
    Step::Look(Box::new(move |context, id| {
        let value = read(context, id);
        seen.lock().unwrap().push(value);
    }))
}

fn press(name: &str) -> Step {
    key(name).into()
}

fn typed(text: &str) -> Vec<Step> {
    text.chars()
        .map(|char| {
            KeyEvent {
                char: Some(char),
                ..key(&char.to_string())
            }
            .into()
        })
        .collect()
}

fn steps(groups: Vec<Vec<Step>>) -> Vec<Step> {
    groups.into_iter().flatten().collect()
}

fn dialog(context: &AppContext, id: WidgetId) -> &FileDialog {
    context.tree.get::<FileDialog>(id).expect("a FileDialog")
}

fn list(context: &AppContext, id: WidgetId, files: bool) -> &FileList {
    let on = dialog(context, id);
    let list = if files { on.files } else { on.dirs };
    context.tree.get::<FileList>(list).expect("a FileList")
}

fn focused(context: &AppContext, widget: WidgetId) -> bool {
    context.tree.focused() == Some(widget)
}

fn line_value(context: &AppContext, id: WidgetId) -> String {
    let target = dialog(context, id).target;
    context
        .tree
        .get::<Field>(target)
        .expect("a Field")
        .value
        .get_untracked()
}

#[test]
fn a_name_typed_over_the_wildcard_closes_with_its_full_path() {
    let (_directory, root) = fixture();
    let answer = run(
        &root,
        FileDialogSetup::default(),
        steps(vec![typed("new.txt"), vec![press("enter")]]),
    );
    assert_eq!(answer, root.join("new.txt").display().to_string());
}

#[test]
fn the_files_list_fills_the_name_line_and_the_info_pane() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answer = run(
        &root,
        FileDialogSetup::default(),
        vec![
            press("tab"),
            press("down"),
            look(&seen, |context, id| {
                let info = dialog(context, id).info;
                let lines = context.tree.get::<FileInfoPane>(info).unwrap().lines();
                (line_value(context, id), lines)
            }),
        ],
    );
    assert_eq!(answer, "open");
    let (value, (path, line)) = seen.lock().unwrap().remove(0);
    assert_eq!(value, "beta.txt");
    assert_eq!(path, format!(" {}/*", root.display()));
    assert!(line.starts_with(" beta.txt     2"), "{line:?}");
}

#[test]
fn enter_on_a_file_closes_with_it() {
    let (_directory, root) = fixture();
    let answer = run(
        &root,
        FileDialogSetup::default(),
        vec![press("tab"), press("down"), press("enter")],
    );
    assert_eq!(answer, root.join("beta.txt").display().to_string());
}

#[test]
fn enter_on_a_directory_lists_it_and_stays_up() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answer = run(
        &root,
        FileDialogSetup::default(),
        vec![
            press("tab"),
            press("tab"),
            press("down"),
            press("enter"),
            look(&seen, |context, id| {
                let dirs = dialog(context, id).dirs;
                (
                    dialog(context, id).directory.clone(),
                    names(&list(context, id, true).file_items()),
                    focused(context, dirs),
                )
            }),
        ],
    );
    assert_eq!(answer, "open");
    let (directory, files, in_dirs) = seen.lock().unwrap().remove(0);
    assert_eq!(directory, root.join("sub"));
    assert_eq!(files, ["inner.txt"]);
    // The keyboard stays on the directories.
    assert!(in_dirs);
}

#[test]
fn a_typed_wildcard_lists_through_it() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answer = run(
        &root,
        FileDialogSetup::default(),
        steps(vec![
            typed("*.txt"),
            vec![
                press("enter"),
                look(&seen, |context, id| {
                    let files = dialog(context, id).files;
                    (
                        dialog(context, id).wildcard.get_untracked(),
                        names(&list(context, id, true).file_items()),
                        focused(context, files),
                    )
                }),
            ],
        ]),
    );
    assert_eq!(answer, "open");
    let (wildcard, files, in_files) = seen.lock().unwrap().remove(0);
    assert_eq!(wildcard, "*.txt");
    assert_eq!(files, ["beta.txt", "gamma.txt"]);
    assert!(in_files);
}

#[test]
fn dot_dot_with_the_wildcard_goes_up() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root.join("sub"),
        FileDialogSetup::default(),
        vec![
            press("tab"),
            press("tab"),
            press("enter"),
            look(&seen, |context, id| dialog(context, id).directory.clone()),
        ],
    );
    assert_eq!(seen.lock().unwrap()[0], root);
}

#[test]
fn right_and_left_move_between_controls_but_not_out_of_the_name_line() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        FileDialogSetup::default(),
        vec![
            press("right"),
            look(&seen, |context, id| {
                let target = dialog(context, id).target;
                let entry = context.tree.get::<Field>(target).unwrap().entry;
                focused(context, entry)
            }),
            press("tab"),
            press("right"),
            look(&seen, |context, id| {
                focused(context, dialog(context, id).dirs)
            }),
            press("left"),
            look(&seen, |context, id| {
                focused(context, dialog(context, id).files)
            }),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), [true, true, true]);
}

#[test]
fn tab_skips_an_empty_files_list() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        FileDialogSetup::default(),
        steps(vec![
            typed("*.none"),
            vec![
                press("enter"),
                press("tab"),
                look(&seen, |context, id| {
                    (
                        list(context, id, true).file_items().is_empty(),
                        focused(context, dialog(context, id).dirs),
                    )
                }),
            ],
        ]),
    );
    assert_eq!(seen.lock().unwrap()[0], (true, true));
}

#[test]
fn typing_in_a_list_searches_it() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        FileDialogSetup::default(),
        steps(vec![
            vec![press("tab")],
            typed("g"),
            vec![look(&seen, |context, id| {
                let files = list(context, id, true);
                (
                    files.selected_item().map(|item| item.name),
                    files.cursor_position().map(|(x, _)| x),
                    files.search.get_untracked(),
                )
            })],
        ]),
    );
    // The caret after the "g" typed.
    assert_eq!(
        seen.lock().unwrap().remove(0),
        (Some("gamma.txt".to_string()), Some(2), "g".to_string())
    );
    run(
        &root,
        FileDialogSetup::default(),
        steps(vec![
            vec![press("tab")],
            typed("gz"),
            vec![look(&seen, |context, id| {
                let files = list(context, id, true);
                (
                    files.selected_item().map(|item| item.name),
                    None,
                    files.search.get_untracked(),
                )
            })],
        ]),
    );
    // Nothing begins "gz": ignored.
    assert_eq!(
        seen.lock().unwrap().remove(0),
        (Some("gamma.txt".to_string()), None, "g".to_string())
    );
}

#[test]
fn a_name_in_no_directory_is_refused() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answer = run(
        &root,
        FileDialogSetup::default(),
        steps(vec![
            typed("nowhere/x.txt"),
            vec![
                press("enter"),
                Step::Do(Action::call(|_| {})),
                look(&seen, |context, _| {
                    let tree = &context.tree;
                    tree.modal()
                        .and_then(|modal| tree.get::<Dialog>(modal))
                        .map(|dialog| dialog.prompt.get_untracked())
                }),
            ],
        ]),
    );
    assert_eq!(answer, "open");
    assert_eq!(
        *seen.lock().unwrap(),
        [Some("Invalid file name.".to_string())]
    );
}

#[test]
fn the_history_keeps_the_full_path() {
    let (_directory, root) = fixture();
    run(
        &root,
        FileDialogSetup {
            history_id: "file_dialog_test".to_string(),
            ..FileDialogSetup::default()
        },
        steps(vec![typed("kept.txt"), vec![press("enter")]]),
    );
    let history = navml::history::shared();
    assert_eq!(
        history.borrow().entries("file_dialog_test")[0],
        root.join("kept.txt").display().to_string()
    );
}

#[test]
fn title_and_label_are_the_callers() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        FileDialogSetup {
            title: Some("Copy block to".to_string()),
            label: "File ~N~ame".to_string(),
            ..FileDialogSetup::default()
        },
        vec![look(&seen, |context, id| {
            let on = dialog(context, id);
            let caption = context.tree.get::<Label>(on.caption).unwrap();
            (
                on.markup.base.modal().title.get_untracked(),
                caption.text.get_untracked(),
            )
        })],
    );
    assert_eq!(
        seen.lock().unwrap().remove(0),
        ("Copy block to".to_string(), "File ~N~ame".to_string())
    );
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn a_bracket_is_a_wildcard_too() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        FileDialogSetup::default(),
        steps(vec![
            // No `*` or `?`: the bracket alone makes it a pattern.
            typed("[bg]eta.txt"),
            vec![
                press("enter"),
                look(&seen, |context, id| {
                    names(&list(context, id, true).file_items())
                }),
            ],
        ]),
    );
    assert_eq!(seen.lock().unwrap()[0], ["beta.txt"]);
}

#[test]
fn dot_dot_is_first_even_before_a_name_that_sorts_before_it() {
    let (_directory, root) = fixture();
    std::fs::create_dir(root.join("-early")).unwrap();
    let (_, dirs) = scan(&root, "*", false);
    assert_eq!(names(&dirs), ["..", "-early", "sub"]);
}

#[test]
fn a_wildcard_in_no_directory_is_refused_and_the_line_takes_the_keyboard() {
    // The directories list puts "sub/*" in the line; sub goes; OK.
    let (_directory, root) = fixture();
    let gone = root.join("sub");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answer = run(
        &root,
        FileDialogSetup::default(),
        vec![
            press("tab"),
            press("tab"),
            press("down"),
            Step::Do(Action::call(move |_| {
                std::fs::remove_dir_all(&gone).unwrap();
            })),
            press("tab"),
            press("enter"),
            Step::Do(Action::call(|_| {})),
            look(&seen, |context, _| {
                let tree = &context.tree;
                tree.modal()
                    .and_then(|modal| tree.get::<Dialog>(modal))
                    .map(|dialog| dialog.prompt.get_untracked())
            }),
            press("enter"),
            Step::Do(Action::call(|_| {})),
            look(&seen, |context, id| {
                let target = dialog(context, id).target;
                let entry = context.tree.get::<Field>(target).unwrap().entry;
                Some(focused(context, entry).to_string())
            }),
        ],
    );
    assert_eq!(answer, "open");
    assert_eq!(
        *seen.lock().unwrap(),
        [
            Some("Invalid drive or directory.".to_string()),
            Some("true".to_string())
        ]
    );
}

#[test]
fn the_directories_list_fills_the_line_with_the_wildcard() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        FileDialogSetup::default(),
        vec![
            press("tab"),
            press("tab"),
            press("down"),
            look(&seen, |context, id| {
                let info = dialog(context, id).info;
                let lines = context.tree.get::<FileInfoPane>(info).unwrap().lines();
                (line_value(context, id), lines.1)
            }),
        ],
    );
    let (value, line) = seen.lock().unwrap().remove(0);
    assert_eq!(value, "sub/*");
    assert!(line.starts_with(" sub          Directory"), "{line:?}");
}

#[test]
fn with_no_files_matching_the_pane_shows_the_first_directory() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run(
        &root,
        FileDialogSetup::default(),
        steps(vec![
            typed("*.none"),
            vec![
                press("enter"),
                look(&seen, |context, id| {
                    let info = dialog(context, id).info;
                    context.tree.get::<FileInfoPane>(info).unwrap().lines().1
                }),
            ],
        ]),
    );
    let line = seen.lock().unwrap().remove(0);
    assert!(line.starts_with(" ..           Directory"), "{line:?}");
}

#[test]
fn the_search_folds_case_and_starts_afresh_after_a_move() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let selected = |seen: &Arc<Mutex<Vec<Option<String>>>>| {
        look(seen, |context, id| {
            list(context, id, true)
                .selected_item()
                .map(|item| item.name)
        })
    };
    run(
        &root,
        FileDialogSetup::default(),
        steps(vec![
            vec![press("tab")],
            // An upper-case letter finds a lower-case name.
            typed("G"),
            vec![selected(&seen), press("up")],
            // A move: "a" begins a search of its own rather than making
            // "Ga", and "Alpha.md" answers it.
            typed("a"),
            vec![selected(&seen)],
        ]),
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [Some("gamma.txt".to_string()), Some("Alpha.md".to_string())]
    );
}
