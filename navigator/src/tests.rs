//! The file manager itself: panel model, layout and key handling.

use std::fs;
use std::path::{Path, PathBuf};

use navkit::events::{MouseAction, MouseButton};
use navkit::style::DEFAULT_STYLE;
use navkit::testing::{FakeTerminal, key, run_app};
use navkit::{Application, Frame, KeyEvent, MouseEvent, ScreenBuffer, Tree, Widget};
use tempfile::TempDir;

use super::{DirEntry, Manager, Navigator, Panel};

/// A small directory tree to list, and its resolved path.
fn fixture() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("alpha")).unwrap();
    fs::create_dir(root.join("beta")).unwrap();
    fs::write(root.join("one.txt"), "x".repeat(10)).unwrap();
    fs::write(root.join("two.txt"), "y".repeat(2048)).unwrap();
    fs::write(root.join("alpha").join("nested.txt"), "z").unwrap();
    (directory, root)
}

/// A directory of `count` empty files.
fn many_files(count: usize) -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for index in 0..count {
        fs::write(root.join(format!("file{index:02}")), "").unwrap();
    }
    (directory, root)
}

fn sized(width: i32, height: i32) -> Frame {
    Frame {
        width,
        height,
        ..Frame::default()
    }
}

/// A panel on `path` and the 40x20 frame it is laid out in.
fn panel(path: &Path) -> (Panel, Frame) {
    (Panel::new(path.to_path_buf()), sized(40, 20))
}

fn names(panel: &Panel) -> Vec<&str> {
    panel
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect()
}

fn selected(panel: &Panel) -> &str {
    &panel.selected().expect("an entry under the cursor").name
}

fn row(buffer: &ScreenBuffer, y: i32) -> String {
    (0..buffer.width)
        .map(|x| buffer.get(x, y).text.to_string())
        .collect()
}

/// A Navigator on an 80x24 fake terminal, both panels showing `path`.
fn navigator(path: &Path) -> Application<Navigator> {
    Navigator::application(path.to_path_buf(), path.to_path_buf())
        .with_terminal(FakeTerminal::new(80, 24))
}

fn manager(app: &Application<Navigator>) -> Manager {
    app.hooks.manager(&app.context.tree)
}

fn left(app: &Application<Navigator>) -> &Panel {
    app.context.tree.get::<Panel>(manager(app).left).unwrap().0
}

fn right(app: &Application<Navigator>) -> &Panel {
    app.context.tree.get::<Panel>(manager(app).right).unwrap().0
}

