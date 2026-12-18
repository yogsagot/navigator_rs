//! The file manager itself: panel model, layout and key handling.
//!
//! A panel's model reacts to what it is told rather than doing it on the
//! spot, so a test driving it without a running application calls
//! `settle()` between acting and asserting -- that is what the event loop
//! does per batch.

use std::fs;
use std::path::{Path, PathBuf};

use navkit::events::{MouseAction, MouseButton};
use navkit::style::{DEFAULT_STYLE, LIGHT_CYAN, RED};
use navkit::stylesheet::{Source, Value, read};
use navkit::testing::{FakeTerminal, key, run_app, settle};
use navkit::widget::Geometry;
use navkit::{
    Application, Frame, KeyEvent, MouseEvent, ScreenBuffer, Surface, Tree, Widget, WidgetId,
};
use tempfile::TempDir;

use super::{DirEntry, Manager, Navigator, Panel, SCHEME_PATH, scheme};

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

/// A panel on `path` sized `width` x `height`, and its geometry.
///
/// A panel outside the desktop has no scheme to resolve against, so it gets
/// the Navigator one directly -- the same sheet `Manager` installs on itself.
fn sized_panel(path: &Path, width: i32, height: i32) -> (Panel, Geometry) {
    let geometry = Geometry::new(Frame {
        width,
        height,
        ..Frame::default()
    });
    geometry.set_stylesheet(scheme());
    let panel = Panel::new(path.to_path_buf(), geometry);
    // What the tree does on insert, so `Panel` rules match.
    geometry.set_type_names(panel.type_names());
    (panel, geometry)
}

/// A 40x20 panel on `path`.
fn panel(path: &Path) -> (Panel, Geometry) {
    sized_panel(path, 40, 20)
}

fn names(panel: &Panel) -> Vec<String> {
    panel
        .entries
        .with(|entries| entries.iter().map(|entry| entry.name.clone()).collect())
}

fn selected(panel: &Panel) -> String {
    panel
        .selected
        .get()
        .expect("an entry under the cursor")
        .name
}

fn last_index(panel: &Panel) -> i32 {
    panel.entries.with(Vec::len) as i32 - 1
}

fn row(buffer: &ScreenBuffer, y: i32) -> String {
    (0..buffer.width)
        .map(|x| buffer.get(x, y).text.to_string())
        .collect()
}

fn painted(panel: &Panel, geometry: Geometry) -> ScreenBuffer {
    let mut buffer = ScreenBuffer::new(40, 20, DEFAULT_STYLE);
    panel.render(&geometry.frame(), &mut buffer);
    buffer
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
    app.context.tree.get::<Panel>(manager(app).left).unwrap()
}

fn right(app: &Application<Navigator>) -> &Panel {
    app.context.tree.get::<Panel>(manager(app).right).unwrap()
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
    assert!(!names(&panel).contains(&"..".to_string()));
}

#[test]
fn unreadable_directory_reports_an_error() {
    let (_directory, root) = fixture();
    let (missing, _) = panel(&root.join("nope"));
    assert!(missing.error.get().is_some());
    // ".." survives, so the user can still climb back out of a dead end.
    assert_eq!(names(&missing), [".."]);
}

#[test]
fn the_error_is_painted_instead_of_a_listing() {
    let (_directory, root) = fixture();
    let (missing, geometry) = panel(&root.join("nope"));
    let buffer = painted(&missing, geometry);
    let error: String = missing.error.get().unwrap().chars().take(20).collect();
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
    let (panel, _) = panel(&root);
    assert_eq!(panel.cursor.get(), 0);
    panel.move_cursor(-5);
    settle();
    assert_eq!(panel.cursor.get(), 0);
    panel.move_cursor(2);
    settle();
    assert_eq!(selected(&panel), "beta");
    panel.move_cursor(999);
    settle();
    assert_eq!(panel.cursor.get(), last_index(&panel));
}

#[test]
fn the_cursor_is_clamped_however_it_was_moved() {
    // Not through move_cursor: the invariant belongs to the panel, not to
    // the one method that used to enforce it.
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.cursor.set(99);
    settle();
    assert_eq!(panel.cursor.get(), last_index(&panel));
}

