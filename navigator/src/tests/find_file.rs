//! Alt+F7: `FindFile`, and the *Find:* listing it fills (`TFindDrive`) --
//! Python's `test_find_file.py`.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::radio_buttons::RadioButtons;
use tempfile::TempDir;

use super::{quiet_navigator, the_manager};
use crate::filefind::{
    Advanced, FindJob, FindRequest, holds_in_chunks, mount_point, parse_size, parse_time, roots,
    search, text_pattern,
};
use crate::widgets::manager::commands::{CompareDir, MakeDirectory};
use crate::widgets::manager::find_file_dialog::FindFileDialog;
use crate::widgets::manager::panel::Panel;
use crate::widgets::manager::panel::panel::make_entry;

/// Python's `tree` fixture: two levels, two READMEs, a big file, a dot-file
/// and a link back to the top.
fn tree() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir_all(root.join("a/deep")).unwrap();
    fs::create_dir(root.join("b")).unwrap();
    fs::write(root.join("top.txt"), "hello world").unwrap();
    fs::write(root.join("a/README"), "Hello there").unwrap();
    fs::write(root.join("a/deep/note.txt"), "helloworld").unwrap();
    fs::write(root.join("b/README"), "nothing").unwrap();
    fs::write(root.join("b/big.bin"), "x".repeat(5000)).unwrap();
    fs::write(root.join(".hidden.txt"), "hello").unwrap();
    std::os::unix::fs::symlink(&root, root.join("b/loop")).unwrap();
    (directory, root)
}