fn press(x: i32, y: i32, button: MouseButton) -> MouseEvent {
    MouseEvent {
        x,
        y,
        button,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

#[test]
fn listing_puts_parent_first_then_directories() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    assert_eq!(names(&panel), ["..", "alpha", "beta", "one.txt", "two.txt"]);
}

#[test]
fn root_has_no_parent_entry() {
    // There is nothing above "/", so it must not offer a ".." entry.
    let (panel, _) = panel(Path::new("/"));
    assert!(!names(&panel).contains(&".."));
}

#[test]
fn unreadable_directory_reports_an_error() {
    let (_directory, root) = fixture();
    let (missing, _) = panel(&root.join("nope"));
    assert!(missing.error.is_some());
    // ".." survives, so the user can still climb back out of a dead end.
    assert_eq!(names(&missing), [".."]);
}

#[test]
fn the_error_is_painted_instead_of_a_listing() {
    let (_directory, root) = fixture();
    let (missing, frame) = panel(&root.join("nope"));
    let mut buffer = ScreenBuffer::new(40, 20, DEFAULT_STYLE);
    missing.render(&frame, &mut buffer);
    let error: String = missing.error.as_ref().unwrap().chars().take(20).collect();
    assert!(row(&buffer, 2).contains(&error), "{:?}", row(&buffer, 2));
}

#[test]
fn size_column() {
    let cases = [
        ("..", true, 0, " UP--DIR"),
        ("alpha", true, 0, "     DIR"),
        ("small", false, 10, "      10"),
        ("big", false, 2048, "      2K"),
        ("huge", false, 5 * 1024 * 1024, "      5M"),
    ];
    for (name, is_dir, size, expected) in cases {
        let entry = DirEntry {
            name: name.to_string(),
            is_dir,
            size,
        };
        assert_eq!(entry.display_size(), expected, "{name}");
    }
}

#[test]
fn size_column_rounds_like_python() {
    // f"{1.5:>7.0f}" rounds half to even, and so does Rust's {:.0}.
    let entry = |size| DirEntry {
        name: "f".to_string(),
        is_dir: false,
        size,
    };
    assert_eq!(entry(1536).display_size(), "      2K");
    assert_eq!(entry(2560).display_size(), "      2K");
    assert_eq!(entry(1023).display_size(), "    1023");
}

#[test]
fn cursor_movement_is_clamped() {
    let (_directory, root) = fixture();
    let (mut panel, frame) = panel(&root);
    assert_eq!(panel.cursor, 0);
    panel.move_cursor(&frame, -5);
    assert_eq!(panel.cursor, 0);
    panel.move_cursor(&frame, 2);
    assert_eq!(selected(&panel), "beta");
    panel.move_cursor(&frame, 999);
    assert_eq!(panel.cursor, panel.entries.len() as i32 - 1);
}

#[test]
fn cursor_scrolls_the_view() {
    let (_directory, root) = many_files(50);
    let mut panel = Panel::new(root);
    let frame = sized(40, 10);
    let count = panel.entries.len() as i32;
    assert_eq!(panel.scroll, 0);
    panel.move_cursor(&frame, count);
    assert!(panel.scroll > 0);
    assert!(panel.scroll <= panel.cursor && panel.cursor < panel.scroll + Panel::rows(&frame));
    panel.move_cursor(&frame, -count);
    assert_eq!(panel.scroll, 0);
}

#[test]
fn entering_a_directory() {
    let (_directory, root) = fixture();
    let (mut panel, frame) = panel(&root);
    panel.move_cursor(&frame, 1); // "alpha"
    panel.enter(&frame);
    assert_eq!(panel.path, root.join("alpha"));
    assert_eq!(names(&panel), ["..", "nested.txt"]);
}

#[test]
fn leaving_a_directory_restores_the_cursor() {
    let (_directory, root) = fixture();
    let (mut panel, frame) = panel(&root);
    panel.move_cursor(&frame, 1);
    panel.enter(&frame); // into alpha
    panel.enter(&frame); // ".." back out
    assert_eq!(panel.path, root);
    assert_eq!(selected(&panel), "alpha");
}

#[test]
fn entering_a_file_does_nothing() {
    let (_directory, root) = fixture();
    let (mut panel, frame) = panel(&root);
    panel.move_cursor(&frame, 3); // "one.txt"
    panel.enter(&frame);
    assert_eq!(panel.path, root);
}

#[test]
fn reload_picks_up_new_files() {
    let (_directory, root) = fixture();
    let (mut panel, _) = panel(&root);
    fs::create_dir(root.join("gamma")).unwrap();
    panel.reload();
    assert!(names(&panel).contains(&"gamma"));
}

/// A desktop on the current directory, laid out to `width` x 24.
fn laid_out_manager(width: i32) -> (Tree, Manager) {
    let mut tree = Tree::new();
    let id = Manager::build(&mut tree, PathBuf::from("."), PathBuf::from("."));
    tree.layout(id, width, 24);
    let manager = *tree.get::<Manager>(id).unwrap().0;
    (tree, manager)
}

#[test]
fn manager_layout_splits_the_screen() {
    let (tree, manager) = laid_out_manager(80);
    let (left, right) = (tree.frame(manager.left), tree.frame(manager.right));
    assert_eq!((left.x, left.width), (0, 40));
    assert_eq!((right.x, right.width), (40, 40));
    assert_eq!(tree.frame(manager.menu).y, 0);
    assert_eq!(tree.frame(manager.keybar).y, 23);
    assert_eq!((left.height, right.height), (22, 22));
}

#[test]
fn manager_layout_survives_an_odd_width() {
    let (tree, manager) = laid_out_manager(81);
    assert_eq!(
        tree.frame(manager.left).width + tree.frame(manager.right).width,
        81
    );
}

#[test]
fn the_left_panel_starts_active() {
    let (mut tree, manager) = laid_out_manager(80);
    assert_eq!(manager.active_panel(&tree), manager.left);
    manager.switch_panel(&mut tree);
    assert_eq!(manager.active_panel(&tree), manager.right);
}

#[test]
fn panel_renders_its_frame_and_contents() {
    let (_directory, root) = fixture();
    let (mut panel, frame) = panel(&root);
    panel.active = true;
    let mut buffer = ScreenBuffer::new(40, 20, DEFAULT_STYLE);
    panel.render(&frame, &mut buffer);
    let (top, first) = (row(&buffer, 0), row(&buffer, 1));
    assert!(top.starts_with('╔')); // the active panel wears a double frame
    let path = panel.path.to_string_lossy();
    let tail: String = path
        .chars()
        .skip(path.chars().count().saturating_sub(10))
        .collect();
    assert!(top.contains(&tail) || top.contains("..."));
    assert!(first.contains(".."));
}

#[test]
fn inactive_panel_uses_a_single_frame() {
    let (_directory, root) = fixture();
    let (panel, frame) = panel(&root);
    let mut buffer = ScreenBuffer::new(40, 20, DEFAULT_STYLE);
    panel.render(&frame, &mut buffer);
    assert!(row(&buffer, 0).starts_with('┌'));
}

#[test]
fn keys_drive_the_active_panel() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![key("down").into(), key("down").into()]).unwrap();
    assert_eq!(selected(left(&app)), "beta");
}

