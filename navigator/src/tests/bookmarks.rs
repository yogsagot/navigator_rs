//! Bookmarks: Alt+F1, Alt+F2 and Alt+C, where DOS Navigator chose a drive.
//! Python's `tests/test_bookmarks.py`.
//!
//! `crate::bookmarks` (the first set, seeding once, adding and removing),
//! navml's `PopupMenu` and the Manager's `choose_bookmark`.  Each test has
//! its own thread, so its own empty database.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::application::{AppContext, Application};
use navkit::capabilities::{FULL, TerminalInfo};
use navkit::events::{MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::screen::{ScreenBuffer, Surface};
use navkit::style::DEFAULT_STYLE;
use navkit::testing::{Action, FakeTerminal, run_app};
use navkit::{KeyEvent, Tree, WidgetId};
use navml::widgets::dialog::control::parse_shortcut;
use navml::widgets::dialog::field::Field;
use navml::widgets::menu::menu_box::MenuBox;
use navml::widgets::menu::menu_item::MenuItem;
use navml::widgets::menu::popup_menu::PopupMenu;
use navml::widgets::menu::sub_menu::{Entry, entries, kind_of, text_of};
use tempfile::TempDir;

use super::{ctrl, quiet_navigator, typed};
use crate::Navigator;
use crate::bookmarks::{
    Places, add_bookmark, bookmarked_paths, bookmarks, default_bookmarks, find_bookmark, hooks,
    label_bookmark, mounted_places, move_bookmark, remove_bookmark, seed_bookmarks,
};
use crate::models::bookmark::Bookmark;
use crate::widgets::manager::bookmark_label_dialog::BookmarkLabelDialog;
use crate::widgets::manager::manager::manager::bookmark_menu;
use crate::widgets::manager::panel::Panel;
use crate::widgets::{Manager, Shell};

/// `start`, `first`, `second` and `gone`, in a directory of their own.
fn places() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for name in ["start", "first", "second", "gone"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    // The machine's own drives stay out of the box; a test that wants some
    // sets this.
    mounted(Vec::new());
    (directory, root)
}

/// What the box is told is mounted now.
fn mounted(paths: Vec<PathBuf>) {
    hooks::MOUNTED.with(|mounted| *mounted.borrow_mut() = Some(paths));
}

fn navigator(path: &Path) -> Application<Navigator> {
    quiet_navigator(path)
}

fn paths() -> Vec<String> {
    bookmarks()
        .unwrap()
        .into_iter()
        .map(|row| row.path)
        .collect()
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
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

/// Waits for the box to be up: it is built once the mounts have been looked
/// at on a thread, which can take the loop a frame or two.
fn box_up() -> Action {
    Action::until(|context| popup(&context.tree).is_some())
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

/// The popup over the screen, if one is up.
fn popup(tree: &Tree) -> Option<WidgetId> {
    let root = tree.root()?;
    tree.children(root)
        .iter()
        .copied()
        .find(|&child| tree.get::<PopupMenu>(child).is_some())
}

fn popup_box(tree: &Tree) -> &MenuBox {
    let popup = tree.get::<PopupMenu>(popup(tree).unwrap()).unwrap();
    tree.find::<MenuBox>(popup.menu_box.unwrap()).unwrap()
}

/// The captions of the popup's entries, lines left out.
fn captions(tree: &Tree) -> Vec<String> {
    popup_box(tree)
        .entries(tree)
        .into_iter()
        .filter(|&entry| kind_of(tree, entry) != Some(Entry::Line))
        .map(|entry| parse_shortcut(&text_of(tree, entry)).0)
        .collect()
}

fn path_of(app: &Application<Navigator>, panel: WidgetId) -> PathBuf {
    app.context.tree.get::<Panel>(panel).unwrap().path.get()
}

fn manager(app: &Application<Navigator>) -> &Manager {
    app.hooks.manager(&app.context.tree)
}

// -- the first set -------------------------------------------------------------

#[test]
fn the_first_set_is_home_its_desktop_folders_and_the_mounts() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let home = root.join("home").join("me");
    for name in ["Documents", "Music", "Videos", "Elsewhere"] {
        fs::create_dir_all(home.join(name)).unwrap();
    }
    let mnt = root.join("mnt");
    fs::create_dir_all(mnt.join("usb")).unwrap();
    fs::create_dir(mnt.join("backup")).unwrap();
    fs::write(mnt.join("file"), "").unwrap();
    let media = root.join("media");
    fs::create_dir_all(media.join("me").join("STICK")).unwrap();
    fs::create_dir(media.join("cdrom")).unwrap();

    let found = default_bookmarks(&Places {
        home: home.clone(),
        config_home: root.join("none"),
        mnt: mnt.clone(),
        media: media.clone(),
        user: "me".to_string(),
        run_media: PathBuf::from("/nowhere/run"),
    });

    assert_eq!(
        found,
        vec![
            home.clone(),
            home.join("Documents"),
            home.join("Music"),
            home.join("Videos"),
            mnt.join("backup"),
            mnt.join("usb"),
            media.join("cdrom"),
            media.join("me").join("STICK"),
        ]
    );
}

#[test]
fn user_dirs_names_the_desktop_folders_and_home_means_none() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let home = root.join("me");
    fs::create_dir_all(home.join("Dokumente")).unwrap();
    fs::create_dir(home.join("Documents")).unwrap();
    fs::create_dir(home.join("Bilder")).unwrap();
    let config = root.join("config");
    fs::create_dir(&config).unwrap();
    fs::write(
        config.join("user-dirs.dirs"),
        format!(
            "# written by xdg-user-dirs-update\n\
             XDG_DOCUMENTS_DIR=\"$HOME/Dokumente\"\n\
             XDG_PICTURES_DIR=\"{}/Bilder\"\n\
             XDG_DESKTOP_DIR=\"$HOME/\"\n\
             XDG_MUSIC_DIR=\"$HOME\"\n",
            home.display()
        ),
    )
    .unwrap();
    let found = default_bookmarks(&Places {
        home: home.clone(),
        config_home: config,
        mnt: root.join("x"),
        media: root.join("y"),
        user: "me".to_string(),
        run_media: PathBuf::from("/nowhere/run"),
    });
    assert_eq!(
        found,
        vec![home.clone(), home.join("Dokumente"), home.join("Bilder")]
    );
}

#[test]
fn the_first_set_is_written_once_and_an_emptied_list_stays_empty() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let (a, b) = (root.join("a"), root.join("b"));
    assert!(seed_bookmarks(Some(&[a.clone(), b.clone()])).unwrap());
    assert_eq!(paths(), vec![text(&a), text(&b)]);
    remove_bookmark(&a).unwrap();
    remove_bookmark(&b).unwrap();
    assert!(!seed_bookmarks(Some(std::slice::from_ref(&a))).unwrap());
    assert_eq!(paths(), Vec::<String>::new());
}