fn found_with(request: FindRequest, start: &Path, show_hidden: bool) -> Vec<String> {
    let job = FindJob::new();
    search(
        &request,
        start,
        |directory, item| make_entry(item, Some(directory.to_path_buf())),
        &job,
        show_hidden,
        &[],
    );
    let mut names: Vec<String> = job
        .found()
        .iter()
        .map(|entry| {
            entry
                .path_in(start)
                .strip_prefix(start)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn found(request: FindRequest, start: &Path) -> Vec<String> {
    found_with(request, start, true)
}

fn masked(mask: &str) -> FindRequest {
    FindRequest {
        mask: mask.to_string(),
        ..FindRequest::default()
    }
}

#[test]
fn the_mask_and_recursion_and_never_through_a_link() {
    let (_directory, root) = tree();
    assert_eq!(
        found(masked("*.txt"), &root),
        [".hidden.txt", "a/deep/note.txt", "top.txt"]
    );
    assert_eq!(
        found(
            FindRequest {
                recursive: false,
                ..masked("*.txt")
            },
            &root
        ),
        [".hidden.txt", "top.txt"]
    );
    assert_eq!(
        found(masked("README;*.bin"), &root),
        ["a/README", "b/README", "b/big.bin"]
    );
    assert_eq!(
        found_with(masked("*.txt"), &root, false),
        ["a/deep/note.txt", "top.txt"]
    );
    // A directory matching the mask is found too, while no text is asked for.
    assert!(found(masked("deep"), &root).contains(&"a/deep".to_string()));
}

fn text(text: &str) -> FindRequest {
    FindRequest {
        text: text.to_string(),
        ..FindRequest::default()
    }
}

#[test]
fn text_is_looked_for_in_files_only_with_case_and_whole_words() {
    let (_directory, root) = tree();
    assert_eq!(
        found_with(text("hello"), &root, false),
        ["a/README", "a/deep/note.txt", "top.txt"]
    );
    assert_eq!(
        found(
            FindRequest {
                case: true,
                ..text("Hello")
            },
            &root
        ),
        ["a/README"]
    );
    assert_eq!(
        found_with(
            FindRequest {
                words: true,
                ..text("hello")
            },
            &root,
            false
        ),
        ["a/README", "top.txt"]
    );
}

#[test]
fn a_match_spanning_two_chunks_is_found() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("f");
    fs::write(&path, b"0123456needle89").unwrap();
    let pattern = text_pattern("needle", true, false).unwrap();
    assert!(holds_in_chunks(&path, &pattern, None, 8));
}

fn limited(mask: &str, limits: Advanced) -> FindRequest {
    FindRequest {
        advanced: true,
        limits,
        ..masked(mask)
    }
}

#[test]
fn advanced_limits_dates_sizes_and_kinds() {
    let (_directory, root) = tree();
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    fs::File::options()
        .write(true)
        .open(root.join("top.txt"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let after = parse_time("2000-01-01");
    assert_eq!(
        found_with(
            limited(
                "*.txt",
                Advanced {
                    after,
                    ..Advanced::default()
                }
            ),
            &root,
            false
        ),
        ["a/deep/note.txt"]
    );
    assert_eq!(
        found(
            limited(
                "*",
                Advanced {
                    greater: Some(4000),
                    ..Advanced::default()
                }
            ),
            &root
        ),
        ["b/big.bin"]
    );
    fs::set_permissions(root.join("a/README"), fs::Permissions::from_mode(0o444)).unwrap();
    assert_eq!(
        found(
            limited(
                "*",
                Advanced {
                    kinds: BTreeSet::from(["read_only"]),
                    ..Advanced::default()
                }
            ),
            &root
        ),
        ["a/README"]
    );
    // Without *Advanced search* ticked the limits do not count.
    let unticked = FindRequest {
        advanced: false,
        ..limited(
            "*",
            Advanced {
                greater: Some(4000),
                ..Advanced::default()
            },
        )
    };
    assert!(found(unticked, &root).len() > 1);
}

#[test]
fn the_parsers_and_the_scopes() {
    let (_directory, root) = tree();
    assert!(parse_time("2026-01-02 03:04").is_some() && parse_time("02.01.2026").is_none());
    assert_eq!(parse_size("12"), Some(12));
    assert_eq!(parse_size(""), None);
    assert_eq!(parse_size("x"), None);
    assert_eq!(roots(&root, "directory", &[]), std::slice::from_ref(&root));
    assert_eq!(roots(&root, "disk", &[]), [mount_point(&root)]);
    assert_eq!(
        roots(&root, "drives", &[PathBuf::from("/mnt/usb")]),
        [PathBuf::from("/"), PathBuf::from("/mnt/usb")]
    );
}

#[test]
fn a_stopped_search_ends() {
    let (_directory, root) = tree();
    let job = FindJob::new();
    job.stop();
    let answer = search(
        &FindRequest::default(),
        &root,
        |directory, item| make_entry(item, Some(directory.to_path_buf())),
        &job,
        true,
        &[],
    );
    assert!(answer.is_empty());
}

// -- in the file manager ------------------------------------------------------

/// Python's `place`: the tree without its loop.
fn place() -> (TempDir, PathBuf) {
    let (directory, root) = tree();
    fs::remove_file(root.join("b/loop")).unwrap();
    (directory, root)
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn press(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn alt(name: &str) -> Action {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(name)
    }
    .into()
}

fn left(tree: &Tree) -> &Panel {
    tree.get::<Panel>(the_manager(tree).left).unwrap()
}

fn right(tree: &Tree) -> &Panel {
    tree.get::<Panel>(the_manager(tree).right).unwrap()
}

fn dialog(tree: &Tree) -> &FindFileDialog {
    tree.get::<FindFileDialog>(tree.modal().unwrap()).unwrap()
}

/// *Find File* filled in.
fn ask(mask: &'static str) -> Action {
    Action::call(move |context| {
        let tree = &context.tree;
        let shown = dialog(tree);
        tree.get::<Field>(shown.mask)
            .unwrap()
            .value
            .set(mask.to_string());
        tree.get::<Field>(shown.text)
            .unwrap()
            .value
            .set(String::new());
    })
}

/// Alt+F7 for `mask`, and the search done.
fn find(mask: &'static str) -> Vec<Action> {
    vec![
        alt("f7"),
        pause(),
        ask(mask),
        press("enter"),
        Action::until(|context| {
            left(&context.tree)
                .found
                .get_untracked()
                .is_some_and(|listing| !listing.0.borrow().live)
        }),
        pause(),
    ]
}

fn keys(panel: &Panel) -> Vec<String> {
    panel.entries().iter().map(|entry| entry.key()).collect()
}

fn to(key: String) -> Action {
    Action::call(move |context| {
        let panel = left(&context.tree);
        let at = keys(panel).iter().position(|shown| *shown == key).unwrap();
        panel.cursor.set(at as i32);
    })
}

fn path_of(root: &Path, name: &str) -> String {
    root.join(name).to_string_lossy().into_owned()
}

#[test]
fn alt_f7_fills_the_panel_with_a_find_listing() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (look, after) = (seen.clone(), seen.clone());
    let mut actions = vec![
        alt("f7"),
        pause(),
        Action::call(move |context| {
            let tree = &context.tree;
            let id = tree.modal().unwrap();
            let shown = dialog(tree);
            let title = tree
                .find::<Dialog>(id)
                .unwrap()
                .modal()
                .title
                .get_untracked();
            let options = tree
                .find::<CheckBoxes>(shown.options)
                .unwrap()
                .value
                .get_untracked();
            let scope = tree
                .find::<RadioButtons>(shown.scope)
                .unwrap()
                .value
                .get_untracked();
            look.lock()
                .unwrap()
                .push(vec![title, options.to_string(), scope.to_string()]);
        }),
        press("escape"),
    ];
    actions.extend(find("README"));
    actions.push(Action::call(move |context| {
        let tree = &context.tree;
        let mut shown = keys(left(tree));
        shown.push(left(tree).title_text());
        shown.push(right(tree).found.get_untracked().is_none().to_string());
        after.lock().unwrap().push(shown);
    }));
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], ["Find File", "4", "1"]);
    assert_eq!(
        seen[1],
        [
            "..".to_string(),
            path_of(&root, "a/README"),
            path_of(&root, "b/README"),
            " Find: README ".to_string(),
            "true".to_string()
        ]
    );
}

#[test]
fn enter_goes_to_the_file_and_up_comes_back() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (footer, after) = (seen.clone(), seen.clone());
    let mut actions = find("note.txt");
    actions.extend([
        to(path_of(&root, "a/deep/note.txt")),
        Action::call(move |context| {
            footer
                .lock()
                .unwrap()
                .push(left(&context.tree).footer_text());
        }),
        press("enter"),
        pause(),
        pause(),
        Action::call(move |context| {
            let panel = left(&context.tree);
            after.lock().unwrap().push(format!(
                "{}|{}|{}",
                panel.path.get_untracked().display(),
                panel.selected_entry().unwrap().name,
                panel.found.get_untracked().is_none()
            ));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].ends_with("/a/deep/note.txt "), "{seen:?}");
    assert_eq!(
        seen[1],
        format!("{}|note.txt|true", root.join("a/deep").display())
    );
}

#[test]
fn dot_dot_leads_back_where_the_panel_was() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    let mut actions = vec![to("top.txt".to_string())];
    actions.extend(find("README"));
    actions.extend([
        to("..".to_string()),
        press("enter"),
        pause(),
        pause(),
        Action::call(move |context| {
            let panel = left(&context.tree);
            after.lock().unwrap().push((
                panel.path.get_untracked(),
                panel.found.get_untracked().is_none(),
                panel.selected_entry().unwrap().name,
            ));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (root.clone(), true, "top.txt".to_string())
    );
}

#[test]
fn shift_enter_sends_the_other_panel_to_the_file() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    let mut actions = find("big.bin");
    actions.extend([
        to(path_of(&root, "b/big.bin")),
        KeyEvent {
            shift: true,
            ..KeyEvent::new("enter")
        }
        .into(),
        pause(),
        pause(),
        Action::call(move |context| {
            let tree = &context.tree;
            after.lock().unwrap().push((
                right(tree).path.get_untracked(),
                right(tree).selected_entry().unwrap().name,
                left(tree).found.get_untracked().is_some(),
            ));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (root.join("b"), "big.bin".to_string(), true)
    );
}

#[test]
fn tags_tell_two_files_of_one_name_apart_and_an_erase_takes_the_right_one() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (marked, after) = (seen.clone(), seen.clone());
    let b_readme = path_of(&root, "b/README");
    let gone = root.join("b/README");
    let mut actions = find("README");
    actions.extend([
        to(b_readme.clone()),
        press("insert"),
        Action::call(move |context| {
            let tags = left(&context.tree).marked.get_untracked();
            marked
                .lock()
                .unwrap()
                .push(tags.into_iter().collect::<Vec<_>>());
        }),
        press("f8"),
        Action::until(|context| context.tree.modal().is_some()),
        press("enter"),
        Action::until(move |_| !gone.exists()),
        Action::until(|context| keys(left(&context.tree)).len() == 2),
        Action::call(move |context| {
            after.lock().unwrap().push(keys(left(&context.tree)));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], [b_readme]);
    assert!(root.join("a/README").exists());
    assert_eq!(seen[1], ["..".to_string(), path_of(&root, "a/README")]);
}

#[test]
fn nothing_found_leaves_the_panel_and_says_so() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    run_app(
        &mut app,
        vec![
            alt("f7"),
            pause(),
            ask("*.nothing"),
            press("enter"),
            Action::until(|context| {
                let tree = &context.tree;
                tree.modal()
                    .and_then(|id| tree.find::<Dialog>(id))
                    .is_some_and(|shown| shown.modal().title.get_untracked() == "Error")
            }),
            Action::call(move |context| {
                let tree = &context.tree;
                let prompt = tree
                    .find::<Dialog>(tree.modal().unwrap())
                    .unwrap()
                    .prompt
                    .get_untracked();
                after
                    .lock()
                    .unwrap()
                    .push((prompt, left(tree).found.get_untracked().is_none()));
            }),
            press("enter"),
        ],
    )
    .unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        ("No files found".to_string(), true)
    );
}

#[test]
fn f7_and_compare_are_off_in_a_find_listing() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    let mut actions = find("README");
    actions.push(Action::call(move |context| {
        let tree = &context.tree;
        after.lock().unwrap().push((
            tree.command_enabled(&MakeDirectory),
            tree.command_enabled(&CompareDir),
        ));
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], (false, false));
}

#[test]
fn alt_f6_renames_a_found_file_in_its_own_directory() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    let memo = root.join("a/deep/memo.txt");
    let mut actions = find("note.txt");
    actions.extend([
        to(path_of(&root, "a/deep/note.txt")),
        alt("f6"),
        Action::until(|context| context.tree.modal().is_some()),
    ]);
    actions.extend("memo.txt".chars().map(|char| {
        KeyEvent {
            char: Some(char),
            ..KeyEvent::new(char.to_string())
        }
        .into()
    }));
    actions.extend([
        press("enter"),
        Action::until(move |_| memo.exists()),
        pause(),
        pause(),
        Action::call(move |context| {
            let panel = left(&context.tree);
            after
                .lock()
                .unwrap()
                .push((keys(panel), panel.selected_entry().unwrap().key()));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    let memo = path_of(&root, "a/deep/memo.txt");
    assert_eq!(
        seen.lock().unwrap()[0],
        (vec!["..".to_string(), memo.clone()], memo)
    );
}

// -- beyond Python's ----------------------------------------------------------

#[test]
fn a_size_of_nought_is_no_limit() {
    assert_eq!(parse_size("0"), None);
    assert_eq!(parse_size(" 7 "), Some(7));
}

#[test]
fn a_whole_word_needs_a_boundary_before_it_too_and_an_underscore_is_part_of_one() {
    let pattern = text_pattern("hello", false, true).unwrap();
    assert!(pattern.search(b"say hello"));
    assert!(!pattern.search(b"xhello"));
    assert!(!pattern.search(b"_hello"));
    assert!(!pattern.search(b"hello_"));
}

#[test]
fn a_whole_word_across_two_chunks_still_sees_the_byte_before_it() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("f");
    // "x" ends the first chunk; "needle" fills the second, so the match is
    // whole only if the byte before it is forgotten.
    fs::write(&path, b"0123456xneedle").unwrap();
    let pattern = text_pattern("needle", true, true).unwrap();
    assert!(!holds_in_chunks(&path, &pattern, None, 8));
}

#[test]
fn every_drive_is_searched_once() {
    assert_eq!(
        roots(
            Path::new("/w"),
            "drives",
            &[PathBuf::from("/"), PathBuf::from("/m"), PathBuf::from("/m")]
        ),
        [PathBuf::from("/"), PathBuf::from("/m")]
    );
}

#[test]
fn a_mount_point_is_the_last_directory_up_on_the_same_device() {
    use std::os::unix::fs::MetadataExt;
    let (_directory, root) = tree();
    let top = mount_point(&root.join("a/deep"));
    let device = |path: &Path| fs::metadata(path).unwrap().dev();
    assert!(root.starts_with(&top));
    assert_eq!(device(&top), device(&root));
    if let Some(parent) = top.parent() {
        assert_ne!(device(parent), device(&top));
    }
    assert_eq!(mount_point(Path::new("/")), PathBuf::from("/"));
}

#[test]
fn the_other_limits_before_less_and_each_kind() {
    let (_directory, root) = tree();
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    fs::File::options()
        .write(true)
        .open(root.join("top.txt"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let limit = |limits: Advanced| found_with(limited("*", limits), &root, false);
    assert_eq!(
        limit(Advanced {
            before: parse_time("2000-01-01"),
            ..Advanced::default()
        }),
        ["top.txt"]
    );
    let small = limit(Advanced {
        less: Some(100),
        ..Advanced::default()
    });
    assert!(!small.contains(&"b/big.bin".to_string()) && small.contains(&"top.txt".to_string()));
    fs::set_permissions(root.join("b/big.bin"), fs::Permissions::from_mode(0o755)).unwrap();
    let kind = |kind: &'static str| {
        found(
            limited(
                "*",
                Advanced {
                    kinds: BTreeSet::from([kind]),
                    ..Advanced::default()
                },
            ),
            &root,
        )
    };
    assert_eq!(kind("executable"), ["b/big.bin"]);
    assert_eq!(kind("symlink"), ["b/loop"]);
    assert_eq!(kind("hidden"), [".hidden.txt"]);
}

#[test]
fn the_job_says_where_it_looked_last() {
    let (_directory, root) = tree();
    let job = FindJob::new();
    search(
        &masked("*"),
        &root,
        |directory, item| make_entry(item, Some(directory.to_path_buf())),
        &job,
        true,
        &[],
    );
    // The walk goes a, a/deep, b: the last directory looked in is b.
    assert_eq!(job.directory(), root.join("b").to_string_lossy());
}

#[test]
fn the_search_box_cuts_a_long_directory_from_the_left() {
    use crate::widgets::manager::find_progress::find_progress::{fit, found_text};
    assert_eq!(fit("/short", 56), "/short");
    let long = format!("/{}", "x".repeat(60));
    let cut = fit(&long, 56);
    assert_eq!(cut.chars().count(), 52);
    assert!(cut.starts_with("...") && cut.ends_with('x'));
    assert_eq!(fit("~home", 56), "~~home");
    assert_eq!(found_text(0), "No files found");
    assert_eq!(found_text(3), "3 files found");
}

fn modal_title(tree: &Tree) -> Option<String> {
    tree.modal()
        .and_then(|id| tree.find::<Dialog>(id))
        .map(|shown| shown.modal().title.get_untracked())
}

#[test]
fn cancel_on_the_search_box_asks_before_it_stops() {
    let (_directory, root) = place();
    crate::filefind::hooks::BEFORE_SEARCH.with(|hook| {
        *hook.borrow_mut() = Some(Arc::new(|| {
            std::thread::sleep(std::time::Duration::from_millis(600));
        }));
    });
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (question, said) = (seen.clone(), seen.clone());
    run_app(
        &mut app,
        vec![
            alt("f7"),
            pause(),
            ask("README"),
            press("enter"),
            Action::until(|context| modal_title(&context.tree).as_deref() == Some("Search")),
            press("escape"),
            Action::until(|context| modal_title(&context.tree).as_deref() == Some("Confirm")),
            Action::call(move |context| {
                let tree = &context.tree;
                let prompt = tree
                    .find::<Dialog>(tree.modal().unwrap())
                    .unwrap()
                    .prompt
                    .get_untracked();
                question.lock().unwrap().push(prompt);
            }),
            press("enter"),
            Action::until_within(std::time::Duration::from_secs(4), |context| {
                modal_title(&context.tree).as_deref() == Some("Error")
            }),
            Action::call(move |context| {
                let tree = &context.tree;
                said.lock()
                    .unwrap()
                    .push(left(tree).found.get_untracked().is_none().to_string());
            }),
            press("enter"),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), ["Cancel search?", "true"]);
}

#[test]
fn shift_enter_is_off_on_dot_dot_and_outside_a_listing() {
    use crate::widgets::manager::commands::ChangeInactive;
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (before, after) = (seen.clone(), seen.clone());
    let mut actions = vec![
        to("top.txt".to_string()),
        Action::call(move |context| {
            let enabled = context.tree.command_enabled(&ChangeInactive);
            before.lock().unwrap().push(enabled);
        }),
    ];
    actions.extend(find("README"));
    actions.extend([
        to("..".to_string()),
        Action::call(move |context| {
            let tree = &context.tree;
            after
                .lock()
                .unwrap()
                .push(tree.command_enabled(&ChangeInactive));
        }),
        to(path_of(&root, "a/README")),
        Action::call({
            let seen = seen.clone();
            move |context| {
                let enabled = context.tree.command_enabled(&ChangeInactive);
                seen.lock().unwrap().push(enabled);
            }
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [false, false, true]);
}

#[test]
fn compare_is_off_while_the_other_panel_shows_a_listing() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    // The listing in the right panel, then the left one active again.
    let mut actions = vec![press("tab"), pause()];
    actions.extend([
        alt("f7"),
        pause(),
        ask("README"),
        press("enter"),
        Action::until(|context| {
            right(&context.tree)
                .found
                .get_untracked()
                .is_some_and(|listing| !listing.0.borrow().live)
        }),
        press("tab"),
        pause(),
        Action::call(move |context| {
            let tree = &context.tree;
            after.lock().unwrap().push((
                tree.command_enabled(&CompareDir),
                tree.command_enabled(&MakeDirectory),
            ));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    // The left panel is a directory: it can have one made in it, but the
    // two cannot be compared.
    assert_eq!(seen.lock().unwrap()[0], (false, true));
}

#[test]
fn a_blank_mask_finds_everything_and_says_so() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    let mut actions = find("   ");
    actions.push(Action::call(move |context| {
        after.lock().unwrap().push(left(&context.tree).title_text());
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], " Find: * ");
}

#[test]
fn the_listing_is_re_read_in_the_panel_s_order_once_the_search_ends() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    let mut actions = find("top.txt;deep");
    actions.push(Action::call(move |context| {
        after.lock().unwrap().push(keys(left(&context.tree)));
    }));
    run_app(&mut app, actions).unwrap();
    // Found top.txt first, in the top directory; re-read, the directory
    // leads, as in any listing.
    assert_eq!(
        seen.lock().unwrap()[0],
        [
            "..".to_string(),
            path_of(&root, "a/deep"),
            path_of(&root, "top.txt")
        ]
    );
}

#[test]
fn a_panel_that_moves_on_during_the_search_is_left_where_it_went() {
    let (_directory, root) = place();
    crate::filefind::hooks::BEFORE_SEARCH.with(|hook| {
        *hook.borrow_mut() = Some(Arc::new(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }));
    });
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    let alpha = root.join("a");
    run_app(
        &mut app,
        vec![
            alt("f7"),
            pause(),
            ask("README"),
            press("enter"),
            Action::call(move |context| left(&context.tree).path.set(alpha.clone())),
            // The listing never filled, so the search says it found nothing,
            // as Python's does.
            Action::until_within(std::time::Duration::from_secs(4), |context| {
                modal_title(&context.tree).as_deref() == Some("Error")
            }),
            Action::call(move |context| {
                let panel = left(&context.tree);
                after.lock().unwrap().push((
                    panel.path.get_untracked(),
                    panel.found.get_untracked().is_none(),
                ));
            }),
            press("enter"),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], (root.join("a"), true));
}

#[test]
fn shift_enter_brings_back_a_hidden_side() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let after = seen.clone();
    let mut actions = vec![
        KeyEvent {
            ctrl: true,
            ..KeyEvent::new("f2")
        }
        .into(),
        pause(),
    ];
    actions.extend(find("big.bin"));
    actions.extend([
        to(path_of(&root, "b/big.bin")),
        KeyEvent {
            shift: true,
            ..KeyEvent::new("enter")
        }
        .into(),
        pause(),
        pause(),
        Action::call(move |context| {
            let tree = &context.tree;
            let manager = the_manager(tree);
            after.lock().unwrap().push((
                manager.hidden_side.get_untracked().is_none(),
                right(tree).path.get_untracked(),
            ));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(seen.lock().unwrap()[0], (true, root.join("b")));
}

#[test]
fn the_mask_s_blanks_are_dropped_and_find_file_opens_as_it_was_left() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (listed, reopened) = (seen.clone(), seen.clone());
    let mut actions = vec![
        alt("f7"),
        pause(),
        ask(" READ ME "),
        // *Recursive search* unticked, *Case sensitive* ticked; scope *All
        // drives* -- then back to *Current directory*, so the search stays
        // in the panel's.
        Action::call(|context| {
            let tree = &context.tree;
            let options = dialog(tree).options;
            tree.find::<CheckBoxes>(options).unwrap().value.set(0b0110);
        }),
        press("enter"),
        Action::until(|context| {
            left(&context.tree)
                .found
                .get_untracked()
                .is_some_and(|listing| !listing.0.borrow().live)
        }),
        pause(),
        Action::call(move |context| {
            listed.lock().unwrap().push(keys(left(&context.tree)).len());
        }),
        alt("f7"),
        pause(),
        Action::call(move |context| {
            let tree = &context.tree;
            let options = dialog(tree).options;
            let value = tree
                .find::<CheckBoxes>(options)
                .unwrap()
                .value
                .get_untracked();
            reopened.lock().unwrap().push(value as usize);
        }),
        press("escape"),
    ];
    actions.push(pause());
    run_app(&mut app, actions).unwrap();
    // `README` in both subdirectories, found recursively: `..` and two.
    assert_eq!(*seen.lock().unwrap(), [3, 0b0110]);
}

#[test]
fn advanced_sets_the_limits_and_ticks_advanced_search_and_clear_all_empties_them() {
    use crate::widgets::manager::advanced_search_dialog::AdvancedSearchDialog;
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (ticked, cleared) = (seen.clone(), seen.clone());
    let advanced = |tree: &Tree| -> Option<WidgetIdOf> {
        tree.modal()
            .and_then(|id| tree.get::<AdvancedSearchDialog>(id))
            .map(|shown| (shown.greater, shown.kinds, shown.clear))
    };
    type WidgetIdOf = (navkit::WidgetId, navkit::WidgetId, navkit::WidgetId);
    run_app(
        &mut app,
        vec![
            alt("f7"),
            pause(),
            Action::call(|context| {
                let tree = &context.tree;
                let options = dialog(tree).options;
                tree.find::<CheckBoxes>(options).unwrap().value.set(4);
            }),
            alt("v"),
            Action::until(move |context| advanced(&context.tree).is_some()),
            Action::call(move |context| {
                let tree = &context.tree;
                let (greater, _, _) = advanced(tree).unwrap();
                tree.get::<Field>(greater)
                    .unwrap()
                    .value
                    .set(" 4000 ".to_string());
            }),
            press("enter"),
            Action::until(|context| {
                context
                    .tree
                    .get::<FindFileDialog>(context.tree.modal().unwrap())
                    .is_some()
            }),
            Action::call(move |context| {
                let tree = &context.tree;
                let shown = dialog(tree);
                let options = tree
                    .find::<CheckBoxes>(shown.options)
                    .unwrap()
                    .value
                    .get_untracked();
                let limits = shown.limits.borrow().clone();
                ticked
                    .lock()
                    .unwrap()
                    .push(format!("{options}|{}", limits.greater));
            }),
            alt("v"),
            Action::until(move |context| advanced(&context.tree).is_some()),
            Action::call(move |context| {
                let tree = &context.tree;
                let (_, kinds, _) = advanced(tree).unwrap();
                tree.find::<CheckBoxes>(kinds).unwrap().value.set(3);
            }),
            alt("c"),
            pause(),
            Action::call(move |context| {
                let tree = &context.tree;
                let (greater, kinds, _) = advanced(tree).unwrap();
                let line = tree.get::<Field>(greater).unwrap().value.get_untracked();
                let bits = tree
                    .find::<CheckBoxes>(kinds)
                    .unwrap()
                    .value
                    .get_untracked();
                cleared.lock().unwrap().push(format!("{line:?}|{bits}"));
            }),
            press("escape"),
            pause(),
            press("escape"),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), ["5|4000", "\"\"|0"]);
}

// -- Alt+V: Read file list ----------------------------------------------------------

fn listed(list: &Path, here: &Path) -> Vec<String> {
    crate::filefind::read_list(list, here, |path| {
        crate::widgets::manager::panel::panel::entry_at(path, path.parent().map(Path::to_path_buf))
    })
    .unwrap()
    .iter()
    .map(|entry| {
        entry
            .path_in(here)
            .strip_prefix(here)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    })
    .collect()
}

#[test]
fn read_list_takes_names_paths_and_masks_once_each() {
    let (_directory, root) = place();
    fs::write(
        root.join("my list.lst"),
        format!(
            "top.txt\n  a/README  \n{}\n*.txt\nmissing\n\ntop.txt\n..\n",
            root.join("b/big.bin").display()
        ),
    )
    .unwrap();
    // `*.txt` matches as a shell's would: not the dot-file, and top.txt is in already.
    assert_eq!(
        listed(&root.join("my list.lst"), &root),
        ["top.txt", "a/README", "b/big.bin"]
    );
}

/// The cursor on `list`, and Alt+V.
fn opened_list(list: &'static str) -> Vec<Action> {
    vec![to(list.to_string()), alt("v")]
}

#[test]
fn alt_v_opens_the_list_at_the_cursor_as_a_listing() {
    let (_directory, root) = place();
    fs::write(root.join("files.lst"), "a/README\nb/README\n").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (first, back) = (seen.clone(), seen.clone());
    let mut actions = opened_list("files.lst");
    actions.extend([
        Action::until(|context| left(&context.tree).found.get_untracked().is_some()),
        pause(),
        Action::call(move |context| {
            let panel = left(&context.tree);
            let title = panel
                .found
                .get_untracked()
                .unwrap()
                .0
                .borrow()
                .title
                .clone();
            first.lock().unwrap().push((keys(panel), title));
        }),
        to("..".to_string()),
        press("enter"),
        pause(),
        pause(),
        Action::call(move |context| {
            let panel = left(&context.tree);
            back.lock()
                .unwrap()
                .push((vec![panel.selected_entry().unwrap().name], String::new()));
        }),
    ]);
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0],
        (
            vec![
                "..".to_string(),
                path_of(&root, "a/README"),
                path_of(&root, "b/README")
            ],
            path_of(&root, "files.lst")
        )
    );
    assert_eq!(seen[1].0, ["files.lst"]);
}

/// The prompt of the box up, and whether the left panel is a listing.
fn box_and_listing(seen: &Arc<Mutex<Vec<(String, bool)>>>) -> Action {
    let after = seen.clone();
    Action::call(move |context| {
        let tree = &context.tree;
        let prompt = tree
            .find::<Dialog>(tree.modal().unwrap())
            .unwrap()
            .prompt
            .get_untracked();
        after
            .lock()
            .unwrap()
            .push((prompt, left(tree).found.get_untracked().is_some()));
    })
}

#[test]
fn a_list_naming_nothing_there_says_so() {
    let (_directory, root) = place();
    fs::write(root.join("empty.lst"), "nothing\n").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = opened_list("empty.lst");
    actions.extend([
        Action::until(|context| context.tree.modal().is_some()),
        box_and_listing(&seen),
        press("enter"),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        ("No files found".to_string(), false)
    );
}

// -- beyond Python's: Read file list ------------------------------------------------

#[test]
fn a_list_that_will_not_read_says_why() {
    let (_directory, root) = place();
    fs::write(root.join("locked.lst"), "top.txt\n").unwrap();
    fs::set_permissions(root.join("locked.lst"), fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(root.join("locked.lst")).is_ok() {
        return; // root reads anything
    }
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = opened_list("locked.lst");
    actions.extend([
        Action::until(|context| context.tree.modal().is_some()),
        box_and_listing(&seen),
        press("enter"),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (
            format!(
                "Cannot read {}: Permission denied",
                path_of(&root, "locked.lst")
            ),
            false
        )
    );
}

#[test]
fn alt_v_waits_for_a_file_and_the_menu_names_it() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (on_dir, on_file) = (seen.clone(), seen.clone());
    let enabled =
        |tree: &Tree| tree.command_enabled(&crate::widgets::manager::commands::ReadFileList);
    run_app(
        &mut app,
        vec![
            to("a".to_string()),
            Action::call(move |context| on_dir.lock().unwrap().push(enabled(&context.tree))),
            to("top.txt".to_string()),
            Action::call(move |context| on_file.lock().unwrap().push(enabled(&context.tree))),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [false, true]);
    let markup = include_str!("../widgets/manager/manager/manager.nml");
    assert!(markup.contains("text: \"Read file ~l~ist\"\n            command: ReadFileList"));
}

#[test]
fn a_list_s_lines_are_split_and_stripped_as_python_s_text() {
    use crate::filefind::{split_lines, strip};
    assert_eq!(
        split_lines(b"a\r\nb\rc\x0bd\x1ee\xc2\x85f\xe2\x80\xa8g\n\nh"),
        [&b"a"[..], b"b", b"c", b"d", b"e", b"f", b"g", b"", b"h"]
    );
    // An undecodable byte is no break and no blank.
    assert_eq!(split_lines(b"x\xff\ny"), [&b"x\xff"[..], b"y"]);
    assert_eq!(split_lines(b"\r"), [&b""[..]]);
    assert_eq!(strip(b" \t\x1f a b \xe2\x80\x83"), b"a b");
    assert_eq!(strip(b" \xff "), b"\xff");
    assert_eq!(strip(b"  "), b"");
    assert_eq!(strip(" a\u{e9} ".as_bytes()), "a\u{e9}".as_bytes());
}

#[test]
fn a_mask_reaches_through_directories_and_a_dot_pattern_finds_dot_names() {
    let (_directory, root) = place();
    fs::write(
        root.join("list"),
        "*/README\n.*.txt\n*/deep\na/../top.txt\n~/nowhere-at-all-here\n",
    )
    .unwrap();
    assert_eq!(
        listed(&root.join("list"), &root),
        ["a/README", "b/README", ".hidden.txt", "a/deep", "top.txt"]
    );
    // A directory component of a mask: only what is inside a directory.
    fs::write(root.join("list"), "*/x\n*.txt/y\n").unwrap();
    fs::write(root.join("a/x"), "").unwrap();
    assert_eq!(listed(&root.join("list"), &root), ["a/x"]);
    // A bracket is a mask too.
    fs::write(root.join("list"), "[t]op.txt\n").unwrap();
    assert_eq!(listed(&root.join("list"), &root), ["top.txt"]);
    // `~` is the home directory.
    let home = std::env::var("HOME").unwrap();
    let glob = crate::filefind::glob(&PathBuf::from(&home).join("*"));
    fs::write(root.join("list"), "~\n").unwrap();
    let entries = crate::filefind::read_list(&root.join("list"), &root, |path| {
        crate::widgets::manager::panel::panel::entry_at(path, path.parent().map(Path::to_path_buf))
    })
    .unwrap();
    assert_eq!(entries[0].path_in(&root), PathBuf::from(&home));
    assert!(glob.windows(2).all(|pair| pair[0] <= pair[1]));
}