#[test]
fn a_rescan_puts_the_cursor_back_at_the_top() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.move_cursor(4);
    settle();
    fs::create_dir(root.join("gamma")).unwrap();
    panel.reload();
    settle();
    assert_eq!(panel.cursor.get(), 0);
}

#[test]
fn cursor_scrolls_the_view() {
    let (_directory, root) = many_files(50);
    let (panel, _) = sized_panel(&root, 40, 10);
    let count = panel.entries.with(Vec::len) as i32;
    assert_eq!(panel.scroll.get(), 0);
    panel.move_cursor(count);
    settle();
    let (scroll, cursor) = (panel.scroll.get(), panel.cursor.get());
    assert!(scroll > 0);
    assert!(scroll <= cursor && cursor < scroll + panel.rows.get());
    panel.move_cursor(-count);
    settle();
    assert_eq!(panel.scroll.get(), 0);
}

#[test]
fn the_scroll_follows_the_cursor_when_the_panel_shrinks() {
    let (_directory, root) = many_files(50);
    let (panel, geometry) = sized_panel(&root, 40, 40);
    panel.move_cursor(30);
    settle();
    assert_eq!(panel.scroll.get(), 0); // everything still fits
    geometry.height.set(10);
    settle();
    // Nothing moved the cursor, but the view has to come and find it.
    let (scroll, cursor) = (panel.scroll.get(), panel.cursor.get());
    assert!(scroll <= cursor && cursor < scroll + panel.rows.get());
}

#[test]
fn entering_a_directory() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.move_cursor(1); // "alpha"
    settle();
    panel.enter();
    settle();
    assert_eq!(panel.path.get(), root.join("alpha"));
    assert_eq!(names(&panel), ["..", "nested.txt"]);
}

#[test]
fn leaving_a_directory_restores_the_cursor() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.move_cursor(1);
    settle();
    panel.enter(); // into alpha
    settle();
    panel.enter(); // ".." back out
    settle();
    assert_eq!(panel.path.get(), root);
    assert_eq!(selected(&panel), "alpha");
}

#[test]
fn entering_a_file_does_nothing() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.move_cursor(3); // "one.txt"
    settle();
    panel.enter();
    settle();
    assert_eq!(panel.path.get(), root);
}

#[test]
fn reload_picks_up_new_files() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    fs::create_dir(root.join("gamma")).unwrap();
    panel.reload();
    settle();
    assert!(names(&panel).contains(&"gamma".to_string()));
}

/// A desktop on the current directory, laid out to `width` x `height`.
fn laid_out_manager(width: i32, height: i32) -> (Tree, Manager, WidgetId) {
    let mut tree = Tree::new();
    let id = Manager::build(&mut tree, PathBuf::from("."), PathBuf::from("."));
    tree.layout(id, width, height);
    let manager = *tree.get::<Manager>(id).unwrap();
    (tree, manager, id)
}

#[test]
fn manager_layout_splits_the_screen() {
    let (tree, manager, _) = laid_out_manager(80, 24);
    let (left, right) = (tree.frame(manager.left), tree.frame(manager.right));
    assert_eq!((left.x, left.width), (0, 40));
    assert_eq!((right.x, right.width), (40, 40));
    assert_eq!(tree.frame(manager.menu).y, 0);
    assert_eq!(tree.frame(manager.keybar).y, 23);
    assert_eq!((left.height, right.height), (22, 22));
}

#[test]
fn manager_layout_survives_an_odd_width() {
    let (tree, manager, _) = laid_out_manager(81, 24);
    assert_eq!(
        tree.frame(manager.left).width + tree.frame(manager.right).width,
        81
    );
}

#[test]
fn the_panels_follow_the_desktop_without_a_layout_method() {
    // Manager declares its children's geometry once and uses the default
    // layout; only the root's size is imperative, and everything else
    // derives.  (Python also checked that Manager defines no layout; in Rust
    // that is visible in its `impl Widget`, which overrides only `render`.)
    let (mut tree, manager, id) = laid_out_manager(80, 24);
    tree.layout(id, 120, 40);
    assert_eq!(
        (tree.frame(manager.left).width, tree.frame(manager.right).x),
        (60, 60)
    );
    assert_eq!(tree.frame(manager.keybar).y, 39);
}