#[test]
fn a_bookmark_added_goes_last_and_only_once() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let (a, b) = (root.join("a"), root.join("b"));
    add_bookmark(&b).unwrap();
    add_bookmark(&a).unwrap();
    add_bookmark(&b).unwrap();
    assert_eq!(paths(), vec![text(&b), text(&a)]);
    assert!(find_bookmark(&a).unwrap().is_some());
    assert!(remove_bookmark(&a).unwrap());
    assert!(!remove_bookmark(&a).unwrap());
}

// -- the box -------------------------------------------------------------------

#[test]
fn the_box_offers_add_or_remove_and_greys_a_directory_that_is_gone() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    add_bookmark(&root.join("gone")).unwrap();
    fs::remove_dir(root.join("gone")).unwrap();
    let mut tree = Tree::new();
    let (menu, toggle) = bookmark_menu(
        &mut tree,
        &bookmarks().unwrap(),
        false,
        &[],
        "/nowhere",
        None,
    );
    let listed = entries(&tree, menu);
    let disabled: Vec<bool> = listed[..2]
        .iter()
        .map(|&entry| tree.geometry(entry).disabled.get())
        .collect();
    assert_eq!(disabled, vec![false, true]);
    assert_eq!(parse_shortcut(&text_of(&tree, listed[0])).2, "1");
    assert_eq!(parse_shortcut(&text_of(&tree, toggle)).0, "Add this folder");
    let (_, toggle) = bookmark_menu(
        &mut tree,
        &bookmarks().unwrap(),
        true,
        &[],
        "/nowhere",
        None,
    );
    assert_eq!(
        parse_shortcut(&text_of(&tree, toggle)).0,
        "Remove this folder"
    );
}

#[test]
fn the_home_directory_is_spelled_with_a_tilde_that_marks_no_key() {
    let directory = TempDir::new().unwrap();
    let home = directory.path();
    add_bookmark(&home.join("docs")).unwrap();
    let mut tree = Tree::new();
    let (menu, _) = bookmark_menu(
        &mut tree,
        &bookmarks().unwrap(),
        false,
        &[],
        &text(home),
        None,
    );
    let (caption, _, letter) = parse_shortcut(&text_of(&tree, entries(&tree, menu)[0]));
    assert_eq!((caption.as_str(), letter.as_str()), ("1 ~/docs", "1"));
}

#[test]
fn alt_f1_sends_the_left_panel_where_the_bookmark_says() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    add_bookmark(&root.join("second")).unwrap();
    let mut app = navigator(&root.join("start"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![
        KeyEvent::new("tab").into(),
        alt("f1"),
        box_up(),
        record(&seen, |context| captions(&context.tree)),
    ];
    actions.extend(typed("2"));
    actions.push(pause());
    run_app(&mut app, actions).unwrap();
    let (left, right) = (manager(&app).left, manager(&app).right);
    assert_eq!(seen.lock().unwrap()[0].last().unwrap(), "Add this folder");
    assert_eq!(path_of(&app, left), root.join("second"));
    assert_eq!(path_of(&app, right), root.join("start"));
    assert_eq!(app.context.tree.focused(), Some(left));
    assert!(popup(&app.context.tree).is_none());
}

#[test]
fn alt_f2_and_escape_change_nothing() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let opened = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f2"),
            box_up(),
            record(&opened, |context| popup(&context.tree).is_some()),
            KeyEvent::new("escape").into(),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*opened.lock().unwrap(), vec![true]);
    assert_eq!(path_of(&app, manager(&app).right), root.join("start"));
    assert!(popup(&app.context.tree).is_none());
}

#[test]
fn the_box_opens_on_the_panels_own_bookmark() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    add_bookmark(&root.join("start")).unwrap();
    let mut app = navigator(&root.join("start"));
    let current = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            record(&current, |context| {
                popup_box(&context.tree).current.get_untracked()
            }),
            KeyEvent::new("escape").into(),
        ],
    )
    .unwrap();
    assert_eq!(*current.lock().unwrap(), vec![1]);
}

#[test]
fn add_bookmarks_the_panels_directory_and_remove_reopens_without_it() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let added = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt("c"), box_up()];
    actions.extend(typed("a"));
    actions.push(pause());
    actions.push(record(&added, |context| {
        (paths(), popup(&context.tree).is_none())
    }));
    actions.extend([
        alt("c"),
        box_up(),
        record(&seen, |context| captions(&context.tree)),
    ]);
    actions.extend(typed("r"));
    actions.push(pause());
    actions.push(record(&seen, |context| captions(&context.tree)));
    actions.extend([KeyEvent::new("escape").into(), pause()]);
    run_app(&mut app, actions).unwrap();
    let start = text(&root.join("start"));
    let (listed, closed) = added.lock().unwrap()[0].clone();
    assert_eq!(listed, vec![text(&root.join("first")), start]);
    assert!(closed);
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].last().unwrap(), "Remove this folder");
    assert_eq!(seen[1].last().unwrap(), "Add this folder");
    assert_eq!(paths(), vec![text(&root.join("first"))]);
}