#[test]
fn tab_switches_panels() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![key("tab").into(), key("down").into()]).unwrap();
    assert_eq!(
        manager(&app).active_panel(&app.context.tree),
        manager(&app).right
    );
    assert_eq!(right(&app).cursor, 1);
    assert_eq!(left(&app).cursor, 0);
}

#[test]
fn enter_descends_in_the_active_panel() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![key("down").into(), key("enter").into()]).unwrap();
    assert_eq!(left(&app).path, root.join("alpha"));
}

#[test]
fn quit_keys_stop_the_application() {
    let (_directory, root) = fixture();
    let ctrl_q = KeyEvent {
        ctrl: true,
        ..key("q")
    };
    let alt_x = KeyEvent {
        alt: true,
        char: Some('x'),
        ..key("x")
    };
    for quit in [key("f10"), ctrl_q, alt_x] {
        let mut app = navigator(&root);
        run_app(&mut app, vec![quit.clone().into(), key("down").into()]).unwrap();
        assert!(!app.is_running());
        // The key after the quit was never acted on.
        assert_eq!(left(&app).cursor, 0, "{}", quit.name());
    }
}

#[test]
fn unhandled_keys_are_ignored() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let z = KeyEvent {
        char: Some('z'),
        ..key("z")
    };
    run_app(&mut app, vec![z.into()]).unwrap();
    assert!(!app.is_running()); // exited by the driver, not by the key
    assert_eq!(left(&app).cursor, 0);
}

#[test]
fn clicking_a_row_moves_the_cursor() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![press(5, 3, MouseButton::Left).into()]).unwrap();
    // Screen row 3 is the second listing line of the left panel: "alpha".
    assert_eq!(selected(left(&app)), "alpha");
}

#[test]
fn clicking_the_other_panel_activates_it() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![press(60, 3, MouseButton::Left).into()]).unwrap();
    assert_eq!(
        manager(&app).active_panel(&app.context.tree),
        manager(&app).right
    );
}

#[test]
fn the_wheel_scrolls_the_panel_under_the_pointer() {
    let (_directory, root) = many_files(30);
    let mut app = navigator(&root);
    run_app(&mut app, vec![press(5, 5, MouseButton::WheelDown).into()]).unwrap();
    assert_eq!(left(&app).cursor, 3);
}