#[test]
fn the_panel_title_and_footer_follow_the_width() {
    let (_directory, root) = fixture();
    let (panel, geometry) = panel(&root);
    let wide = panel.title_text.get();
    geometry.width.set(12);
    let narrow = panel.title_text.get();
    assert_ne!(narrow, wide);
    assert!(narrow.chars().count() <= 12, "{narrow:?}");
    assert!(panel.footer_text.get().chars().count() <= 12);
}

#[test]
fn the_left_panel_starts_active() {
    let (_tree, manager, _) = laid_out_manager(80, 24);
    assert_eq!(manager.active_panel.get(), manager.left);
    manager.switch_panel();
    assert_eq!(manager.active_panel.get(), manager.right);
}

#[test]
fn panel_renders_its_frame_and_contents() {
    let (_directory, root) = fixture();
    let (panel, geometry) = panel(&root);
    panel.active.set(true);
    let buffer = painted(&panel, geometry);
    let (top, first) = (row(&buffer, 0), row(&buffer, 1));
    assert!(top.starts_with('╔')); // the active panel wears a double frame
    let path = panel.path.get().to_string_lossy().into_owned();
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
    let (panel, geometry) = panel(&root);
    assert!(row(&painted(&panel, geometry), 0).starts_with('┌'));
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
    assert_eq!(manager(&app).active_panel.get(), manager(&app).right);
    assert_eq!(right(&app).cursor.get(), 1);
    assert_eq!(left(&app).cursor.get(), 0);
}

#[test]
fn enter_descends_in_the_active_panel() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![key("down").into(), key("enter").into()]).unwrap();
    assert_eq!(left(&app).path.get(), root.join("alpha"));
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
        assert_eq!(left(&app).cursor.get(), 0, "{}", quit.name());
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
    assert_eq!(left(&app).cursor.get(), 0);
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
    assert_eq!(manager(&app).active_panel.get(), manager(&app).right);
}

#[test]
fn the_wheel_scrolls_the_panel_under_the_pointer() {
    let (_directory, root) = many_files(30);
    let mut app = navigator(&root);
    run_app(&mut app, vec![press(5, 5, MouseButton::WheelDown).into()]).unwrap();
    assert_eq!(left(&app).cursor.get(), 3);
}

/// The scheme read from its file, with `theme` loaded after it.
fn with_theme(theme: &str) -> navkit::Stylesheet {
    read(&[
        Path::new(SCHEME_PATH).into(),
        Source::Text {
            name: "theme.nss",
            text: theme,
        },
    ])
    .unwrap()
}

#[test]
fn the_scheme_drives_the_panel_rather_than_decorating_it() {
    // Swapping the sheet must change what the panel paints.  The migration
    // is only real if the render methods read the cascade: a theme that
    // redefines one variable should reach the frame colour without touching
    // a single rule.
    let (_directory, root) = fixture();
    let (panel, geometry) = panel(&root);
    assert_eq!(geometry.style.get().fg, Some(LIGHT_CYAN)); // from $panel-fg
    // A theme is a second sheet loaded after the first, redefining a variable
    // its rules already use -- no rule here is repeated or overridden.
    geometry.set_stylesheet(with_theme("$panel-fg: red;"));
    assert_eq!(geometry.style.get().fg, Some(RED));
    let buffer = painted(&panel, geometry);
    assert_eq!(buffer.get(0, 0).style.fg, Some(RED)); // the frame really is painted in it
}

#[test]
fn the_border_comes_from_the_sheet_not_from_active() {
    // `active` picks the frame only because a rule says so.
    let (_directory, root) = fixture();
    let (panel, geometry) = panel(&root);
    panel.active.set(true);
    assert_eq!(
        geometry.style_property("border"),
        Some(Value::Keyword("double".to_string()))
    );
    geometry.set_stylesheet(with_theme("Panel:active { border: single }"));
    assert_eq!(
        geometry.style_property("border"),
        Some(Value::Keyword("single".to_string()))
    );
    assert!(row(&painted(&panel, geometry), 0).starts_with('┌'));
}