#[test]
fn alt_f1_brings_a_hidden_left_side_back() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let mut actions = vec![ctrl("f1").into(), alt("f1"), box_up()];
    actions.extend(typed("1"));
    actions.push(pause());
    run_app(&mut app, actions).unwrap();
    let left = manager(&app).left;
    assert_eq!(manager(&app).hidden_side.get(), None);
    assert!(app.context.tree.geometry(left).visible.get());
    assert_eq!(path_of(&app, left), root.join("first"));
    assert_eq!(app.context.tree.focused(), Some(left));
}

#[test]
fn alt_f2_puts_the_panel_back_in_place_of_the_tree() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let mut actions = vec![ctrl("t").into(), pause(), alt("f2"), box_up()];
    actions.extend(typed("1"));
    actions.push(pause());
    run_app(&mut app, actions).unwrap();
    let right = manager(&app).right;
    assert_eq!(manager(&app).replacement.get(), None);
    assert!(app.context.tree.geometry(right).visible.get());
    assert_eq!(path_of(&app, right), root.join("first"));
}

#[test]
fn a_greyed_bookmark_cannot_be_chosen() {
    let (_directory, root) = places();
    add_bookmark(&root.join("gone")).unwrap();
    fs::remove_dir(root.join("gone")).unwrap();
    let mut app = navigator(&root.join("start"));
    let still = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt("f1"), box_up()];
    actions.extend(typed("1"));
    actions.push(pause());
    actions.push(record(&still, |context| popup(&context.tree).is_some()));
    actions.push(KeyEvent::new("escape").into());
    run_app(&mut app, actions).unwrap();
    assert_eq!(*still.lock().unwrap(), vec![true]);
    assert_eq!(path_of(&app, manager(&app).left), root.join("start"));
}

// -- beyond Python's: what its tests leave unpinned ------------------------------

/// The box's frame on the screen, which is where the popup's layer is.
fn box_frame(tree: &Tree) -> navkit::Frame {
    let popup = tree.get::<PopupMenu>(popup(tree).unwrap()).unwrap();
    tree.frame(popup.menu_box.unwrap())
}

/// `panel`'s frame on the screen.
fn screen_frame(tree: &Tree, panel: WidgetId) -> navkit::Frame {
    let (dx, dy) = tree.offset(panel);
    let mut frame = tree.frame(panel);
    frame.x += dx;
    frame.y += dy;
    frame
}

fn mouse(x: i32, y: i32, action: MouseAction) -> Action {
    MouseClickEvent {
        x,
        y,
        button: MouseButton::Left,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    }
    .into()
}

#[test]
fn user_dirs_is_read_as_a_shell_would_and_its_last_line_wins() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let home = root.join("me");
    for name in ["Music", "Videos", "Pictures", "Pics2"] {
        fs::create_dir_all(home.join(name)).unwrap();
    }
    let config = root.join("config");
    fs::create_dir(&config).unwrap();
    // `$HOME` alone is "none"; a relative value is no answer, so the
    // English folder stands; a name given twice keeps its last.
    fs::write(
        config.join("user-dirs.dirs"),
        "XDG_MUSIC_DIR=\"$HOME\"\n\
         XDG_VIDEOS_DIR=\"Films\"\n\
         XDG_PICTURES_DIR=\"$HOME/Pictures\"\n\
         XDG_PICTURES_DIR=\"$HOME/Pics2\"\n",
    )
    .unwrap();
    let found = default_bookmarks(&Places {
        home: home.clone(),
        config_home: config,
        mnt: root.join("x"),
        media: root.join("y"),
        user: "me".to_string(),
        run_media: PathBuf::from("/nowhere/run"),
    });
    assert_eq!(
        found,
        vec![home.clone(), home.join("Pics2"), home.join("Videos")]
    );
}

#[test]
fn the_mounts_are_offered_sorted() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let mnt = root.join("mnt");
    let names = [
        "zeta", "alpha", "mu", "gamma", "omega", "beta", "kappa", "delta",
    ];
    for name in names {
        fs::create_dir_all(mnt.join(name)).unwrap();
    }
    let found = default_bookmarks(&Places {
        home: root.join("home"),
        config_home: root.join("none"),
        mnt: mnt.clone(),
        media: root.join("none"),
        user: "me".to_string(),
        run_media: PathBuf::from("/nowhere/run"),
    });
    let mut sorted = names.to_vec();
    sorted.sort();
    let expected: Vec<PathBuf> = std::iter::once(root.join("home"))
        .chain(sorted.iter().map(|name| mnt.join(name)))
        .collect();
    assert_eq!(found, expected);
}

#[test]
fn home_is_spelled_with_a_tilde_only_where_a_name_ends() {
    let mut tree = Tree::new();
    let row = |path: &str| Bookmark {
        path: path.to_string(),
        seq: 1,
        ..Bookmark::default()
    };
    let (menu, _) = bookmark_menu(
        &mut tree,
        &[row("/x/meadow"), row("/x/me")],
        false,
        &[],
        "/x/me/",
        None,
    );
    let shown: Vec<String> = entries(&tree, menu)[..2]
        .iter()
        .map(|&entry| parse_shortcut(&text_of(&tree, entry)).0)
        .collect();
    assert_eq!(shown, vec!["1 /x/meadow", "2 ~"]);
}

#[test]
fn past_the_marked_keys_a_bookmark_has_none_and_no_bookmarks_no_line() {
    let mut tree = Tree::new();
    let rows: Vec<Bookmark> = (0..36)
        .map(|n| Bookmark {
            path: format!("/nowhere/{n}"),
            seq: n,
            ..Bookmark::default()
        })
        .collect();
    let (menu, _) = bookmark_menu(&mut tree, &rows, false, &[], "/home/none", None);
    let listed = entries(&tree, menu);
    let (caption, _, letter) = parse_shortcut(&text_of(&tree, listed[33]));
    assert_eq!((caption.as_str(), letter.as_str()), ("z /nowhere/33", "z"));
    let (caption, _, letter) = parse_shortcut(&text_of(&tree, listed[34]));
    assert_eq!((caption.as_str(), letter.as_str()), ("  /nowhere/34", ""));
    let (menu, toggle) = bookmark_menu(&mut tree, &[], false, &[], "/home/none", None);
    assert_eq!(entries(&tree, menu), vec![toggle]);
}

#[test]
fn the_box_s_keys_move_skip_the_line_and_a_ctrl_letter_chooses_nothing() {
    let (_directory, root) = places();
    for name in ["first", "second", "gone"] {
        add_bookmark(&root.join(name)).unwrap();
    }
    let mut app = navigator(&root.join("start"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let current = |seen: &Arc<Mutex<Vec<i32>>>| {
        record(seen, |context| {
            popup_box(&context.tree).current.get_untracked()
        })
    };
    let mut actions = vec![alt("f1"), box_up(), current(&seen)];
    for name in ["end", "up", "down", "home"] {
        actions.push(KeyEvent::new(name).into());
        actions.push(current(&seen));
    }
    actions.push(
        KeyEvent {
            ctrl: true,
            char: Some('2'),
            ..KeyEvent::new("2")
        }
        .into(),
    );
    actions.push(pause());
    let open = Arc::new(Mutex::new(Vec::new()));
    actions.push(record(&open, |context| popup(&context.tree).is_some()));
    actions.push(KeyEvent::new("escape").into());
    run_app(&mut app, actions).unwrap();
    // Three bookmarks, the line at 3, the toggle at 4.
    assert_eq!(*seen.lock().unwrap(), vec![0, 4, 2, 4, 0]);
    assert_eq!(*open.lock().unwrap(), vec![true]);
    assert_eq!(path_of(&app, manager(&app).left), root.join("start"));
}

#[test]
fn a_click_chooses_on_release_and_a_press_outside_closes() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    add_bookmark(&root.join("second")).unwrap();
    let mut app = navigator(&root.join("start"));
    let frames = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            record(&frames, |context| box_frame(&context.tree)),
            KeyEvent::new("escape").into(),
            pause(),
        ],
    )
    .unwrap();
    // The second bookmark's row, well inside the frame.
    let frame = frames.lock().unwrap()[0];
    let (x, y) = (frame.x + 4, frame.y + 2);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            mouse(x, y, MouseAction::Press),
            pause(),
            record(&seen, |context| {
                (
                    popup(&context.tree).is_some(),
                    popup_box(&context.tree).current.get_untracked(),
                )
            }),
            mouse(x, y, MouseAction::Release),
            pause(),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![(true, 1)]);
    assert_eq!(path_of(&app, manager(&app).left), root.join("second"));
    let open = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            mouse(0, 23, MouseAction::Press),
            pause(),
            pause(),
            record(&open, |context| popup(&context.tree).is_some()),
        ],
    )
    .unwrap();
    assert_eq!(*open.lock().unwrap(), vec![false]);
    assert_eq!(path_of(&app, manager(&app).left), root.join("second"));
}

#[test]
fn the_box_is_centred_on_the_panel_one_row_under_its_top() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let place = |seen: &Arc<Mutex<Vec<(navkit::Frame, navkit::Frame)>>>, left: bool| {
        record(seen, move |context| {
            let manager = context
                .tree
                .get::<Shell>(context.tree.root().unwrap())
                .unwrap()
                .manager;
            let manager = context.tree.get::<Manager>(manager).unwrap();
            let panel = if left { manager.left } else { manager.right };
            (box_frame(&context.tree), screen_frame(&context.tree, panel))
        })
    };
    run_app(
        &mut app,
        vec![
            alt("f2"),
            box_up(),
            place(&seen, false),
            KeyEvent::new("escape").into(),
            pause(),
            // A side just brought back: placed where it now stands.
            ctrl("f1").into(),
            pause(),
            alt("f1"),
            box_up(),
            place(&seen, true),
            KeyEvent::new("escape").into(),
        ],
    )
    .unwrap();
    for (menu_box, panel) in seen.lock().unwrap().iter() {
        assert!(menu_box.width < panel.width);
        assert_eq!(menu_box.x, panel.x + (panel.width - menu_box.width) / 2);
        assert_eq!(menu_box.y, panel.y + 1);
    }
}

#[test]
fn a_box_too_big_for_the_screen_is_cut_to_it_and_kept_on_it() {
    let (_directory, root) = places();
    let long = root.join("l".repeat(120));
    fs::create_dir(&long).unwrap();
    add_bookmark(&long).unwrap();
    let mut app = navigator(&root.join("start"));
    let wide = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f2"),
            box_up(),
            record(&wide, |context| box_frame(&context.tree)),
            KeyEvent::new("escape").into(),
        ],
    )
    .unwrap();
    let frame = wide.lock().unwrap()[0];
    assert_eq!((frame.x, frame.width), (0, 80));
    for n in 0..30 {
        add_bookmark(&root.join(format!("n{n}"))).unwrap();
    }
    let tall = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f2"),
            box_up(),
            record(&tall, |context| box_frame(&context.tree)),
            KeyEvent::new("escape").into(),
        ],
    )
    .unwrap();
    let frame = tall.lock().unwrap()[0];
    // Cut to the screen since Python's `3129850c3`, and scrolling.
    assert_eq!((frame.y, frame.height), (0, 24));
}

#[test]
fn the_popup_and_its_menu_leave_the_arena_when_it_closes() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let ids = Arc::new(Mutex::new(Vec::new()));
    let note = ids.clone();
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            Action::call(move |context| {
                let id = popup(&context.tree).unwrap();
                let menu = context.tree.get::<PopupMenu>(id).unwrap().menu;
                note.lock().unwrap().extend([id, menu]);
            }),
            KeyEvent::new("escape").into(),
            pause(),
        ],
    )
    .unwrap();
    for id in ids.lock().unwrap().iter() {
        assert!(!app.context.tree.contains(*id));
    }
}

#[test]
fn a_popup_taken_down_another_way_answers_nothing_and_goes() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let ids = Arc::new(Mutex::new(Vec::new()));
    let note = ids.clone();
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            Action::call(move |context| {
                let id = popup(&context.tree).unwrap();
                note.lock().unwrap().push(id);
                let root = context.tree.root().unwrap();
                context.tree.remove(root, id);
            }),
            pause(),
            pause(),
        ],
    )
    .unwrap();
    assert!(!app.context.tree.contains(ids.lock().unwrap()[0]));
    assert_eq!(path_of(&app, manager(&app).left), root.join("start"));
}

#[test]
fn after_a_removal_the_box_reopens_on_the_same_row() {
    let (_directory, root) = places();
    for name in ["first", "start", "second"] {
        add_bookmark(&root.join(name)).unwrap();
    }
    let mut app = navigator(&root.join("start"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![alt("f1"), box_up()];
    actions.extend(typed("r"));
    actions.extend([
        pause(),
        record(&seen, |context| {
            (
                captions(&context.tree),
                popup_box(&context.tree).current.get_untracked(),
            )
        }),
        KeyEvent::new("escape").into(),
    ]);
    run_app(&mut app, actions).unwrap();
    let (listed, current) = seen.lock().unwrap()[0].clone();
    assert_eq!(listed.len(), 3);
    assert_eq!(current, 1);
}

#[test]
fn alt_c_is_for_the_active_panel() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let mut actions = vec![KeyEvent::new("tab").into(), alt("c"), box_up()];
    actions.extend(typed("1"));
    actions.push(pause());
    run_app(&mut app, actions).unwrap();
    let (left, right) = (manager(&app).left, manager(&app).right);
    assert_eq!(path_of(&app, right), root.join("first"));
    assert_eq!(path_of(&app, left), root.join("start"));
    assert_eq!(app.context.tree.focused(), Some(right));
}

// -- Bookmarks enhancements: order, labels, mounts --------------------------------

/// The indices of the popup's lines.
fn lines(tree: &Tree) -> Vec<usize> {
    popup_box(tree)
        .entries(tree)
        .into_iter()
        .enumerate()
        .filter(|&(_, entry)| kind_of(tree, entry) == Some(Entry::Line))
        .map(|(index, _)| index)
        .collect()
}

/// The label dialog up, if one is.
fn label_dialog(tree: &Tree) -> Option<WidgetId> {
    let root = tree.root()?;
    tree.children(root)
        .iter()
        .copied()
        .find(|&child| tree.get::<BookmarkLabelDialog>(child).is_some())
}

/// The label dialog's field.
fn label_field(tree: &Tree) -> &Field {
    let dialog = tree
        .get::<BookmarkLabelDialog>(label_dialog(tree).unwrap())
        .unwrap();
    tree.get::<Field>(dialog.entry).unwrap()
}

fn ctrl_key(name: &str) -> Action {
    ctrl(name).into()
}

fn key(name: &str) -> Action {
    KeyEvent::new(name).into()
}

#[test]
fn a_bookmark_moves_one_place_and_not_past_either_end() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    for name in ["a", "b", "c"] {
        add_bookmark(&root.join(name)).unwrap();
    }
    remove_bookmark(&root.join("b")).unwrap();
    add_bookmark(&root.join("d")).unwrap();
    let named = |names: &[&str]| {
        names
            .iter()
            .map(|name| text(&root.join(name)))
            .collect::<Vec<_>>()
    };

    assert!(move_bookmark(&root.join("d"), -1).unwrap());
    assert_eq!(paths(), named(&["a", "d", "c"]));
    assert!(move_bookmark(&root.join("a"), 1).unwrap());
    assert_eq!(paths(), named(&["d", "a", "c"]));
    assert!(!move_bookmark(&root.join("d"), -1).unwrap());
    assert!(!move_bookmark(&root.join("c"), 1).unwrap());
    assert!(!move_bookmark(&root.join("nowhere"), 1).unwrap());
    assert_eq!(paths(), named(&["d", "a", "c"]));
}

#[test]
fn a_label_is_shown_in_place_of_the_path_which_moves_to_the_key_column() {
    let directory = TempDir::new().unwrap();
    let home = directory.path();
    add_bookmark(&home.join("work")).unwrap();
    add_bookmark(&home.join("play")).unwrap();
    assert!(label_bookmark(&home.join("work"), "  ~Projects  ").unwrap());
    assert!(!label_bookmark(&home.join("elsewhere"), "No").unwrap());
    let mut tree = Tree::new();
    let (menu, _) = bookmark_menu(
        &mut tree,
        &bookmarks().unwrap(),
        false,
        &[],
        &text(home),
        None,
    );
    let listed = entries(&tree, menu);
    let item = |entry| tree.get::<MenuItem>(entry).unwrap();
    let (caption, _, letter) = parse_shortcut(&text_of(&tree, listed[0]));
    assert_eq!((caption.as_str(), letter.as_str()), ("1 ~Projects", "1"));
    assert_eq!(item(listed[0]).key.get(), "~/work");
    assert_eq!(parse_shortcut(&text_of(&tree, listed[1])).0, "2 ~/play");
    assert_eq!(item(listed[1]).key.get(), "");
    label_bookmark(&home.join("work"), "").unwrap();
    let (menu, _) = bookmark_menu(
        &mut tree,
        &bookmarks().unwrap(),
        false,
        &[],
        &text(home),
        None,
    );
    assert_eq!(
        parse_shortcut(&text_of(&tree, entries(&tree, menu)[0])).0,
        "1 ~/work"
    );
}

#[test]
fn what_is_mounted_is_read_from_the_mount_table() {
    let directory = TempDir::new().unwrap();
    let table = directory.path().join("mounts");
    fs::write(
        &table,
        "/dev/sda1 / ext4 rw 0 0\n\
         /dev/sdb1 /mnt/usb vfat rw 0 0\n\
         /dev/sdc1 /media/me/MY\\040DISK exfat rw 0 0\n\
         /dev/sdd1 /run/media/me/STICK vfat rw 0 0\n\
         /dev/sde1 /media/cdrom iso9660 ro 0 0\n\
         /dev/sdf1 /mnt/usb/inner ext4 rw 0 0\n\
         tmpfs /media/me tmpfs rw 0 0\n\
         /dev/sdg1 /run/media/other/THEIRS vfat rw 0 0\n",
    )
    .unwrap();
    let places = Places {
        home: PathBuf::from("/home/me"),
        config_home: PathBuf::from("/home/me/.config"),
        mnt: PathBuf::from("/mnt"),
        media: PathBuf::from("/media"),
        run_media: PathBuf::from("/run/media"),
        user: "me".to_string(),
    };
    assert_eq!(
        mounted_places(&table, &places),
        [
            "/media/cdrom",
            "/media/me/MY DISK",
            "/mnt/usb",
            "/run/media/me/STICK"
        ]
        .map(PathBuf::from)
    );
}

#[test]
fn without_a_mount_table_every_mount_directory_is_offered() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    fs::create_dir_all(root.join("mnt").join("empty")).unwrap();
    fs::create_dir_all(root.join("media").join("me").join("STICK")).unwrap();
    fs::create_dir_all(root.join("run").join("me").join("DISK")).unwrap();
    let places = Places {
        home: root.join("home"),
        config_home: root.join("config"),
        mnt: root.join("mnt"),
        media: root.join("media"),
        run_media: root.join("run"),
        user: "me".to_string(),
    };
    assert_eq!(
        mounted_places(&root.join("no-proc"), &places),
        vec![
            root.join("mnt").join("empty"),
            root.join("media").join("me").join("STICK"),
            root.join("run").join("me").join("DISK"),
        ]
    );
}

#[test]
fn ctrl_up_and_down_move_the_selected_bookmark_and_keep_it_selected() {
    let (_directory, root) = places();
    for name in ["first", "second", "gone"] {
        add_bookmark(&root.join(name)).unwrap();
    }
    let mut app = navigator(&root.join("start"));
    let order = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            key("down"),
            key("down"),
            pause(),
            ctrl_key("up"),
            box_up(),
            ctrl_key("up"),
            box_up(),
            ctrl_key("up"),
            box_up(),
            record(&order, |context| {
                (paths(), popup_box(&context.tree).current.get_untracked())
            }),
            ctrl_key("down"),
            box_up(),
            record(&after, |_| paths()),
            key("enter"),
            pause(),
        ],
    )
    .unwrap();
    let [first, second, gone] = ["first", "second", "gone"].map(|name| text(&root.join(name)));
    assert_eq!(
        order.lock().unwrap()[0],
        (vec![gone.clone(), first.clone(), second.clone()], 0)
    );
    assert_eq!(after.lock().unwrap()[0], vec![first, gone, second]);
    assert_eq!(path_of(&app, manager(&app).left), root.join("gone"));
}

#[test]
fn ctrl_down_on_add_moves_nothing_and_leaves_the_box_open() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            key("end"),
            pause(),
            ctrl_key("down"),
            pause(),
            record(&seen, |context| {
                (
                    popup(&context.tree).is_some(),
                    popup_box(&context.tree).current.get_untracked(),
                )
            }),
            key("escape"),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![(true, 2)]);
    assert_eq!(paths(), vec![text(&root.join("first"))]);
}

#[test]
fn f2_labels_the_selected_bookmark_and_the_box_comes_back() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    add_bookmark(&root.join("second")).unwrap();
    label_bookmark(&root.join("second"), "Old").unwrap();
    let mut app = navigator(&root.join("start"));
    let was = Arc::new(Mutex::new(Vec::new()));
    let shown = Arc::new(Mutex::new(Vec::new()));
    let note = was.clone();
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            key("down"),
            key("f2"),
            pause(),
            Action::call(move |context| {
                let field = label_field(&context.tree);
                note.lock().unwrap().push(field.value.get());
                field.value.set("Two".to_string());
            }),
            key("enter"),
            pause(),
            record(&shown, |context| {
                (
                    captions(&context.tree),
                    popup_box(&context.tree).current.get_untracked(),
                )
            }),
            key("escape"),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*was.lock().unwrap(), vec!["Old".to_string()]);
    let (captions, current) = shown.lock().unwrap()[0].clone();
    assert_eq!(
        captions[..2],
        [
            format!("1 {}", text(&root.join("first"))),
            "2 Two".to_string()
        ]
    );
    assert_eq!(current, 1);
    let labels: Vec<String> = bookmarks()
        .unwrap()
        .into_iter()
        .map(|row| row.label)
        .collect();
    assert_eq!(labels, vec!["", "Two"]);
}

#[test]
fn an_emptied_label_goes_and_cancel_keeps_it() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    label_bookmark(&root.join("first"), "One").unwrap();
    let mut app = navigator(&root.join("start"));
    let kept = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            key("f2"),
            pause(),
            key("escape"),
            pause(),
            record(&kept, |_| bookmarks().unwrap()[0].label.clone()),
            key("f2"),
            pause(),
            Action::call(|context| label_field(&context.tree).value.set("  ".to_string())),
            key("enter"),
            pause(),
            key("escape"),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*kept.lock().unwrap(), vec!["One".to_string()]);
    assert_eq!(bookmarks().unwrap()[0].label, "");
}

/// The bookmarks, the selection, the captions and whether the box is up.
type BoxState = (Vec<String>, i32, Vec<String>, bool);

#[test]
fn del_removes_the_selected_bookmark_and_selects_the_next() {
    let (_directory, root) = places();
    for name in ["first", "second", "gone"] {
        add_bookmark(&root.join(name)).unwrap();
    }
    let mut app = navigator(&root.join("start"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let state = |seen: &Arc<Mutex<Vec<BoxState>>>| {
        record(seen, |context| {
            let tree = &context.tree;
            (
                paths(),
                popup_box(tree).current.get_untracked(),
                captions(tree),
                popup(tree).is_some(),
            )
        })
    };
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            key("down"),
            key("delete"),
            pause(),
            state(&seen),
            key("delete"),
            pause(),
            state(&seen),
            key("delete"),
            pause(),
            state(&seen),
            key("delete"),
            pause(),
            state(&seen),
            key("escape"),
            pause(),
        ],
    )
    .unwrap();
    let [first, gone] = ["first", "gone"].map(|name| text(&root.join(name)));
    let seen = seen.lock().unwrap();
    assert_eq!(
        (seen[0].0.clone(), seen[0].1),
        (vec![first.clone(), gone], 1)
    );
    assert_eq!((seen[1].0.clone(), seen[1].1), (vec![first], 0));
    assert_eq!(
        (seen[2].0.clone(), seen[2].2.clone()),
        (vec![], vec!["Add this folder".to_string()])
    );
    assert_eq!(
        (seen[3].3, seen[3].2.clone()),
        (true, vec!["Add this folder".to_string()])
    );
    assert_eq!(path_of(&app, manager(&app).left), root.join("start"));
}

#[test]
fn mounts_not_bookmarked_follow_the_bookmarks_and_can_be_chosen() {
    let (_directory, root) = places();
    for name in ["usb", "disk"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    mounted(vec![
        root.join("disk"),
        root.join("first"),
        root.join("usb"),
    ]);
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("start"));
    let shown = Arc::new(Mutex::new(Vec::new()));
    let went = Arc::new(Mutex::new(Vec::new()));
    let unplugged = Arc::new(Mutex::new(Vec::new()));
    let still = Arc::new(Mutex::new(Vec::new()));
    let (disk, first) = (root.join("disk"), root.join("first"));
    let mut actions = vec![
        alt("f1"),
        box_up(),
        record(&shown, |context| {
            (captions(&context.tree), lines(&context.tree))
        }),
    ];
    actions.extend(typed("3"));
    actions.extend([
        pause(),
        record(&went, |context| {
            let root = context.tree.root().unwrap();
            let manager = context.tree.get::<Shell>(root).unwrap().manager;
            let left = context.tree.get::<Manager>(manager).unwrap().left;
            context.tree.get::<Panel>(left).unwrap().path.get()
        }),
        Action::call(move |_| mounted(vec![disk, first])),
        alt("f1"),
        box_up(),
        record(&unplugged, |context| captions(&context.tree)),
        key("down"),
        pause(),
        key("delete"),
        box_up(),
        key("f2"),
        box_up(),
        ctrl_key("up"),
        box_up(),
        record(&still, |context| {
            (
                captions(&context.tree),
                paths(),
                popup_box(&context.tree).current.get_untracked(),
            )
        }),
        key("escape"),
        pause(),
    ]);
    run_app(&mut app, actions).unwrap();
    let [first, disk, usb] = ["first", "disk", "usb"].map(|name| text(&root.join(name)));
    let (captions, lines) = shown.lock().unwrap()[0].clone();
    assert_eq!(
        captions,
        [
            format!("1 {first}"),
            format!("2 {disk}"),
            format!("3 {usb}"),
            "Add this folder".to_string()
        ]
    );
    assert_eq!(lines, vec![1, 4]);
    assert_eq!(went.lock().unwrap()[0], root.join("usb"));
    // The panel stood at the drive, which is gone: the box opens on the
    // first entry.
    let unplugged = unplugged.lock().unwrap()[0].clone();
    assert_eq!(
        unplugged,
        [
            format!("1 {first}"),
            format!("2 {disk}"),
            "Add this folder".to_string()
        ]
    );
    // On a mount's entry Del, F2 and Ctrl+Up pass by: nothing stored, the
    // box still open there.
    assert_eq!(still.lock().unwrap()[0], (unplugged, vec![first], 2));
}

#[test]
fn the_box_opens_on_the_mount_the_panel_is_at_and_add_bookmarks_it() {
    let (_directory, root) = places();
    fs::create_dir(root.join("usb")).unwrap();
    mounted(vec![root.join("usb")]);
    add_bookmark(&root.join("first")).unwrap();
    let mut app = navigator(&root.join("usb"));
    let current = Arc::new(Mutex::new(Vec::new()));
    let shown = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![
        alt("f1"),
        box_up(),
        record(&current, |context| {
            popup_box(&context.tree).current.get_untracked()
        }),
    ];
    actions.extend(typed("a"));
    actions.extend([
        pause(),
        alt("f1"),
        box_up(),
        record(&shown, |context| {
            (captions(&context.tree), lines(&context.tree))
        }),
        key("escape"),
        pause(),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*current.lock().unwrap(), vec![2]);
    let [first, usb] = ["first", "usb"].map(|name| text(&root.join(name)));
    assert_eq!(paths(), vec![first.clone(), usb.clone()]);
    let (captions, lines) = shown.lock().unwrap()[0].clone();
    assert_eq!(
        captions,
        [
            format!("1 {first}"),
            format!("2 {usb}"),
            "Remove this folder".to_string()
        ]
    );
    assert_eq!(lines, vec![2]);
}

// -- beyond Python's, again -------------------------------------------------------

#[test]
fn a_mount_listed_twice_is_offered_once() {
    let directory = TempDir::new().unwrap();
    let table = directory.path().join("mounts");
    fs::write(
        &table,
        "/dev/sdb1 /mnt/usb vfat rw 0 0\n/dev/sdb1 /mnt/usb vfat rw 0 0\n",
    )
    .unwrap();
    let places = Places {
        home: PathBuf::from("/home/me"),
        config_home: PathBuf::from("/home/me/.config"),
        mnt: PathBuf::from("/mnt"),
        media: PathBuf::from("/media"),
        run_media: PathBuf::from("/run/media"),
        user: "me".to_string(),
    };
    assert_eq!(
        mounted_places(&table, &places),
        vec![PathBuf::from("/mnt/usb")]
    );
}

#[test]
fn del_on_the_last_bookmark_selects_the_one_before() {
    let (_directory, root) = places();
    for name in ["first", "second", "gone"] {
        add_bookmark(&root.join(name)).unwrap();
    }
    let mut app = navigator(&root.join("start"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            key("down"),
            key("down"),
            key("delete"),
            pause(),
            record(&seen, |context| {
                popup_box(&context.tree).current.get_untracked()
            }),
            key("escape"),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![1]);
}

#[test]
fn with_no_bookmarks_the_mounts_need_no_line_above_them() {
    let (_directory, root) = places();
    mounted(vec![root.join("first")]);
    let mut app = navigator(&root.join("start"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            alt("f1"),
            box_up(),
            record(&seen, |context| lines(&context.tree)),
            key("escape"),
            pause(),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![vec![1]]);
}

#[test]
fn the_label_dialog_opens_with_its_text_selected_so_typing_replaces_it() {
    let (_directory, root) = places();
    add_bookmark(&root.join("first")).unwrap();
    label_bookmark(&root.join("first"), "Old").unwrap();
    let mut app = navigator(&root.join("start"));
    let mut actions = vec![alt("f1"), box_up(), key("f2"), pause()];
    actions.extend(typed("New"));
    actions.extend([key("enter"), pause(), key("escape"), pause()]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(bookmarks().unwrap()[0].label, "New");
}

// -- Bookmarks icon ---------------------------------------------------------------

#[test]
fn bookmarked_paths_follows_every_change_and_never_another_database() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let set = |names: &[&str]| -> HashSet<String> {
        names.iter().map(|name| text(&root.join(name))).collect()
    };
    add_bookmark(&root.join("one")).unwrap();
    assert_eq!(*bookmarked_paths().unwrap(), set(&["one"]));
    add_bookmark(&root.join("two")).unwrap();
    // Beyond Python's: read between the two, so the removal has to forget.
    assert_eq!(*bookmarked_paths().unwrap(), set(&["one", "two"]));
    remove_bookmark(&root.join("one")).unwrap();
    assert_eq!(*bookmarked_paths().unwrap(), set(&["two"]));
    move_bookmark(&root.join("two"), 1).unwrap();
    assert_eq!(*bookmarked_paths().unwrap(), set(&["two"]));
    // What the next test gets.
    navkit::database::shared().open_in_memory().unwrap();
    assert_eq!(*bookmarked_paths().unwrap(), set(&[]));
    seed_bookmarks(Some(&[root.join("three")])).unwrap();
    assert_eq!(*bookmarked_paths().unwrap(), set(&["three"]));
}

#[test]
fn adding_from_the_box_marks_the_row_in_the_other_panel_at_once() {
    let (_directory, root) = places();
    let info = TerminalInfo {
        glyphs: GLYPHS_UNICODE,
        ..FULL
    };
    let mut app = navigator(&root).with_terminal(FakeTerminal::with_info(80, 24, info));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let gutter = |seen: &Arc<Mutex<Vec<String>>>| {
        record(seen, |context| {
            let tree = &mut context.tree;
            let shell = tree.root().unwrap();
            let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
            tree.render_tree(shell, &mut buffer);
            let manager = tree.get::<Shell>(shell).unwrap().manager;
            let left = tree.get::<Manager>(manager).unwrap().left;
            let row = tree
                .get::<Panel>(left)
                .unwrap()
                .entries()
                .iter()
                .position(|entry| entry.name == "first")
                .unwrap();
            buffer.get(1, 2 + row as i32).text.to_string()
        })
    };
    let first = root.join("first");
    let mut actions = vec![
        Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.root().unwrap();
            let manager = tree.get::<Shell>(shell).unwrap().manager;
            let right = tree.get::<Manager>(manager).unwrap().right;
            tree.get::<Panel>(right).unwrap().path.set(first);
        }),
        pause(),
        gutter(&seen),
        alt("f2"),
        box_up(),
    ];
    actions.extend(typed("a"));
    actions.extend([pause(), gutter(&seen)]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        ["/".to_string(), Panel::BOOKMARK_MARK.to_string()]
    );
}

/// Beyond Python's: `..` is never marked, even where a bookmark spells the
/// parent so -- a key keeps a path's `..` as Python's `Path.absolute` does.
#[test]
fn the_parent_row_is_never_marked() {
    let (_directory, root) = places();
    add_bookmark(&root.join("start").join("..")).unwrap();
    let info = TerminalInfo {
        glyphs: GLYPHS_UNICODE,
        ..FULL
    };
    let mut app =
        navigator(&root.join("start")).with_terminal(FakeTerminal::with_info(80, 24, info));
    run_app(&mut app, vec![]).unwrap();
    let left = manager(&app).left;
    let panel = app.context.tree.get::<Panel>(left).unwrap();
    let parent = panel
        .entries()
        .into_iter()
        .find(|entry| entry.name == "..")
        .unwrap();
    assert!(!panel.is_bookmarked(&parent));
}
