//! The file manager itself: panel model, layout and key handling.
//!
//! A panel's model reacts to what it is told rather than doing it on the
//! spot, so a test driving it without a running application calls
//! `settle()` between acting and asserting -- that is what the event loop
//! does per batch.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::application::AppContext;
use navkit::capabilities::FULL;
use navkit::events::{CustomEvent, EventType, Modifiers, ModifiersEvent};
use navkit::events::{MouseAction, MouseButton};
use navkit::glyphs::{GLYPHS_ASCII, GLYPHS_NERD, GLYPHS_UNICODE};
use navkit::screen::char_width;
use navkit::style::{BLUE, Color, DEFAULT_STYLE, LIGHT_GRAY, RED};
use navkit::stylesheet::{Source, Value, parse_source};
use navkit::terminal::{SHOW_CURSOR, encode_key};
use navkit::testing::{Action, FakeTerminal, awaited, key, run_app, run_app_settling, settle};
use navkit::widget::{BORDER, Geometry};
use navkit::{
    Application, Event, Frame, Handled, KeyEvent, MouseClickEvent, ScreenBuffer, Surface, Tree,
    Widget, WidgetId, handled,
};
use navml::widgets::dialog::input_line::InputLine;
use navml::widgets::dialog::scroll_bar::ScrollBar;
use navml::widgets::dialog::static_text::StaticText;
use navml::widgets::timer::{Timer, TimerEvent};
use navml::widgets::window::Window;
use tempfile::TempDir;

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use navkit::events::DoubleClickEvent;
use navkit::widget::ClipboardRequest;

use crate::subshell::CompletionsReady;
use crate::widgets::shell::completion_list::CompletionList;

use navkit::commands::Binding;

use super::{Navigator, USAGE, filetypes, icons, parse_arguments, version_banner};

/// Python's `tests/test_ascii_chart.py`.
mod ascii_chart;
/// Python's `tests/test_attr_dialog.py`.
mod attr_dialog;
/// Python's `tests/test_background_reads.py`.
mod background_reads;
/// Python's `tests/test_bookmarks.py`.
mod bookmarks;
/// Python's `tests/test_calculator.py`.
mod calculator;
/// Python's `tests/test_compare_dirs.py`.
mod compare_dirs;
/// Python's `tests/test_copy_dialog.py`.
mod copy_dialog;
/// Python's `tests/test_delete_dialog.py`.
mod delete_dialog;
/// Python's `tests/test_dir_length.py`.
mod dir_length;
/// Python's `tests/test_editor.py`.
mod editor;
/// Python's `tests/test_editor_loading.py`.
mod editor_loading;
mod fast_rename;
/// Python's `tests/test_file_history.py`.
mod file_history;
/// Python's `tests/test_fileattr.py`.
mod fileattr;
/// Python's `tests/test_filecopy.py`.
mod filecopy;
/// Python's `tests/test_fileerase.py`.
mod fileerase;
mod find_file;
/// Python's `tests/test_info_panel.py`.
mod info_panel;
/// Python's `tests/test_linedraw.py`.
mod linedraw;
/// Python's `tests/test_link_dialog.py`.
mod link_dialog;
mod make_list;
/// Python's `tests/test_panel_scan.py`.
mod panel_scan;
/// Python's `tests/test_panel_setup.py`.
mod panel_setup;
/// Python's `tests/test_panel_sort.py`.
mod panel_sort;
/// Python's `tests/test_print_file.py`.
mod print_file;
/// Python's `tests/test_settings.py`.
mod settings;
/// Python's `tests/test_smartpad.py`.
mod smartpad;
/// Python's `tests/test_swap_panels.py`.
mod swap_panels;
/// Python's `tests/test_user_menu.py`.
mod user_menu;
/// Python's `tests/test_viewer.py`.
mod viewer;
use crate::commands::{Help, Quit, ToggleConsole};
use crate::scheme::{THEMES, default_scheme, load_scheme, theme_names};
use crate::widgets::about_dialog::AboutDialog;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::file_ops::mkdir_dialog::MkdirDialog;
use crate::widgets::manager::commands::InvertSelection;
use crate::widgets::manager::manager::ManagerMarkup;
use crate::widgets::manager::manager::manager::Side;
use crate::widgets::manager::panel::DirEntry;
use crate::widgets::manager::panel::panel::hooks as panel_hooks;
use crate::widgets::manager::panel::panel::{Column, MAX_OWNER_WIDTH, MIN_NAME_WIDTH, ShowMode};
use crate::widgets::manager::select_dialog::SelectDialog;
use crate::widgets::shell::clock::Clock;
use crate::widgets::shell::command_line::CommandLine;
use crate::widgets::shell::commands::OpenTreeWindow;
use crate::widgets::shell::console::Console;
use crate::widgets::shell::keybar::KeyBar;
use crate::widgets::shell::main_menu::MainMenu;
use crate::widgets::shell::shell::ShellMarkup;
use crate::widgets::shell::shell::shell::hooks as shell_hooks;
use crate::widgets::tree::change_dir_dialog::ChangeDirDialog;
use crate::widgets::tree::directory_tree::DirectoryTree;
use crate::widgets::tree::directory_tree::directory_tree::{
    count_files, directory_node, files_line, path_of, show_path,
};
use crate::widgets::tree::tree_window::TreeWindow;
use crate::widgets::viewer::file_viewer::ViewMode;
use crate::widgets::viewer::file_window::FileWindow;
use crate::widgets::viewer::quick_viewer::QuickViewer;
use crate::widgets::{Manager, Panel, Shell};
use navml::widgets::Field;
use navml::widgets::desktop::Desktop;
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::control::parse_shortcut;
use navml::widgets::dialog::history::HistoryList;
use navml::widgets::dialog::label::Label;
use navml::widgets::dialog::tree_view::TreeView;
use navml::widgets::menu::commands::OpenMenu;
use navml::widgets::menu::menu_bar::{MenuBar, MenuSession, SHADOW};
use navml::widgets::menu::menu_box::{MenuBox, key_caption};
use navml::widgets::menu::menu_item::MenuCommand;
use navml::widgets::menu::menu_item::MenuItem;
use navml::widgets::menu::sub_menu::{self, Anchor, Place, SubMenu};
use navml::widgets::window_list::WindowList;
use navml::widgets::window_manager::WindowManagerDialog;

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

/// A panel mounted as the root of a tree of its own.
///
/// Python's `conftest.mounted`: a panel's effects live in `mounted()` now,
/// so a detached one never rescans and its listing would be empty.  It
/// derefs to the panel, so a test reads it as one.
struct Mounted {
    tree: Tree,
    id: WidgetId,
}

impl std::ops::Deref for Mounted {
    type Target = Panel;

    fn deref(&self) -> &Panel {
        self.tree.get::<Panel>(self.id).expect("a Panel")
    }
}

impl Mounted {
    /// Give the panel the keyboard, as a click or Tab would.
    fn focus(&self) {
        assert!(self.tree.focus(self.id), "the panel takes the focus");
    }
}

/// A panel on `path` sized `width` x `height`, mounted, and its geometry.
///
/// A panel outside the desktop has no scheme to resolve against, so it gets
/// the Navigator one directly -- the same sheet `Manager` installs on itself.
fn sized_panel(path: &Path, width: i32, height: i32) -> (Mounted, Geometry) {
    let mut tree = Tree::new();
    let id = Panel::on(&mut tree, path.to_path_buf(), Frame::default());
    let geometry = tree.geometry(id);
    geometry.set_stylesheet(default_scheme());
    tree.set_root(Some(id));
    tree.layout(id, width, height);
    settle();
    (Mounted { tree, id }, geometry)
}

/// A 40x20 panel on `path`.
fn panel(path: &Path) -> (Mounted, Geometry) {
    sized_panel(path, 40, 20)
}

fn names(panel: &Panel) -> Vec<String> {
    panel
        .entries()
        .into_iter()
        .map(|entry| entry.name)
        .collect()
}

fn selected(panel: &Panel) -> String {
    panel
        .selected_entry()
        .expect("an entry under the cursor")
        .name
}

fn last_index(panel: &Panel) -> i32 {
    panel.entries().len() as i32 - 1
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
    Navigator::application(path.to_path_buf(), path.to_path_buf(), default_scheme())
        .unwrap()
        .with_terminal(FakeTerminal::new(80, 24))
}

fn manager(app: &Application<Navigator>) -> &Manager {
    app.hooks.manager(&app.context.tree)
}

fn left(app: &Application<Navigator>) -> &Panel {
    app.context.tree.get::<Panel>(manager(app).left).unwrap()
}

fn right(app: &Application<Navigator>) -> &Panel {
    app.context.tree.get::<Panel>(manager(app).right).unwrap()
}

fn press(x: i32, y: i32, button: MouseButton) -> MouseClickEvent {
    MouseClickEvent {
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
    // Row 1, immediately under the top frame, which is where a list's first
    // row goes.  It was row 2 while the panel painted its own listing;
    // `ListViewer` puts the message where the rows it replaces would start.
    assert!(row(&buffer, 1).contains(&error), "{:?}", row(&buffer, 1));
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
            ..DirEntry::default()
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
        ..DirEntry::default()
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

/// DOS Navigator's RereadDir found the current file again by name, so a
/// re-read after a command left the cursor where the user had it.
#[test]
fn a_rescan_keeps_the_cursor_on_its_entry() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.move_cursor(4);
    settle();
    let name = selected(&panel);
    fs::create_dir(root.join("aaa")).unwrap(); // sorts in above it, moving it down a row
    panel.reload();
    settle();
    assert_eq!(selected(&panel), name);
}

#[test]
fn a_rescan_stays_in_place_when_the_entry_went() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    let at = names(&panel)
        .iter()
        .position(|name| name == "one.txt")
        .unwrap();
    panel.cursor.set(at as i32);
    settle();
    let place = panel.cursor.get();
    fs::remove_file(root.join("one.txt")).unwrap();
    panel.reload();
    settle();
    assert_eq!(panel.cursor.get(), place.min(last_index(&panel)));
}

#[test]
fn a_rescan_after_a_change_of_directory_starts_at_the_top() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.move_cursor(2);
    settle();
    panel.reload();
    panel.path.set(root.join("alpha"));
    settle();
    assert_eq!(panel.cursor.get(), 0);
}

#[test]
fn cursor_scrolls_the_view() {
    let (_directory, root) = many_files(50);
    let (panel, _) = sized_panel(&root, 40, 10);
    let count = panel.entries().len() as i32;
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

/// The whole Navigator screen on `left` and `right`, laid out to `width` x
/// `height` and mounted -- Python's `screen()`, as `conftest.mounted` mounts
/// it: the panels' effects, the window's fit and the focus are made by the
/// mount walk.
fn screen_on(left: &Path, right: &Path, width: i32, height: i32) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = Shell::screen(&mut tree, left.to_path_buf(), right.to_path_buf(), None);
    tree.layout(id, width, height);
    tree.set_root(Some(id));
    settle();
    (tree, id)
}

/// [`screen_on`] the current directory.
fn screen(width: i32, height: i32) -> (Tree, WidgetId) {
    screen_on(Path::new("."), Path::new("."), width, height)
}

fn shell_of(tree: &Tree, id: WidgetId) -> &Shell {
    tree.get::<Shell>(id).unwrap()
}

fn manager_of(tree: &Tree, id: WidgetId) -> &Manager {
    tree.get::<Manager>(shell_of(tree, id).manager).unwrap()
}

#[test]
fn manager_layout_splits_the_screen() {
    let (tree, id) = screen(80, 24);
    let (shell, manager) = (shell_of(&tree, id), manager_of(&tree, id));
    let (left, right) = (tree.frame(manager.left), tree.frame(manager.right));
    assert_eq!((left.x, left.width), (0, 40));
    assert_eq!((right.x, right.width), (40, 40));
    assert_eq!(tree.frame(shell.menu).y, 0);
    assert_eq!(tree.frame(shell.keybar).y, 23);
    assert_eq!(tree.frame(shell.command_line).y, 22);
    assert_eq!((left.height, right.height), (21, 21));
}

#[test]
fn manager_layout_survives_an_odd_width() {
    let (tree, id) = screen(81, 24);
    let manager = manager_of(&tree, id);
    assert_eq!(
        tree.frame(manager.left).width + tree.frame(manager.right).width,
        81
    );
}

#[test]
fn the_panels_follow_the_desktop_without_a_layout_method() {
    // The screen declares its children's geometry once; only the root's size
    // is imperative, and everything else derives -- the zoomed file manager
    // included, which re-fits itself when its desktop's size moves.
    let (mut tree, id) = screen(80, 24);
    tree.layout(id, 120, 40);
    settle();
    let (shell, manager) = (shell_of(&tree, id), manager_of(&tree, id));
    assert_eq!(
        (tree.frame(manager.left).width, tree.frame(manager.right).x),
        (60, 60)
    );
    assert_eq!(tree.frame(manager.left).height, 37);
    assert_eq!(tree.frame(shell.keybar).y, 39);
    let line = tree.frame(shell.command_line);
    assert_eq!((line.y, line.width), (38, 120));
}

// -- the screen is markup ----------------------------------------------------

/// `Manager` and `Shell` are both markup, and say so.
#[test]
fn the_desktop_is_built_from_its_document() {
    use navml::component::{Component, TYPE_NAME};
    assert_eq!(<ManagerMarkup as Component>::SOURCE, "manager.nml");
    assert_eq!(<ShellMarkup as Component>::SOURCE, "shell.nml");
    assert_eq!(ManagerMarkup::TYPE_NAMES, ["Manager", "Window", TYPE_NAME]);
    // A layout, so a sheet's `DockLayout { }` or `Layout { }` matches it.
    assert_eq!(
        ShellMarkup::TYPE_NAMES,
        ["Shell", "DockLayout", "Layout", TYPE_NAME]
    );
}

#[test]
fn the_geometry_in_the_document_is_what_places_the_children() {
    let (tree, id) = screen(100, 30);
    let shell = shell_of(&tree, id);
    let manager = shell.manager;
    let on = manager_of(&tree, id);
    let (left, right) = (tree.geometry(on.left), tree.geometry(on.right));
    // The row is bound to the window; the panels in it are arranged by it,
    // so their own geometry is the layout's to write and carries no binding.
    assert!(tree.geometry(on.panels).width.is_bound());
    assert!(!left.width.is_bound());
    assert!(tree.geometry(shell.desktop).visible.is_bound());
    assert!(!tree.geometry(manager).width.is_bound());
    assert_eq!((left.width.get(), right.x.get()), (50, 50));
    let console = tree.geometry(shell.console);
    assert_eq!((console.y.get(), console.height.get()), (1, 27));
    let (keybar, desktop) = (tree.geometry(shell.keybar), tree.geometry(shell.desktop));
    assert_eq!((keybar.y.get(), desktop.height.get()), (29, 27));
    assert_eq!(tree.geometry(shell.command_line).y.get(), 28);
}

#[test]
fn the_file_manager_opens_zoomed_on_the_desktop() {
    use navml::widgets::desktop::Desktop;
    use navml::widgets::window::Window;
    let (tree, id) = screen(80, 24);
    let shell = shell_of(&tree, id);
    let manager = shell.manager;
    assert_eq!(tree.parent(manager), Some(shell.desktop));
    let desktop = tree.get::<Desktop>(shell.desktop).unwrap();
    assert_eq!(desktop.active_window.get(), Some(manager));
    assert!(tree.find::<Window>(manager).unwrap().zoomed.get());
    let frame = tree.frame(manager);
    assert_eq!(
        (frame.x, frame.y, frame.width, frame.height),
        (0, 0, 80, 21)
    );
}

/// The one rule converting this screen turned up.
///
/// A markup property line compiles to a binding, and `Panel::enter` assigns
/// `path` on every descent -- so binding `path` would have the binding and the
/// panel fighting over it.  A property a widget *navigates* takes a starting
/// value from its parent and cannot be bound to one, which is why the
/// document declares nothing about these three.
#[test]
fn a_panel_s_path_is_seeded_rather_than_bound() {
    let (_directory, root) = fixture();
    let (tree, id) = screen_on(&root, &root, 80, 24);
    let manager = manager_of(&tree, id);
    let left = tree.get::<Panel>(manager.left).unwrap();
    assert!(!left.path.is_bound());
    settle();
    assert_eq!(left.path.get(), root);
    let console = shell_of(&tree, id).console;
    assert_eq!(tree.get::<Console>(console).unwrap().cwd, root);
    let alpha = names(left).iter().position(|name| name == "alpha").unwrap();
    left.cursor.set(alpha as i32);
    left.enter();
    settle();
    assert_eq!(left.path.get(), root.join("alpha"));
}

/// `load_scheme` registers the properties the sheet names.
///
/// A sheet is checked against the properties widgets declare, so
/// `navigator.nss`'s `icons: auto` is an unknown property until `Panel::ICONS`
/// is registered.  While every screen lived in one module that was a rule
/// about where to put the parse; now the registration is inside `load_scheme`
/// so that no caller has to know.  The registry is process-wide and every
/// other test has filled it, so this runs the one below in a process of its
/// own, as Python's test runs a fresh interpreter.
#[test]
fn a_scheme_parses_without_the_caller_registering_anything_first() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::a_scheme_parses_in_a_fresh_process"])
        .args(["--ignored", "--test-threads=1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("1 passed"), "{stdout}");
}

/// Only meaningful alone in its process; see the test above.
#[test]
#[ignore = "run in a fresh process by a_scheme_parses_without_the_caller_registering_anything_first"]
fn a_scheme_parses_in_a_fresh_process() {
    assert!(!default_scheme().rules.is_empty());
}

/// The half of the part check a stylesheet parse cannot do for itself.
///
/// A `::part` selector matches by type *name*, so the parser has no widget to
/// ask and `Panel::rwo` would be accepted and silently match nothing.  Here
/// the widgets are in hand, so the question can be asked -- and asking it of
/// the shipped sheet is what turns a typo into a failure.
#[test]
fn every_part_the_sheet_names_is_one_a_widget_paints() {
    let mut tree = Tree::new();
    let id = Shell::screen(&mut tree, PathBuf::from("."), PathBuf::from("."), None);
    let (shell, manager) = (shell_of(&tree, id), manager_of(&tree, id));
    let quick = tree
        .get::<QuickViewer>(manager.quick)
        .expect("a QuickViewer")
        .viewer;
    let (menu, manager_id, left, console, keybar, quick_view) = (
        shell.menu,
        shell.manager,
        manager.left,
        shell.console,
        shell.keybar,
        manager.quick,
    );
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("f");
    std::fs::write(&file, "text").unwrap();
    let window = FileWindow::insert_for(&mut tree, Frame::default(), &file, Some(ViewMode::Text))
        .expect("a viewer");
    let edit_window =
        EditWindow::insert_for(&mut tree, Frame::default(), &file, false).expect("an editor");
    let editor = tree.get::<EditWindow>(edit_window).unwrap().editor;
    let painted: Vec<(Vec<&str>, Vec<&str>)> = [
        id,
        menu,
        manager_id,
        left,
        console,
        keybar,
        quick_view,
        quick,
        window,
        edit_window,
        editor,
    ]
    .into_iter()
    .map(|widget| {
        let geometry = tree.geometry(widget);
        (geometry.type_names(), geometry.parts())
    })
    .collect();
    let mut checked = 0;
    for rule in &default_scheme().rules {
        // Only the subject may carry a part; the grammar allows it nowhere else.
        let compound = &rule.selector.subject;
        let (Some(part), Some(type_name)) = (&compound.part, &compound.type_name) else {
            continue;
        };
        let Some((_, parts)) = painted
            .iter()
            .find(|(names, _)| names.first() == Some(&type_name.as_str()))
        else {
            continue; // a type this crate does not define
        };
        assert!(
            parts.contains(&part.as_str()),
            "{type_name}::{part} names a part {type_name} does not paint"
        );
        checked += 1;
    }
    assert!(
        checked > 0,
        "the sheet names no parts at all -- has the selector moved?"
    );
}

#[test]
fn the_panel_title_and_footer_follow_the_width() {
    let (_directory, root) = fixture();
    let (panel, geometry) = panel(&root);
    let wide = panel.title_text();
    geometry.width.set(12);
    let narrow = panel.title_text();
    assert_ne!(narrow, wide);
    assert!(narrow.chars().count() <= 12, "{narrow:?}");
    assert!(panel.footer_text().chars().count() <= 12);
}

#[test]
fn the_left_panel_starts_active() {
    let (tree, id) = screen(80, 24);
    // And "active" is now "holds the keyboard", not a flag of its own.
    // Opening the window on the desktop is what puts it there, and it has to:
    // the panel keys reach a panel along the focus path, and `Panel:focused`
    // is what paints the cursor row.
    let manager = manager_of(&tree, id);
    assert_eq!(tree.focused(), Some(manager.left));
    assert_eq!(manager.active_panel.get(), manager.left);
    manager.switch_panel(&tree);
    assert_eq!(tree.focused(), Some(manager.right));
    assert_eq!(manager.active_panel.get(), manager.right);
}

#[test]
fn panel_renders_its_frame_and_contents() {
    let (_directory, root) = fixture();
    let (panel, geometry) = panel(&root);
    panel.focus();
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

// -- hiding a side (Ctrl+F1, Ctrl+F2, Ctrl+P) ----------------------------------

fn ctrl_key(name: &str) -> Action {
    KeyEvent {
        ctrl: true,
        ..key(name)
    }
    .into()
}

/// The manager's window rectangle and whether it is zoomed.
fn window_of(app: &Application<Navigator>) -> ((i32, i32, i32, i32), bool) {
    let window = &manager(app).markup.base;
    let geometry = window.geometry;
    (
        (
            geometry.x.get(),
            geometry.y.get(),
            geometry.width.get(),
            geometry.height.get(),
        ),
        window.zoomed.get(),
    )
}

/// The manager of the tree `context` runs.
fn the_manager(tree: &Tree) -> &Manager {
    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
    tree.get::<Manager>(shell.manager).unwrap()
}

fn focused_is(app: &Application<Navigator>, id: WidgetId) -> bool {
    app.context.tree.focused() == Some(id)
}

#[test]
fn ctrl_f1_hides_the_left_side_and_shrinks_the_window_to_the_right() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let before = Arc::new(Mutex::new(None));
    let remember = before.clone();
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                let manager = the_manager(&context.tree);
                let window = manager.markup.base.geometry;
                let right = context.tree.geometry(manager.right);
                *remember.lock().unwrap() =
                    Some((window.x.get(), right.x.get(), right.width.get()));
            }),
            ctrl_key("f1"),
        ],
    )
    .unwrap();
    let (window_x, right_x, right_width) = before.lock().unwrap().unwrap();
    let manager = manager(&app);
    let tree = &app.context.tree;
    assert!(!tree.geometry(manager.left).visible.get());
    assert_eq!(manager.hidden_side.get(), Some(Side::Left));
    // The window takes the right side's rectangle; the console shows where
    // the left side stood.
    let ((x, _, width, _), zoomed) = window_of(&app);
    assert!(!zoomed);
    assert_eq!((x, width), (window_x + right_x, right_width));
    let right = tree.geometry(manager.right);
    assert_eq!((right.x.get(), right.width.get()), (0, right_width));
    assert!(focused_is(&app, manager.right));
    assert_eq!(manager.active_panel.get(), manager.right);
}

#[test]
fn ctrl_f1_again_gives_the_window_back_as_it_was() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let before = Arc::new(Mutex::new(None));
    let remember = before.clone();
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                let manager = the_manager(&context.tree);
                let window = manager.markup.base.geometry;
                let left = context.tree.geometry(manager.left);
                *remember.lock().unwrap() =
                    Some((window.x.get(), window.width.get(), left.width.get()));
            }),
            ctrl_key("f1"),
            ctrl_key("f1"),
        ],
    )
    .unwrap();
    let manager = manager(&app);
    let tree = &app.context.tree;
    assert!(
        tree.geometry(manager.left).visible.get() && tree.geometry(manager.right).visible.get()
    );
    assert_eq!(manager.hidden_side.get(), None);
    let ((x, _, width, _), zoomed) = window_of(&app);
    assert!(zoomed);
    let left_width = tree.geometry(manager.left).width.get();
    assert_eq!(Some((x, width, left_width)), *before.lock().unwrap());
}

#[test]
fn ctrl_f2_hides_the_right_side_and_keeps_the_left_in_place() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let before = Arc::new(Mutex::new(0));
    let remember = before.clone();
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                let manager = the_manager(&context.tree);
                *remember.lock().unwrap() = context.tree.geometry(manager.left).width.get();
            }),
            ctrl_key("f2"),
        ],
    )
    .unwrap();
    let manager = manager(&app);
    assert!(!app.context.tree.geometry(manager.right).visible.get());
    let ((x, _, width, _), _) = window_of(&app);
    assert_eq!((x, width), (0, *before.lock().unwrap()));
    assert!(focused_is(&app, manager.left));
}

#[test]
fn a_moved_window_grows_back_by_the_share_it_lost() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            Action::call(|context| the_manager(&context.tree).markup.base.locate(10, 2, 60, 12)),
            ctrl_key("f2"),
            Action::call(|context| the_manager(&context.tree).markup.base.move_to(5, 2)),
            ctrl_key("f2"),
        ],
    )
    .unwrap();
    assert_eq!(manager(&app).hidden_side.get(), None);
    let ((x, _, width, _), _) = window_of(&app);
    assert_eq!((x, width), (5, 60));
}

/// Beyond Python's: the left side grows back leftwards, its right edge
/// staying where the move put it.
#[test]
fn a_moved_window_grows_back_leftwards_for_the_left_side() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            Action::call(|context| the_manager(&context.tree).markup.base.locate(10, 2, 60, 12)),
            ctrl_key("f1"),
            Action::call(|context| the_manager(&context.tree).markup.base.move_to(45, 2)),
            ctrl_key("f1"),
        ],
    )
    .unwrap();
    assert_eq!(manager(&app).hidden_side.get(), None);
    let ((x, _, width, _), _) = window_of(&app);
    // 30 columns at 45 grow by 30 to the left: 15..75.
    assert_eq!((x, width), (15, 60));
}

/// Beyond Python's: from a viewer, Ctrl+F1 is not the console's, so the file
/// manager does not come forward.
#[test]
fn ctrl_f1_from_a_viewer_leaves_the_viewer_in_front() {
    let (_directory, root) = fixture();
    fs::write(root.join("note.txt"), "hello\n").unwrap();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            key("end").into(),
            key("f3").into(),
            Action::call(|_| {}),
            ctrl_key("f1"),
        ],
    )
    .unwrap();
    let tree = &app.context.tree;
    let shell = shell(&app);
    let active = tree
        .get::<Desktop>(shell.desktop)
        .unwrap()
        .active_window
        .get();
    assert!(active.is_some_and(|window| tree.get::<FileWindow>(window).is_some()));
    assert_eq!(manager(&app).hidden_side.get(), None);
}

#[test]
fn tab_has_nowhere_to_go_while_a_side_is_hidden() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let enabled = Arc::new(Mutex::new(None));
    let seen = enabled.clone();
    run_app(
        &mut app,
        vec![
            ctrl_key("f1"),
            key("tab").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                *seen.lock().unwrap() = Some(tree.command_enabled_from(
                    &crate::widgets::manager::commands::SwitchPanel,
                    tree.focused(),
                ));
            }),
        ],
    )
    .unwrap();
    assert!(focused_is(&app, manager(&app).right));
    // Refused, not merely going nowhere: the key bar greys it.
    assert_eq!(*enabled.lock().unwrap(), Some(false));
}

#[test]
fn hiding_the_only_side_left_shows_the_console() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, vec![ctrl_key("f1"), ctrl_key("f2")]).unwrap();
    assert!(shell(&app).console_visible.get());
    assert_eq!(manager(&app).hidden_side.get(), Some(Side::Left));
}

#[test]
fn the_key_from_the_console_brings_that_side_back_alone() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, vec![ctrl_key("o"), ctrl_key("f1")]).unwrap();
    let manager = manager(&app);
    let tree = &app.context.tree;
    assert!(!shell(&app).console_visible.get());
    assert!(tree.geometry(manager.left).visible.get());
    assert!(!tree.geometry(manager.right).visible.get());
    assert_eq!(manager.hidden_side.get(), Some(Side::Right));
    assert!(focused_is(&app, manager.left));
}

#[test]
fn ctrl_t_brings_a_hidden_side_back_first() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![ctrl_key("f2"), ctrl_key("t")]).unwrap();
    let manager = manager(&app);
    let tree = &app.context.tree;
    assert_eq!(manager.hidden_side.get(), None);
    assert!(tree.geometry(manager.directory_tree).visible.get());
    assert!(!tree.geometry(manager.right).visible.get());
    assert!(window_of(&app).1);
}

#[test]
fn ctrl_p_hides_the_side_without_the_keyboard_and_shows_it_again() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let states = Arc::new(Mutex::new(Vec::new()));
    let look = states.clone();
    run_app(
        &mut app,
        vec![
            ctrl_key("p"),
            Action::call(move |context| {
                let manager = the_manager(&context.tree);
                look.lock().unwrap().push((
                    manager.hidden_side.get(),
                    context.tree.focused() == Some(manager.left),
                ));
            }),
            ctrl_key("p"),
        ],
    )
    .unwrap();
    assert_eq!(*states.lock().unwrap(), [(Some(Side::Right), true)]);
    assert_eq!(manager(&app).hidden_side.get(), None);
    assert!(window_of(&app).1);
}

#[test]
fn ctrl_p_from_the_right_panel_hides_the_left() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![key("tab").into(), ctrl_key("p")]).unwrap();
    assert_eq!(manager(&app).hidden_side.get(), Some(Side::Left));
    assert!(focused_is(&app, manager(&app).right));
}

#[test]
fn ctrl_p_shows_a_side_ctrl_f1_hid_and_never_the_console() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, vec![ctrl_key("f1"), ctrl_key("p")]).unwrap();
    assert_eq!(manager(&app).hidden_side.get(), None);
    assert!(!shell(&app).console_visible.get());
}

#[test]
fn ctrl_p_hides_the_tree_standing_in_the_passive_place() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![ctrl_key("t"), ctrl_key("p")]).unwrap();
    let manager = manager(&app);
    let tree = &app.context.tree;
    assert_eq!(manager.hidden_side.get(), Some(Side::Right));
    assert!(!tree.geometry(manager.directory_tree).visible.get());
    assert!(tree.geometry(manager.left).visible.get());
}

#[test]
fn the_manager_menu_shows_and_hides_the_sides() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let enabled = Arc::new(Mutex::new(Vec::new()));
    let seen = enabled.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let menu = tree.get::<Shell>(tree.root().unwrap()).unwrap().menu;
            for caption in [
                "Show/hide left panel",
                "Show/hide right panel",
                "Show/hide inactive panel",
            ] {
                let item = menu_entry(tree, menu, &["Manager", caption]);
                let command = tree.get::<MenuItem>(item).unwrap().command.get();
                seen.lock()
                    .unwrap()
                    .push(command.is_some_and(|command| tree.command_enabled(command)));
            }
        })],
    )
    .unwrap();
    assert_eq!(*enabled.lock().unwrap(), [true, true, true]);
}

/// Tab moves the focus and nothing else, and Python's application did not
/// repaint for its own observables -- so the switch appeared only with the
/// next key.  Counted in frames, because the state was right all along.
#[test]
fn tab_repaints_on_its_own() {
    let (_directory, root) = fixture();
    let terminal = FakeTerminal::new(80, 24);
    let mut app = Navigator::application(root.clone(), root.clone(), default_scheme())
        .unwrap()
        .with_terminal(terminal.clone());
    let painted = Arc::new(Mutex::new(Vec::new()));
    let probe = |terminal: FakeTerminal, painted: Arc<Mutex<Vec<usize>>>| {
        Action::call(move |_| painted.lock().unwrap().push(terminal.state().frames.len()))
    };
    run_app(
        &mut app,
        vec![
            probe(terminal.clone(), painted.clone()),
            key("tab").into(),
            probe(terminal.clone(), painted.clone()),
        ],
    )
    .unwrap();
    let painted = painted.lock().unwrap();
    assert_eq!(painted[1], painted[0] + 1);
}

#[test]
fn enter_descends_in_the_active_panel() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![key("down").into(), key("enter").into()]).unwrap();
    assert_eq!(left(&app).path.get(), root.join("alpha"));
}

/// DOS Navigator's F10 is `cmMenu`, not Quit: it highlights the first entry
/// on the bar, and the keys after it are the menu's.
#[test]
fn f10_is_the_menu_and_holds_the_keys_after_it() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            key("f10").into(),
            key("down").into(),
            Action::call(move |context| {
                let root = context.tree.root().unwrap();
                let menu = context.tree.get::<Shell>(root).unwrap().menu;
                let current = context.tree.find::<MenuBar>(menu).unwrap().current.get();
                probe.lock().unwrap().push((current, context.is_running()));
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(0, true)]);
    assert_eq!(left(&app).cursor.get(), 0);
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

// The original entered a directory on a double-click, and until navkit grew
// one the mouse could not enter a directory at all.  Row 3 of the left panel
// is "alpha", which is a directory.

fn double(x: i32, y: i32) -> Vec<Action> {
    vec![
        press(x, y, MouseButton::Left).into(),
        press(x, y, MouseButton::Left).into(),
    ]
}

fn left_name(app: &Application<Navigator>) -> String {
    left(app)
        .path
        .get()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn selected_name(app: &Application<Navigator>) -> String {
    left(app).selected_entry().unwrap().name
}

#[test]
fn double_clicking_a_directory_row_enters_it() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, double(5, 3)).unwrap();
    assert_eq!(left_name(&app), "alpha");
}

/// `..` is an entry like any other, so `enter()` needed nothing added for it
/// -- and the cursor lands on the directory just left, which is what
/// `return_to` is for.
#[test]
fn double_clicking_dotdot_goes_up_and_puts_the_cursor_back() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root.join("alpha"));
    // Screen row 2 is the first listing line, which is always "..".
    run_app(&mut app, double(5, 2)).unwrap();
    assert_eq!(left(&app).path.get(), root);
    assert_eq!(selected_name(&app), "alpha");
}

/// The handler is the panel's, so routing by position picks which one
/// without anything having to ask.  Python also checks the application has
/// no `on_double_click` of its own; `Navigator` simply does not implement
/// `Hooks::on_double_click`, which nothing can check at run time.
#[test]
fn the_panel_under_the_pointer_is_the_one_that_opens() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, double(60, 3)).unwrap();
    let right = app.context.tree.get::<Panel>(manager(&app).right).unwrap();
    assert_eq!(right.path.get(), root.join("alpha"));
    assert_eq!(left(&app).path.get(), root);
}

/// The press is delivered either way -- the double-click is *additional* --
/// which is what lets `on_double_click` be three lines that only enter.
#[test]
fn one_click_only_moves_the_cursor() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![press(5, 3, MouseButton::Left).into()]).unwrap();
    assert_eq!(selected_name(&app), "alpha");
    assert_eq!(left(&app).path.get(), root);
}

#[test]
fn two_clicks_on_different_rows_are_not_a_double_click() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let clicks = vec![
        press(5, 3, MouseButton::Left).into(),
        press(5, 4, MouseButton::Left).into(),
    ];
    run_app(&mut app, clicks).unwrap();
    assert_eq!(left(&app).path.get(), root);
}

/// The window is shrunk rather than the test sleeping 0.4s: `run_app` leaves
/// 20ms between actions, which is twenty times too slow for this one.
#[test]
fn a_slow_pair_is_not_a_double_click() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root).with_double_click(0.001);
    run_app(&mut app, double(5, 3)).unwrap();
    assert_eq!(left(&app).path.get(), root);
}

/// `enter()` does nothing on anything but a directory, so the guard in the
/// handler is about rows that exist rather than about what is on them.
#[test]
fn double_clicking_a_file_row_does_nothing() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, double(5, 5)).unwrap();
    assert_eq!(left(&app).path.get(), root);
    assert_eq!(selected_name(&app), "one.txt");
}

/// A detent arrives as a press and is not one -- two notches in a cell is
/// the normal way to use a wheel.
#[test]
fn the_wheel_never_enters_anything() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let wheel = || press(5, 3, MouseButton::WheelDown).into();
    run_app(&mut app, vec![wheel(), wheel()]).unwrap();
    assert_eq!(left(&app).path.get(), root);
}

#[test]
fn the_wheel_ends_a_run_of_clicks() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let clicks = vec![
        press(5, 3, MouseButton::Left).into(),
        press(5, 3, MouseButton::WheelUp).into(),
        press(5, 3, MouseButton::Left).into(),
    ];
    run_app(&mut app, clicks).unwrap();
    assert_eq!(left(&app).path.get(), root);
}

#[test]
fn the_wheel_scrolls_the_panel_under_the_pointer() {
    let (_directory, root) = many_files(30);
    let mut app = navigator(&root);
    run_app(&mut app, vec![press(5, 5, MouseButton::WheelDown).into()]).unwrap();
    assert_eq!(left(&app).cursor.get(), 3);
}

// -- show modes (Ctrl+Y) -----------------------------------------------------

fn text_at(buffer: &ScreenBuffer, y: i32) -> String {
    (0..buffer.width)
        .map(|x| buffer.get(x, y).text.to_string())
        .collect()
}

/// A directory of `count` empty files named `f00000` on: Python's
/// `many_files(path, count)`, whose names are six characters.
fn six_letter_files(count: usize) -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for index in 0..count {
        fs::write(root.join(format!("f{index:05}")), "").unwrap();
    }
    (directory, root)
}

/// The panel's own paint, children aside: Python's `panel.render(buffer)`.
fn panel_paint(panel: &Mounted, width: i32, height: i32) -> ScreenBuffer {
    let mut buffer = ScreenBuffer::new(width, height, DEFAULT_STYLE);
    panel.render(&panel.tree.frame(panel.id), &mut buffer);
    buffer
}

/// A panel on `path`, sized, in the list mode.
fn list_panel(path: &Path, width: i32, height: i32) -> Mounted {
    let (panel, _) = sized_panel(path, width, height);
    panel.cycle_view_mode();
    panel.cycle_view_mode();
    settle();
    panel
}

#[test]
fn ctrl_y_cycles_the_show_modes() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    let state = |panel: &Mounted| (panel.view_mode.get(), panel.header.get());
    assert_eq!(state(&panel), (ShowMode::Simple, 0));
    panel.cycle_view_mode();
    assert_eq!(state(&panel), (ShowMode::Detailed, 1));
    panel.cycle_view_mode();
    assert_eq!(state(&panel), (ShowMode::List, 1));
    panel.cycle_view_mode();
    assert_eq!(state(&panel), (ShowMode::Simple, 0));
}

/// Seconds since the epoch of a wall-clock time in the user's timezone:
/// Python's `datetime(...).timestamp()`.
fn local_stamp(year: i32, month: i32, day: i32, hour: i32, minute: i32) -> i64 {
    // SAFETY: `mktime` reads and normalises the `tm` it is given, ours.
    unsafe {
        let mut local: libc::tm = std::mem::zeroed();
        local.tm_year = year - 1900;
        local.tm_mon = month - 1;
        local.tm_mday = day;
        local.tm_hour = hour;
        local.tm_min = minute;
        local.tm_isdst = -1;
        libc::mktime(&mut local)
    }
}

#[test]
fn a_dir_entry_carries_permissions_and_a_date() {
    use std::os::unix::fs::PermissionsExt;
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    let file = root.join("one.txt");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    let stamp = local_stamp(2021, 3, 4, 5, 6);
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(stamp as u64);
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_times(fs::FileTimes::new().set_accessed(time).set_modified(time))
        .unwrap();
    panel.reload();
    settle();
    let entry = panel
        .entries()
        .into_iter()
        .find(|entry| entry.name == "one.txt")
        .unwrap();
    assert_eq!(entry.display_attributes(), "rw-r-----");
    assert_eq!(entry.display_date(), "04-03-2021 05:06");
}

/// `stat.filemode`'s letters for the three special bits -- not in Python's
/// tests, which only read a plain file.
#[test]
fn the_attributes_spell_the_special_bits_as_ls_does() {
    let entry = |mode| DirEntry {
        mode,
        ..DirEntry::default()
    };
    assert_eq!(entry(0o4755).display_attributes(), "rwsr-xr-x");
    assert_eq!(entry(0o2644).display_attributes(), "rw-r-Sr--");
    assert_eq!(entry(0o1777).display_attributes(), "rwxrwxrwt");
    assert_eq!(entry(0o1666).display_attributes(), "rw-rw-rwT");
}

#[test]
fn the_detailed_mode_draws_its_columns() {
    // The owner column is as wide as the longest owner, so whoever runs the
    // suite would decide whether it fits (`runner:docker` does not, at 62).
    let _owner = owner("user:group");
    let (_directory, root) = fixture();
    let (panel, _) = sized_panel(&root, 62, 10);
    panel.cycle_view_mode();
    settle();
    let keys: Vec<Column> = panel
        .detail_columns
        .get()
        .iter()
        .map(|column| column.0)
        .collect();
    assert_eq!(
        keys,
        [
            Column::Name,
            Column::Size,
            Column::Attributes,
            Column::Owner,
            Column::Date
        ]
    );
    let buffer = panel_paint(&panel, 62, 10);
    let heading = text_at(&buffer, 1);
    for title in ["Name", "Size", "Attr", "Owner", "Date"] {
        assert!(heading.contains(title), "{heading}");
    }
    let owner = panel
        .entries()
        .into_iter()
        .find(|entry| entry.name == "two.txt")
        .unwrap()
        .display_owner();
    let owner: String = owner.chars().take(5).collect();
    let row = (2..9)
        .map(|y| text_at(&buffer, y))
        .find(|row| row.contains("two.txt"))
        .unwrap();
    let inner: String = {
        let cells: Vec<char> = row.chars().collect();
        cells[1..cells.len() - 1].iter().collect()
    };
    assert!(
        row.contains("2K")
            && row.contains("rw")
            && row.contains(&owner)
            && inner.matches('│').count() == 4,
        "{row}"
    );
    // The name column takes what the others leave.
    let columns = panel.detail_columns.get();
    let owner_width = columns[3].2;
    let (_, x, width) = columns[0];
    assert_eq!((x, width), (1, 60 - (8 + 9 + owner_width + 16 + 4)));
}

#[test]
fn the_owner_column_is_user_colon_group() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    let entry = panel
        .entries()
        .into_iter()
        .find(|entry| entry.name == "one.txt")
        .unwrap();
    // SAFETY: `getuid` and `getgid` cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let expected = format!(
        "{}:{}",
        crate::fileattr::user_name(uid),
        crate::fileattr::group_name(gid)
    );
    assert_eq!(entry.display_owner(), expected);
    // An id with no name is shown as its number; an unread entry as nothing.
    let unknown = DirEntry {
        uid: Some(2_000_000_001),
        gid: Some(2_000_000_002),
        ..DirEntry::default()
    };
    assert_eq!(unknown.display_owner(), "2000000001:2000000002");
    assert_eq!(DirEntry::default().display_owner(), "");
}

#[test]
fn the_owner_column_is_as_wide_as_the_longest_owner() {
    let (_directory, root) = fixture();
    let (panel, _) = sized_panel(&root, 80, 10);
    panel.cycle_view_mode();
    settle();
    let longest = panel
        .entries()
        .iter()
        .map(|entry| entry.display_owner().chars().count() as i32)
        .max()
        .unwrap();
    let width = panel
        .detail_columns
        .get()
        .into_iter()
        .find(|column| column.0 == Column::Owner)
        .unwrap()
        .2;
    assert_eq!(width, 5.max(longest.min(MAX_OWNER_WIDTH)));
}

/// Beyond Python's: a `user:group` past the cap ends in `...` rather than
/// being cut off mid-name, and the column stops at the cap.
#[test]
fn a_long_owner_ends_in_an_ellipsis() {
    let (_directory, root) = fixture();
    let (panel, _) = sized_panel(&root, 80, 10);
    panel.cycle_view_mode();
    let entry = DirEntry {
        name: "far.txt".to_string(),
        uid: Some(2_000_000_001),
        gid: Some(2_000_000_002),
        ..DirEntry::default()
    };
    panel
        .items
        .set(vec![navml::widgets::dialog::list_viewer::Item::new(entry)]);
    settle();
    let columns = panel.detail_columns.get();
    let owner = columns
        .iter()
        .find(|column| column.0 == Column::Owner)
        .unwrap();
    assert_eq!(owner.2, MAX_OWNER_WIDTH);
    let buffer = panel_paint(&panel, 80, 10);
    let row = text_at(&buffer, 2);
    assert!(row.contains("│2000000001:200...│"), "{row}");
}

/// Beyond Python's: the owner goes before the attributes -- at a width where
/// giving up one is enough, it is the owner.
#[test]
fn the_owner_is_given_up_before_the_attributes() {
    let (_directory, root) = fixture();
    let (panel, _) = sized_panel(&root, 50, 10);
    panel.cycle_view_mode();
    settle();
    let keys: Vec<Column> = panel.detail_columns.get().iter().map(|c| c.0).collect();
    assert_eq!(
        keys,
        [Column::Name, Column::Size, Column::Attributes, Column::Date]
    );
}

/// Beyond Python's: a listing with no owner to show still gets a column as
/// wide as its heading.
#[test]
fn the_owner_column_is_never_narrower_than_its_heading() {
    let (_directory, root) = fixture();
    let (panel, _) = sized_panel(&root, 80, 10);
    panel.cycle_view_mode();
    let entry = DirEntry {
        name: "unread".to_string(),
        ..DirEntry::default()
    };
    panel
        .items
        .set(vec![navml::widgets::dialog::list_viewer::Item::new(entry)]);
    settle();
    let columns = panel.detail_columns.get();
    let owner = columns
        .iter()
        .find(|column| column.0 == Column::Owner)
        .unwrap();
    assert_eq!(owner.2, "Owner".len() as i32);
}

/// Beyond Python's: the group is looked up as a group, which a gid whose
/// number is also some user's tells apart.
#[test]
fn the_owner_names_the_group_by_its_own_database() {
    use crate::fileattr::{group_name, user_name};
    let Some(gid) = (0..1000).find(|&gid| user_name(gid) != group_name(gid)) else {
        return;
    };
    let entry = DirEntry {
        uid: Some(gid),
        gid: Some(gid),
        ..DirEntry::default()
    };
    assert_eq!(
        entry.display_owner(),
        format!("{}:{}", user_name(gid), group_name(gid))
    );
}

#[test]
fn a_narrow_detailed_panel_gives_up_owner_and_attributes_first() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.cycle_view_mode();
    settle();
    // 40 wide is half an 80-column screen: name, size and date still fit.
    let columns = panel.detail_columns.get();
    let keys: Vec<Column> = columns.iter().map(|column| column.0).collect();
    assert_eq!(keys, [Column::Name, Column::Size, Column::Date]);
    assert!(columns[0].2 >= MIN_NAME_WIDTH);
}

#[test]
fn the_list_mode_lays_names_out_in_columns() {
    let (_directory, root) = six_letter_files(30);
    let panel = list_panel(&root, 40, 10);
    assert_eq!(panel.rows.get(), 7); // 10, less the frame and the heading
    let columns = panel.list_columns.get();
    // ".." and 30 names, seven to a column; each as wide as its longest name.
    let firsts: Vec<usize> = columns.iter().map(|column| column.0).take(3).collect();
    assert_eq!(firsts, [0, 7, 14]);
    assert_eq!(columns[1].2, panel.gutter() + 6);
    let buffer = panel_paint(&panel, 40, 10);
    assert!(text_at(&buffer, 2).contains("f00006")); // the second column's first row
    assert!(text_at(&buffer, 1).contains("Name"));
}

#[test]
fn the_list_mode_draws_no_divider_after_the_last_column() {
    let (_directory, root) = six_letter_files(10);
    let panel = list_panel(&root, 60, 10);
    let columns = panel.list_columns.get();
    assert_eq!(columns.len(), 2);
    let buffer = panel_paint(&panel, 60, 10);
    let glyph = panel.divider_glyph();
    let between = (columns[0].1 + columns[0].2) as usize;
    let last = columns.last().unwrap();
    let after = last.1 + last.2;
    assert!(after < panel.inset.get() + panel.inner_width.get());
    let top = panel.inset.get();
    for y in top..top + panel.header.get() + panel.rows.get() {
        let row: Vec<String> = (0..60).map(|x| buffer.get(x, y).text.to_string()).collect();
        assert_eq!(row[between], glyph, "row {y}");
        assert_ne!(row[after as usize], glyph, "row {y}");
    }
}

// -- names cut short, and scrolled (Left, Right) ----------------------------

#[test]
fn fit_text_ends_a_name_cut_short_in_an_ellipsis() {
    use crate::widgets::manager::panel::panel::fit_text;
    assert_eq!(fit_text("short", 10), "short");
    assert_eq!(fit_text("exactly10!", 10), "exactly10!");
    assert_eq!(fit_text("a_rather_long_name.txt", 10), "a_rathe...");
    assert_eq!(fit_text("abcdef", 3), "abc"); // no room for the marker and a letter
    // Measured in cells: a wide character that would straddle the cut goes.
    assert_eq!(fit_text("日本語のファイル", 8), "日本...");
}

#[test]
fn skip_cells_drops_the_start_of_a_name() {
    use crate::widgets::manager::panel::panel::skip_cells;
    assert_eq!(skip_cells("abcdef", 0), "abcdef");
    assert_eq!(skip_cells("abcdef", 2), "cdef");
    assert_eq!(skip_cells("日本語", 2), "本語");
    assert_eq!(skip_cells("日本語", 1), " 本語"); // half a wide character is a blank
    assert_eq!(skip_cells("ab", 5), "");
}

#[test]
fn window_text_marks_both_ends_of_a_scrolled_name() {
    use crate::widgets::manager::panel::panel::window_text;
    assert_eq!(window_text("abcdefghijkl", 0, 8), "abcde...");
    assert_eq!(window_text("abcdefghijkl", 2, 8), "...fg...");
    // Scrolled to its end, only the leading marker: cells 4 to 12.
    assert_eq!(window_text("abcdefghijkl", 4, 8), "...hijkl");
    // A short name scrolled out of the window still shows it is there.
    assert_eq!(window_text("ab", 4, 8), "...");
    assert_eq!(window_text("abcdef", 1, 3), "bcd"); // too narrow for a marker
}

const LONG_NAME: &str = "a_file_whose_name_is_much_too_long_for_its_column.txt";

/// A directory holding [`LONG_NAME`] alone.
fn long_name() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join(LONG_NAME), "").unwrap();
    (directory, root)
}

#[test]
fn a_name_too_long_for_its_column_ends_in_an_ellipsis() {
    for modes in 0..3 {
        let (_directory, root) = long_name();
        let (panel, _) = sized_panel(&root, 40, 10);
        for _ in 0..modes {
            panel.cycle_view_mode();
        }
        settle();
        let buffer = panel_paint(&panel, 40, 10);
        let row = (0..10)
            .map(|y| text_at(&buffer, y))
            .find(|row| row.contains("a_file"))
            .unwrap();
        assert!(row.contains("..."), "{modes}: {row}");
        assert!(!row.contains(".txt"), "{modes}: {row}");
    }
}

#[test]
fn left_and_right_scroll_the_names_and_stop_at_the_ends() {
    let (_directory, root) = long_name();
    let mut app = quiet_navigator(&root);
    let rights: Vec<Action> = (0..200).map(|_| key("right").into()).collect();
    run_app(&mut app, rights).unwrap();
    let panel = left(&app);
    assert!(panel.max_name_scroll.get() > 0);
    assert_eq!(panel.name_offset.get(), panel.max_name_scroll.get());
    // Scrolled to the end, the longest name's tail shows after a marker.
    let (width, height) = (panel.geometry.width.get(), panel.geometry.height.get());
    let mut buffer = ScreenBuffer::new(width, height, DEFAULT_STYLE);
    panel.render(&panel.geometry.frame(), &mut buffer);
    let row = (0..height)
        .map(|y| text_at(&buffer, y))
        .find(|row| row.contains("column.txt"))
        .unwrap();
    assert_eq!(row.matches("...").count(), 1, "{row}");
    assert!(row.find("...").unwrap() < row.find("column.txt").unwrap());
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            key("right").into(),
            key("right").into(),
            key("right").into(),
            key("left").into(),
        ],
    )
    .unwrap();
    assert_eq!(left(&app).name_offset.get(), 2);
}

#[test]
fn left_and_right_move_the_caret_while_the_line_has_text() {
    let (_directory, root) = long_name();
    let mut app = quiet_navigator(&root);
    let mut actions = cased("ls");
    actions.push(key("left").into());
    run_app(&mut app, actions).unwrap();
    assert_eq!(left(&app).name_offset.get(), 0);
    assert_eq!(command_line(&app).cursor.get(), 1);
    // Rust only: Left at offset 0 had nothing to scroll anyway; Right has.
    let mut app = quiet_navigator(&root);
    let mut actions = cased("ls");
    actions.extend([key("left").into(), key("right").into()]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(left(&app).name_offset.get(), 0);
    assert_eq!(command_line(&app).cursor.get(), 2);
}

#[test]
fn the_name_scroll_resets_on_a_change_of_mode() {
    let (_directory, root) = long_name();
    let (panel, _) = sized_panel(&root, 40, 10);
    panel.scroll_names(5);
    assert_eq!(panel.name_offset.get(), 5);
    panel.cycle_view_mode();
    assert_eq!(panel.name_offset.get(), 0);
    // Rust only: what is shown is clamped to what the longest name needs.
    panel.name_scroll.set(1000);
    assert_eq!(panel.name_offset.get(), panel.max_name_scroll.get());
    panel.name_scroll.set(0);
    // And on a change of directory (Rust only: Python tests the mode alone).
    panel.cycle_view_mode();
    panel.cycle_view_mode();
    panel.scroll_names(5);
    assert_eq!(panel.name_offset.get(), 5);
    fs::create_dir(root.join("sub")).unwrap();
    panel.path.set(root.join("sub"));
    settle();
    panel.path.set(root.clone());
    settle();
    assert_eq!(panel.name_offset.get(), 0);
}

/// Rust only: the list mode's last column, running past the edge, ends its
/// names there with the marker rather than clipped.
#[test]
fn the_list_mode_marks_a_name_cut_at_the_edge() {
    // Four columns of short names, then a long one sorted after them, whose
    // column starts too near the edge for its width.
    let (_directory, root) = six_letter_files(27);
    fs::write(root.join(format!("z{LONG_NAME}")), "").unwrap();
    let panel = list_panel(&root, 40, 10);
    let columns = panel.list_columns.get();
    let last = columns.last().unwrap();
    assert!(last.1 + last.2 > panel.inset.get() + panel.inner_width.get());
    let buffer = panel_paint(&panel, 40, 10);
    let row = (0..10)
        .map(|y| text_at(&buffer, y))
        .find(|row| row.contains(" f00006"))
        .unwrap();
    // The marker ends the name at the frame, rather than "za_f" clipped.
    assert!(row.ends_with(" za...│"), "{row}");
}

// -- dividers meeting the frame ---------------------------------------------

/// The panel's own paint at its own size.
fn painted_panel(panel: &Panel) -> ScreenBuffer {
    let frame = panel.geometry.frame();
    let mut buffer = ScreenBuffer::new(frame.width, frame.height, DEFAULT_STYLE);
    panel.render(&frame, &mut buffer);
    buffer
}

/// Where the dividers stand: after every column but the last.
fn divider_columns(panel: &Panel) -> Vec<i32> {
    let spans = panel.column_spans();
    spans[..spans.len().saturating_sub(1)]
        .iter()
        .map(|&(_, x, width)| x + width)
        .collect()
}

#[test]
fn a_divider_meets_the_frame_in_a_tee_matching_the_frame() {
    let (_directory, root) = fixture();
    // Wide enough that the path leaves a divider clear.
    let mut app = Navigator::application(root.clone(), root.clone(), default_scheme())
        .unwrap()
        .with_terminal(FakeTerminal::new(200, 24));
    run_app(&mut app, vec![]).unwrap();
    left(&app).cycle_view_mode();
    right(&app).cycle_view_mode();
    settle();
    // The active panel's frame is double, the other's single.
    for (panel, tees) in [(left(&app), ["╤", "╧"]), (right(&app), ["┬", "┴"])] {
        let buffer = painted_panel(panel);
        let columns = divider_columns(panel);
        assert!(!columns.is_empty());
        let bottom = panel.geometry.height.get() - 1;
        let title = panel.title_text();
        for &x in &columns {
            // The top edge carries the path, which may stand on the cell.
            let top = char_at(&buffer, x, 0);
            assert!(top == tees[0] || title.contains(&top), "{top}");
            // And the bottom the footer, likewise.
            let bottom = char_at(&buffer, x, bottom);
            assert!(
                bottom == tees[1] || panel.footer_text().contains(&bottom),
                "{bottom}"
            );
        }
        assert!(columns.iter().any(|&x| char_at(&buffer, x, 0) == tees[0]));
    }
}

/// A departure from DN's *List divider*: the rules are in the frame's own
/// colours, so a rule and the tees joining it read as one line.
#[test]
fn a_divider_is_drawn_in_the_frame_s_colours() {
    let (_directory, root) = fixture();
    let (panel, _) = sized_panel(&root, 60, 10);
    panel.cycle_view_mode();
    settle();
    let buffer = painted_panel(&panel);
    let frame = buffer.get(0, 3).style;
    let bottom = panel.geometry.height.get() - 1;
    for x in divider_columns(&panel) {
        for y in [3, bottom] {
            let style = buffer.get(x, y).style;
            assert_eq!((style.fg, style.bg), (frame.fg, frame.bg), "{x},{y}");
        }
    }
}

#[test]
fn the_list_mode_has_no_tee_after_its_last_column() {
    let (_directory, root) = six_letter_files(10);
    let panel = list_panel(&root, 60, 10);
    let buffer = painted_panel(&panel);
    let columns = panel.list_columns.get();
    let between = columns[0].1 + columns[0].2;
    let last = columns.last().unwrap();
    let after = last.1 + last.2;
    assert_eq!(char_at(&buffer, between, 9), "┴");
    assert_eq!(char_at(&buffer, after, 9), "─");
}

#[test]
fn a_tee_leaves_the_footer_standing_on_its_cell() {
    let name = "a_long_name_crossing_the_divider";
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join(name), "").unwrap();
    let (panel, _) = sized_panel(&root, 40, 10);
    panel.cycle_view_mode();
    settle();
    panel.cursor.set(1);
    settle();
    let buffer = painted_panel(&panel);
    let footer = row_of(&buffer, 9);
    assert!(footer.contains(name), "{footer}");
    assert!(!footer.contains('┴') && !footer.contains('╧'), "{footer}");
}

#[test]
fn an_ascii_terminal_joins_the_divider_with_a_plus() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_ASCII);
    run_app(&mut app, vec![]).unwrap();
    let panel = right(&app);
    panel.cycle_view_mode();
    settle();
    let buffer = painted_panel(panel);
    let x = divider_columns(panel)[0];
    assert_eq!(char_at(&buffer, x, panel.geometry.height.get() - 1), "+");
}

#[test]
fn left_and_right_move_a_column_in_the_list_mode() {
    let (_directory, root) = six_letter_files(30);
    let mut panel = list_panel(&root, 40, 10);
    panel.focus();
    let id = panel.id;
    assert!(awaited(panel.tree.dispatch_key(id, &key("right"))));
    settle();
    assert_eq!(panel.cursor.get(), panel.rows.get());
    assert!(awaited(panel.tree.dispatch_key(id, &key("left"))));
    settle();
    assert_eq!(panel.cursor.get(), 0);
    // Outside the list mode they are declined, and reach the command line.
    panel.cycle_view_mode();
    assert!(!awaited(panel.tree.dispatch_key(id, &key("right"))));
}

#[test]
fn the_list_mode_scrolls_a_whole_column() {
    let (_directory, root) = six_letter_files(100);
    let panel = list_panel(&root, 40, 10);
    panel.cursor.set(80);
    settle();
    let rows = panel.rows.get();
    assert_eq!(panel.scroll.get() % rows, 0);
    let right = panel.inset.get() + panel.inner_width.get();
    assert!(panel.list_columns.get().iter().any(|&(first, x, width)| {
        (first as i32) <= 80 && 80 < first as i32 + rows && x + width <= right
    }));
    panel.cursor.set(3);
    settle();
    assert_eq!(panel.scroll.get(), 0);
}

#[test]
fn a_click_in_the_list_mode_picks_the_column() {
    use navml::widgets::dialog::list_viewer::ListPainter;
    let (_directory, root) = six_letter_files(30);
    let panel = list_panel(&root, 40, 10);
    let (first, x, _) = panel.list_columns.get()[1];
    let top = panel.inset.get() + panel.header.get();
    let index_at = |x, y| ListPainter::index_at(&*panel, &panel.base, x, y);
    assert_eq!(index_at(x, top + 2), Some(first + 2));
    assert_eq!(index_at(x - 1, top), None); // the divider
}

#[test]
fn ctrl_y_changes_only_the_active_panel() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let ctrl_y = KeyEvent {
        ctrl: true,
        ..key("y")
    };
    run_app(&mut app, vec![ctrl_y.into()]).unwrap();
    assert_eq!(left(&app).view_mode.get(), ShowMode::Detailed);
    assert_eq!(right(&app).view_mode.get(), ShowMode::Simple);
}

// -- dot-files (Ctrl+H) ---------------------------------------------------------

#[test]
fn ctrl_h_hides_and_shows_the_dot_files() {
    let (_directory, root) = fixture();
    fs::write(root.join(".hidden"), "h").unwrap();
    fs::create_dir(root.join(".config")).unwrap();
    let (panel, _) = panel(&root);
    let dotted = |panel: &Panel| {
        let listed = names(panel);
        [".hidden", ".config"]
            .iter()
            .all(|name| listed.iter().any(|listed| listed == name))
    };
    assert!(dotted(&panel));
    panel.toggle_hidden();
    settle();
    assert!(!panel.show_hidden.get());
    let listed = names(&panel);
    assert_eq!(listed[0], "..");
    assert!(
        !listed
            .iter()
            .any(|name| name.starts_with('.') && name != ".."),
        "{listed:?}"
    );
    panel.toggle_hidden();
    settle();
    assert!(dotted(&panel));
}

#[test]
fn ctrl_h_keeps_the_cursor_and_drops_hidden_tags() {
    let (_directory, root) = fixture();
    fs::write(root.join(".hidden"), "h").unwrap();
    let (panel, _) = panel(&root);
    let index = |name: &str| names(&panel).iter().position(|n| n == name).unwrap() as i32;
    panel.cursor.set(index(".hidden"));
    settle();
    panel.toggle_mark();
    panel.cursor.set(index("two.txt"));
    settle();
    assert_eq!(marked(&panel), set_of(&[".hidden"]));
    panel.toggle_hidden();
    settle();
    assert_eq!(selected(&panel), "two.txt");
    assert_eq!(marked(&panel), BTreeSet::new());
}

#[test]
fn ctrl_h_changes_only_the_active_panel() {
    let (_directory, root) = fixture();
    fs::write(root.join(".hidden"), "h").unwrap();
    let mut app = navigator(&root);
    run_app(&mut app, vec![ctrl("h").into()]).unwrap();
    assert!(!names(left(&app)).contains(&".hidden".to_string()));
    assert!(names(right(&app)).contains(&".hidden".to_string()));
}

// -- quick search (Ctrl+S) ----------------------------------------------------

/// `text` typed one key at a time, a capital with Shift: Python's `keys`.
fn cased(text: &str) -> Vec<Action> {
    text.chars()
        .map(|char| {
            KeyEvent {
                char: Some(char),
                shift: char.is_uppercase(),
                ..key(&char.to_lowercase().to_string())
            }
            .into()
        })
        .collect()
}

/// Ctrl+S, then `actions`.
fn searching(root: &Path, actions: Vec<Action>) -> Application<Navigator> {
    let mut app = navigator(root);
    let mut all = vec![ctrl("s").into()];
    all.extend(actions);
    run_app(&mut app, all).unwrap();
    app
}

/// Record the left panel's selected name.
fn note_selected(seen: &Arc<Mutex<Vec<String>>>) -> Action {
    let probe = seen.clone();
    Action::call(move |context| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let left = tree.get::<Manager>(shell.manager).unwrap().left;
        let panel = tree.get::<Panel>(left).unwrap();
        probe.lock().unwrap().push(selected(panel));
    })
}

#[test]
fn ctrl_s_jumps_to_the_first_name_the_typing_begins() {
    let (_directory, root) = fixture();
    let app = searching(&root, cased("T"));
    let panel = left(&app);
    assert_eq!(selected(panel), "two.txt");
    assert_eq!(panel.quick_search.get(), Some("T".to_string()));
    // Typed into the search, not onto the command line.
    assert_eq!(command_line(&app).value(), "");
}

#[test]
fn a_character_that_names_nothing_is_refused() {
    let (_directory, root) = fixture();
    let app = searching(&root, cased("bx"));
    let panel = left(&app);
    assert_eq!(panel.quick_search.get(), Some("b".to_string()));
    assert_eq!(selected(panel), "beta");
}

#[test]
fn the_search_takes_wildcards_and_backspace() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = cased("*.t");
    actions.push(note_selected(&seen));
    actions.extend([key("backspace").into(), key("backspace").into()]);
    let probe = seen.clone();
    actions.push(Action::call(move |context| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let left = tree.get::<Manager>(shell.manager).unwrap().left;
        let search = tree.get::<Panel>(left).unwrap().quick_search.get();
        probe.lock().unwrap().push(search.unwrap());
    }));
    actions.extend(cased("?w"));
    let app = searching(&root, actions);
    assert_eq!(*seen.lock().unwrap(), ["one.txt", "*"]);
    assert_eq!(selected(left(&app)), "two.txt");
}

#[test]
fn ctrl_s_again_finds_the_next_match_and_wraps() {
    let (_directory, root) = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = cased("*txt");
    actions.extend([
        note_selected(&seen),
        ctrl("s").into(),
        note_selected(&seen),
        ctrl("s").into(),
        note_selected(&seen),
    ]);
    searching(&root, actions);
    assert_eq!(*seen.lock().unwrap(), ["one.txt", "two.txt", "one.txt"]);
}

#[test]
fn the_search_never_finds_the_parent_entry() {
    let (_directory, root) = fixture();
    let app = searching(&root, cased("."));
    assert_eq!(left(&app).quick_search.get(), Some(String::new()));
    assert_eq!(left(&app).cursor.get(), 0);
}

#[test]
fn enter_ends_the_search_and_stays_without_running_the_line() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions = vec![recording()];
    actions.extend(cased("ls"));
    actions.push(ctrl("s").into());
    actions.extend(cased("be"));
    actions.push(key("enter").into());
    run_app(&mut app, actions).unwrap();
    let panel = left(&app);
    assert_eq!(panel.quick_search.get(), None);
    assert_eq!(selected(panel), "beta");
    assert_eq!(panel.path.get(), root);
    assert_eq!(command_line(&app).value(), "ls");
    assert_eq!(console(&app).ran.borrow().clone().unwrap(), []);
}

#[test]
fn another_key_ends_the_search_and_does_its_job() {
    let (_directory, root) = fixture();
    let mut actions = cased("a");
    actions.push(key("down").into());
    let app = searching(&root, actions);
    let panel = left(&app);
    assert_eq!(panel.quick_search.get(), None);
    assert_eq!(selected(panel), "beta");
}

#[test]
fn tab_ends_the_search_and_switches_panel() {
    let (_directory, root) = fixture();
    let mut actions = cased("o");
    actions.push(key("tab").into());
    let app = searching(&root, actions);
    assert_eq!(left(&app).quick_search.get(), None);
    assert_eq!(manager(&app).active_panel.get(), manager(&app).right);
}

/// Rust only: Python tests none of the three other ways a search ends.
#[test]
fn a_click_a_move_and_losing_the_keyboard_end_the_search() {
    let (_directory, root) = fixture();
    // A press in the panel.
    let mut actions = cased("t");
    actions.push(press(5, 5, MouseButton::Left).into());
    let app = searching(&root, actions);
    assert_eq!(left(&app).quick_search.get(), None);
    // A change of directory.
    let mut actions = cased("a");
    actions.push(left_to(root.join("alpha")));
    let app = searching(&root, actions);
    assert_eq!(left(&app).path.get(), root.join("alpha"));
    assert_eq!(left(&app).quick_search.get(), None);
    // The keyboard going elsewhere.
    let mut actions = cased("o");
    actions.push(Action::call(|context| {
        let tree = &mut context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let right = tree.get::<Manager>(shell.manager).unwrap().right;
        tree.focus(right);
    }));
    let app = searching(&root, actions);
    assert_eq!(left(&app).quick_search.get(), None);
}

#[test]
fn the_search_shows_on_the_footer_with_the_caret_after_it() {
    let (_directory, root) = fixture();
    let app = searching(&root, cased("tw"));
    let panel = left(&app);
    let footer = panel.footer_text();
    assert_eq!(footer, " Search: tw ");
    let x = navml::widgets::dialog::list_viewer::ListViewer::label_x(
        panel.geometry.width.get(),
        &footer,
    );
    assert_eq!(
        Widget::cursor_position(panel),
        Some((
            x + " Search: tw".chars().count() as i32,
            panel.geometry.height.get() - 1
        ))
    );
}

#[test]
fn the_panel_menu_carries_ctrl_h() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            let item = menu_entry(tree, shell.menu, &["Panel", "Show/hide hidden files"]);
            let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
            probe.lock().unwrap().push((
                key_caption(tree, item, Some(left)),
                tree.command_enabled_from(command, Some(left)),
            ));
        })],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [("Ctrl-H".to_string(), true)]);
}

// Beyond Python's: a mutation showed the entry's command uncaught.
#[test]
fn file_edit_new_file_runs_shift_f4() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            let item = menu_entry(tree, shell.menu, &["File", "Edit", "Edit new file..."]);
            let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
            probe.lock().unwrap().push((
                key_caption(tree, item, Some(left)),
                tree.command_enabled_from(command, Some(left)),
            ));
        })],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [("Shift-F4".to_string(), true)]);
}

#[test]
fn the_panel_menu_carries_ctrl_y_and_ctrl_s() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            for caption in ["View mode", "Quick search"] {
                let item = menu_entry(tree, shell.menu, &["Panel", caption]);
                let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
                probe.lock().unwrap().push((
                    key_caption(tree, item, Some(left)),
                    tree.command_enabled_from(command, Some(left)),
                ));
            }
        })],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [("Ctrl-Y".to_string(), true), ("Ctrl-S".to_string(), true)]
    );
}

#[test]
fn panel_view_mode_from_the_menu_cycles_the_active_panel() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let mut actions: Vec<Action> = vec![key("f10").into()];
    actions.extend(typed("pw"));
    run_app(&mut app, actions).unwrap();
    assert_eq!(left(&app).view_mode.get(), ShowMode::Detailed);
    assert_eq!(right(&app).view_mode.get(), ShowMode::Simple);
}

/// Not in Python's tests: the entry gained its command in the same step.
/// Panel > Quick view since the Panel menu became the file manager's.
#[test]
fn panel_quick_view_from_the_menu_opens_it() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let mut actions: Vec<Action> = vec![key("f10").into()];
    actions.extend(typed("pk"));
    run_app(&mut app, actions).unwrap();
    let quick = manager(&app).quick;
    assert!(app.context.tree.geometry(quick).visible.get());
}

/// The bar closes before the command runs, so the panel has the keyboard
/// back when its search starts, and the search survives to take what follows.
#[test]
fn panel_quick_search_from_the_menu_keeps_the_keys_after_it() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    let mut actions: Vec<Action> = vec![key("f10").into()];
    actions.extend(typed("pe"));
    actions.extend(typed("tw"));
    actions.push(Action::call(move |context| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let left = tree.get::<Manager>(shell.manager).unwrap().left;
        probe
            .lock()
            .unwrap()
            .push(tree.get::<Panel>(left).unwrap().quick_search.get());
    }));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some("tw".to_string())]);
}

#[test]
fn the_menu_ticks_ctrl_h_while_the_active_panel_shows_dot_files() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = || {
        let probe = seen.clone();
        Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            let item = menu_entry(tree, shell.menu, &["Panel", "Show/hide hidden files"]);
            let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
            probe
                .lock()
                .unwrap()
                .push(tree.command_checked_from(command, Some(left)));
        })
    };
    run_app(
        &mut app,
        vec![look(), ctrl("h").into(), look(), key("tab").into(), look()],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some(true), Some(false), Some(true)]);
}

/// The default scheme, with `theme` loaded after it.
fn with_theme(theme: &str) -> navkit::Stylesheet {
    load_scheme(
        "default",
        &[Source::Text {
            name: "theme.nss",
            text: theme,
        }],
    )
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
    // $panel-fg, out of themes/default.nss: entry 85 of DEFAULT.PAL is $87,
    // light gray on dark gray, lifted to the viewer's #D8D8D8 by palconv's
    // DEPARTURES.
    assert_eq!(
        geometry.style.get().fg,
        Some(navkit::style::Color::Rgb(0xD8, 0xD8, 0xD8))
    );
    // A theme is a further sheet loaded after the others, redefining a
    // variable the rules already use -- no rule here is repeated or
    // overridden.
    geometry.set_stylesheet(with_theme("$panel-fg: red;"));
    assert_eq!(geometry.style.get().fg, Some(RED));
    let buffer = painted(&panel, geometry);
    assert_eq!(buffer.get(0, 0).style.fg, Some(RED)); // the frame really is painted in it
}

#[test]
fn the_border_comes_from_the_sheet_not_from_focus() {
    // Holding the keyboard picks the frame only because a rule says so.
    let (_directory, root) = fixture();
    let (panel, geometry) = panel(&root);
    panel.focus();
    assert_eq!(
        geometry.property(&BORDER),
        Value::Keyword("double".to_string())
    );
    geometry.set_stylesheet(with_theme("Panel:focused { border: single }"));
    assert_eq!(
        geometry.property(&BORDER),
        Value::Keyword("single".to_string())
    );
    assert!(row(&painted(&panel, geometry), 0).starts_with('┌'));
}

// The themes are generated from DOS Navigator's `.PAL` palettes by
// tools/palconv, and the sheet they complete defines no variable of its own.
// So the two halves have to be checked against each other: renaming a
// variable in navigator.nss without regenerating leaves a theme that no
// longer parses, and the failure would otherwise surface only when someone
// asked for it.

/// A desktop on `path` in `theme`, laid out at 80x24 and painted.
fn themed_desktop(path: &Path, theme: &str) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = Shell::screen(
        &mut tree,
        path.to_path_buf(),
        path.to_path_buf(),
        Some(load_scheme(theme, &[]).unwrap_or_else(|error| panic!("{theme}: {error}"))),
    );
    tree.layout(id, 80, 24);
    // Not mounted, so the window has not fitted itself to the desktop.
    let manager = shell_of(&tree, id).manager;
    tree.layout(manager, 80, 22);
    let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
    tree.render_tree(id, &mut buffer);
    (tree, id)
}

#[test]
fn every_theme_completes_the_scheme() {
    // Each theme must define every variable the rules read, and paint.
    let (_directory, root) = fixture();
    assert!(theme_names().contains(&"default"));
    for theme in theme_names() {
        let (tree, id) = themed_desktop(&root, theme);
        let style = tree.frame(manager_of(&tree, id).left).style;
        assert!(style.fg.is_some() && style.bg.is_some(), "{theme}");
    }
}

/// Every theme's own variables, read from its file alone.
fn theme_variables() -> Vec<(&'static str, BTreeSet<String>)> {
    THEMES
        .iter()
        .map(|(theme, text)| {
            let sheet = parse_source(text, theme, 0).unwrap_or_else(|error| panic!("{error}"));
            (*theme, sheet.variables.keys().cloned().collect())
        })
        .collect()
}

#[test]
fn the_themes_all_carry_the_same_palette() {
    // Every theme must define the same variables, being the same 144
    // entries.  They are generated together from DOS Navigator's Colors
    // dialog, so a theme with a different set is one that was regenerated
    // against a different table -- or not regenerated at all.  Compared
    // against each other rather than against a count, so adding an entry to
    // the tool needs no edit here.
    let themes = theme_variables();
    // The palettes that reprogram the VGA registers carry sixteen more names.
    let core = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names
            .iter()
            .filter(|name| !name.starts_with("dn-"))
            .cloned()
            .collect()
    };
    let reference = core(
        &themes
            .iter()
            .find(|(theme, _)| *theme == "default")
            .unwrap()
            .1,
    );
    assert!(reference.len() >= 2 * 144);
    for (theme, names) in &themes {
        assert_eq!(
            core(names),
            reference,
            "{theme} defines a different palette"
        );
        let registers = names.len() - reference.len();
        assert!(
            registers == 0 || registers == 16,
            "{theme} has {registers} registers"
        );
    }
}

#[test]
fn a_theme_only_ever_sets_colours() {
    // A palette may not smuggle in a property.  A DOS attribute byte is four
    // bits of foreground and four of background and carries nothing else --
    // no bold, no underline, and no border.  So a `.PAL` has no way to
    // express one, and a theme that defined anything but an `-fg` or a `-bg`
    // would be palconv inventing rather than transcribing.
    //
    // Which is why this asks the theme files rather than the resolved styles:
    // a rule in navigator.nss may well set `bold` -- one does, on directory
    // rows, deliberately -- and that is the sheet's business, not the
    // palette's.
    for (theme, names) in theme_variables() {
        for name in names {
            // The sixteen VGA registers a custom-DAC palette pins are whole
            // colours rather than a slot's fore- or background.
            if name.starts_with("dn-") {
                continue;
            }
            assert!(
                name.ends_with("-fg") || name.ends_with("-bg"),
                "{theme}: ${name}"
            );
        }
    }
}

#[test]
fn directories_are_bold_by_the_sheet_alone() {
    // The one property navigator.nss sets that no palette could.
    let (_directory, root) = fixture();
    let (tree, id) = themed_desktop(&root, "default");
    let panel = tree.geometry(manager_of(&tree, id).left);
    assert!(panel.part_style("row", &["directory"], &[]).bold);
    assert!(!panel.part_style("row", &[], &[]).bold);
}

#[test]
fn an_unknown_theme_is_refused_with_the_choices() {
    let error = load_scheme("nope", &[]).expect_err("no such theme");
    assert!(error.contains("no theme 'nope'"), "{error}");
    assert!(error.contains("default"), "{error}");
}

/// The application asks the desktop at paint time rather than being told the
/// colours separately: `Manager { fg: $desktop-fg; bg: $desktop-bg }` is the
/// one place that says them.
#[test]
fn the_desktop_is_cleared_in_the_palettes_colours() {
    let (_directory, root) = fixture();
    let app = navigator(&root);
    // DEFAULT.PAL entry 1 is $71: blue on light gray.
    let style = app.background();
    assert_eq!((style.fg, style.bg), (Some(BLUE), Some(LIGHT_GRAY)));
}

#[test]
fn the_command_line_reads_like_argparse() {
    let arguments = |line: &[&str]| {
        parse_arguments(&line.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    };
    let parsed = arguments(&["/a", "--theme", "norton", "/b"]).unwrap();
    assert_eq!(
        (
            parsed.left.as_deref(),
            parsed.right.as_deref(),
            parsed.theme.as_deref()
        ),
        (Some("/a"), Some("/b"), Some("norton"))
    );
    assert_eq!(
        arguments(&["--theme=vax"]).unwrap().theme.as_deref(),
        Some("vax")
    );
    assert!(arguments(&["--list-themes"]).unwrap().list_themes);
    assert!(arguments(&["--theme"]).is_err());
    assert!(arguments(&["--colour"]).is_err());
    assert!(arguments(&["a", "b", "c"]).is_err());

    // What a colour name means: unsaid is the DOS registers, decided later.
    assert_eq!(arguments(&[]).unwrap().is_dos_palette, None);
    assert_eq!(
        arguments(&["--palette", "dos"]).unwrap().is_dos_palette,
        Some(true)
    );
    assert_eq!(
        arguments(&["--palette=terminal"]).unwrap().is_dos_palette,
        Some(false)
    );
    assert_eq!(
        arguments(&["--palette", "vga"]).unwrap_err(),
        "argument --palette: invalid choice: 'vga' (choose from 'dos', 'terminal')"
    );
    assert!(arguments(&["--palette"]).is_err());
    assert!(
        arguments(&["--reprogram-palette"])
            .unwrap()
            .reprogram_palette
    );
}

// -- the console and Ctrl+O ----------------------------------------------------

fn ctrl(name: &str) -> KeyEvent {
    KeyEvent {
        ctrl: true,
        ..key(name)
    }
}

fn shell(app: &Application<Navigator>) -> &Shell {
    app.hooks.shell(&app.context.tree)
}

fn console(app: &Application<Navigator>) -> &Console {
    app.context.tree.get::<Console>(shell(app).console).unwrap()
}

fn command_line(app: &Application<Navigator>) -> &CommandLine {
    app.context
        .tree
        .get::<CommandLine>(shell(app).command_line)
        .unwrap()
}

/// The application on `path`, its console kept from forking a shell.
///
/// Most of what Ctrl+O does has nothing to do with the child: it is which
/// widgets paint, and that is worth testing without a process in the way.
/// `the_console_runs_a_real_child` covers the other half.
fn quiet_navigator(path: &Path) -> Application<Navigator> {
    let app = navigator(path);
    console(&app).is_quiet.set(true);
    app
}

/// Run `call` on the console from inside the loop.
fn on_console(call: impl FnOnce(&Console) + Send + 'static) -> Action {
    Action::call(move |context| {
        let root = context.tree.root().unwrap();
        let id = context.tree.get::<Shell>(root).unwrap().console;
        call(context.tree.get::<Console>(id).unwrap());
    })
}

/// Paint the whole screen and hand back the buffer.
fn desktop(app: &mut Application<Navigator>) -> ScreenBuffer {
    let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
    let root = app.hooks.shell;
    app.context.tree.layout(root, 80, 24);
    settle();
    app.context.tree.render_tree(root, &mut buffer);
    buffer
}

fn row_of(buffer: &ScreenBuffer, y: i32) -> String {
    (0..buffer.width)
        .map(|x| {
            let text = buffer.get(x, y).text;
            if text.is_empty() {
                " ".to_string()
            } else {
                text.to_string()
            }
        })
        .collect()
}

fn sixty_lines() -> Vec<u8> {
    (0..60)
        .flat_map(|n| format!("line{n}\r\n").into_bytes())
        .collect()
}

#[test]
fn ctrl_o_shows_the_console_in_place_of_the_panels() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, vec![ctrl("o").into()]).unwrap();
    let shell = shell(&app);
    assert!(shell.console_visible.get());
    // One flag, one widget: the desktop goes, and every window with it.  The
    // console was showing all along, behind the windows.
    let tree = &app.context.tree;
    assert!(tree.geometry(shell.console).visible.get());
    assert!(!tree.geometry(shell.desktop).visible.get());
    assert_eq!(tree.focused(), Some(shell.console));
}

#[test]
fn ctrl_o_toggles_back() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, vec![ctrl("o").into(), ctrl("o").into()]).unwrap();
    assert!(!shell(&app).console_visible.get());
    assert!(app.context.tree.geometry(shell(&app).desktop).visible.get());
}

#[test]
fn the_menu_bar_and_key_bar_stay_over_the_console() {
    // The whole point of Ctrl+O, and what Midnight Commander cannot do.
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            ctrl("o").into(),
            on_console(|console| console.on_output(b"previous output")),
        ],
    )
    .unwrap();
    let buffer = desktop(&mut app);
    assert!(row_of(&buffer, 0).contains("File")); // the menu bar, still there
    assert!(row_of(&buffer, 23).contains("Menu")); // the key bar, still there
    assert!(row_of(&buffer, 1).contains("previous output")); // and the output behind them
    // The panels really are gone rather than merely covered.
    assert!(!row_of(&buffer, 1).contains('╔'));
}

#[test]
fn the_console_is_the_size_of_the_band_the_panels_shared() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, vec![ctrl("o").into()]).unwrap();
    let frame = app.context.tree.frame(shell(&app).console);
    assert_eq!((frame.width, frame.height), (80, 21));
    // And the screen behind it was resized to match, without a layout pass.
    let screen = console(&app).screen.borrow();
    assert_eq!((screen.columns(), screen.lines()), (80, 21));
}

/// Pretend a command the command line sent is running on the console.
fn running() -> Action {
    on_console(|console| console.busy.set(true))
}

#[test]
fn keys_go_to_the_program_while_a_command_runs() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let x = KeyEvent {
        char: Some('x'),
        ..key("x")
    };
    run_app(
        &mut app,
        vec![
            ctrl("o").into(),
            running(),
            on_console(|console| *console.typed.borrow_mut() = Some(Vec::new())),
            key("down").into(),
            x.into(),
            key("enter").into(),
        ],
    )
    .unwrap();
    let typed = console(&app).typed.borrow().clone().unwrap();
    assert_eq!(typed, [b"\x1b[B".to_vec(), b"x".to_vec(), b"\r".to_vec()]);
    assert_eq!(typed[0], encode_key(&key("down")));
    // The panel did not also act on them, and nothing reached the line.
    assert_eq!(left(&app).cursor.get(), 0);
    assert_eq!(command_line(&app).value(), "");
}

/// Ctrl+O shows output; the prompt the user types at is still the line.
#[test]
fn typing_at_the_idle_console_reaches_the_command_line() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions: Vec<Action> = vec![ctrl("o").into()];
    actions.extend(typed("ls"));
    run_app(&mut app, actions).unwrap();
    assert!(shell(&app).console_visible.get());
    assert_eq!(command_line(&app).value(), "ls");
}

/// Alt+X is the child's while the console is over the windows, so the way
/// out is the one DOS Navigator gave: F10, File, Exit.
#[test]
fn quit_still_works_from_the_console() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            ctrl("o").into(),
            key("f10").into(),
            letter_key('f').into(),
            letter_key('x').into(),
        ],
    )
    .unwrap();
    assert!(!app.is_running());
}

#[test]
fn shift_pageup_scrolls_the_console_back() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let shift_pageup = KeyEvent {
        shift: true,
        ..key("pageup")
    };
    run_app(
        &mut app,
        vec![
            ctrl("o").into(),
            on_console(|console| console.on_output(&sixty_lines())),
            shift_pageup.into(),
        ],
    )
    .unwrap();
    assert!(console(&app).screen.borrow().scrolled_back());
}

#[test]
fn the_wheel_scrolls_the_console_rather_than_a_panel() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            ctrl("o").into(),
            on_console(|console| console.on_output(&sixty_lines())),
            press(10, 10, MouseButton::WheelUp).into(),
        ],
    )
    .unwrap();
    assert!(console(&app).screen.borrow().scrolled_back());
    assert_eq!(left(&app).cursor.get(), 0);
}

/// What is typed, as one batch of keys: what a paste of keystrokes or fast
/// typing posts, so a test with a slow settle need not wait between letters.
fn typed_at_once(text: &str) -> Action {
    Action::Batch(
        text.chars()
            .map(|char| {
                Event::Key(KeyEvent {
                    char: Some(char),
                    ..key(&char.to_string())
                })
            })
            .collect(),
    )
}

/// `nav` on `path` whose command line runs a real `/bin/sh` -- Python sets
/// `SHELL`, which a parallel test may not.
fn navigator_with_sh(path: &Path) -> Application<Navigator> {
    let app = navigator(path);
    console(&app).subshell.borrow_mut().shell = "/bin/sh".to_string();
    app
}

/// End to end: a command line's output really does end up behind the panels.
///
/// Typed on the line, run by a real shell in the panel's directory, echoed
/// after the prompt the shell printed, and the panels back once it is done.
#[test]
fn the_console_runs_a_real_child() {
    let (_directory, root) = fixture();
    let mut app = navigator_with_sh(&root);
    // A generous settle: the child's output reaches the loop from a reader
    // thread, and the shell has its rc file to read first.
    let mut actions = vec![typed_at_once("echo captured"), key("enter").into()];
    actions.extend((0..6).map(|_| Action::call(|_| {})));
    run_app_settling(&mut app, actions, std::time::Duration::from_millis(300)).unwrap();
    let screen = console(&app).screen.borrow().display().join("\n");
    assert!(
        screen.contains(&format!("{}>echo captured", root.display())),
        "{screen}"
    );
    assert!(screen.contains("\ncaptured"), "{screen}");
    assert!(!shell(&app).console_visible.get());
    assert_eq!(command_line(&app).value(), "");
}

// -- glyphs: what the terminal's font can actually draw ------------------------
//
// The sheet says which character set is *wanted* and the terminal says which
// can be *shown*; a panel owes both a look.  These go through a live
// application rather than the detached `panel` helper, because the tier is
// read off the terminal and a detached widget has none to read.

/// A Navigator whose terminal admits to exactly `glyphs`.
fn navigator_with(path: &Path, glyphs: u8) -> Application<Navigator> {
    let info = navkit::TerminalInfo { glyphs, ..FULL };
    Navigator::application(path.to_path_buf(), path.to_path_buf(), default_scheme())
        .unwrap()
        .with_terminal(FakeTerminal::with_info(80, 24, info))
}

/// The frame degrades wholesale rather than arriving as replacement boxes.
#[test]
fn an_ascii_terminal_gets_a_plus_and_minus_frame() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_ASCII);
    run_app(&mut app, vec![]).unwrap();
    let buffer = desktop(&mut app);
    assert!(row_of(&buffer, 1).starts_with('+')); // a corner
    assert!(row_of(&buffer, 2).starts_with('|')); // and a side
    // Nothing above US-ASCII survives anywhere on the desktop, which is the
    // whole point: one replacement box per line is worse than a plain frame.
    let painted: String = (0..24).map(|y| row_of(&buffer, y)).collect();
    assert!(!painted.chars().any(|char| "┌┐└┘─│╔╗╚╝═║".contains(char)));
}

/// The default look is unchanged by any of this.
#[test]
fn a_unicode_terminal_still_gets_the_dos_frame() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![]).unwrap();
    assert!(row_of(&desktop(&mut app), 1).contains('╔')); // the active panel's double frame
}

/// A Nerd Font glyph is a replacement box without the font, so it waits.
#[test]
fn icons_appear_only_when_the_font_can_draw_them() {
    let (_directory, root) = fixture();
    let mut plain = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut plain, vec![]).unwrap();
    assert!(!left(&plain).show_icons());
    assert_eq!(left(&plain).gutter(), 1);

    let mut fancy = navigator_with(&root, GLYPHS_NERD);
    run_app(&mut fancy, vec![]).unwrap();
    assert!(left(&fancy).show_icons());
    assert_eq!(left(&fancy).gutter(), 2);
}

/// Two cells go to the icon and one to the type mark without it; the size
/// column is where it always was.
#[test]
fn the_icon_gutter_shifts_the_name_without_touching_the_size_column() {
    let (_directory, root) = fixture();
    let mut plain = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut plain, vec![]).unwrap();
    let without = row_of(&desktop(&mut plain), 2);

    let mut fancy = navigator_with(&root, GLYPHS_NERD);
    run_app(&mut fancy, vec![]).unwrap();
    let with_icons = row_of(&desktop(&mut fancy), 2);

    // ".." is the first entry either way, and moves right by the
    // difference.  (Columns, not bytes: the icon is three bytes long.)
    let column = |row: &str| row.chars().position(|char| char == '.').unwrap();
    assert_eq!(column(&without) + 1, column(&with_icons));
    // The size column is drawn from the right edge and does not move.
    let tail = |row: &str| row.chars().skip(68).collect::<String>();
    assert_eq!(tail(&without), tail(&with_icons));
    // A name has that much less room, so the two agree on the total width.
    assert_eq!(left(&fancy).name_width.get(), left(&plain).name_width.get());
}

// -- tagging and the type mark -------------------------------------------------

/// A key typing `char`: Python's `KeyEvent(char, char)`.
fn char_key(char: char) -> KeyEvent {
    KeyEvent {
        char: Some(char),
        ..key(&char.to_string())
    }
}

/// A keypad operator typing `char`: Python's `KeyEvent("kp_plus", "+")`.
fn gray(name: &str, char: char) -> KeyEvent {
    KeyEvent {
        char: Some(char),
        ..key(name)
    }
}

/// `count` presses of `event`, posted together.
fn presses(event: KeyEvent, count: usize) -> Action {
    Action::Batch((0..count).map(|_| Event::Key(event.clone())).collect())
}

fn marked(panel: &Panel) -> BTreeSet<String> {
    panel.marked.get()
}

fn set_of(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// The character at `x, y`.
fn char_at(buffer: &ScreenBuffer, x: i32, y: i32) -> String {
    buffer.get(x, y).text.to_string()
}

/// Read through the panel's own rescan, so the link wiring is covered too.
#[test]
fn every_kind_of_entry_gets_midnight_commanders_type_mark() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};

    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("plain"), "x").unwrap();
    fs::write(root.join("run"), "x").unwrap();
    fs::set_permissions(root.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    symlink("plain", root.join("to_file")).unwrap();
    symlink("dir", root.join("to_dir")).unwrap();
    symlink("nowhere", root.join("stale")).unwrap();
    symlink("/dev/null", root.join("chr")).unwrap();
    let fifo = std::ffi::CString::new(root.join("fifo").as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
    let _socket = std::os::unix::net::UnixListener::bind(root.join("sock")).unwrap();
    let (panel, _) = panel(&root);
    let marks: BTreeMap<String, char> = panel
        .entries()
        .into_iter()
        .map(|entry| (entry.name.clone(), entry.type_mark()))
        .collect();
    let expected: BTreeMap<String, char> = [
        ("..", '/'),
        ("dir", '/'),
        ("plain", ' '),
        ("run", '*'),
        ("to_file", '@'),
        ("to_dir", '~'),
        ("stale", '!'),
        ("chr", '@'),
        ("fifo", '|'),
        ("sock", '='),
    ]
    .into_iter()
    .map(|(name, mark)| (name.to_string(), mark))
    .collect();
    assert_eq!(marks, expected);
}

#[test]
fn the_type_mark_reads_the_mode() {
    for (mode, expected) in [
        (0o020666, '-'),
        (0o060660, '+'),
        (0o010644, '|'),
        (0o140755, '='),
        (0o100644, ' '),
        (0o100744, '*'),
        (0o100601, '*'),
        (0, ' '),
    ] {
        let entry = DirEntry {
            name: "x".to_string(),
            mode,
            ..DirEntry::default()
        };
        assert_eq!(entry.type_mark(), expected, "{mode:o}");
    }
}

#[test]
fn without_icons_the_gutter_holds_the_type_mark() {
    use std::os::unix::fs::PermissionsExt;

    let (_directory, root) = fixture();
    fs::write(root.join("run.sh"), "#!/bin/sh").unwrap();
    fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![]).unwrap();
    let buffer = desktop(&mut app);
    let entries = left(&app).entries();
    let marks: Vec<String> = (0..entries.len())
        .map(|row| char_at(&buffer, 1, 2 + row as i32))
        .collect();
    let expected: Vec<String> = entries
        .iter()
        .map(|entry| entry.type_mark().to_string())
        .collect();
    assert_eq!(marks, expected);
    assert_eq!(marks[0], "/"); // ".."
    let run = entries
        .iter()
        .position(|entry| entry.name == "run.sh")
        .unwrap();
    assert_eq!(marks[run], "*");
    let row: Vec<char> = row_of(&buffer, 2).chars().collect();
    assert_eq!(row.windows(2).position(|pair| pair == ['.', '.']), Some(2));
}

/// DN's `kbIns`: `..` is never tagged, the cursor moves down either way.
#[test]
fn insert_tags_the_entry_and_steps_down() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![presses(key("insert"), 3)]).unwrap();
    let panel = left(&app);
    assert_eq!(names(panel)[..3], ["..", "alpha", "beta"]);
    assert_eq!(marked(panel), set_of(&["alpha", "beta"]));
    assert_eq!(panel.cursor.get(), 3);
}

#[test]
fn insert_again_untags() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.cursor.set(1);
    settle();
    panel.toggle_mark();
    panel.cursor.set(1);
    settle();
    panel.toggle_mark();
    settle();
    assert_eq!(marked(&panel), BTreeSet::new());
    assert_eq!(panel.cursor.get(), 2);
}

#[test]
fn a_tagged_row_shows_the_tag_char_and_its_own_colours() {
    use navml::widgets::dialog::list_viewer::ListPainter;

    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![key("insert").into(), key("insert").into()]).unwrap();
    let buffer = desktop(&mut app);
    let panel = left(&app);
    assert_eq!(marked(panel), set_of(&["alpha"]));
    let cell = buffer.get(1, 3); // "alpha", the second row
    assert_eq!(cell.text.to_string(), "√");
    let tagged = panel
        .geometry
        .part_style("row", &["directory", "marked"], &[]);
    assert_eq!(cell.style, tagged);
    let directory = panel.geometry.part_style("row", &["directory"], &[]);
    assert_ne!(cell.style.fg, directory.fg);
    assert_eq!(char_at(&buffer, 1, 4), "/"); // "beta", untagged, keeps its type mark
    // Under the cursor a tagged row is [89], not the plain cursor.
    panel.cursor.set(1);
    settle();
    let item = panel.items.get()[1].clone();
    let cursor = panel.geometry.part_style("row", &[], &[("selected", true)]);
    assert_ne!(ListPainter::row_style(panel, &panel.base, 1, &item), cursor);
}

#[test]
fn the_ascii_tier_tags_with_a_plus() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_ASCII);
    run_app(&mut app, vec![presses(key("insert"), 2)]).unwrap();
    assert_eq!(char_at(&desktop(&mut app), 1, 3), "+");
}

#[test]
fn the_icon_gives_way_to_the_tag() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_NERD);
    run_app(&mut app, vec![presses(key("insert"), 2)]).unwrap();
    assert_eq!(char_at(&desktop(&mut app), 1, 3), "√");
}

#[test]
fn tags_survive_a_reread_but_not_a_move() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.marked.set(set_of(&["one.txt", "two.txt"]));
    fs::remove_file(root.join("two.txt")).unwrap();
    panel.reload();
    settle();
    assert_eq!(marked(&panel), set_of(&["one.txt"]));
    // A name the next directory has too, so only the move can drop it
    // (Python's test would pass without the rule, alpha holding no one.txt).
    fs::write(root.join("alpha").join("one.txt"), "").unwrap();
    let alpha = names(&panel)
        .iter()
        .position(|name| name == "alpha")
        .unwrap();
    panel.cursor.set(alpha as i32);
    settle();
    panel.enter();
    settle();
    assert_eq!(marked(&panel), BTreeSet::new());
}

#[test]
fn the_footer_sums_the_tagged_files() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.marked.set(set_of(&["one.txt", "two.txt"]));
    assert_eq!(panel.footer_text(), " 2,058 bytes in 2 selected files ");
}

#[test]
fn the_footer_names_a_symlinks_target() {
    let (_directory, root) = fixture();
    std::os::unix::fs::symlink("one.txt", root.join("link")).unwrap();
    std::os::unix::fs::symlink("/nowhere/at/all", root.join("stale")).unwrap();
    let (panel, _) = panel(&root);
    panel.reload();
    settle();
    let at = |name: &str| {
        names(&panel)
            .iter()
            .position(|entry| entry == name)
            .unwrap() as i32
    };
    panel.cursor.set(at("link"));
    assert_eq!(panel.footer_text(), " link -> one.txt ");
    panel.cursor.set(at("stale"));
    assert_eq!(panel.footer_text(), " stale -> /nowhere/at/all ");
    panel.cursor.set(at("one.txt"));
    assert_eq!(panel.footer_text(), " one.txt ");
}

/// DN's `fmoSpaceToggle`: Space is Insert until something is typed.
#[test]
fn space_tags_while_the_command_line_is_empty() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![presses(char_key(' '), 2)]).unwrap();
    let panel = left(&app);
    assert_eq!(marked(panel), set_of(&["alpha"]));
    assert_eq!(panel.cursor.get(), 2);
    assert_eq!(command_line(&app).value(), "");
}

#[test]
fn space_types_once_the_command_line_has_text() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![typed_at_once("ls -l")]).unwrap();
    assert_eq!(command_line(&app).value(), "ls -l");
    assert_eq!(marked(left(&app)), BTreeSet::new());
}

// -- going up (Backspace, Ctrl+PgUp) -------------------------------------------

#[test]
fn go_up_lands_on_the_directory_it_left() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    panel.path.set(root.join("alpha"));
    settle();
    panel.go_up();
    settle();
    assert_eq!(panel.path.get(), root);
    assert_eq!(selected(&panel), "alpha");
}

#[test]
fn go_up_at_the_root_stays() {
    let (panel, _) = panel(Path::new("/"));
    panel.go_up();
    settle();
    assert_eq!(panel.path.get(), Path::new("/"));
}

/// Send the left panel of the application to `path`.
fn left_to(path: PathBuf) -> Action {
    Action::call(move |context| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let left = tree.get::<Manager>(shell.manager).unwrap().left;
        tree.get::<Panel>(left).unwrap().path.set(path);
    })
}

/// DN's `fmoBackGoesBack`.
#[test]
fn backspace_goes_up_while_the_command_line_is_empty() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(
        &mut app,
        vec![left_to(root.join("alpha")), key("backspace").into()],
    )
    .unwrap();
    assert_eq!(left(&app).path.get(), root);
    assert_eq!(selected(left(&app)), "alpha");
}

#[test]
fn backspace_edits_the_command_line_once_it_has_text() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![typed_at_once("ls"), key("backspace").into()]).unwrap();
    assert_eq!(command_line(&app).value(), "l");
    assert_eq!(left(&app).path.get(), root);
}

#[test]
fn shift_backspace_goes_up_whatever_the_command_line_holds() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    let shift_backspace = KeyEvent {
        shift: true,
        ..key("backspace")
    };
    run_app(&mut app, vec![typed_at_once("ls"), shift_backspace.into()]).unwrap();
    assert_eq!(command_line(&app).value(), "ls");
    assert_eq!(left(&app).path.get(), root.parent().unwrap());
}

#[test]
fn ctrl_pageup_goes_up_whatever_the_command_line_holds() {
    for line in ["", "ls"] {
        let (_directory, root) = fixture();
        let mut app = navigator_with(&root, GLYPHS_UNICODE);
        run_app(
            &mut app,
            vec![
                left_to(root.join("alpha")),
                typed_at_once(line),
                ctrl("pageup").into(),
            ],
        )
        .unwrap();
        assert_eq!(command_line(&app).value(), line);
        assert_eq!(left(&app).path.get(), root, "{line:?}");
        assert_eq!(selected(left(&app)), "alpha", "{line:?}");
    }
}

/// Python's `mixed` fixture: five files, one of them without a dot, and a
/// directory whose name a `*.txt` would match.
fn mixed() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for name in ["a.txt", "B.TXT", "c.py", "Makefile", "notes.md"] {
        fs::write(root.join(name), "x").unwrap();
    }
    fs::create_dir(root.join("docs.txt")).unwrap();
    (directory, root)
}

#[test]
fn select_group_tags_the_files_a_mask_matches() {
    let (_directory, root) = mixed();
    let (panel, _) = panel(&root);
    panel.select_group("*.txt", true, false);
    // Case counts, as in a POSIX glob; a directory is passed over.
    assert_eq!(marked(&panel), set_of(&["a.txt"]));
    panel.marked.set(BTreeSet::new());
    panel.select_group("*.TXT", true, false);
    assert_eq!(marked(&panel), set_of(&["B.TXT"]));
}

#[test]
fn star_dot_star_needs_a_dot() {
    let (_directory, root) = mixed();
    let (panel, _) = panel(&root);
    panel.select_group("*.*", true, false);
    assert_eq!(
        marked(&panel),
        set_of(&["a.txt", "B.TXT", "c.py", "notes.md"])
    );
    panel.marked.set(BTreeSet::new());
    panel.select_group("*", true, false);
    assert_eq!(
        marked(&panel),
        set_of(&["a.txt", "B.TXT", "c.py", "Makefile", "notes.md"])
    );
}

#[test]
fn select_group_takes_several_masks_and_an_except() {
    let (_directory, root) = mixed();
    let (panel, _) = panel(&root);
    panel.select_group("*.py; *.md", true, false);
    assert_eq!(marked(&panel), set_of(&["c.py", "notes.md"]));
    panel.marked.set(BTreeSet::new());
    panel.select_group("*.txt", true, true);
    assert_eq!(
        marked(&panel),
        set_of(&["B.TXT", "c.py", "Makefile", "notes.md"])
    );
}

#[test]
fn unselect_group_reaches_directories_and_never_tags() {
    let (_directory, root) = mixed();
    let (panel, _) = panel(&root);
    panel.marked.set(set_of(&["a.txt", "c.py", "docs.txt"]));
    panel.select_group("*.txt", false, false);
    assert_eq!(marked(&panel), set_of(&["c.py"]));
    panel.select_group("*", false, true);
    assert_eq!(marked(&panel), set_of(&["c.py"]));
}

/// Rust only: the bracket expressions Python's `fnmatch` reads, by hand.
#[test]
fn a_mask_reads_brackets_as_fnmatch_does() {
    let (_directory, root) = mixed();
    let (panel, _) = panel(&root);
    panel.select_group("[ab].txt", true, false);
    assert_eq!(marked(&panel), set_of(&["a.txt"]));
    panel.marked.set(BTreeSet::new());
    panel.select_group("[!a-b]*", true, false);
    assert_eq!(
        marked(&panel),
        set_of(&["B.TXT", "c.py", "Makefile", "notes.md"])
    );
    panel.marked.set(BTreeSet::new());
    panel.select_group("?.py", true, false);
    assert_eq!(marked(&panel), set_of(&["c.py"]));
}

#[test]
fn gray_star_inverts_the_files_and_leaves_directories_alone() {
    let (_directory, root) = mixed();
    let (panel, _) = panel(&root);
    panel.marked.set(set_of(&["a.txt", "docs.txt"]));
    panel.invert_marks(false);
    // docs.txt is a directory: it keeps its tag.
    assert_eq!(
        marked(&panel),
        set_of(&["B.TXT", "c.py", "Makefile", "notes.md", "docs.txt"])
    );
}

#[test]
fn ctrl_gray_star_inverts_the_directories_too() {
    let (_directory, root) = mixed();
    let (panel, _) = panel(&root);
    panel.marked.set(set_of(&["a.txt", "docs.txt"]));
    panel.invert_marks(true);
    assert_eq!(
        marked(&panel),
        set_of(&["B.TXT", "c.py", "Makefile", "notes.md"])
    );
    assert!(!marked(&panel).contains(".."));
}

#[test]
fn gray_star_and_ctrl_gray_star_reach_the_panel() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![gray("kp_multiply", '*').into()]).unwrap();
    assert_eq!(marked(left(&app)), set_of(&["one.txt", "two.txt"]));

    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    let ctrl = KeyEvent {
        ctrl: true,
        ..gray("kp_multiply", '*')
    };
    run_app(&mut app, vec![ctrl.into()]).unwrap();
    assert_eq!(
        marked(left(&app)),
        set_of(&["alpha", "beta", "one.txt", "two.txt"])
    );
}

#[test]
fn a_gray_key_types_once_the_command_line_has_text() {
    for (name, char) in [("kp_plus", '+'), ("kp_minus", '-'), ("kp_multiply", '*')] {
        let (_directory, root) = fixture();
        let mut app = navigator_with(&root, GLYPHS_UNICODE);
        let shifted = KeyEvent {
            shift: true,
            ..gray(name, char)
        };
        run_app(
            &mut app,
            vec![typed_at_once("ls"), gray(name, char).into(), shifted.into()],
        )
        .unwrap();
        assert_eq!(
            command_line(&app).value(),
            format!("ls{char}{char}"),
            "{name}"
        );
        assert_eq!(app.context.tree.modal(), None, "{name}");
        assert_eq!(marked(left(&app)), BTreeSet::new(), "{name}");
    }
}

/// Midnight Commander's rule, for terminals that send Gray + as a plain +.
#[test]
fn the_plain_characters_act_as_the_gray_keys_on_an_empty_line() {
    for char in ['+', '-', '*'] {
        let (_directory, root) = fixture();
        let mut app = navigator_with(&root, GLYPHS_UNICODE);
        let seen = Arc::new(Mutex::new(None));
        let probe = seen.clone();
        run_app(
            &mut app,
            vec![
                char_key(char).into(),
                Action::call(move |context| {
                    let tree = &context.tree;
                    let select = tree.modal().map(|modal| {
                        tree.get::<SelectDialog>(modal)
                            .map(|dialog| dialog.select.get())
                    });
                    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                    let line = tree.get::<CommandLine>(shell.command_line).unwrap().value();
                    *probe.lock().unwrap() = Some((select, line));
                }),
            ],
        )
        .unwrap();
        let (select, line) = seen.lock().unwrap().clone().unwrap();
        assert_eq!(line, "", "{char}");
        if char == '*' {
            assert_eq!(select, None);
            assert_eq!(marked(left(&app)), set_of(&["one.txt", "two.txt"]));
        } else {
            assert_eq!(select, Some(Some(char == '+')), "{char}");
        }
    }
}

#[test]
fn the_plain_characters_type_after_anything_else() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, typed("a+b-c*d")).unwrap();
    assert_eq!(command_line(&app).value(), "a+b-c*d");
    assert_eq!(app.context.tree.modal(), None);
}

/// Only the keys step aside: they are characters, a menu entry is not.
#[test]
fn the_menu_entries_work_whatever_the_command_line_holds() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_UNICODE);
    run_app(&mut app, vec![typed_at_once("ls")]).unwrap();
    let tree = &app.context.tree;
    let id = shell(&app).manager;
    let manager = manager(&app);
    assert!(manager.enables(id, tree, &InvertSelection::default()));
    let by_key = InvertSelection {
        by_key: true,
        ..InvertSelection::default()
    };
    assert!(!manager.enables(id, tree, &by_key));
}

/// The select dialog's mask field and its *Except mask* box, while it is
/// the modal.
fn select_parts(tree: &Tree) -> (&SelectDialog, &Field, i64) {
    let dialog = tree
        .get::<SelectDialog>(tree.modal().expect("a modal"))
        .expect("a SelectDialog");
    let field = tree.get::<Field>(dialog.mask).unwrap();
    let options = tree.find::<CheckBoxes>(dialog.options).unwrap().value.get();
    (dialog, field, options)
}

/// End to end: Gray +, the dialog painted, a mask typed, Enter.
#[test]
fn gray_plus_asks_for_a_mask_and_tags_what_it_matches() {
    let (_directory, root) = mixed();
    let terminal = FakeTerminal::new(80, 24);
    let mut app = Navigator::application(root.clone(), root.clone(), default_scheme())
        .unwrap()
        .with_terminal(terminal.clone());
    let seen = Arc::new(Mutex::new(None));
    let (probe, after) = (seen.clone(), Arc::new(Mutex::new(None)));
    let gone = after.clone();
    let mut actions = vec![
        gray("kp_plus", '+').into(),
        Action::call(move |context| {
            let painted = terminal
                .state()
                .frames
                .last()
                .is_some_and(|frame| frame.contains(" Select "));
            let (_, field, options) = select_parts(&context.tree);
            let line = context.tree.get::<InputLine>(field.entry).unwrap();
            *probe.lock().unwrap() =
                Some((painted, field.value.get(), options, line.selected_text()));
        }),
    ];
    // The default is selected, so the first key replaces it.
    actions.extend(typed("*.md"));
    actions.push(key("enter").into());
    actions.push(Action::call(|_| {}));
    actions.push(Action::call(move |context| {
        *gone.lock().unwrap() = Some(context.tree.modal().is_none());
    }));
    run_app(&mut app, actions).unwrap();
    let (painted, mask, options, selected) = seen.lock().unwrap().clone().unwrap();
    assert!(painted, "the dialog was not painted");
    assert_eq!(mask, "*");
    assert_eq!(options, 0);
    assert_eq!(selected, "*");
    assert_eq!(*after.lock().unwrap(), Some(true));
    assert_eq!(marked(left(&app)), set_of(&["notes.md"]));
}

/// DN's `HistoryStr(hsSelectBox, 0)`: the newest mask, shared by both.
#[test]
fn the_select_dialog_opens_on_the_last_mask() {
    navml::history::shared().borrow_mut().add("select", "*.py");
    let mut tree = Tree::new();
    let id = SelectDialog::insert_with(&mut tree, Frame::default(), false, false);
    settle();
    let dialog = tree.get::<SelectDialog>(id).unwrap();
    assert_eq!(tree.get::<Field>(dialog.mask).unwrap().value.get(), "*.py");
    assert_eq!(dialog.markup.base.modal().title.get(), "Unselect");
}

#[test]
fn shift_gray_minus_opens_unselect_with_except_ticked() {
    let (_directory, root) = mixed();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(None));
    let probe = seen.clone();
    let shifted = KeyEvent {
        shift: true,
        ..gray("kp_minus", '-')
    };
    run_app(
        &mut app,
        vec![
            shifted.into(),
            Action::call(move |context| {
                let (dialog, _, options) = select_parts(&context.tree);
                let title = dialog.markup.base.modal().title.get();
                *probe.lock().unwrap() = Some((title, options));
            }),
            key("escape").into(),
        ],
    )
    .unwrap();
    assert_eq!(
        seen.lock().unwrap().clone(),
        Some(("Unselect".to_string(), 1))
    );
    assert_eq!(app.context.tree.modal(), None);
}

/// `icons: none` is the escape hatch for strict DOS fidelity.
#[test]
fn a_sheet_may_refuse_icons_on_a_terminal_that_could_draw_them() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_NERD);
    run_app(&mut app, vec![]).unwrap();
    let panel = left(&app);
    assert!(panel.show_icons());
    panel
        .geometry
        .set_stylesheet(with_theme("Panel { icons: none }"));
    settle();
    assert_eq!(
        panel.geometry.property(&Panel::ICONS),
        Value::Keyword("none".to_string())
    );
    assert!(!panel.show_icons());
    assert_eq!(panel.gutter(), 1);
}

/// `icons: mone` used to mean icons-on, since the read site only tested for
/// `none`.  The declaration on `Panel` is what closes that.
#[test]
fn a_misspelled_icons_value_fails_at_the_sheet_and_not_silently() {
    let bad = |text| {
        load_scheme(
            "default",
            &[Source::Text {
                name: "bad.nss",
                text,
            }],
        )
    };
    let error = bad("Panel { icons: mone }").unwrap_err();
    assert!(error.contains("not a valid icons"), "{error}");
    assert!(error.contains("bad.nss:1"), "{error}");
    // The spelling it was reaching for still loads.
    bad("Panel { icons: none }").unwrap();
}

#[test]
fn a_directory_and_a_file_get_different_icons() {
    let (_directory, root) = fixture();
    let mut app = navigator_with(&root, GLYPHS_NERD);
    run_app(&mut app, vec![]).unwrap();
    let buffer = desktop(&mut app);
    let entries = left(&app).entries();
    // Row 2 is the first listing line; ".." leads, then the directories.
    let drawn: Vec<String> = (0..entries.len() as i32)
        .map(|row| buffer.get(1, 2 + row).text.to_string())
        .collect();
    let at =
        |test: &dyn Fn(&DirEntry) -> bool| drawn[entries.iter().position(test).unwrap()].clone();
    assert_eq!(drawn[0], icons::PARENT.to_string());
    assert_eq!(
        at(&|entry| entry.is_dir && entry.name != ".."),
        icons::FOLDER.to_string()
    );
    assert_eq!(
        at(&|entry| !entry.is_dir),
        icons::by_extension("txt").unwrap().to_string()
    );
}

#[test]
fn the_icon_table_reads_a_name() {
    let extension = |name| icons::by_extension(name).unwrap();
    let cases = [
        ("..", true, icons::PARENT),
        ("src", true, icons::FOLDER),
        ("main.py", false, extension("py")),
        ("MAIN.PY", false, extension("py")), // extensions fold case
        ("README", false, icons::FILE),
        (".gitignore", false, icons::HIDDEN_FILE), // a leading dot is not an extension
        (".config", true, icons::HIDDEN_FOLDER),
        (".config.json", false, extension("json")), // a known extension wins
        ("archive.tar.gz", false, extension("gz")),
        ("thing.unheardof", false, icons::FILE),
    ];
    for (name, is_dir, expected) in cases {
        assert_eq!(
            icons::icon_for(name, is_dir, ' ', false),
            expected,
            "{name}"
        );
    }
}

#[test]
fn the_type_mark_picks_the_icon() {
    let by_type = |mark| icons::by_type(mark).unwrap();
    let mut cases: Vec<(&str, bool, char, char)> = icons::BY_TYPE
        .iter()
        .map(|&(mark, glyph)| ("thing", false, mark, glyph))
        .collect();
    cases.extend([
        ("build.sh", false, '*', by_type('*')), // the type beats the extension
        ("lib", true, '~', by_type('~')),       // a link to a directory is a link
        ("src", true, '/', icons::FOLDER),
        ("..", true, '/', icons::PARENT),
        ("main.py", false, ' ', icons::by_extension("py").unwrap()),
        (".local", true, '~', by_type('~')), // a hidden link is a link
        (".run", false, '*', by_type('*')),  // a hidden executable runs
        (".cache", true, '/', icons::HIDDEN_FOLDER),
    ]);
    for (name, is_dir, mark, expected) in cases {
        assert_eq!(
            icons::icon_for(name, is_dir, mark, false),
            expected,
            "{name} {mark:?}"
        );
    }
}

#[test]
fn a_bookmark_beats_the_type_and_the_hidden_folder() {
    for (name, is_dir, mark, expected) in [
        ("src", true, '/', icons::BOOKMARKED_FOLDER),
        (".cache", true, '/', icons::BOOKMARKED_FOLDER),
        // The place named, wherever it leads.
        ("lib", true, '~', icons::BOOKMARKED_FOLDER),
        ("..", true, '/', icons::PARENT),
        ("main.py", false, ' ', icons::by_extension("py").unwrap()),
    ] {
        assert_eq!(
            icons::icon_for(name, is_dir, mark, true),
            expected,
            "{name}"
        );
    }
}

#[test]
fn a_bookmarked_directory_has_a_gutter_glyph_of_its_own() {
    use crate::bookmarks::add_bookmark;
    use std::os::unix::fs::symlink;

    // None: every type mark as it was.
    for (tier, bookmarked, plain) in [
        (GLYPHS_NERD, Some(icons::BOOKMARKED_FOLDER), icons::FOLDER),
        (GLYPHS_UNICODE, Some('\u{2666}'), '/'),
        (GLYPHS_ASCII, None, '/'),
    ] {
        navkit::database::shared().open_in_memory().unwrap();
        let directory = TempDir::new().unwrap();
        let root = fs::canonicalize(directory.path()).unwrap();
        for name in ["marked", "plain", ".hidden"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        symlink("marked", root.join("to_marked")).unwrap();
        fs::write(root.join("file"), "x").unwrap();
        add_bookmark(&root.join("marked")).unwrap();
        add_bookmark(&root.join(".hidden")).unwrap();
        add_bookmark(&root.join("to_marked")).unwrap();
        // Not a directory: no mark.
        add_bookmark(&root.join("file")).unwrap();
        // The panel's own: no row stands for it.
        add_bookmark(&root).unwrap();
        let mut app = navigator_with(&root, tier);
        run_app(&mut app, vec![]).unwrap();
        let buffer = desktop(&mut app);
        let drawn: BTreeMap<String, String> = left(&app)
            .entries()
            .iter()
            .enumerate()
            .map(|(row, entry)| (entry.name.clone(), char_at(&buffer, 1, 2 + row as i32)))
            .collect();
        match bookmarked {
            None => assert_eq!(
                (&*drawn["marked"], &*drawn[".hidden"], &*drawn["to_marked"]),
                ("/", "/", "~")
            ),
            Some(glyph) => {
                let glyph = glyph.to_string();
                for name in ["marked", ".hidden", "to_marked"] {
                    assert_eq!(drawn[name], glyph, "{name}");
                }
                assert_ne!(drawn["file"], glyph);
                assert_ne!(drawn[".."], glyph);
            }
        }
        assert_eq!(drawn["plain"], plain.to_string());
    }
}

#[test]
fn a_tag_still_wins_over_the_bookmark_glyph() {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("marked")).unwrap();
    crate::bookmarks::add_bookmark(&root.join("marked")).unwrap();
    let mut app = navigator_with(&root, GLYPHS_NERD);
    run_app(&mut app, vec![key("down").into(), key("insert").into()]).unwrap();
    assert_eq!(
        left(&app).marked.get(),
        BTreeSet::from(["marked".to_string()])
    );
    let row = left(&app)
        .entries()
        .iter()
        .position(|entry| entry.name == "marked")
        .unwrap();
    let buffer = desktop(&mut app);
    assert_eq!(
        char_at(&buffer, 1, 2 + row as i32),
        Panel::TAG_CHAR.to_string()
    );
}

#[test]
fn the_nerd_gutter_shows_each_type_as_a_glyph() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};

    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("plain.txt"), "x").unwrap();
    fs::write(root.join("run.sh"), "x").unwrap();
    fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    symlink("plain.txt", root.join("to_file")).unwrap();
    symlink("dir", root.join("to_dir")).unwrap();
    symlink("nowhere", root.join("stale")).unwrap();
    let fifo = std::ffi::CString::new(root.join("fifo").as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
    let mut app = navigator_with(&root, GLYPHS_NERD);
    run_app(&mut app, vec![]).unwrap();
    let buffer = desktop(&mut app);
    let entries = left(&app).entries();
    let drawn: BTreeMap<String, String> = entries
        .iter()
        .enumerate()
        .map(|(row, entry)| (entry.name.clone(), char_at(&buffer, 1, 2 + row as i32)))
        .collect();
    for (name, mark) in [
        ("run.sh", '*'),
        ("to_file", '@'),
        ("to_dir", '~'),
        ("stale", '!'),
        ("fifo", '|'),
    ] {
        assert_eq!(
            drawn[name],
            icons::by_type(mark).unwrap().to_string(),
            "{name}"
        );
    }
    assert_eq!(drawn["dir"], icons::FOLDER.to_string());
    assert_eq!(
        drawn["plain.txt"],
        icons::by_extension("txt").unwrap().to_string()
    );

    // A tag still takes the gutter over the type's glyph.
    let panel = left(&app);
    panel.marked.set(set_of(&["to_file"]));
    settle();
    let frame = app.context.tree.frame(manager(&app).left);
    let mut own = ScreenBuffer::new(frame.width, frame.height, DEFAULT_STYLE);
    panel.render(&frame, &mut own);
    let row = entries
        .iter()
        .position(|entry| entry.name == "to_file")
        .unwrap();
    assert_eq!(char_at(&own, 1, 1 + row as i32), "√");
}

#[test]
fn the_file_type_picks_the_row_class() {
    let mut cases: Vec<(&str, bool, char, Option<&str>)> = filetypes::BY_TYPE
        .iter()
        .map(|&(mark, class)| ("thing", false, mark, Some(class)))
        .collect();
    cases.extend([
        ("src", true, '/', None),        // a plain directory is `.directory` alone
        ("backup.zip", true, '/', None), // and never an archive
        ("..", true, '/', None),
        ("README", false, ' ', None),
        (".bashrc", false, ' ', None), // a leading dot is not an extension
        // Nor when what follows it is one: Python's `.bashrc` would pass without
        // the rule, `bashrc` being no category's.
        (".zip", false, ' ', None),
        ("archive.tar.gz", false, ' ', Some("archive")),
        ("PHOTO.JPG", false, ' ', Some("image")), // masks fold case, as DN's did
        ("song.flac", false, ' ', Some("media")),
        ("report.pdf", false, ' ', Some("document")),
        ("main.py", false, ' ', Some("source")),
        ("notes~", false, ' ', Some("temp")),
        ("#draft#", false, ' ', Some("temp")),
        (".main.py.swp", false, ' ', Some("temp")),
        ("build.sh", false, '*', Some("executable")), // the type beats the extension
        ("photos.zip", false, '@', Some("symlink")),
        ("lib", true, '~', Some("symlink")),
        ("thing.unheardof", false, ' ', None),
    ]);
    for (name, is_dir, mark, expected) in cases {
        assert_eq!(
            filetypes::category_of(name, is_dir, mark),
            expected,
            "{name} {mark:?}"
        );
    }
}

#[test]
fn a_row_is_coloured_by_its_file_type() {
    use navml::widgets::dialog::list_viewer::ListPainter;
    use std::os::unix::fs::{PermissionsExt, symlink};

    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for name in ["plain", "pack.zip", "shot.png", "old.bak", "run"] {
        fs::write(root.join(name), "x").unwrap();
    }
    fs::set_permissions(root.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("plain", root.join("link")).unwrap();
    symlink("nowhere", root.join("stale")).unwrap();
    let (panel, _) = panel(&root);
    let items = panel.items.get();
    let index_of = |name: &str| {
        items
            .iter()
            .position(|item| item.get::<DirEntry>().unwrap().name == name)
            .unwrap()
    };
    let style_of = |name: &str| {
        ListPainter::row_style(&*panel, &panel.base, index_of(name), &items[index_of(name)])
    };
    let plain = panel.geometry.part_style("row", &[], &[]);
    for (name, class) in [
        ("pack.zip", "archive"),
        ("shot.png", "image"),
        ("old.bak", "temp"),
        ("run", "executable"),
        ("link", "symlink"),
        ("stale", "stale-link"),
    ] {
        assert_eq!(
            style_of(name),
            panel.geometry.part_style("row", &[class], &[]),
            "{name}"
        );
        assert_ne!(style_of(name).fg, plain.fg, "{name}");
    }
    assert_eq!(style_of("plain"), plain);

    // The cursor and a tag both win over the file type.
    panel.focus();
    panel.cursor.set(index_of("pack.zip") as i32);
    settle();
    assert_eq!(
        style_of("pack.zip"),
        panel.geometry.part_style("row", &[], &[("selected", true)])
    );
    panel.marked.set(set_of(&["pack.zip"]));
    settle();
    assert_eq!(
        style_of("pack.zip"),
        panel
            .geometry
            .part_style("row", &["marked"], &[("selected", true)])
    );
}

/// `nf-mdi` (U+F500 to U+FD46) was dropped in Nerd Fonts 3 and moved to the
/// supplementary planes, so a glyph from it is a box on a current font.
#[test]
fn no_icon_comes_from_the_range_nerd_fonts_3_removed() {
    let removed: Vec<String> = every_icon()
        .filter(|glyph| ('\u{F500}'..='\u{FD46}').contains(glyph))
        .map(|glyph| format!("{:#x}", glyph as u32))
        .collect();
    assert!(removed.is_empty(), "{removed:?}");
}

/// Every glyph the icon tables hold.
fn every_icon() -> impl Iterator<Item = char> {
    [
        icons::FOLDER,
        icons::PARENT,
        icons::FILE,
        icons::HIDDEN_FILE,
        icons::HIDDEN_FOLDER,
    ]
    .into_iter()
    .chain(icons::BY_EXTENSION.iter().map(|(_, glyph)| *glyph))
    .chain(icons::BY_TYPE.iter().map(|(_, glyph)| *glyph))
}

/// The gutter is two columns wide and the second is a space by design.
///
/// A Nerd Font *Mono* build patches its icons to one cell and `char_width`
/// agrees, the Private Use Area measuring as ambiguous.  If one of these ever
/// measured two, the name would be shoved along on the Mono build too.
#[test]
fn every_icon_is_a_single_cell() {
    let widths: BTreeSet<i32> = every_icon().map(char_width).collect();
    assert_eq!(widths, BTreeSet::from([1]));
}

#[test]
fn the_command_line_names_a_glyph_tier() {
    let arguments = |line: &[&str]| {
        parse_arguments(&line.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    };
    assert_eq!(arguments(&[]).unwrap().glyphs, None);
    assert_eq!(arguments(&["--glyphs", "auto"]).unwrap().glyphs, None);
    assert_eq!(
        arguments(&["--glyphs", "ascii"]).unwrap().glyphs,
        Some(GLYPHS_ASCII)
    );
    assert_eq!(
        arguments(&["--glyphs=nerd"]).unwrap().glyphs,
        Some(GLYPHS_NERD)
    );
    assert_eq!(
        arguments(&["--glyphs", "bad"]).unwrap_err(),
        "argument --glyphs: invalid choice: 'bad' (choose from 'auto', 'ascii', 'unicode', 'nerd')"
    );
}

/// argparse's `BooleanOptionalAction`: either spelling, the last one
/// winning, and neither taking a value.
#[test]
fn the_command_line_turns_dimming_on_or_off() {
    let arguments = |line: &[&str]| {
        parse_arguments(&line.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    };
    assert_eq!(arguments(&[]).unwrap().is_dim_modal, None);
    assert_eq!(
        arguments(&["--dim-modal"]).unwrap().is_dim_modal,
        Some(true)
    );
    assert_eq!(
        arguments(&["--dim-modal", "--no-dim-modal"])
            .unwrap()
            .is_dim_modal,
        Some(false)
    );
    assert_eq!(
        arguments(&["--dim-modal=x"]).unwrap_err(),
        "argument --dim-modal/--no-dim-modal: ignored explicit argument 'x'"
    );
    assert!(USAGE.contains("[--dim-modal | --no-dim-modal]"));
}

/// Not the version alone: *which* copy printed it.
///
/// Navigator can be installed as a system package, a `cargo install` copy and
/// a checkout at the same time, and PATH decides which one runs -- so the path
/// is the half of this that answers a bug report.
#[test]
fn the_version_banner_names_the_command_and_the_running_copy() {
    let banner = version_banner();
    assert!(banner.starts_with(&format!("nav {} from ", env!("CARGO_PKG_VERSION"))));
    // The executable running this, whichever copy that is.
    let here = std::env::current_exe().unwrap().canonicalize().unwrap();
    assert!(banner.ends_with(&here.display().to_string()), "{banner}");
}

/// As argparse's version action does, `--version` acts where it stands: what
/// follows it is never read, so not even a bad argument stops it.
#[test]
fn version_is_answered_before_anything_after_it_is_read() {
    let arguments = |line: &[&str]| {
        parse_arguments(&line.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    };
    assert!(arguments(&["--version"]).unwrap().version);
    assert!(arguments(&["--version", "--colour"]).unwrap().version);
    assert!(!arguments(&[]).unwrap().version);
}

/// The installed command is `nav`, and the usage says so.
#[test]
fn usage_names_the_installed_command() {
    assert!(USAGE.starts_with("usage: nav "));
    assert!(USAGE.contains("[--version]"));
}

// -- the console's cursor is the terminal's own -------------------------------

/// [`quiet_navigator`] on a terminal the test keeps a handle to.
fn quiet_navigator_on(path: &Path, terminal: &FakeTerminal) -> Application<Navigator> {
    quiet_navigator(path).with_terminal(terminal.clone())
}

fn show_console_with(output: &'static [u8]) -> Action {
    Action::call(move |context| {
        let root = context.tree.root().unwrap();
        Shell::toggle_console(&mut context.tree, root);
        let console = context.tree.get::<Shell>(root).unwrap().console;
        let console = context.tree.get::<Console>(console).unwrap();
        console.on_output(output);
    })
}

#[test]
fn the_console_takes_the_keyboard_while_it_is_showing() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, vec![ctrl("o").into(), Action::call(|_| {})]).unwrap();
    assert_eq!(app.context.tree.focused(), Some(shell(&app).console));
}

/// To exactly the widget that had it -- activating a window restores it.
#[test]
fn hiding_the_console_gives_the_keyboard_back() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let focus_right = Action::call(|context| {
        let root = context.tree.root().unwrap();
        let manager = context.tree.get::<Shell>(root).unwrap().manager;
        let right = context.tree.get::<Manager>(manager).unwrap().right;
        context.tree.focus(right);
    });
    run_app(
        &mut app,
        vec![
            focus_right,
            ctrl("o").into(),
            ctrl("o").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert_eq!(app.context.tree.focused(), Some(manager(&app).right));
}

#[test]
fn the_console_reports_the_childs_cursor() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            running(),
            show_console_with(b"hello: "),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    // Stopping stopped the shell, which is no longer running anything.
    console(&app).busy.set(true);
    // Seven characters in, on the first line of the console's own area.
    assert_eq!(console(&app).cursor_position(), Some((7, 0)));
    // The console starts one row down, under the menu bar.
    assert_eq!(app.cursor(), Some((7, 1, "default".to_string())));
}

#[test]
fn the_terminals_cursor_is_placed_where_the_child_put_it() {
    let (_directory, root) = fixture();
    let terminal = FakeTerminal::new(80, 24);
    let mut app = quiet_navigator_on(&root, &terminal);
    run_app(
        &mut app,
        vec![
            running(),
            show_console_with(b"hello: "),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert!(
        terminal
            .state()
            .painted()
            .contains(&format!("\x1b[2;8H{SHOW_CURSOR}"))
    );
}

/// The panel holds the keyboard and has no caret; what it declines is typed
/// on the line, so that is where the terminal's cursor goes.
#[test]
fn the_caret_is_on_the_command_line_while_the_panels_are_up() {
    let (_directory, root) = fixture();
    let terminal = FakeTerminal::new(80, 24);
    let mut app = quiet_navigator_on(&root, &terminal);
    let mut actions = typed("l");
    actions.push(Action::call(|_| {}));
    run_app(&mut app, actions).unwrap();
    let prompt = command_line(&app).shown_prompt().chars().count() as i32;
    // "default": the user's own cursor shape, as at any other shell prompt.
    assert_eq!(app.cursor(), Some((prompt + 1, 22, "default".to_string())));
    assert!(
        terminal
            .state()
            .painted()
            .contains(&format!("\x1b[23;{}H{SHOW_CURSOR}", prompt + 2))
    );
}

#[test]
fn the_idle_console_leaves_the_caret_to_the_command_line() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![show_console_with(b"hello: "), Action::call(|_| {})],
    )
    .unwrap();
    assert_eq!(console(&app).cursor_position(), None);
    assert_eq!(app.cursor().map(|(_, y, _)| y), Some(22));
}

#[test]
fn the_console_reports_no_cursor_while_it_is_scrolled_back() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let lines: &'static [u8] = Box::leak(sixty_lines().into_boxed_slice());
    run_app(
        &mut app,
        vec![
            running(),
            show_console_with(lines),
            on_console(|console| console.scroll_back()),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert!(console(&app).screen.borrow().scrolled_back());
    console(&app).busy.set(true); // as it was before the stop
    // The rows on screen are history; the live cursor means nothing among
    // them -- and the program still has the keys, so the line gets no caret.
    assert_eq!(console(&app).cursor_position(), None);
    assert_eq!(app.cursor(), None);
}

#[test]
fn a_hidden_child_cursor_is_not_drawn() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    // The child hides its own cursor.
    run_app(
        &mut app,
        vec![
            running(),
            show_console_with(b"\x1b[?25l"),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    console(&app).busy.set(true); // as it was before the stop
    assert_eq!(console(&app).cursor_position(), None);
}

// -- who owns which key -------------------------------------------------------

/// A paste, or fast typing: both events are dispatched before any effect
/// runs, so a focus handover queued as an effect would still be pointing at
/// the panels when the second key is routed.
#[test]
fn ctrl_o_and_the_key_behind_it_arrive_in_one_batch() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let x = KeyEvent {
        char: Some('x'),
        ..key("x")
    };
    run_app(
        &mut app,
        vec![
            running(),
            on_console(|console| *console.typed.borrow_mut() = Some(Vec::new())),
            Action::Batch(vec![Event::Key(ctrl("o")), Event::Key(x)]),
        ],
    )
    .unwrap();
    assert_eq!(
        console(&app).typed.borrow().clone().unwrap(),
        [b"x".to_vec()]
    );
    assert_eq!(left(&app).cursor.get(), 0);
}

/// Nothing to type at, and the panels are behind it showing nothing -- a key
/// that fell through would move a cursor the user cannot see.
#[test]
fn the_console_swallows_keys_it_has_no_child_for() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            ctrl("o").into(),
            running(),
            key("down").into(),
            key("down").into(),
        ],
    )
    .unwrap();
    assert!(!console(&app).is_running());
    assert_eq!(left(&app).cursor.get(), 0);
}

pub(super) fn alt_x() -> KeyEvent {
    KeyEvent {
        char: Some('x'),
        alt: true,
        ..key("x")
    }
}

#[test]
fn alt_x_quits_from_the_panels() {
    let (_directory, root) = fixture();
    // About the key, not the question *Exit confirmation* asks.
    crate::settings::shared().confirmations.exit.set(false);
    let mut app = navigator(&root);
    let alive = Arc::new(Mutex::new(Vec::new()));
    let seen = alive.clone();
    run_app(
        &mut app,
        vec![
            alt_x().into(),
            Action::call(move |context| seen.lock().unwrap().push(context.is_running())),
        ],
    )
    .unwrap();
    // The loop stopped after Alt+X's batch, so the probe never ran.
    assert!(alive.lock().unwrap().is_empty());
    assert!(!app.is_running());
}

/// It used to be `Manager`'s, so closing the window took the key with it.
#[test]
fn alt_x_quits_once_the_file_manager_is_closed() {
    let (_directory, root) = fixture();
    crate::settings::shared().confirmations.exit.set(false);
    let mut app = quiet_navigator(&root);
    let ctrl_f4 = ctrl("f4");
    let alive = Arc::new(Mutex::new(Vec::new()));
    let seen = alive.clone();
    run_app(
        &mut app,
        vec![
            ctrl_f4.into(),
            Action::call(|_| {}),
            alt_x().into(),
            Action::call(move |context| seen.lock().unwrap().push(context.is_running())),
        ],
    )
    .unwrap();
    let manager = shell(&app).manager;
    assert_eq!(app.context.tree.parent(manager), None);
    // The loop stopped after Alt+X's batch, so the probe never ran: run_app
    // exits by itself once the actions are done, so `is_running` alone
    // would pass without the key doing anything.
    assert!(alive.lock().unwrap().is_empty());
    assert!(!app.is_running());
}

/// It is a desktop key rather than a global one: with the console up over
/// the windows it is a keystroke like any other.
#[test]
fn alt_x_goes_to_the_child_from_the_console() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let alive = Arc::new(Mutex::new(Vec::new()));
    let seen = alive.clone();
    run_app(
        &mut app,
        vec![
            ctrl("o").into(),
            running(),
            on_console(|console| *console.typed.borrow_mut() = Some(Vec::new())),
            alt_x().into(),
            // run_app exits the application itself once the actions are
            // done, so "still running" has to be read while it still is.
            Action::call(move |context| seen.lock().unwrap().push(context.is_running())),
        ],
    )
    .unwrap();
    assert_eq!(*alive.lock().unwrap(), [true]);
    assert_eq!(
        console(&app).typed.borrow().clone().unwrap(),
        [b"\x1bx".to_vec()]
    );
}

/// Reached through the tree now, not from the application hook: nothing is
/// focused while the panels are up, so the root widget is offered the key.
#[test]
fn the_desktop_owns_the_panel_keys() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![key("down").into()]).unwrap();
    assert_eq!(left(&app).cursor.get(), 1);
}

/// The command a binding asks for, if it is a `T`.
fn bound<T: 'static>(binding: &Binding) -> Option<&T> {
    (&**binding as &dyn Any).downcast_ref::<T>()
}

/// The application's table is consulted before any widget's, so what it
/// binds is kept from the whole tree -- the ways in and out of the console
/// and of Navigator, and the two commands that are nobody's panel's.
#[test]
fn the_application_keeps_only_what_is_global() {
    let (_directory, root) = fixture();
    let app = quiet_navigator(&root);
    let table = app.context.tree.application_keys();
    let keys: BTreeSet<&str> = table.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            "ctrl+o",
            "ctrl+f3",
            "f1",
            "f10",
            "alt+x",
            // Show/hide a side: the console's too, as DN's user screen took them.
            "ctrl+f1",
            "ctrl+f2",
            // File Edit History and File View History: Utilities, nobody's panel's.
            "alt+pageup",
            "alt+pagedown",
            // Utilities > Character table, for the command line; the SmartPad.
            "ctrl+b",
            "alt+q",
            // The command line's, while it has text; the panel's otherwise.
            "enter",
            "home",
            "end",
            "tab",
        ])
    );
    assert!(bound::<ToggleConsole>(&table["ctrl+o"]).is_some());
    assert!(bound::<Help>(&table["f1"]).is_some());
    assert!(bound::<OpenMenu>(&table["f10"]).is_some());
    assert_eq!(
        bound::<Quit>(&table["alt+x"]),
        Some(&Quit { desktop: true })
    );
}

/// A child block compiles to `insert(tree, frame)`, so that has to work.
///
/// It did not: the path was a required argument, which would have kept the
/// panel out of any document and the desktop out of markup for a reason
/// nothing had written down.  A panel built this way lists the working
/// directory until a `path:` binding arrives.
#[test]
fn a_panel_can_be_built_the_way_markup_builds_one() {
    let (_directory, root) = fixture();
    let mut tree = Tree::new();
    let id = Panel::insert(
        &mut tree,
        Frame {
            width: 40,
            height: 20,
            ..Frame::default()
        },
    );
    settle();
    let built = tree.get::<Panel>(id).unwrap();
    assert_eq!(built.path.get(), PathBuf::from("."));
    assert_eq!(tree.geometry(id).width.get(), 40);
    // And the ordinary spelling is untouched.
    assert_eq!(panel(&root).0.path.get(), root);
}

// -- the desktop, frozen -----------------------------------------------------

/// Every cell of the desktop, as its character and its style runs.
///
/// Characters alone would miss a colour regression and a whole `Style` per
/// cell would be unreadable, so each row is its text followed by the style
/// runs underneath it -- Python's `desktop_dump`, to the character, so the
/// fixture is Python's own.
fn desktop_dump(tree: &Tree, root: WidgetId, width: i32, height: i32) -> String {
    let colour = |colour: Option<navkit::style::Color>| match colour {
        None => "None".to_string(),
        Some(navkit::style::Color::Indexed(index)) => index.to_string(),
        Some(navkit::style::Color::Rgb(red, green, blue)) => format!("({red}, {green}, {blue})"),
    };
    let mut buffer = ScreenBuffer::new(width, height, DEFAULT_STYLE);
    tree.render_tree(root, &mut buffer);
    let mut lines = Vec::new();
    for y in 0..height {
        let mut chars = String::new();
        let mut runs: Vec<(String, usize)> = Vec::new();
        for x in 0..width {
            let cell = buffer.get(x, y);
            chars.push_str(if cell.text.is_empty() {
                " "
            } else {
                &cell.text
            });
            let style = cell.style;
            let spec = format!(
                "{},{},{}",
                colour(style.fg),
                colour(style.bg),
                u8::from(style.bold)
            );
            match runs.last_mut() {
                Some((last, count)) if *last == spec => *count += 1,
                _ => runs.push((spec, 1)),
            }
        }
        let runs: Vec<String> = runs
            .into_iter()
            .map(|(spec, count)| format!("{spec}x{count}"))
            .collect();
        lines.push(format!("{}\n  | {}", chars.trim_end(), runs.join(" ")));
    }
    lines.join("\n") + "\n"
}

/// The frame this refactor may not change, captured before it started.
///
/// `manager.nml`'s conversion was proved by comparing escape streams on a pty
/// -- a one-off between two commits.  This is the same guarantee in a form the
/// suite can run on every change: Python's fixture, captured from the tree as
/// it was, compared against what this tree paints now.
///
/// The panels list `.` from inside the fixture directory, so their titles are
/// `.` and not a temporary path whose length changes what the title clips to.
/// A process has one working directory and tests run in parallel, so the
/// desktop is painted by the ignored test below in a process of its own,
/// started there -- where Python's test monkeypatches `chdir`.
///
/// It has changed once, deliberately: when the file manager became a window
/// on a desktop, the fixture gained exactly its two icons -- `[■]` on the
/// left panel's top edge and `[↕]` on the right's -- and not one other cell,
/// which is what the conversion was checked against.  And once more when
/// the clock arrived: the last five cells of the menu bar, pinned to `12:34`
/// so the fixture does not depend on when it runs.  And once more when the
/// key bar began reading its captions off the key tables: the same ten
/// captions, with every one whose command has no handler yet in the status
/// line's *Disabled* colour -- the bottom row's styles, and nothing else.
/// That is also why this runs under `Navigator`: F1, F9 and F10 are the
/// application's keys.  And once more when F3 got its viewer: *View* left
/// the *Disabled* colour, and the key bar's styles are the only thing that
/// moved.  And once more, the same way, when F4 got its editor.  And once
/// more when rows took their file type's colour: `one.txt` and `two.txt` are
/// documents, and their two rows' styles are all that moved.  And once more
/// when F5 and F6 got the copy: *Copy* and *Ren* left the *Disabled* colour,
/// the key bar's styles again the only thing that moved.  And once more,
/// the same way, when F8 got the delete.  And once more when the prompt
/// dropped DOS's `>` for a POSIX shell's `$`: `.>` became `.$`, and nothing
/// else moved.  And once more when F2 got the user menu: *User* left the
/// *Disabled* colour, the key bar's styles the only line that moved.
#[test]
fn the_desktop_paints_what_it_has_always_painted() {
    let directory = TempDir::new().unwrap();
    fs::create_dir(directory.path().join("alpha")).unwrap();
    fs::create_dir(directory.path().join("beta")).unwrap();
    fs::write(directory.path().join("one.txt"), "").unwrap();
    fs::write(directory.path().join("two.txt"), "").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::the_desktop_painted_in_the_current_directory",
        ])
        .args(["--ignored", "--test-threads=1", "--nocapture"])
        .current_dir(directory.path())
        .env("NAVKIT_DESKTOP_DUMP", directory.path().join("dump.txt"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("1 passed"), "{stdout}");
    let dump = fs::read_to_string(directory.path().join("dump.txt")).unwrap();
    let golden = include_str!("../tests/fixtures/desktop-80x24.txt");
    assert!(dump == golden, "the desktop changed:\n{dump}");
}

/// Only meaningful in the directory the test above starts it in.
#[test]
#[ignore = "run in a fresh process by the_desktop_paints_what_it_has_always_painted"]
fn the_desktop_painted_in_the_current_directory() {
    let target = std::env::var("NAVKIT_DESKTOP_DUMP").expect("started by the test above");
    let mut app = Navigator::application(PathBuf::from("."), PathBuf::from("."), default_scheme())
        .unwrap()
        .with_terminal(FakeTerminal::new(80, 24));
    let clock = shell(&app).clock;
    app.context.tree.get_mut::<Clock>(clock).unwrap().now = || (12, 34);
    let dump = Arc::new(Mutex::new(String::new()));
    let into = dump.clone();
    let actions = (0..7)
        .map(|_| Action::call(|_| {}))
        .chain([Action::call(move |context| {
            let root = context.tree.root().expect("a desktop");
            *into.lock().unwrap() = desktop_dump(&context.tree, root, 80, 24);
        })])
        .collect();
    run_app(&mut app, actions).unwrap();
    fs::write(target, dump.lock().unwrap().as_str()).unwrap();
}

// -- the first dialog wired into the application -----------------------------

/// Characters typed one at a time, as the keyboard sends them.
fn typed(text: &str) -> Vec<Action> {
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

/// The library, end to end, in the real desktop.
///
/// Everything the widget library is for happens in this one path: a handler
/// *starts* a dialog rather than waiting for one, the dialog paints while the
/// loop keeps running, the keyboard goes into its input line, Enter accepts,
/// the answer comes back out of `execute` into the task, and the focus lands
/// back on the panel because the mount walks put it there.
#[test]
fn f7_makes_a_directory() {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let terminal = FakeTerminal::new(80, 24);
    let mut app = Navigator::application(root.clone(), root.clone(), default_scheme())
        .unwrap()
        .with_terminal(terminal.clone());
    let seen = Arc::new(Mutex::new((false, false, false)));
    let (opened, back) = (seen.clone(), seen.clone());
    let probe = terminal.clone();
    let mut actions = vec![
        key("f7").into(),
        Action::call(move |context| {
            // Painted *before* anything answers it, which is the whole rule.
            let painted = probe
                .state()
                .frames
                .last()
                .is_some_and(|frame| frame.contains("Make directory"));
            let tree = &context.tree;
            let is_mkdir = tree
                .modal()
                .is_some_and(|modal| tree.get::<MkdirDialog>(modal).is_some());
            let is_input = tree
                .focused()
                .is_some_and(|id| tree.get::<InputLine>(id).is_some());
            let mut seen = opened.lock().unwrap();
            (seen.0, seen.1) = (painted, is_mkdir && is_input);
        }),
    ];
    actions.extend(typed("reports"));
    actions.push(key("enter").into());
    actions.push(Action::call(|_| {}));
    actions.push(Action::call(|_| {}));
    actions.push(Action::call(move |context| {
        let tree = &context.tree;
        back.lock().unwrap().2 = tree
            .focused()
            .is_some_and(|id| tree.get::<Panel>(id).is_some());
    }));
    run_app(&mut app, actions).unwrap();
    let (painted, opened, came_back) = *seen.lock().unwrap();
    assert!(painted, "the dialog was not painted before it was answered");
    assert!(
        opened,
        "F7 did not open a MkdirDialog with the keyboard in its line"
    );
    assert!(
        root.join("reports").is_dir(),
        "the directory was not created"
    );
    assert!(
        names(left(&app)).contains(&"reports".to_string()),
        "the panel did not rescan"
    );
    assert!(came_back, "the keyboard did not come back");
}

#[test]
fn escaping_f7_makes_nothing() {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let mut app = navigator(&root);
    let mut actions = vec![key("f7").into()];
    actions.extend(typed("nope"));
    actions.push(key("escape").into());
    actions.push(Action::call(|_| {}));
    run_app(&mut app, actions).unwrap();
    assert_eq!(app.context.tree.modal(), None);
    assert!(!root.join("nope").exists());
}

// -- the file manager is a window --------------------------------------------

/// An application hook runs before the modal routing, so it has to ask.
#[test]
fn ctrl_o_and_f10_wait_while_a_dialog_is_open() {
    let directory = TempDir::new().unwrap();
    let mut app = quiet_navigator(directory.path());
    let seen = Arc::new(Mutex::new(None));
    let into = seen.clone();
    run_app(
        &mut app,
        vec![
            key("f7").into(),
            Action::call(|_| {}),
            ctrl("o").into(),
            key("f10").into(),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let is_mkdir = tree
                    .modal()
                    .is_some_and(|modal| tree.get::<MkdirDialog>(modal).is_some());
                let root = tree.root().unwrap();
                let console_visible = tree.get::<Shell>(root).unwrap().console_visible.get();
                *into.lock().unwrap() = Some((is_mkdir, context.is_running(), console_visible));
            }),
        ],
    )
    .unwrap();
    let (is_mkdir, running, console_visible) = seen.lock().unwrap().unwrap();
    assert!(is_mkdir);
    assert!(running && !console_visible);
}

#[test]
fn closing_the_file_manager_leaves_the_console() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let ctrl_f4 = ctrl("f4");
    run_app(
        &mut app,
        vec![ctrl_f4.into(), Action::call(|_| {}), Action::call(|_| {})],
    )
    .unwrap();
    let shell_id = app.hooks.shell;
    let tree = &mut app.context.tree;
    let shell = tree.get::<Shell>(shell_id).unwrap();
    let (manager, console, console_visible) = (shell.manager, shell.console, shell.console_visible);
    assert_eq!(tree.parent(manager), None);
    assert!(console_visible.get());
    assert_eq!(tree.focused(), Some(console));
    // And Ctrl+O has no windows to bring back.
    Shell::toggle_console(tree, shell_id);
    assert!(console_visible.get());
}

#[test]
fn dragging_the_restored_file_manager_moves_both_panels() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let zoom = press(80 - 5, 1, MouseButton::Left);
    let start = Arc::new(Mutex::new((0, 0)));
    let into = start.clone();
    let drag = Action::call(move |context| {
        // Restored now: take hold of the left panel's title and pull.
        let root = context.tree.root().unwrap();
        let manager = context.tree.get::<Shell>(root).unwrap().manager;
        let frame = context.tree.frame(manager);
        let (x, y) = (frame.x, frame.y);
        *into.lock().unwrap() = (x, y);
        let grab = press(x + 10, 1 + y, MouseButton::Left);
        let pulled = MouseClickEvent {
            x: x + 13,
            y: 1 + y + 2,
            action: MouseAction::Move,
            ..grab
        };
        let released = MouseClickEvent {
            action: MouseAction::Release,
            ..pulled
        };
        for event in [grab, pulled, released] {
            context.waker().post(Event::MouseClick(event));
        }
    });
    let released = MouseClickEvent {
        action: MouseAction::Release,
        ..zoom
    };
    run_app(
        &mut app,
        vec![
            zoom.into(),
            released.into(),
            Action::call(|_| {}),
            drag,
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let (x, y) = *start.lock().unwrap();
    let manager = shell(&app).manager;
    let tree = &app.context.tree;
    assert!(
        !tree
            .find::<navml::widgets::window::Window>(manager)
            .unwrap()
            .zoomed
            .get()
    );
    let frame = tree.frame(manager);
    assert_eq!((frame.x, frame.y), (x + 3, y + 2));
    assert_eq!(
        tree.frame(manager_of(tree, app.hooks.shell).right).x,
        frame.width / 2
    );
    let buffer = desktop(&mut app);
    // The console shows around the window now, and the panels moved with it.
    let row: Vec<char> = row_of(&buffer, 1 + y + 2).chars().collect();
    assert!("╔┌".contains(row[(x + 3) as usize]), "{row:?}");
}

// -- the clock ---------------------------------------------------------------

#[test]
fn the_clock_sits_in_the_top_right_corner() {
    let (_directory, root) = fixture();
    let app = navigator(&root);
    let clock = shell(&app).clock;
    assert!(app.context.tree.get::<Clock>(clock).is_some());
    let frame = app.context.tree.frame(clock);
    assert_eq!((frame.x, frame.y, frame.width, frame.height), (75, 0, 5, 1));
}

#[test]
fn the_clock_shows_24_hour_time_and_blinks_its_colon() {
    let mut tree = Tree::new();
    let id = Clock::insert(&mut tree, Frame::default());
    let clock = tree.get_mut::<Clock>(id).unwrap();
    clock.now = || (17, 5);
    assert_eq!(clock.text(), "17:05");
    clock.blink.set(false);
    assert_eq!(clock.text(), "17 05");
}

#[test]
fn the_clock_blinks_every_half_second() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let clock = shell(&app).clock;
    let (tick, blink) = {
        let on = app.context.tree.get::<Clock>(clock).unwrap();
        (on.tick, on.blink)
    };
    assert_eq!(
        app.context.tree.get::<Timer>(tick).unwrap().interval.get(),
        500
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let on = context.tree.get::<Clock>(clock).unwrap();
            into.lock().unwrap().push(on.blink.get());
        })],
    )
    .unwrap();
    // One tick of its timer flips it, and the next flips it back.
    let mut seen = seen.lock().unwrap().clone();
    for _ in 0..2 {
        awaited(app.context.tree.emit(tick, TimerEvent));
        seen.push(blink.get());
    }
    assert_eq!(seen, [true, false, true]);
}

// -- the panel's scrollbar ---------------------------------------------------

fn bar(panel: &Mounted) -> (Frame, &ScrollBar) {
    let bar = panel.bar;
    (
        panel.tree.frame(bar),
        panel.tree.get::<ScrollBar>(bar).unwrap(),
    )
}

#[test]
fn a_panel_that_fits_shows_no_scrollbar() {
    let (_directory, root) = fixture();
    let (panel, _) = panel(&root);
    assert!(panel.items.with(Vec::len) as i32 <= panel.rows.get());
    assert!(!bar(&panel).0.visible);
}

#[test]
fn a_long_listing_shows_the_scrollbar_on_the_right_frame() {
    let (_directory, root) = many_files(60);
    let (panel, _) = panel(&root);
    let (frame, scroll_bar) = bar(&panel);
    assert!(frame.visible);
    assert_eq!(
        (frame.x, frame.y, frame.width, frame.height),
        (39, 1, 1, 18)
    );
    // Turbo Vision's rule: the bar's value is the cursor, not the scroll.
    let count = panel.items.with(Vec::len) as i32;
    assert_eq!(
        (scroll_bar.value.get(), scroll_bar.maximum.get()),
        (0, count - 1)
    );
    panel.cursor.set(45);
    settle();
    assert_eq!(bar(&panel).1.value.get(), 45);

    let mut buffer = ScreenBuffer::new(40, 20, DEFAULT_STYLE);
    panel.tree.render_tree(panel.id, &mut buffer);
    let column: Vec<String> = (1..19)
        .map(|y| buffer.get(39, y).text.to_string())
        .collect();
    assert_eq!((column[0].as_str(), column[17].as_str()), ("▲", "▼"));
}

#[test]
fn working_the_scrollbar_moves_the_cursor_and_the_scroll_follows() {
    let (_directory, root) = many_files(60);
    let (mut panel, _) = panel(&root);
    let id = panel.id;
    // A click on the bottom arrow asks for one more; on the track below the
    // thumb, a page more.  In the panel's coordinates: the bar is column 39
    // from row 1.
    awaited(
        panel
            .tree
            .dispatch_mouse(id, &press(39, 1 + 17, MouseButton::Left)),
    );
    settle();
    assert_eq!(panel.cursor.get(), 1);
    awaited(
        panel
            .tree
            .dispatch_mouse(id, &press(39, 1 + 10, MouseButton::Left)),
    );
    settle();
    assert_eq!(panel.cursor.get(), 1 + panel.page());
    let (scroll, cursor, rows) = (panel.scroll.get(), panel.cursor.get(), panel.rows.get());
    assert!(scroll <= cursor && cursor < scroll + rows);
}

// -- the key bar reads the key tables ------------------------------------------

/// DOS Navigator's own file-panel status line, `StatusDef hcFilePanel`.
const STATUS: &str =
    " F1 Help  F2 User  F3 View  F4 Edit  F5 Copy  F6 Ren  F7 MkDir  F8 Del  F10 Menu";

/// The status line's items, read on the loop: each title, and whether its
/// command can run.
type Captions = Arc<Mutex<Vec<(String, bool)>>>;

/// Read [`Captions`] on the loop.
fn key_bar(seen: Captions) -> Action {
    Action::call(move |context| {
        let tree = &context.tree;
        let root = tree.root().unwrap();
        let width = tree
            .geometry(tree.get::<Shell>(root).unwrap().keybar)
            .width
            .get();
        *seen.lock().unwrap() = KeyBar::items(tree, width)
            .into_iter()
            .map(|item| {
                (
                    item.command.title().to_string(),
                    tree.command_enabled(&*item.command),
                )
            })
            .collect();
    })
}

/// The column of `text` in the status line.
fn status_column(text: &str) -> i32 {
    STATUS.find(text).unwrap() as i32
}

#[test]
fn the_key_bar_is_dos_navigators_status_line() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(&mut app, vec![]).unwrap();
    assert_eq!(row_of(&desktop(&mut app), 23).trim_end(), STATUS);
}

#[test]
fn the_key_bar_greys_what_nobody_can_run_yet() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(&mut app, vec![key_bar(seen.clone())]).unwrap();
    // The user menu, View, Edit, MkDir and the menu work; the rest wait on
    // something.  Python's test kept Edit out until `f43ce4387` "Tests fix",
    // failing at the commit that made F4 work.
    let enabled: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, on)| *on)
        .map(|(title, _)| title.clone())
        .collect();
    assert_eq!(enabled, ["User", "View", "Edit", "MkDir", "Menu"]);
}

#[test]
fn the_key_bar_follows_the_keyboard_into_the_console() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(&mut app, vec![ctrl("o").into(), key_bar(seen.clone())]).unwrap();
    // The panel keys are the file manager's, and the console has the keyboard.
    let shown: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(t, _)| t.clone())
        .collect();
    assert_eq!(shown, ["Help", "Menu"]);
}

#[test]
fn a_click_on_an_item_asks_for_its_command() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            press(status_column("F10"), 23, MouseButton::Left).into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert_eq!(main_menu(&app).base.current.get(), 0);
}

#[test]
fn a_click_on_a_greyed_caption_does_nothing_and_goes_nowhere() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            press(status_column("F3"), 23, MouseButton::Left).into(),
            Action::call(move |context| {
                probe
                    .lock()
                    .unwrap()
                    .push((context.is_running(), context.tree.modal().is_none()));
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, true)]);
}

/// The same line while each modifier is held: the `-`, `+` and `:` items of
/// `StatusDef hcFilePanel`, the function keys first, then the letters nearest
/// table first -- the file manager's, the desktop's Zoom and Close, the
/// application's.  The Ctrl row has room for *Show* since Ctrl+K's
/// `descript.ion` *Desc* went; the Shift row lost *Phones* and *Reanimate*
/// the same way.  The Alt row closes before *Exit*: E Attr, which DN's row
/// did not carry, takes its room.
const ALT_STATUS: &str =
    " F6 Ren  F7 Find  B Sort  C Drive  S Setup  L List  R Re-read  E Attr  Z Zoom";
const CTRL_STATUS: &str =
    " F3 New Manager  F4 Close  F6 Calc  F9 Print  L Info  T Tree  Q Preview  Y Show";
const SHIFT_STATUS: &str = " F1 Arc  F2 Ext  F4 Edit...  F5 SymLnk  F8 Del";

/// Row `y` of the screen, painted on the loop.
fn screen_row(context: &mut AppContext, y: i32) -> String {
    let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
    let root = context.tree.root().unwrap();
    context.tree.layout(root, 80, 24);
    settle();
    context.tree.render_tree(root, &mut buffer);
    row_of(&buffer, y).trim_end().to_string()
}

fn holding(names: &[&str]) -> Action {
    Event::Modifiers(ModifiersEvent {
        modifiers: Modifiers::of(names),
    })
    .into()
}

#[test]
fn a_held_modifier_swaps_the_key_bar_for_its_row() {
    for (held, expected) in [
        (&["alt"], ALT_STATUS),
        (&["ctrl"], CTRL_STATUS),
        (&["shift"], SHIFT_STATUS),
    ] {
        let (_directory, root) = fixture();
        let mut app = navigator(&root);
        let rows = Arc::new(Mutex::new(Vec::new()));
        let (during, after) = (rows.clone(), rows.clone());
        run_app(
            &mut app,
            vec![
                holding(held),
                Action::call(move |context| during.lock().unwrap().push(screen_row(context, 23))),
                holding(&[]),
                Action::call(move |context| after.lock().unwrap().push(screen_row(context, 23))),
            ],
        )
        .unwrap();
        assert_eq!(*rows.lock().unwrap(), [expected, STATUS], "{held:?}");
    }
}

#[test]
fn the_ctrl_row_greys_what_is_not_written_and_not_what_is() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let enabled = Arc::new(Mutex::new(Vec::new()));
    let probe = enabled.clone();
    run_app(
        &mut app,
        vec![
            holding(&["ctrl"]),
            Action::call(move |context| {
                let tree = &context.tree;
                probe.lock().unwrap().extend(
                    KeyBar::items(tree, 80)
                        .into_iter()
                        .filter(|item| tree.command_enabled(&*item.command))
                        .map(|item| item.command.title().to_string()),
                );
            }),
        ],
    )
    .unwrap();
    let enabled = enabled.lock().unwrap();
    assert!(!enabled.contains(&"Print".to_string()));
    assert_eq!(
        *enabled,
        [
            "New Manager",
            "Close",
            "Calc",
            "Info",
            "Tree",
            "Preview",
            "Show"
        ]
    );
}

#[test]
fn a_click_on_a_held_row_runs_that_row_s_command() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let counts = Arc::new(Mutex::new(Vec::new()));
    let (before, after) = (counts.clone(), counts.clone());
    let count = |context: &AppContext| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        Desktop::windows(tree, shell.desktop).len()
    };
    let x = CTRL_STATUS.find("F3").unwrap() as i32;
    run_app(
        &mut app,
        vec![
            Action::call(move |context| before.lock().unwrap().push(count(context))),
            holding(&["ctrl"]),
            press(x, 23, MouseButton::Left).into(),
            Action::call(move |context| after.lock().unwrap().push(count(context))),
        ],
    )
    .unwrap();
    let counts = counts.lock().unwrap();
    assert_eq!(counts[1], counts[0] + 1);
}

/// Python's `Hex`: a window's own F4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hex;

impl CustomEvent for Hex {}

impl navkit::commands::Command for Hex {
    fn title(&self) -> &'static str {
        "Hex"
    }
}

/// Python's `Editor(Window)` with `keys = {"f4": Hex}` and an `on_hex`.
struct Editor {
    window: Window,
}

impl Widget for Editor {
    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.window)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.window)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.window.render(frame, surface);
    }

    fn keys(&self) -> Vec<(&'static str, navkit::commands::Binding)> {
        vec![("f4", navkit::commands::binding(Hex))]
    }

    fn handles(&self) -> Vec<EventType> {
        vec![EventType::of::<Hex>()]
    }

    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        handled(event.downcast_ref::<Hex>().is_some())
    }
}

#[test]
fn a_window_s_own_function_key_takes_the_bar() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let rows = Arc::new(Mutex::new(Vec::new()));
    let probe = rows.clone();
    run_app(
        &mut app,
        vec![
            Action::call(|context| {
                let tree = &mut context.tree;
                let frame = Frame {
                    width: 20,
                    height: 5,
                    ..Frame::default()
                };
                let editor = tree.insert_building(frame, |tree, id, geometry| Editor {
                    window: Window::build(tree, id, geometry),
                });
                tree.geometry(editor).can_focus.set(true);
                let desktop = tree.get::<Shell>(tree.root().unwrap()).unwrap().desktop;
                Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, editor));
                tree.focus(editor);
            }),
            Action::call(move |context| probe.lock().unwrap().push(screen_row(context, 23))),
        ],
    )
    .unwrap();
    let rows = rows.lock().unwrap();
    assert!(
        rows[0].contains(" F4 Hex ") && !rows[0].contains("Edit"),
        "{}",
        rows[0]
    );
}

#[test]
fn alt_x_is_vetoed_while_a_program_is_over_the_windows() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let answers = Arc::new(Mutex::new(Vec::new()));
    let ask = |quit: Quit| {
        let answers = answers.clone();
        Action::call(move |context| {
            answers
                .lock()
                .unwrap()
                .push(context.tree.command_enabled(&quit));
        })
    };
    run_app(
        &mut app,
        vec![
            ask(Quit { desktop: true }),
            ctrl("o").into(),
            // Idle, the console is only showing output: Alt+X still quits.
            ask(Quit { desktop: true }),
            running(),
            ask(Quit { desktop: true }),
            // Every command is the program's while it runs, the menu's Exit too.
            ask(Quit::default()),
        ],
    )
    .unwrap();
    assert_eq!(*answers.lock().unwrap(), [true, true, false, false]);
}

// -- DOS Navigator's main menu -------------------------------------------------

/// A letter typed: the key and the character it produced.
fn letter_key(letter: char) -> KeyEvent {
    KeyEvent {
        char: Some(letter),
        ..key(&letter.to_string())
    }
}

fn main_menu(app: &Application<Navigator>) -> &MainMenu {
    app.context.tree.get::<MainMenu>(shell(app).menu).unwrap()
}

/// The entry reached by following `captions` down the menu tree.
fn menu_entry(tree: &Tree, menu: WidgetId, captions: &[&str]) -> WidgetId {
    let mut node = menu;
    for caption in captions {
        // A bar's entries with the active window's spliced in; a submenu's
        // own.
        node = MenuBar::entries(tree, node)
            .into_iter()
            .find(|&entry| parse_shortcut(&sub_menu::text_of(tree, entry)).0 == *caption)
            .unwrap_or_else(|| panic!("no entry {caption}"));
    }
    node
}

#[test]
fn the_menu_is_dos_navigators_own() {
    let (_directory, root) = fixture();
    let app = navigator(&root);
    let tree = &app.context.tree;
    let bar: Vec<String> = MenuBar::entries(tree, shell(&app).menu)
        .into_iter()
        .map(|entry| parse_shortcut(&sub_menu::text_of(tree, entry)).0)
        .collect();
    assert_eq!(
        bar,
        [
            "≡",
            "File",
            "Disk",
            "Utilities",
            "Panel",
            "Manager",
            "Options",
            "Window"
        ]
    );
}

#[test]
fn the_menu_makes_a_directory_like_f7_does() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            key("f10").into(),
            letter_key('f').into(),
            letter_key('m').into(),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let is_mkdir = tree
                    .modal()
                    .is_some_and(|modal| tree.get::<MkdirDialog>(modal).is_some());
                probe.lock().unwrap().push(is_mkdir);
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn alt_letter_drops_its_menu_from_the_panels() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    let alt_d = KeyEvent {
        alt: true,
        ..letter_key('d')
    };
    run_app(
        &mut app,
        vec![
            alt_d.into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let root = tree.root().unwrap();
                let menu = tree.get::<Shell>(root).unwrap().menu;
                let current = tree.find::<MenuBar>(menu).unwrap().current.get();
                let boxes = MenuSession::boxes(tree, tree.modal().unwrap()).len();
                probe.lock().unwrap().push((current, boxes));
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(2, 1)]); // Disk, dropped
}

#[test]
fn a_bound_entry_shows_its_live_key_and_an_unbound_one_dos_navigators() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let manager = tree.get::<Manager>(shell.manager).unwrap();
            let behind = Some(manager.left);
            let captions: Vec<String> = [
                &["File", "Make directory"][..], // bound: F7
                &["File", "Exit"],               // unbound Quit::default(): the original's
                &["Panel", "Re-read"],           // bound twice: the first binding
                &["Window", "Zoom"],             // the desktop's table
                &["Utilities", "Calculator"],    // bound, and the screen handles it
            ]
            .iter()
            .map(|path| key_caption(tree, menu_entry(tree, shell.menu, path), behind))
            .collect();
            *probe.lock().unwrap() = captions;
        })],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        ["F7", "Alt-X", "Alt-R", "Alt-Z", "Ctrl-F6"]
    );
}

#[test]
fn only_entries_with_a_handler_behind_them_are_enabled() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let behind = Some(tree.get::<Manager>(shell.manager).unwrap().left);
            let file = menu_entry(tree, shell.menu, &["File"]);
            *probe.lock().unwrap() = sub_menu::entries(tree, file)
                .into_iter()
                .filter(|&entry| {
                    sub_menu::kind_of(tree, entry) != Some(sub_menu::Entry::Line)
                        && MenuBox::enabled(tree, entry, behind)
                })
                .map(|entry| parse_shortcut(&sub_menu::text_of(tree, entry)).0)
                .collect::<Vec<_>>();
        })],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        ["View", "Edit", "Find...", "Make directory", "Exit"]
    );
}

/// Options > Configuration opens inside the Options box, and its shadow
/// falls on it -- which it only does if each box is painted over its own
/// shadow in turn, as Turbo Vision drew them.
#[test]
fn a_nested_menu_shades_the_box_it_opened_from() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let alt_o = KeyEvent {
        alt: true,
        ..letter_key('o')
    };
    run_app(&mut app, vec![alt_o.into(), key("right").into()]).unwrap_or(());
    let session = app.context.tree.modal().expect("the menu is open");
    let boxes = MenuSession::boxes(&app.context.tree, session);
    let (parent, nested) = (
        app.context.tree.frame(boxes[0]),
        app.context.tree.frame(boxes[1]),
    );
    let buffer = desktop(&mut app);
    let (x, y) = (nested.x + nested.width, nested.y + 1);
    assert!(parent.contains(x, y));
    assert_eq!(buffer.get(x, y).style, SHADOW);
}

/// Two columns down the right, one row along the bottom starting two in --
/// and the file manager, zoomed, casts one that the desktop clips away.
#[test]
fn a_dialog_and_a_window_cast_turbo_visions_shadow() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    let look = Action::call(move |context| {
        let tree = &context.tree;
        let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
        tree.render_tree(tree.root().expect("a root"), &mut buffer);
        let d = tree.frame(tree.modal().expect("the dialog is open"));
        let style = |x, y| buffer.get(x, y).style;
        let right = (0..2).all(|dx| style(d.x + d.width + dx, d.y + 1) == SHADOW);
        let bottom = [
            style(d.x + 1, d.y + d.height),
            style(d.x + 2, d.y + d.height),
        ];
        record
            .lock()
            .unwrap()
            .push((right, bottom[0] != SHADOW, bottom[1] == SHADOW));
    });
    let actions = vec![key("f7").into(), Action::call(|_| {}), look];
    run_app(&mut app, actions).unwrap_or(());
    assert_eq!(*seen.lock().unwrap(), [(true, true, true)]);
    let tree = &app.context.tree;
    let manager = managers(tree)[0];
    assert!(tree.has_shadow(manager));
    let window = tree
        .find::<navml::widgets::window::Window>(manager)
        .unwrap();
    assert!(window.zoomed.get());
}

#[test]
fn every_menu_has_an_id_a_plugin_can_reach_it_by() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let menu = main_menu(&app);
    let ids = [
        menu.system,
        menu.file,
        menu.file_view,
        menu.file_edit,
        menu.disk,
        menu.utilities,
        menu.manager,
        menu.options,
        menu.options_configuration,
        menu.options_file_manager,
        menu.options_archives,
        menu.window,
    ];
    let (file, file_view) = (menu.file, menu.file_view);
    let tree = &mut app.context.tree;
    assert!(ids.iter().all(|&id| tree.get::<SubMenu>(id).is_some()));
    // Panel is the file manager's own, reached through the window -- and the
    // main menu has no `panel` field, which the compiler holds.
    let manager = shell(&app).manager;
    let tree = &mut app.context.tree;
    let panel_menu = tree.get::<Manager>(manager).unwrap().panel_menu;
    assert!(tree.get::<SubMenu>(panel_menu).is_some());
    assert_eq!(tree.parent(file_view), Some(file));
    // And the one-line way in for a plugin.
    sub_menu::add_item(
        tree,
        file,
        "~Z~ip...",
        MenuCommand::default(),
        "Alt-Z",
        Place::After(Anchor::Caption("Make directory")),
    )
    .unwrap();
    let entries = sub_menu::entries(tree, file);
    let at = entries
        .iter()
        .position(|&entry| {
            Some(entry) == sub_menu::entry(tree, file, &Anchor::Caption("Make directory"))
        })
        .unwrap();
    assert_eq!(sub_menu::text_of(tree, entries[at + 1]), "~Z~ip...");
}

// -- input history in the Make directory dialog -------------------------------
//
// Python's `tests/test_history.py`, its second half.  The shared store is the
// thread's, and the loop runs on the test's thread, so what a test adds before
// it starts is what the dialog finds.

/// The Make directory dialog's field, while it is the modal.
fn mkdir_field(tree: &Tree) -> &Field {
    let dialog = tree.get::<MkdirDialog>(tree.modal().unwrap()).unwrap();
    tree.get::<Field>(dialog.entry).unwrap()
}

/// The modal's type, as Python's `type(a.modal).__name__` names it.
fn modal_name(tree: &Tree) -> &'static str {
    let modal = tree.modal().unwrap();
    if tree.get::<MkdirDialog>(modal).is_some() {
        "MkdirDialog"
    } else if tree.get::<HistoryList>(modal).is_some() {
        "HistoryList"
    } else if tree.get::<ChangeDirDialog>(modal).is_some() {
        "ChangeDirDialog"
    } else {
        "?"
    }
}

fn history_of(id: &str) -> Vec<String> {
    navml::history::shared().borrow().entries(id)
}

fn remember(text: &str) {
    navml::history::shared().borrow_mut().add("mkdir", text);
}

#[test]
fn accepting_a_dialog_records_its_line_and_cancelling_does_not() {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            key("f7").into(),
            Action::call(|_| {}),
            letter_key('n').into(),
            key("enter").into(),
            Action::call(|_| {}),
            key("f7").into(),
            Action::call(|_| {}),
            letter_key('q').into(),
            key("escape").into(),
        ],
    )
    .unwrap();
    assert!(root.join("n").is_dir());
    assert_eq!(history_of("mkdir"), ["n"]);
}

#[test]
fn down_drops_the_list_on_the_second_entry_and_enter_takes_it() {
    remember("older");
    remember("newer");
    let directory = TempDir::new().unwrap();
    let mut app = navigator(directory.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (first, second) = (seen.clone(), seen.clone());
    run_app(
        &mut app,
        vec![
            key("f7").into(),
            Action::call(|_| {}),
            letter_key('t').into(),
            key("down").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let list = &tree.get::<HistoryList>(tree.modal().unwrap()).unwrap().list;
                let items: Vec<String> = list
                    .items
                    .get()
                    .iter()
                    .map(|item| item.to_string())
                    .collect();
                first
                    .lock()
                    .unwrap()
                    .push((modal_name(tree), items, list.cursor.get()));
            }),
            key("enter").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let value = mkdir_field(tree).value.get();
                second
                    .lock()
                    .unwrap()
                    .push((modal_name(tree), vec![value], 0));
            }),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    // What was typed is recorded first, so it is the top of the list, and the
    // list opens on the entry after it.
    assert_eq!(
        seen[0],
        (
            "HistoryList",
            vec!["t".to_string(), "newer".into(), "older".into()],
            1
        )
    );
    assert_eq!(seen[1], ("MkdirDialog", vec!["newer".to_string()], 0));
}

/// A history list is not a list of choices: typing in it does not search.
#[test]
fn a_history_list_does_not_search() {
    remember("older");
    remember("newer");
    let directory = TempDir::new().unwrap();
    let mut app = navigator(directory.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            key("f7").into(),
            Action::call(|_| {}),
            key("down").into(),
            letter_key('o').into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let list = tree.get::<HistoryList>(tree.modal().unwrap()).unwrap();
                probe.lock().unwrap().push((
                    modal_name(tree),
                    list.search.get(),
                    list.list.cursor.get(),
                ));
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [("HistoryList", None, 1)]);
}

#[test]
fn escape_leaves_the_line_as_it_was() {
    remember("old");
    let directory = TempDir::new().unwrap();
    let mut app = navigator(directory.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            key("f7").into(),
            Action::call(|_| {}),
            letter_key('n').into(),
            key("down").into(),
            key("escape").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                probe
                    .lock()
                    .unwrap()
                    .push((modal_name(tree), mkdir_field(tree).value.get()));
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [("MkdirDialog", "n".to_string())]);
}

#[test]
fn a_click_on_the_button_drops_the_list() {
    remember("old");
    let directory = TempDir::new().unwrap();
    let mut app = navigator(directory.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            key("f7").into(),
            Action::call(|_| {}),
            Action::call(|context| {
                let button = mkdir_field(&context.tree).history;
                let (dx, dy) = context.tree.offset(button);
                let frame = context.tree.frame(button);
                context.waker().post(navkit::Event::MouseClick(press(
                    dx + frame.x + 1,
                    dy + frame.y,
                    MouseButton::Left,
                )));
            }),
            Action::call(|_| {}),
            Action::call(move |context| probe.lock().unwrap().push(modal_name(&context.tree))),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), ["HistoryList"]);
}

#[test]
fn the_list_is_where_thistory_puts_it() {
    remember("old");
    let directory = TempDir::new().unwrap();
    let mut app = navigator(directory.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            key("f7").into(),
            Action::call(|_| {}),
            key("down").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let window = tree.modal().unwrap();
                let line = tree
                    .get::<HistoryList>(window)
                    .unwrap()
                    .button
                    .as_ref()
                    .unwrap()
                    .link
                    .get()
                    .unwrap();
                let (dx, dy) = tree.offset(line);
                let line = tree.frame(line);
                let (lx, ly) = (dx + line.x, dy + line.y);
                let window = tree.frame(window);
                probe.lock().unwrap().push((
                    (window.x, window.y, window.width, window.height),
                    (lx - 1, ly - 1, line.width + 2),
                ));
            }),
        ],
    )
    .unwrap();
    let [(window, (x, y, width))] = seen.lock().unwrap()[..] else {
        panic!("one look");
    };
    // One column out on either side, from the row above; eight rows unless
    // the dialog clips it, and the eight-row Make directory dialog does.
    assert_eq!((window.0, window.1, window.2), (x, y, width));
    assert!(0 < window.3 && window.3 <= 8, "{window:?}");
}

// -- the directory tree in the file manager ----------------------------------
//
// Python's `tests/test_tree.py`, its second part.  Python's `tree` id is
// `directory_tree` here: `tree` is the name every generated `build` takes.

/// alpha (with inner and a five-byte file), beta and gamma.
fn places() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for sub in ["alpha/inner", "beta", "gamma"] {
        fs::create_dir_all(root.join(sub)).unwrap();
    }
    fs::write(root.join("alpha").join("file.txt"), "hello").unwrap();
    (directory, root)
}

#[test]
fn the_info_band_counts_the_files_with_their_bytes() {
    let (_directory, root) = places();
    assert_eq!(count_files(&root.join("alpha")), (1, 5));
    assert_eq!(files_line(1, 5), "1 file with 5 bytes");
    assert_eq!(files_line(3, 1), "3 files with 1 byte");
    assert_eq!(files_line(2, 12345), "2 files with 12,345 bytes");
}

#[test]
fn ctrl_t_puts_a_tree_where_the_passive_panel_was() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    let id = shell(&app).manager;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            ctrl("t").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let manager = tree.get::<Manager>(id).unwrap();
                let children = tree.children(manager.panels);
                let at = |child| children.iter().position(|&c| c == child).unwrap();
                let view = tree.get::<DirectoryTree>(manager.directory_tree).unwrap();
                probe.lock().unwrap().push((
                    tree.geometry(manager.left).visible.get(),
                    tree.geometry(manager.right).visible.get(),
                    tree.geometry(manager.directory_tree).visible.get(),
                    at(manager.directory_tree) < at(manager.right),
                    tree.focused() == Some(manager.left),
                    view.selected_path.get(),
                ));
            }),
        ],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [(true, false, true, true, true, Some(root.clone()))]
    );
}

#[test]
fn ctrl_t_again_restores_the_panel() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![ctrl("t").into(), key("tab").into(), ctrl("t").into()],
    )
    .unwrap();
    let manager = manager(&app);
    let tree = &app.context.tree;
    assert_eq!(
        (
            tree.geometry(manager.right).visible.get(),
            tree.geometry(manager.directory_tree).visible.get()
        ),
        (true, false)
    );
    assert_eq!(manager.tree_replaces.get(), None);
    // The tree had it; the panel gets it.
    assert_eq!(tree.focused(), Some(manager.right));
}

#[test]
fn the_tree_follows_the_active_panel() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    let id = shell(&app).manager;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            ctrl("t").into(),
            // The panel goes into alpha.
            key("down").into(),
            key("enter").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let manager = tree.get::<Manager>(id).unwrap();
                let view = tree.get::<DirectoryTree>(manager.directory_tree).unwrap();
                probe.lock().unwrap().push(view.selected_path.get());
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some(root.join("alpha"))]);
}

/// The tree opens the branches *above* the panel's directory, not its own:
/// "+" opens it, and Down reaches its first subdirectory.
#[test]
fn enter_in_the_tree_sends_the_panel_there_now() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            ctrl("t").into(),
            key("tab").into(),
            letter_key('+').into(),
            key("down").into(),
            key("enter").into(),
        ],
    )
    .unwrap();
    assert_eq!(left(&app).path.get(), root.join("alpha"));
}

#[test]
fn typing_in_the_ctrl_t_tree_goes_to_the_command_line() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![ctrl("t").into(), key("tab").into(), letter_key('g').into()],
    )
    .unwrap();
    assert_eq!(command_line(&app).value(), "g");
    let view = manager(&app).directory_tree;
    let search = app
        .context
        .tree
        .get::<DirectoryTree>(view)
        .unwrap()
        .search
        .get();
    assert_eq!(search, None);
}

/// From the root, every directory down to `alpha` typed whole, `/` between.
fn walk_to_alpha(root: &Path) -> String {
    format!("{}/alpha", root.display())
}

#[test]
fn ctrl_s_in_the_ctrl_t_tree_walks_a_path_and_enter_sends_the_panel() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    let walk = walk_to_alpha(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    let mut actions: Vec<Action> = vec![ctrl("t").into(), key("tab").into(), ctrl("s").into()];
    actions.extend(typed(&walk));
    actions.push(Action::call(move |context| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let view = tree.get::<Manager>(shell.manager).unwrap().directory_tree;
        let search_path = tree.get::<DirectoryTree>(view).unwrap().search_path.get();
        probe
            .lock()
            .unwrap()
            .push((search_path, tree.edits_text(view)));
    }));
    actions.push(key("enter").into());
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(walk, true)]);
    // Enter ended the search and chose, as DN's did; the command line kept out.
    assert_eq!(left(&app).path.get(), root.join("alpha"));
    assert_eq!(command_line(&app).value(), "");
    let view = manager(&app).directory_tree;
    let search = app
        .context
        .tree
        .get::<DirectoryTree>(view)
        .unwrap()
        .search
        .get();
    assert_eq!(search, None);
}

#[test]
fn a_cursor_at_rest_in_the_tree_takes_the_panel_with_it() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    manager(&app)
        .locate_delay
        .set(std::time::Duration::from_millis(10));
    navkit::testing::run_app_settling(
        &mut app,
        vec![
            ctrl("t").into(),
            key("tab").into(),
            letter_key('+').into(),
            key("down").into(),
            Action::call(|_| {}),
        ],
        std::time::Duration::from_millis(100),
    )
    .unwrap();
    assert_eq!(left(&app).path.get(), root.join("alpha"));
}

#[test]
fn the_tree_menu_entry_is_ctrl_t_and_is_enabled() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            let item = menu_entry(tree, shell.menu, &["Panel", "Directory tree"]);
            let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
            probe.lock().unwrap().push((
                key_caption(tree, item, Some(left)),
                tree.command_enabled_from(command, Some(left)),
            ));
        })],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [("Ctrl-T".to_string(), true)]);
}

// -- Choose Directory (Alt+T) ------------------------------------------------
//
// Python's `tests/test_tree.py`, its last part.  The dialog's tree is
// `directory_tree` and its path line `location`, Python's `tree` and `where`.

fn alt_letter(letter: char) -> KeyEvent {
    KeyEvent {
        alt: true,
        ..letter_key(letter)
    }
}

/// The modal *Choose Directory*, while it is up.
fn change_dir_dialog(tree: &Tree) -> &ChangeDirDialog {
    tree.get::<ChangeDirDialog>(tree.modal().unwrap()).unwrap()
}

/// `navigator` on `places`, Alt+T, then `actions`.
fn chdir_run(places: &Path, actions: Vec<Action>) -> Application<Navigator> {
    let mut app = navigator(places);
    let mut all = vec![alt_letter('t').into(), Action::call(|_| {})];
    all.extend(actions);
    all.push(Action::call(|_| {}));
    run_app(&mut app, all).unwrap();
    app
}

/// Python's `test_the_small_dialogs_say_so_in_their_markup`, with the other
/// small dialog its markup names.
#[test]
fn the_small_dialogs_close_on_a_click_outside() {
    let (_directory, root) = places();
    let mut tree = Tree::new();
    let id = ChangeDirDialog::insert_at(&mut tree, Frame::default(), &root, true);
    let dialog = tree.find::<navml::widgets::Dialog>(id).unwrap();
    assert!(dialog.close_on_outside_click.get());
    let id = MkdirDialog::insert(&mut tree, Frame::default());
    let dialog = tree.find::<navml::widgets::Dialog>(id).unwrap();
    assert!(dialog.close_on_outside_click.get());
    let id = navml::widgets::Dialog::insert(&mut tree, Frame::default());
    let dialog = tree.get::<navml::widgets::Dialog>(id).unwrap();
    assert!(!dialog.close_on_outside_click.get());
}

#[test]
fn the_dialog_is_laid_out_as_ttreedialog_lays_it_out() {
    let (_directory, root) = places();
    let mut tree = Tree::new();
    let id = ChangeDirDialog::insert_at(&mut tree, Frame::default(), &root, true);
    settle();
    let dialog = tree.get::<ChangeDirDialog>(id).unwrap();
    let modal = dialog.markup.base.modal();
    assert_eq!(
        (
            modal.modal_width.get(),
            modal.modal_height.get(),
            modal.title.get()
        ),
        (49, 17, "Choose Directory".to_string())
    );
    let view = tree.get::<TreeView>(dialog.directory_tree).unwrap();
    let frame = tree.frame(dialog.directory_tree);
    assert_eq!(
        (
            view.framed.get(),
            frame.x,
            frame.y,
            frame.width,
            frame.height
        ),
        (false, 1, 1, 34, 14)
    );
    let buttons = dialog.buttons_row();
    let captions: Vec<String> = buttons
        .iter()
        .map(|&button| parse_shortcut(&tree.get::<Button>(button).unwrap().text.get()).0)
        .collect();
    assert_eq!(captions, ["OK", "Drive...", "Re-read", "MkDir", "Cancel"]);
    let places: Vec<(i32, i32, i32)> = buttons
        .iter()
        .map(|&button| {
            let frame = tree.frame(button);
            (frame.x, frame.y, frame.width)
        })
        .collect();
    assert_eq!(places, [2, 5, 8, 11, 14].map(|y| (36, y, 11)));
    assert!(tree.get::<Button>(dialog.pick).unwrap().default.get());
    assert!(tree.geometry(dialog.drive).disabled.get());
    // Dialog's own bottom row is not this one's.
    assert!(!tree.geometry(dialog.markup.base.row).visible.get());
    assert_eq!(dialog.accept(), Some(root.clone()));
    // The row under the tree is the path under the cursor.
    assert_eq!(
        tree.get::<StaticText>(dialog.location).unwrap().text.get(),
        format!(" {}", root.display())
    );
}

/// The original's 49 by 17 is the floor, and the dialog grows with the
/// screen, and its controls with it.
#[test]
fn the_dialog_takes_its_size_from_the_screen() {
    for ((columns, lines), (width, height, step)) in
        [((80, 24), (60, 19, 3)), ((120, 40), (90, 32, 6))]
    {
        let (_directory, root) = places();
        let mut app = Navigator::application(root.clone(), root.clone(), default_scheme())
            .unwrap()
            .with_terminal(FakeTerminal::new(columns, lines));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let probe = seen.clone();
        run_app(
            &mut app,
            vec![
                alt_letter('t').into(),
                Action::call(|_| {}),
                Action::call(move |context| {
                    let tree = &context.tree;
                    let dialog = change_dir_dialog(tree);
                    let own = tree.frame(tree.modal().unwrap());
                    let view = tree.frame(dialog.directory_tree);
                    let location = tree.frame(dialog.location);
                    let buttons: Vec<(i32, i32, i32)> = dialog
                        .buttons_row()
                        .iter()
                        .map(|&button| {
                            let frame = tree.frame(button);
                            (frame.x, frame.y, frame.width)
                        })
                        .collect();
                    probe.lock().unwrap().push((
                        (own.width, own.height),
                        (view.x, view.y, view.width, view.height),
                        (location.y, location.width),
                        buttons,
                    ));
                }),
            ],
        )
        .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [(
                (width, height),
                (1, 1, width - 15, height - 3),
                (height - 2, width - 16),
                (0..5)
                    .map(|index| (width - 13, 2 + index * step, 11))
                    .collect::<Vec<_>>(),
            )],
            "{columns}x{lines}"
        );
    }
}

#[test]
fn alt_t_opens_it_on_the_active_panel_s_directory() {
    let (_directory, root) = places();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    chdir_run(
        &root,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let dialog = change_dir_dialog(tree);
            probe.lock().unwrap().push((
                modal_name(tree),
                dialog.accept(),
                tree.focused() == Some(dialog.directory_tree),
            ));
        })],
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [("ChangeDirDialog", Some(root.clone()), true)]
    );
}

#[test]
fn enter_in_the_tree_sends_the_panel_there() {
    let (_directory, root) = places();
    let app = chdir_run(
        &root,
        vec![
            letter_key('+').into(),
            key("down").into(),
            key("enter").into(),
        ],
    );
    assert_eq!(app.context.tree.modal(), None);
    assert_eq!(left(&app).path.get(), root.join("alpha"));
    assert_eq!(app.context.tree.focused(), Some(manager(&app).left));
}

#[test]
fn ok_sends_the_panel_and_escape_leaves_it() {
    let (_directory, root) = places();
    let app = chdir_run(
        &root,
        vec![
            letter_key('+').into(),
            key("down").into(),
            key("down").into(),
            key("down").into(),
            alt_letter('k').into(),
        ],
    );
    assert_eq!(left(&app).path.get(), root.join("gamma"));
    let app = chdir_run(
        &root,
        vec![
            letter_key('+').into(),
            key("down").into(),
            key("escape").into(),
        ],
    );
    assert_eq!(app.context.tree.modal(), None);
    assert_eq!(left(&app).path.get(), root);
}

#[test]
fn mkdir_makes_the_directory_where_the_tree_points() {
    let (_directory, root) = places();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    chdir_run(
        &root,
        vec![
            letter_key('+').into(),
            key("down").into(),     // alpha
            alt_letter('m').into(), // MkDir, over the dialog
            Action::call(|_| {}),
            letter_key('n').into(),
            letter_key('e').into(),
            letter_key('w').into(),
            key("enter").into(),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                probe
                    .lock()
                    .unwrap()
                    .push((modal_name(tree), change_dir_dialog(tree).accept()));
            }),
        ],
    );
    assert!(root.join("alpha").join("new").is_dir());
    assert_eq!(
        *seen.lock().unwrap(),
        [("ChangeDirDialog", Some(root.join("alpha").join("new")))]
    );
}

#[test]
fn reread_keeps_the_cursor_and_finds_what_appeared() {
    let (_directory, root) = places();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (accepted, children) = (seen.clone(), seen.clone());
    let fresh = root.join("alpha").join("fresh");
    chdir_run(
        &root,
        vec![
            letter_key('+').into(),
            key("down").into(),
            Action::call(move |_| fs::create_dir(&fresh).unwrap()),
            alt_letter('r').into(),
            Action::call(move |context| {
                let path = change_dir_dialog(&context.tree).accept();
                accepted.lock().unwrap().push(format!("{:?}", path));
            }),
            letter_key('+').into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let dialog = change_dir_dialog(tree);
                let view = tree.get::<TreeView>(dialog.directory_tree).unwrap();
                let node = view.selected_node.get().unwrap();
                let names: Vec<String> = node
                    .children()
                    .iter()
                    .map(|child| child.name().to_string())
                    .collect();
                children.lock().unwrap().push(format!("{:?}", names));
            }),
        ],
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [
            format!("{:?}", Some(root.join("alpha"))),
            format!("{:?}", ["fresh", "inner"]),
        ]
    );
}

#[test]
fn the_change_directory_menu_entry_is_alt_t_and_is_enabled() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            let item = menu_entry(tree, shell.menu, &["Panel", "Change directory"]);
            let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
            probe.lock().unwrap().push((
                key_caption(tree, item, Some(left)),
                tree.command_enabled_from(command, Some(left)),
            ));
        })],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [("Alt-T".to_string(), true)]);
}

// -- the Directory Tree window (Disk > Directory tree) ------------------------
//
// Python's `tests/test_tree.py`, its last part.  The window's tree is
// `directory_tree`, Python's `tree`.

/// The desktop's active window.
fn active_window(tree: &Tree) -> Option<WidgetId> {
    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
    tree.get::<Desktop>(shell.desktop)
        .unwrap()
        .active_window
        .get()
}

/// `navigator` on `places`, the tree window opened, then `actions`.
///
/// Python spawns `run_command(OpenTreeWindow)`; the command is emitted from
/// its origin, which `emit_soon` does once the call returns.
fn tree_window_run(places: &Path, actions: Vec<Action>) -> Application<Navigator> {
    let mut app = navigator(places);
    let mut all = vec![
        Action::call(|context| {
            let tree = &mut context.tree;
            let origin = tree.origin().unwrap();
            tree.emit_soon(origin, OpenTreeWindow);
        }),
        Action::call(|_| {}),
    ];
    all.extend(actions);
    all.push(Action::call(|_| {}));
    run_app(&mut app, all).unwrap();
    app
}

#[test]
fn the_window_opens_on_the_active_panel_s_directory_with_the_keys() {
    let (_directory, root) = places();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    tree_window_run(
        &root,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let id = active_window(tree).unwrap();
            let window = tree.get::<TreeWindow>(id).unwrap();
            let view = tree.get::<DirectoryTree>(window.directory_tree).unwrap();
            let (outer, inner) = (tree.frame(id), tree.frame(window.directory_tree));
            let bar = tree.frame(view.bar);
            probe.lock().unwrap().push((
                window.markup.base.title.get(),
                view.selected_path.get(),
                tree.focused() == Some(window.directory_tree),
                (
                    view.framed.get(),
                    inner.x,
                    inner.y,
                    inner.width,
                    inner.height,
                ) == (false, 1, 1, outer.width - 1, outer.height - 2),
                inner.x + bar.x == outer.width - 1,
            ));
        })],
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [(
            "Directory Tree".to_string(),
            Some(root.clone()),
            true,
            true,
            true
        )]
    );
}

#[test]
fn enter_sends_the_file_manager_s_panel_and_keeps_the_keyboard() {
    let (_directory, root) = places();
    let app = tree_window_run(
        &root,
        vec![
            letter_key('+').into(),
            key("down").into(),
            key("enter").into(),
        ],
    );
    assert_eq!(left(&app).path.get(), root.join("alpha"));
    let tree = &app.context.tree;
    let window = tree
        .get::<TreeWindow>(active_window(tree).unwrap())
        .unwrap();
    assert_eq!(tree.focused(), Some(window.directory_tree));
}

#[test]
fn escape_closes_the_window() {
    let (_directory, root) = places();
    let app = tree_window_run(&root, vec![key("escape").into()]);
    assert_eq!(active_window(&app.context.tree), Some(shell(&app).manager));
}

#[test]
fn closing_the_window_gives_the_keyboard_back_to_the_right_panel() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            key("tab").into(),
            Action::call(|context| {
                let tree = &mut context.tree;
                let origin = tree.origin().unwrap();
                tree.emit_soon(origin, OpenTreeWindow);
            }),
            Action::call(|_| {}),
            key("escape").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let tree = &app.context.tree;
    assert_eq!(active_window(tree), Some(shell(&app).manager));
    assert_eq!(tree.focused(), Some(manager(&app).right));
}

// -- the quick search in the dialog and the window ---------------------------

#[test]
fn the_alt_t_tree_searches_by_typing_or_ctrl_s() {
    for start in [Vec::new(), vec![Action::from(ctrl("s"))]] {
        let (_directory, root) = places();
        let found = Arc::new(Mutex::new(Vec::new()));
        let after = Arc::new(Mutex::new(Vec::new()));
        let (first, second) = (found.clone(), after.clone());
        let mut actions = start;
        actions.extend(typed(&walk_to_alpha(&root)));
        actions.push(Action::call(move |context| {
            let tree = &context.tree;
            let dialog = change_dir_dialog(tree);
            let view = tree.get::<TreeView>(dialog.directory_tree).unwrap();
            first
                .lock()
                .unwrap()
                .push((dialog.accept(), view.search.get().is_some()));
        }));
        actions.push(key("escape").into());
        actions.push(Action::call(move |context| {
            let tree = &context.tree;
            let dialog = change_dir_dialog(tree);
            let view = tree.get::<TreeView>(dialog.directory_tree).unwrap();
            second.lock().unwrap().push(view.search.get());
        }));
        chdir_run(&root, actions);
        assert_eq!(*found.lock().unwrap(), [(Some(root.join("alpha")), true)]);
        // Esc ended the search and left the dialog up (`change_dir_dialog`
        // found it).
        assert_eq!(*after.lock().unwrap(), [None]);
    }
}

#[test]
fn the_tree_window_searches_and_enter_sends_the_panel() {
    let (_directory, root) = places();
    let mut actions = typed(&walk_to_alpha(&root));
    actions.push(key("enter").into());
    let app = tree_window_run(&root, actions);
    assert_eq!(left(&app).path.get(), root.join("alpha"));
}

#[test]
fn the_tree_window_shows_the_search_on_its_bottom_frame() {
    let (_directory, root) = places();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let bottom = |seen: &Arc<Mutex<Vec<_>>>| {
        let probe = seen.clone();
        Action::call(move |context| {
            let tree = &context.tree;
            let window = active_window(tree).unwrap();
            let frame = tree.frame(window);
            // render_tree paints a widget where it stands in its parent.
            let mut buffer =
                ScreenBuffer::new(frame.x + frame.width, frame.y + frame.height, DEFAULT_STYLE);
            tree.render_tree(window, &mut buffer);
            let row: String = (0..frame.width)
                .map(|x| {
                    let text = buffer
                        .get(frame.x + x, frame.y + frame.height - 1)
                        .text
                        .to_string();
                    if text.is_empty() {
                        " ".to_string()
                    } else {
                        text
                    }
                })
                .collect();
            let view = tree.get::<TreeWindow>(window).unwrap().directory_tree;
            probe.lock().unwrap().push((
                row,
                tree.get::<DirectoryTree>(view).unwrap().cursor_position(),
                tree.get::<TreeWindow>(window).unwrap().cursor_position(),
                frame.height,
            ));
        })
    };
    tree_window_run(
        &root,
        vec![
            ctrl("s").into(),
            letter_key('/').into(),
            bottom(&seen),
            key("escape").into(),
            bottom(&seen),
        ],
    );
    let seen = seen.lock().unwrap();
    let (row, tree_caret, window_caret, height) = &seen[0];
    assert!(row.contains(" Search: / "), "{row}");
    // The caret is the window's, on the frame right after what was typed.
    assert_eq!(*tree_caret, None);
    let (x, y) = window_caret.unwrap();
    assert_eq!(y, height - 1);
    let cells: Vec<char> = row.chars().collect();
    let label = " Search: /";
    let before: String = cells[x as usize - label.len()..x as usize].iter().collect();
    assert_eq!(before, label);
    let (row, _, window_caret, _) = &seen[1];
    assert!(!row.contains("Search"), "{row}"); // Esc ended it
    assert_eq!(*window_caret, None);
}

#[test]
fn ctrl_r_rereads_the_window_s_tree() {
    let (_directory, root) = places();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    let fresh = root.join("alpha").join("fresh");
    tree_window_run(
        &root,
        vec![
            letter_key('+').into(),
            key("down").into(),
            Action::call(move |_| fs::create_dir(&fresh).unwrap()),
            ctrl("r").into(),
            letter_key('+').into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let window = tree
                    .get::<TreeWindow>(active_window(tree).unwrap())
                    .unwrap();
                let view = tree.get::<DirectoryTree>(window.directory_tree).unwrap();
                let names: Vec<String> = view
                    .selected_node
                    .get()
                    .unwrap()
                    .children()
                    .iter()
                    .map(|child| child.name().to_string())
                    .collect();
                probe.lock().unwrap().push(names);
            }),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), [["fresh", "inner"]]);
}

#[test]
fn the_disk_menu_entry_is_enabled() {
    let (_directory, root) = places();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            let item = menu_entry(tree, shell.menu, &["Disk", "Directory tree"]);
            let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
            probe
                .lock()
                .unwrap()
                .push(tree.command_enabled_from(command, Some(left)));
        })],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

// -- dot-directories ---------------------------------------------------------------

/// The names of the children of the node under `view`'s cursor, which must
/// stand for `path`.
fn children_of(view: &DirectoryTree, path: &Path) -> Vec<String> {
    let node = view.selected_node.get().unwrap();
    assert_eq!(path_of(&node), Some(fs::canonicalize(path).unwrap()));
    node.children()
        .iter()
        .map(|child| child.name().to_string())
        .collect()
}

fn child_names(node: &navml::widgets::dialog::tree_view::TreeNode) -> Vec<String> {
    node.children()
        .iter()
        .map(|child| child.name().to_string())
        .collect()
}

#[test]
fn a_directory_node_hides_dot_directories_when_asked() {
    let (_directory, root) = places();
    fs::create_dir(root.join(".secret")).unwrap();
    assert!(child_names(&directory_node(&root, None, true)).contains(&".secret".to_string()));
    assert!(!child_names(&directory_node(&root, None, false)).contains(&".secret".to_string()));
    fs::create_dir(root.join("gamma").join(".only")).unwrap();
    assert!(!directory_node(&root.join("gamma"), None, false).has_children());
}

#[test]
fn show_path_grafts_the_dot_directory_it_goes_through() {
    let (_directory, root) = places();
    fs::create_dir_all(root.join(".config").join("app")).unwrap();
    fs::create_dir(root.join(".other")).unwrap();
    let mut tree = Tree::new();
    let id = DirectoryTree::insert(&mut tree, Frame::default());
    tree.set_root(Some(id));
    tree.layout(id, 40, 20);
    settle();
    let view = tree.get::<DirectoryTree>(id).unwrap();
    view.set_show_hidden(false);
    assert!(!view.show_hidden());
    let target = root.join(".config").join("app");
    show_path(view.view.cells(), &target);
    settle();
    let node = view.selected_node.get().unwrap();
    assert_eq!(path_of(&node), Some(target));
    let siblings = child_names(&node.parent().unwrap().parent().unwrap());
    assert!(siblings.contains(&".config".to_string()), "{siblings:?}");
    assert!(!siblings.contains(&".other".to_string()), "{siblings:?}");
}

#[test]
fn ctrl_h_hides_dot_directories_in_the_ctrl_t_tree() {
    let (_directory, root) = places();
    fs::create_dir(root.join(".secret")).unwrap();
    let mut app = navigator(&root);
    let id = shell(&app).manager;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = || {
        let (probe, root) = (seen.clone(), root.clone());
        Action::call(move |context| {
            let tree = &context.tree;
            let manager = tree.get::<Manager>(id).unwrap();
            let view = tree.get::<DirectoryTree>(manager.directory_tree).unwrap();
            probe.lock().unwrap().push(children_of(view, &root));
        })
    };
    run_app(
        &mut app,
        vec![
            ctrl("t").into(),
            key("tab").into(),
            letter_key('+').into(),
            look(),
            ctrl("h").into(),
            letter_key('+').into(),
            look(),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].contains(&".secret".to_string()), "{seen:?}");
    assert!(!seen[1].contains(&".secret".to_string()), "{seen:?}");
    assert!(seen[1].contains(&"alpha".to_string()), "{seen:?}");
}

#[test]
fn alt_t_and_the_tree_window_take_the_panels_setting() {
    let (_directory, root) = places();
    fs::create_dir(root.join(".secret")).unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (probe, at) = (seen.clone(), root.clone());
    let in_dialog = Action::call(move |context| {
        let tree = &context.tree;
        let view = tree
            .get::<TreeView>(change_dir_dialog(tree).directory_tree)
            .unwrap();
        let node = view.selected_node.get().unwrap();
        assert_eq!(path_of(&node), Some(at.clone()));
        probe.lock().unwrap().push(child_names(&node));
    });
    let (probe, at) = (seen.clone(), root.clone());
    let in_window = Action::call(move |context| {
        let tree = &context.tree;
        let window = tree
            .get::<TreeWindow>(active_window(tree).unwrap())
            .unwrap();
        let view = tree.get::<DirectoryTree>(window.directory_tree).unwrap();
        probe.lock().unwrap().push(children_of(view, &at));
    });
    run_app(
        &mut app,
        vec![
            ctrl("h").into(),
            alt_letter('t').into(),
            Action::call(|_| {}),
            letter_key('+').into(),
            in_dialog,
            key("escape").into(),
            Action::call(|context| {
                let tree = &mut context.tree;
                let origin = tree.origin().unwrap();
                tree.emit_soon(origin, OpenTreeWindow);
            }),
            Action::call(|_| {}),
            letter_key('+').into(),
            in_window,
        ],
    )
    .unwrap();
    let expected: Vec<String> = ["alpha", "beta", "gamma"].map(String::from).to_vec();
    assert_eq!(*seen.lock().unwrap(), [expected.clone(), expected]);
}

// -- Manager > New (Ctrl+F3) ---------------------------------------------------

/// Every file manager on the desktop, bottom first.
fn managers(tree: &Tree) -> Vec<WidgetId> {
    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
    Desktop::windows(tree, shell.desktop)
        .into_iter()
        .filter(|&window| tree.get::<Manager>(window).is_some())
        .collect()
}

#[test]
fn ctrl_f3_opens_another_file_manager_where_the_active_panel_is() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![
            key("down").into(),
            key("enter").into(), // left panel into alpha
            ctrl("f3").into(),
            Action::call(move |context| {
                probe.lock().unwrap().push(active_window(&context.tree));
            }),
        ],
    )
    .unwrap();
    let tree = &app.context.tree;
    let [first, second] = managers(tree)[..] else {
        panic!("two file managers");
    };
    assert_eq!(*seen.lock().unwrap(), [Some(second)]);
    assert_eq!(first, shell(&app).manager);
    let manager = tree.get::<Manager>(second).unwrap();
    assert!(manager.markup.base.zoomed.get());
    let path_of = |panel| tree.get::<Panel>(panel).unwrap().path.get();
    assert_eq!(path_of(manager.left), root.join("alpha"));
    assert_eq!(path_of(manager.right), root.join("alpha"));
    assert!(tree.holds(second, tree.focused()));
}

#[test]
fn ctrl_f3_from_the_console_with_no_file_manager_left() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            ctrl("f4").into(), // close the only one
            Action::call(|_| {}),
            ctrl("f3").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let tree = &app.context.tree;
    assert!(!tree.is_mounted(shell(&app).manager));
    let [only] = managers(tree)[..] else {
        panic!("one file manager");
    };
    assert!(!shell(&app).console_visible.get());
    assert!(tree.holds(only, tree.focused()));
}

/// Opening a window is what shows it: the desktop announces the opening and
/// the shell hides the console, so no command has to remember to.
#[test]
fn a_tree_window_opened_behind_the_console_brings_the_desktop_back() {
    // Ctrl+O, or close the last window.
    for hide in [ctrl("o"), ctrl("f4")] {
        let (_directory, root) = fixture();
        let mut app = quiet_navigator(&root);
        run_app(
            &mut app,
            vec![
                hide.into(),
                Action::call(|_| {}),
                Action::call(|context| {
                    let tree = &mut context.tree;
                    let origin = tree.origin().unwrap();
                    tree.emit_soon(origin, OpenTreeWindow);
                }),
                Action::call(|_| {}),
            ],
        )
        .unwrap();
        let tree = &app.context.tree;
        let window = active_window(tree).expect("a window in front");
        assert!(tree.get::<TreeWindow>(window).is_some());
        assert!(!shell(&app).console_visible.get());
        assert!(tree.holds(window, tree.focused()));
    }
}

#[test]
fn the_tree_window_steers_the_file_manager_in_front() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            ctrl("f3").into(),
            Action::call(|_| {}),
            Action::call(|context| {
                let tree = &mut context.tree;
                let origin = tree.origin().unwrap();
                tree.emit_soon(origin, OpenTreeWindow);
            }),
            Action::call(|_| {}),
            letter_key('+').into(),
            key("down").into(),
            key("enter").into(),
        ],
    )
    .unwrap();
    let tree = &app.context.tree;
    let [first, second] = managers(tree)[..] else {
        panic!("two file managers");
    };
    let left_of = |manager| {
        let left = tree.get::<Manager>(manager).unwrap().left;
        tree.get::<Panel>(left).unwrap().path.get()
    };
    assert_eq!(left_of(second), root.join("alpha"));
    assert_eq!(left_of(first), root);
}

#[test]
fn the_new_entry_is_ctrl_f3_and_is_enabled() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            let item = menu_entry(tree, shell.menu, &["Manager", "New"]);
            let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
            probe.lock().unwrap().push((
                key_caption(tree, item, Some(left)),
                tree.command_enabled_from(command, Some(left)),
            ));
        })],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [("Ctrl-F3".to_string(), true)]);
}

// -- Window > List: Windows Manager (Python's test_window_manager.py) -------------

fn alt_0() -> KeyEvent {
    KeyEvent {
        char: Some('0'),
        alt: true,
        ..key("0")
    }
}

fn wait() -> Action {
    Action::call(|_| {})
}

/// The Windows Manager on top, if one is.
fn window_manager_of(tree: &Tree) -> Option<&WindowManagerDialog> {
    tree.modal()
        .and_then(|modal| tree.get::<WindowManagerDialog>(modal))
}

/// The rows of the open Windows Manager, as painted.
fn window_rows(tree: &Tree) -> Vec<String> {
    let dialog = window_manager_of(tree).expect("the Windows Manager is up");
    let list = tree.get::<WindowList>(dialog.windows).unwrap();
    (0..list.windows().len())
        .map(|index| list.row_text(index).unwrap())
        .collect()
}

fn listing(app: &mut Application<Navigator>, actions: Vec<Action>) {
    let mut actions = actions;
    actions.push(wait());
    run_app(app, actions).unwrap();
}

#[test]
fn the_dialog_is_laid_out_as_dlgwindowmanager_lays_it_out() {
    let mut tree = Tree::new();
    let id = WindowManagerDialog::insert(&mut tree, Frame::default());
    settle();
    let dialog = tree.get::<WindowManagerDialog>(id).unwrap();
    let modal = dialog.markup.base.modal();
    assert_eq!(
        (
            modal.modal_width.get(),
            modal.modal_height.get(),
            modal.title.get()
        ),
        (70, 14, "Windows Manager".to_string())
    );
    let caption = tree.frame(dialog.caption);
    assert_eq!(
        (
            tree.get::<Label>(dialog.caption).unwrap().text.get(),
            caption.x,
            caption.y
        ),
        ("~W~indows".to_string(), 2, 2)
    );
    let windows = tree.frame(dialog.windows);
    assert_eq!(
        (
            tree.get::<WindowList>(dialog.windows).unwrap().framed.get(),
            windows.x,
            windows.y,
            windows.width,
            windows.height
        ),
        (false, 2, 3, 56, 9)
    );
    let buttons = dialog.buttons_row();
    let captions: Vec<String> = buttons
        .iter()
        .map(|&button| parse_shortcut(&tree.get::<Button>(button).unwrap().text.get()).0)
        .collect();
    assert_eq!(captions, ["OK", "Close", "Cancel", "Help"]);
    let places: Vec<(i32, i32, i32)> = buttons
        .iter()
        .map(|&button| {
            let frame = tree.frame(button);
            (frame.x, frame.y, frame.width)
        })
        .collect();
    assert_eq!(places, [3, 5, 7, 11].map(|y| (58, y, 10)));
    assert!(tree.get::<Button>(dialog.pick).unwrap().default.get());
    assert!(tree.geometry(dialog.helper).disabled.get());
    assert!(!tree.geometry(dialog.markup.base.row).visible.get());
}

#[test]
fn alt_0_lists_the_windows_top_first_on_the_active_one() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    listing(
        &mut app,
        vec![
            // The first into alpha.
            key("down").into(),
            key("enter").into(),
            ctrl("f3").into(),
            wait(),
            alt_0().into(),
            wait(),
            Action::call(move |context| {
                let tree = &context.tree;
                let dialog = window_manager_of(tree).expect("the Windows Manager is up");
                let list = tree.get::<WindowList>(dialog.windows).unwrap();
                probe.lock().unwrap().push((
                    list.windows(),
                    dialog.accept(),
                    tree.focused() == Some(dialog.windows),
                    window_rows(tree),
                ));
            }),
        ],
    );
    let [first, second] = managers(&app.context.tree)[..] else {
        panic!("two file managers");
    };
    let alpha = format!(" {}", root.join("alpha").display());
    assert_eq!(
        *seen.lock().unwrap(),
        [(
            vec![second, first],
            Some(second),
            true,
            vec![alpha.clone(), alpha]
        )]
    );
}

/// The first manager's right panel had the keyboard, and its left one is
/// somewhere else: the list has to say where the right one is, although the
/// focus is in the dialog and the first manager is behind the second.
#[test]
fn a_background_manager_is_named_after_the_panel_it_had() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    listing(
        &mut app,
        vec![
            // Right into alpha.
            key("tab").into(),
            key("down").into(),
            key("enter").into(),
            // Both of its panels in alpha.
            ctrl("f3").into(),
            wait(),
            // Its left back up, on `..`.
            key("enter").into(),
            wait(),
            alt_0().into(),
            wait(),
            Action::call(move |context| probe.lock().unwrap().push(window_rows(&context.tree))),
        ],
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [vec![
            format!(" {}", root.display()),
            format!(" {}", root.join("alpha").display())
        ]]
    );
}

#[test]
fn enter_switches_to_the_window_under_the_cursor() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    listing(
        &mut app,
        vec![
            ctrl("f3").into(),
            wait(),
            alt_0().into(),
            wait(),
            key("down").into(),
            key("enter").into(),
            wait(),
        ],
    );
    let tree = &app.context.tree;
    let first = shell(&app).manager;
    assert!(tree.modal().is_none());
    // Brought forward, so now last.
    assert_eq!(active_window(tree), Some(first));
    assert_eq!(managers(tree).last(), Some(&first));
    assert!(tree.holds(first, tree.focused()));
}

#[test]
fn ok_switches_and_escape_changes_nothing() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    listing(
        &mut app,
        vec![
            ctrl("f3").into(),
            wait(),
            alt_0().into(),
            wait(),
            key("down").into(),
            alt_letter('k').into(),
            wait(),
        ],
    );
    assert_eq!(active_window(&app.context.tree), Some(shell(&app).manager));

    let mut app = navigator(&root);
    listing(
        &mut app,
        vec![
            ctrl("f3").into(),
            wait(),
            alt_0().into(),
            wait(),
            key("down").into(),
            key("escape").into(),
            wait(),
        ],
    );
    let tree = &app.context.tree;
    let [_first, second] = managers(tree)[..] else {
        panic!("two file managers");
    };
    assert!(tree.modal().is_none());
    assert_eq!(active_window(tree), Some(second));
    assert!(tree.holds(second, tree.focused()));
}

#[test]
fn close_takes_the_window_off_and_stays_up() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    listing(
        &mut app,
        vec![
            ctrl("f3").into(),
            wait(),
            alt_0().into(),
            wait(),
            key("down").into(),
            alt_letter('l').into(),
            wait(),
            Action::call(move |context| {
                let tree = &context.tree;
                let dialog = window_manager_of(tree).expect("still up");
                let list = tree.get::<WindowList>(dialog.windows).unwrap();
                probe
                    .lock()
                    .unwrap()
                    .push((list.windows(), list.cursor.get()));
            }),
        ],
    );
    let tree = &app.context.tree;
    let [only] = managers(tree)[..] else {
        panic!("one file manager");
    };
    assert_eq!(tree.parent(shell(&app).manager), None);
    assert_eq!(*seen.lock().unwrap(), [(vec![only], 0)]);
}

#[test]
fn closing_the_last_window_ends_the_dialog() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    listing(
        &mut app,
        vec![alt_0().into(), wait(), alt_letter('l').into(), wait()],
    );
    let tree = &app.context.tree;
    assert!(tree.modal().is_none());
    assert!(managers(tree).is_empty());
    assert!(shell(&app).console_visible.get());
}

#[test]
fn a_window_with_no_name_is_not_listed() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    listing(
        &mut app,
        vec![
            Action::call(|context| {
                let tree = &mut context.tree;
                let desktop = tree.get::<Shell>(tree.root().unwrap()).unwrap().desktop;
                let window = Window::insert(tree, Frame::default());
                Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, window));
            }),
            wait(),
            alt_0().into(),
            wait(),
            Action::call(move |context| {
                let tree = &context.tree;
                let dialog = window_manager_of(tree).expect("the Windows Manager is up");
                let list = tree.get::<WindowList>(dialog.windows).unwrap();
                probe.lock().unwrap().push(list.windows());
            }),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), [vec![shell(&app).manager]]);
}

#[test]
fn the_list_entry_is_alt_0_and_is_enabled() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            let item = menu_entry(tree, shell.menu, &["Window", "List..."]);
            let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
            probe.lock().unwrap().push((
                key_caption(tree, item, Some(left)),
                tree.command_enabled_from(command, Some(left)),
            ));
        })],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [("Alt-0".to_string(), true)]);
}

#[test]
fn alt_0_behind_the_console_is_left_for_the_child() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    listing(
        &mut app,
        vec![ctrl("o").into(), wait(), alt_0().into(), wait()],
    );
    assert!(app.context.tree.modal().is_none());
}

#[test]
fn tile_cascade_and_close_all_are_enabled_with_a_file_manager_open() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = seen.clone();
    run_app(
        &mut app,
        vec![Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let left = tree.get::<Manager>(shell.manager).unwrap().left;
            for caption in ["Tile", "Cascade", "Close all"] {
                let item = menu_entry(tree, shell.menu, &["Window", caption]);
                let command = tree.get::<MenuItem>(item).unwrap().command.get().unwrap();
                probe
                    .lock()
                    .unwrap()
                    .push(tree.command_enabled_from(command, Some(left)));
            }
        })],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true, true, true]);
}

/// Emit `command` from the focus, as Python spawns `emit` on a widget.
fn emitted(command: impl navkit::events::CustomEvent + Send + 'static) -> Action {
    Action::call(move |context| {
        let tree = &mut context.tree;
        let origin = tree.origin().unwrap();
        tree.emit_soon(origin, command);
    })
}

#[test]
fn tile_puts_two_file_managers_one_above_the_other() {
    use navml::commands::TileWindows;

    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    listing(
        &mut app,
        vec![ctrl("f3").into(), wait(), emitted(TileWindows), wait()],
    );
    let tree = &app.context.tree;
    let desktop = tree.frame(shell(&app).desktop);
    let [first, second] = managers(tree)[..] else {
        panic!("two file managers")
    };
    let zoomed = |id| tree.find::<Window>(id).unwrap().zoomed.get();
    assert!(!zoomed(first) && !zoomed(second));
    let (first, second) = (tree.frame(first), tree.frame(second));
    assert_eq!((first.y, first.height + second.height), (0, desktop.height));
    assert_eq!(second.y, first.height);
    assert_eq!((first.width, second.width), (desktop.width, desktop.width));
}

#[test]
fn tile_arranges_the_tree_window_with_the_file_manager() {
    use navml::commands::TileWindows;

    let (_directory, root) = fixture();
    let app = tree_window_run(&root, vec![emitted(TileWindows), Action::call(|_| {})]);
    let tree = &app.context.tree;
    let desktop = shell(&app).desktop;
    let [manager, tree_window] = Desktop::windows(tree, desktop)[..] else {
        panic!("two windows")
    };
    assert!(tree.get::<TreeWindow>(tree_window).is_some());
    let (desktop, manager, tree_window) = (
        tree.frame(desktop),
        tree.frame(manager),
        tree.frame(tree_window),
    );
    assert_eq!((manager.x, manager.y, manager.width), (0, 0, desktop.width));
    assert_eq!((tree_window.x, tree_window.y), (0, manager.height));
    assert_eq!(manager.height + tree_window.height, desktop.height);
}

// -- ≡ > About (Python's `test_about.py`) -------------------------------------

/// The workspace `Cargo.toml`'s value for `key` in `[workspace.package]`, read
/// by hand: the facts the About box shows are that table's, and only that.
fn workspace_value(key: &str) -> String {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.toml"))
            .unwrap();
    let table = manifest.split("[workspace.package]").nth(1).unwrap();
    let line = table
        .lines()
        .find(|line| line.split('=').next().unwrap().trim() == key)
        .unwrap_or_else(|| panic!("no {key} in [workspace.package]"));
    let value = line.split_once('=').unwrap().1.trim();
    value
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_matches('"')
        .to_string()
}

#[test]
fn the_about_box_reads_the_workspace_package_table() {
    use crate::about::{project_info, split_author};

    let info = project_info();
    assert_eq!(info.version, workspace_value("version"));
    assert_eq!(info.license, workspace_value("license"));
    assert_eq!(info.homepage, workspace_value("homepage"));
    let (author, email) = split_author(&workspace_value("authors"));
    assert_eq!((info.author, info.email), (author, email));
    // The description is nav's own package's, not the workspace's.
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    assert!(manifest.contains(&format!("description = \"{}\"", info.summary)));
}

/// Python reads `"Ada Lovelace" <ada@example.org>` out of an installed copy's
/// `Author-email`; Cargo's authors are the same form.
#[test]
fn an_author_splits_into_a_name_and_an_address() {
    use crate::about::split_author;

    let pair = |name: &str, email: &str| (name.to_string(), email.to_string());
    assert_eq!(
        split_author("Ada Lovelace <ada@example.org>"),
        pair("Ada Lovelace", "ada@example.org")
    );
    assert_eq!(
        split_author("\"Ada Lovelace\" <ada@example.org>"),
        pair("Ada Lovelace", "ada@example.org")
    );
    assert_eq!(split_author("Ada Lovelace"), pair("Ada Lovelace", ""));
    assert_eq!(split_author("ada@example.org"), pair("", "ada@example.org"));
    assert_eq!(split_author(""), pair("", ""));
}

#[test]
fn the_text_leaves_out_what_is_missing() {
    use crate::about::{ProjectInfo, about_text};

    let bare = ProjectInfo {
        version: "1.0".to_string(),
        ..ProjectInfo::default()
    };
    assert_eq!(about_text(&bare), "Navigator\nVersion 1.0");
    let some = ProjectInfo {
        license: "MIT".to_string(),
        homepage: "https://x".to_string(),
        ..bare
    };
    assert_eq!(
        about_text(&some),
        "Navigator\nVersion 1.0\n\nLicense: MIT\n\nhttps://x"
    );
}

#[test]
fn the_about_entry_opens_the_dialog_and_enter_closes_it() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (first, second) = (seen.clone(), seen.clone());
    run_app(
        &mut app,
        vec![
            key("f10").into(),
            key("enter").into(),    // the ≡ menu
            letter_key('a').into(), // ~A~bout...
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let seen = tree
                    .modal()
                    .and_then(|modal| tree.get::<AboutDialog>(modal))
                    .map(|dialog| {
                        let message = tree.get::<StaticText>(dialog.base.message).unwrap();
                        (message.text.get(), message.align.get(), message.links.get())
                    });
                first.lock().unwrap().push(seen);
            }),
            key("enter").into(),
            Action::call(|_| {}),
            Action::call(move |context| {
                second
                    .lock()
                    .unwrap()
                    .push(context.tree.modal().map(|_| Default::default()));
            }),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    let (text, align, links) = seen[0].clone().expect("the About box is the modal");
    assert!(text.contains(&format!("Version {}", crate::about::project_info().version)));
    assert_eq!(align, "center");
    assert!(links);
    assert_eq!(seen[1], None);
}

#[test]
fn the_home_page_is_a_link() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let homepage = crate::about::project_info().homepage;
    let links = Arc::new(Mutex::new(Vec::new()));
    let found = links.clone();
    run_app(
        &mut app,
        vec![
            key("f10").into(),
            key("enter").into(),
            letter_key('a').into(),
            Action::call(|_| {}),
            Action::call(move |context| {
                let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
                let root = context.tree.root().unwrap();
                context.tree.render_tree(root, &mut buffer);
                for y in 0..24 {
                    let row: std::collections::BTreeSet<String> = (0..80)
                        .filter_map(|x| buffer.get(x, y).style.link.map(str::to_string))
                        .collect();
                    if !row.is_empty() {
                        found.lock().unwrap().push(row);
                    }
                }
            }),
        ],
    )
    .unwrap();
    assert_eq!(
        *links.lock().unwrap(),
        vec![std::collections::BTreeSet::from([homepage])]
    );
}

// -- the command line ----------------------------------------------------------

/// The shell, taken out of the tree to call `call` on it, as a handler would.
fn with_shell(call: impl FnOnce(&mut Shell, &mut Tree) + Send + 'static) -> Action {
    Action::call(move |context| {
        let root = context.tree.root().unwrap();
        let mut shell = context.tree.take_widget::<Shell>(root).unwrap();
        call(&mut shell, &mut context.tree);
        context.tree.restore_widget(root, shell);
    })
}

/// The shell reports the command line's command done, in `cwd`.
fn finished(cwd: PathBuf) -> Action {
    with_shell(move |shell, tree| shell.command_finished(tree, 0, Some(&cwd)))
}

/// What the console would have run is kept, and nothing finishes.
fn recording() -> Action {
    on_console(|console| *console.ran.borrow_mut() = Some(Vec::new()))
}

fn prompt_of(tree: &Tree) -> String {
    let root = tree.root().unwrap();
    tree.get::<Shell>(root).unwrap().command_prompt(tree)
}

#[test]
fn the_command_line_sits_above_the_key_bar_with_the_panel_s_prompt() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions = typed("ls");
    actions.push(Action::call(|_| {}));
    run_app(&mut app, actions).unwrap();
    let buffer = desktop(&mut app);
    assert_eq!(
        row_of(&buffer, 22).trim_end(),
        format!("{}ls", command_line(&app).shown_prompt())
    );
    assert!(row_of(&buffer, 23).contains("F1"));
}

#[test]
fn the_prompt_follows_the_active_panel() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = || {
        let seen = seen.clone();
        Action::call(move |context| seen.lock().unwrap().push(prompt_of(&context.tree)))
    };
    let alpha = root.join("alpha");
    run_app(
        &mut app,
        vec![
            look(),
            Action::call(move |context| {
                let root = context.tree.root().unwrap();
                let manager = context.tree.get::<Shell>(root).unwrap().manager;
                let right = context.tree.get::<Manager>(manager).unwrap().right;
                context.tree.get::<Panel>(right).unwrap().path.set(alpha);
            }),
            key("tab").into(),
            look(),
        ],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            format!("{}$", root.display()),
            format!("{}$", root.join("alpha").display())
        ]
    );
}

/// Pretend the shell printed `data` as its prompt, in `cwd`.
fn shell_prompt_with(cwd: PathBuf, data: &'static [u8]) -> Action {
    on_console(move |console| console.prompted(data, Some(cwd)))
}

fn shell_prompt(cwd: PathBuf) -> Action {
    shell_prompt_with(cwd, b"\x1b[32mme\x1b[0m$ ")
}

/// Move the right panel to `path`, as a navigation would.
fn right_panel_to(path: PathBuf) -> Action {
    Action::call(move |context| {
        let root = context.tree.root().unwrap();
        let manager = context.tree.get::<Shell>(root).unwrap().manager;
        let right = context.tree.get::<Manager>(manager).unwrap().right;
        context.tree.get::<Panel>(right).unwrap().path.set(path);
    })
}

#[test]
fn the_shell_s_own_prompt_is_painted_with_its_colours() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions = typed("ls");
    actions.push(shell_prompt(root.clone()));
    run_app(&mut app, actions).unwrap();
    let buffer = desktop(&mut app);
    assert_eq!(row_of(&buffer, 22).trim_end(), "me$ ls");
    assert_eq!(buffer.get(0, 22).style.fg, Some(navkit::style::GREEN));
    // What the shell left uncoloured is the line's own colour, not the terminal's.
    let line = app.context.tree.geometry(shell(&app).command_line);
    assert_eq!(buffer.get(2, 22).style.fg, line.style.get().fg);
    assert_eq!(
        command_line(&app).cursor_position(),
        Some(("me$ ls".len() as i32, 0))
    );
}

#[test]
fn a_prompt_printed_in_another_directory_is_not_shown() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            shell_prompt(root.clone()),
            right_panel_to(root.join("alpha")),
            key("tab").into(),
        ],
    )
    .unwrap();
    // The shell has not caught up with the panel yet: DOS Navigator's prompt
    // stands in until it does.
    let buffer = desktop(&mut app);
    assert!(command_line(&app).prompt_cells.borrow().is_empty());
    assert_eq!(
        *command_line(&app).prompt.borrow(),
        format!("{}$", root.join("alpha").display())
    );
    assert!(row_of(&buffer, 22).starts_with(&command_line(&app).shown_prompt()));
    console(&app).prompted(b"\x1b[32mme\x1b[0m$ ", Some(root.join("alpha")));
    settle();
    assert!(row_of(&desktop(&mut app), 22).starts_with("me$ "));
}

/// The command line's row as painted now, read inside the loop.
fn note_command_row(seen: &Arc<Mutex<Vec<String>>>) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let root = context.tree.root().unwrap();
        context.tree.layout(root, 80, 24);
        settle();
        let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
        context.tree.render_tree(root, &mut buffer);
        seen.lock()
            .unwrap()
            .push(row_of(&buffer, 22).trim_end().to_string());
    })
}

#[test]
fn the_last_prompt_stays_while_the_shell_follows_the_panel() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    // Python replaces `Subshell.catching_up`.
    console(&app).pretend_catching_up.set(Some(true));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let empty = Arc::new(Mutex::new(Vec::new()));
    let note_empty = empty.clone();
    let alpha = root.join("alpha");
    run_app(
        &mut app,
        vec![
            shell_prompt_with(root.clone(), b"old$ "),
            right_panel_to(alpha.clone()),
            key("tab").into(),
            // The silent cd is on its way: no <dir>$ flashes up before its prompt.
            note_command_row(&seen),
            on_console(|console| console.pretend_catching_up.set(Some(false))),
            shell_prompt_with(alpha.clone(), b"new$ "),
            note_command_row(&seen),
            // A cd that failed prints its prompt where the shell already was.
            right_panel_to(root.clone()),
            shell_prompt_with(alpha.clone(), b"new$ "),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                note_empty
                    .lock()
                    .unwrap()
                    .push(shell.command_prompt_cells(tree).is_empty());
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), ["old$", "new$"]);
    assert_eq!(*empty.lock().unwrap(), [true]);
}

#[test]
fn the_idle_shell_follows_the_active_panel() {
    let (_directory, root) = fixture();
    let app = quiet_navigator(&root);
    // Python replaces `Subshell.sync`; the console keeps what it was asked.
    *console(&app).synced.borrow_mut() = Some(Vec::new());
    let mut app = app;
    run_app(
        &mut app,
        vec![right_panel_to(root.join("alpha")), key("tab").into()],
    )
    .unwrap();
    let asked = console(&app).synced.borrow().clone().unwrap();
    assert_eq!(asked.first(), Some(&root));
    assert_eq!(asked.last(), Some(&root.join("alpha")));
}

#[test]
fn printable_keys_on_a_panel_are_typed_on_the_command_line() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions = typed("lsx");
    actions.extend([
        key("backspace").into(),
        key("left").into(),
        KeyEvent {
            char: Some(' '),
            ..key("space")
        }
        .into(),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(command_line(&app).value(), "l s");
    assert_eq!(left(&app).cursor.get(), 0);
}

#[test]
fn enter_on_an_empty_line_is_still_the_panel_s() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            key("down").into(),
            key("enter").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert_eq!(left(&app).path.get(), root.join("alpha"));
    assert!(!shell(&app).console_visible.get());
}

#[test]
fn home_and_end_are_the_line_s_only_while_it_has_text() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = || {
        let seen = seen.clone();
        Action::call(move |context| {
            let root = context.tree.root().unwrap();
            let shell = context.tree.get::<Shell>(root).unwrap();
            let line = context.tree.get::<CommandLine>(shell.command_line).unwrap();
            let manager = context.tree.get::<Manager>(shell.manager).unwrap();
            let left = context.tree.get::<Panel>(manager.left).unwrap();
            seen.lock()
                .unwrap()
                .push((line.cursor.get(), left.cursor.get()));
        })
    };
    let mut actions = vec![key("end").into(), look(), key("home").into()];
    actions.extend(typed("abc"));
    actions.extend([key("home").into(), look(), key("end").into(), look()]);
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    // End went to the panel's last row; then Home and End were the line's.
    assert!(seen[0].1 > 0);
    assert_eq!(seen[1..], [(0, 0), (3, 0)]);
}

#[test]
fn escape_clears_the_line() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions = typed("rm -rf");
    actions.push(key("escape").into());
    run_app(&mut app, actions).unwrap();
    assert_eq!(command_line(&app).value(), "");
}

#[test]
fn enter_runs_the_line_and_the_panels_come_back() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let mut actions = vec![
        recording(),
        Action::call(|context| {
            let root = context.tree.root().unwrap();
            let manager = context.tree.get::<Shell>(root).unwrap().manager;
            let right = context.tree.get::<Manager>(manager).unwrap().right;
            context.tree.focus(right);
        }),
    ];
    actions.extend(typed("make"));
    actions.extend([
        key("enter").into(),
        Action::call(move |context| {
            let root = context.tree.root().unwrap();
            let shell = context.tree.get::<Shell>(root).unwrap();
            let line = context.tree.get::<CommandLine>(shell.command_line).unwrap();
            look.lock().unwrap().push((
                shell.console_visible.get(),
                context.tree.focused() == Some(shell.console),
                line.value(),
            ));
        }),
        finished(root.clone()),
        Action::call(|_| {}),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        console(&app).ran.borrow().clone().unwrap(),
        [("make".to_string(), Some(root.clone()))]
    );
    assert_eq!(*seen.lock().unwrap(), [(true, true, String::new())]);
    assert!(!shell(&app).console_visible.get());
    assert_eq!(app.context.tree.focused(), Some(manager(&app).right));
}

#[test]
fn a_cd_in_the_shell_moves_the_active_panel() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions = vec![recording()];
    actions.extend(typed("cd alpha"));
    actions.extend([
        key("enter").into(),
        finished(root.join("alpha")),
        Action::call(|_| {}),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(left(&app).path.get(), root.join("alpha"));
}

#[test]
fn a_command_run_from_ctrl_o_leaves_the_console_up() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions = vec![recording(), ctrl("o").into()];
    actions.extend(typed("ls"));
    actions.extend([
        key("enter").into(),
        finished(root.clone()),
        Action::call(|_| {}),
    ]);
    run_app(&mut app, actions).unwrap();
    assert!(shell(&app).console_visible.get());
    assert_eq!(app.context.tree.focused(), Some(shell(&app).console));
}

/// A quiet console has no shell to run in: the command finishes at once,
/// with 127, and the panels are back.
#[test]
fn a_command_with_no_shell_finishes_at_once() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let mut actions = typed("ls");
    actions.extend([key("enter").into(), Action::call(|_| {})]);
    run_app(&mut app, actions).unwrap();
    assert!(!shell(&app).console_visible.get());
    assert_eq!(command_line(&app).value(), "");
}

#[test]
fn ctrl_e_and_ctrl_x_walk_the_command_history() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = || {
        let seen = seen.clone();
        Action::call(move |context| {
            let root = context.tree.root().unwrap();
            let line = context.tree.get::<Shell>(root).unwrap().command_line;
            let value = context.tree.get::<CommandLine>(line).unwrap().value();
            seen.lock().unwrap().push(value);
        })
    };
    let mut actions = vec![recording()];
    for command in ["one", "two"] {
        actions.extend(typed(command));
        actions.extend([key("enter").into(), finished(root.clone())]);
    }
    actions.extend([
        ctrl("e").into(),
        record(),
        ctrl("e").into(),
        record(),
        ctrl("e").into(), // no older one: stays
        record(),
        ctrl("x").into(),
        record(),
        ctrl("x").into(), // past the newest: the empty line
        record(),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), ["two", "one", "one", "two", ""]);
}

#[test]
fn a_paste_lands_on_the_command_line() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let paste = Event::Paste(navkit::events::PasteEvent {
        text: "echo a\nb".to_string(),
    });
    run_app(&mut app, vec![paste.into()]).unwrap();
    assert_eq!(command_line(&app).value(), "echo a b");
}

#[test]
fn a_real_cd_moves_the_panel() {
    let (_directory, root) = fixture();
    let mut app = navigator_with_sh(&root);
    let mut actions = vec![typed_at_once("cd alpha"), key("enter").into()];
    actions.extend((0..6).map(|_| Action::call(|_| {})));
    run_app_settling(&mut app, actions, std::time::Duration::from_millis(300)).unwrap();
    assert_eq!(left(&app).path.get(), root.join("alpha"));
    assert!(!shell(&app).console_visible.get());
}

// -- a full-screen program on the console ------------------------------------------

/// A command running on the console, whose input is collected rather than
/// sent, and the console up showing `output`: Python's `program` fixture.
fn program(output: &'static [u8]) -> Action {
    Action::call(move |context| {
        let root = context.tree.root().unwrap();
        let console = context.tree.get::<Shell>(root).unwrap().console;
        {
            let console = context.tree.get::<Console>(console).unwrap();
            console.busy.set(true);
            *console.typed.borrow_mut() = Some(Vec::new());
        }
        Shell::toggle_console(&mut context.tree, root);
        let console = context.tree.get::<Console>(console).unwrap();
        console.screen.borrow_mut().feed(output);
    })
}

fn typed_at_program(app: &Application<Navigator>) -> Vec<Vec<u8>> {
    console(app).typed.borrow().clone().unwrap()
}

/// F10 is how htop and mc are left; Navigator's menu must not take it.
#[test]
fn f10_and_the_command_line_keys_are_the_program_s_while_it_runs() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let half_typed = Action::call(|context| {
        let root = context.tree.root().unwrap();
        let line = context.tree.get::<Shell>(root).unwrap().command_line;
        let line = context.tree.get::<CommandLine>(line).unwrap();
        line.set_text("half-typed");
    });
    run_app(
        &mut app,
        vec![
            half_typed,
            program(b""),
            key("f10").into(),
            key("enter").into(),
            key("home").into(),
            KeyEvent {
                ctrl: true,
                ..key("f3")
            }
            .into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert_eq!(
        typed_at_program(&app),
        [
            b"\x1b[21~".to_vec(),
            b"\r".to_vec(),
            b"\x1b[H".to_vec(),
            b"\x1b[1;5R".to_vec()
        ]
    );
    assert!(app.context.tree.modal().is_none()); // no menu dropped
    let desktop = shell(&app).desktop;
    let windows = navml::widgets::desktop::Desktop::windows(&app.context.tree, desktop);
    assert_eq!(windows.len(), 1); // no second manager
    assert_eq!(command_line(&app).value(), "half-typed");
}

#[test]
fn arrows_follow_the_program_s_cursor_mode() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, vec![program(b"\x1b[?1h"), key("up").into()]).unwrap();
    assert_eq!(typed_at_program(&app), [b"\x1bOA".to_vec()]);
}

#[test]
fn the_mouse_goes_to_a_program_that_asked_for_it() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            program(b"\x1b[?1000h\x1b[?1006h"),
            press(9, 9, MouseButton::Left).into(),
            press(9, 9, MouseButton::WheelUp).into(),
        ],
    )
    .unwrap();
    // One row down: the console starts under the menu bar.
    assert_eq!(
        typed_at_program(&app),
        [b"\x1b[<0;10;9M".to_vec(), b"\x1b[<64;10;9M".to_vec()]
    );
    assert!(!console(&app).screen.borrow().scrolled_back());
}

/// mc's own panel toggle, nano's Write Out: nothing is kept back.
#[test]
fn ctrl_o_is_the_program_s_too() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(
        &mut app,
        vec![
            program(b""),
            ctrl("o").into(),
            alt_x().into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert_eq!(
        typed_at_program(&app),
        [b"\x0f".to_vec(), b"\x1bx".to_vec()]
    );
    assert!(shell(&app).console_visible.get());
    assert_eq!(app.context.tree.focused(), Some(shell(&app).console));
}

// -- the console's selection ---------------------------------------------------

/// The console laid out at 80x24 and showing `text`.
fn console_with(app: &mut Application<Navigator>, text: &[u8]) -> WidgetId {
    let tree = &mut app.context.tree;
    let root = tree.root().unwrap();
    tree.layout(root, 80, 24);
    settle(); // the console's size first: the screen drops rows when it shrinks
    let id = tree.get::<Shell>(root).unwrap().console;
    let console = tree.get::<Console>(id).unwrap();
    console.on_output(text);
    settle();
    id
}

fn mouse(x: i32, y: i32, action: MouseAction) -> MouseClickEvent {
    MouseClickEvent {
        action,
        ..press(x, y, MouseButton::Left)
    }
}

fn drag(tree: &mut Tree, console: WidgetId, start: (i32, i32), end: (i32, i32)) {
    for event in [
        mouse(start.0, start.1, MouseAction::Press),
        mouse(end.0, end.1, MouseAction::Move),
        mouse(end.0, end.1, MouseAction::Release),
    ] {
        let mut widget = tree.take_widget::<Console>(console).unwrap();
        awaited(widget.on_mouse_click(console, tree, &event));
        tree.restore_widget(console, widget);
    }
}

fn copied(tree: &Tree) -> Vec<(String, bool)> {
    tree.take_clipboard_requests()
        .into_iter()
        .filter_map(|request| match request {
            ClipboardRequest::Copy { text, primary } => Some((text, primary)),
            ClipboardRequest::Paste { .. } => None,
        })
        .collect()
}

#[test]
fn a_drag_over_the_console_selects_and_copies_its_text() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let id = console_with(&mut app, b"first line\r\nsecond line");
    let tree = &mut app.context.tree;
    drag(tree, id, (6, 0), (5, 1));
    let console = tree.get::<Console>(id).unwrap();
    assert_eq!(console.selected_text(), "line\nsecond");
    assert_eq!(copied(tree), [("line\nsecond".to_string(), true)]);
    // Shown reversed, as a terminal shows its own.
    let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
    console.render(&tree.frame(id), &mut buffer);
    assert!(buffer.get(6, 0).style.reverse && !buffer.get(5, 0).style.reverse);
}

#[test]
fn ctrl_insert_copies_the_console_s_selection_before_the_command_line() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let id = console_with(&mut app, b"some output");
    let tree = &mut app.context.tree;
    drag(tree, id, (0, 0), (3, 0));
    tree.take_clipboard_requests();
    let shell = tree.root().unwrap();
    let mut widget = tree.take_widget::<Shell>(shell).unwrap();
    assert!(awaited(widget.on_key(shell, tree, &ctrl("insert"))));
    tree.restore_widget(shell, widget);
    assert_eq!(copied(tree), [("some".to_string(), false)]);
}

#[test]
fn a_double_click_selects_a_word_of_output() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let id = console_with(&mut app, b"ls -la /etc/hosts done");
    let tree = &mut app.context.tree;
    let mut widget = tree.take_widget::<Console>(id).unwrap();
    let event = DoubleClickEvent::of(&press(9, 0, MouseButton::Left));
    awaited(widget.on_double_click(id, tree, &event));
    tree.restore_widget(id, widget);
    assert_eq!(
        tree.get::<Console>(id).unwrap().selected_text(),
        "/etc/hosts"
    );
}

#[test]
fn new_output_clears_the_selection() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let id = console_with(&mut app, b"old");
    let tree = &mut app.context.tree;
    drag(tree, id, (0, 0), (2, 0));
    let console = tree.get::<Console>(id).unwrap();
    assert!(console.selection.get_untracked().is_some());
    console.on_output(b" new");
    assert_eq!(console.selection.get_untracked(), None);
}

#[test]
fn a_program_that_tracks_the_mouse_keeps_it() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    // A program running, with the mouse turned on, and its writes kept.
    let id = console_with(&mut app, b"text\x1b[?1000h");
    let tree = &mut app.context.tree;
    {
        let console = tree.get::<Console>(id).unwrap();
        console.busy.set(true);
        *console.typed.borrow_mut() = Some(Vec::new());
    }
    drag(tree, id, (0, 0), (3, 0));
    let console = tree.get::<Console>(id).unwrap();
    assert_eq!(console.selection.get_untracked(), None);
    assert!(!console.typed.borrow().as_ref().unwrap().is_empty());
}

// -- Tab completion ------------------------------------------------------------

/// What the stand-in shell was asked: the line, the caret and the directory.
type AskedList = Rc<RefCell<Vec<(String, usize, Option<PathBuf>)>>>;

/// A shell that is running, can complete, and answers with `candidates`
/// that start with the word from `start` (Python's `completing` fixture).
fn completing(app: &Application<Navigator>, start: usize, candidates: &[&str]) -> AskedList {
    let asked: AskedList = Rc::default();
    let kept = asked.clone();
    let candidates: Vec<String> = candidates.iter().map(|c| c.to_string()).collect();
    *console(app).completer.borrow_mut() = Some(Box::new(move |line, point, cwd| {
        kept.borrow_mut()
            .push((line.to_string(), point, cwd.map(Path::to_path_buf)));
        let word: String = line.chars().skip(start).take(point - start).collect();
        let found = candidates
            .iter()
            .filter(|candidate| candidate.starts_with(&word))
            .cloned()
            .collect();
        (start, found)
    }));
    asked
}

fn line_value(app: &Application<Navigator>) -> String {
    command_line(app).value()
}

/// The open modal's items, if it is a completion list: read inside the loop.
fn note_list(seen: &Arc<Mutex<Vec<Option<Vec<String>>>>>) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let items = context.tree.modal().and_then(|modal| {
            context.tree.get::<CompletionList>(modal).map(|list| {
                list.base
                    .list
                    .items
                    .get_untracked()
                    .iter()
                    .map(ToString::to_string)
                    .collect()
            })
        });
        seen.lock().unwrap().push(items);
    })
}

#[test]
fn tab_on_an_empty_line_still_switches_panels() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let asked = completing(&app, 0, &[]);
    run_app(&mut app, vec![key("tab").into()]).unwrap();
    assert_eq!(manager(&app).active_panel.get(), manager(&app).right);
    assert!(asked.borrow().is_empty());
}

#[test]
fn tab_completes_the_only_candidate_and_ends_the_word() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let asked = completing(&app, 0, &["echo"]);
    let mut actions = typed("ech");
    actions.push(key("tab").into());
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *asked.borrow(),
        [("ech".to_string(), 3, Some(root.clone()))]
    );
    assert_eq!(line_value(&app), "echo ");
    assert_eq!(manager(&app).active_panel.get(), manager(&app).left);
}

#[test]
fn a_directory_ends_in_a_slash() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    completing(&app, 3, &["alpha"]);
    let mut actions = typed("ls al");
    actions.push(key("tab").into());
    run_app(&mut app, actions).unwrap();
    assert_eq!(line_value(&app), "ls alpha/");
}

#[test]
fn a_name_the_shell_would_split_is_escaped() {
    let (_directory, root) = fixture();
    fs::write(root.join("my file"), "").unwrap();
    let mut app = quiet_navigator(&root);
    completing(&app, 3, &["my file"]);
    let mut actions = typed("ls my");
    actions.push(key("tab").into());
    run_app(&mut app, actions).unwrap();
    assert_eq!(line_value(&app), "ls my\\ file ");
}

#[test]
fn candidates_that_agree_extend_the_word() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    completing(&app, 4, &["checkout ", "cherry ", "cherry-pick "]);
    let mut actions = typed("git ch");
    actions.push(key("tab").into());
    run_app(&mut app, actions).unwrap();
    assert_eq!(line_value(&app), "git che");
}

#[test]
fn candidates_that_do_not_agree_are_listed() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    completing(&app, 3, &["alpha", "beta"]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = typed("ls ");
    actions.extend([
        key("tab").into(),
        note_list(&seen),
        key("down").into(),
        key("enter").into(),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [Some(vec!["alpha".to_string(), "beta".to_string()])]
    );
    assert_eq!(line_value(&app), "ls beta/");
    assert_eq!(app.context.tree.modal(), None);
}

/// Beyond Python's: the list is over the command line, not a dialog, so a
/// click past it leaves it open, where every other drop-down closes.
#[test]
fn a_click_outside_the_completion_list_leaves_it_open() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    completing(&app, 3, &["alpha", "beta"]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = typed("ls ");
    actions.extend([
        key("tab").into(),
        press(0, 0, MouseButton::Left).into(),
        note_list(&seen),
    ]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [Some(vec!["alpha".to_string(), "beta".to_string()])]
    );
}

#[test]
fn an_answer_to_a_line_that_moved_on_is_dropped() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    run_app(&mut app, typed("ls x")).unwrap();
    let tree = &mut app.context.tree;
    let id = tree.root().unwrap();
    let mut shell = tree.take_widget::<Shell>(id).unwrap();
    let ready = CompletionsReady {
        line: "ls ".to_string(),
        point: 3,
        start: 3,
        candidates: vec!["alpha".to_string()],
    };
    shell.completions_ready(tree, &ready);
    tree.restore_widget(id, shell);
    assert_eq!(line_value(&app), "ls x");
}

#[test]
fn typing_with_the_list_open_narrows_it_and_edits_the_line() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    completing(&app, 3, &["alpha", "apple", "beta"]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let note_line = || {
        let lines = lines.clone();
        Action::call(move |context| {
            let root = context.tree.root().unwrap();
            let line = context.tree.get::<Shell>(root).unwrap().command_line;
            let value = context.tree.get::<CommandLine>(line).unwrap().value();
            lines.lock().unwrap().push(value);
        })
    };
    let mut actions = typed("ls ");
    actions.push(key("tab").into());
    actions.extend(typed("a"));
    actions.extend([note_line(), note_list(&seen)]);
    actions.extend(typed("l"));
    actions.extend([note_line(), note_list(&seen)]);
    actions.extend([
        key("backspace").into(),
        note_list(&seen),
        key("enter").into(),
    ]);
    run_app(&mut app, actions).unwrap();
    let list = |items: &[&str]| Some(items.iter().map(|item| item.to_string()).collect());
    assert_eq!(*lines.lock().unwrap(), ["ls a", "ls al"]);
    assert_eq!(
        *seen.lock().unwrap(),
        [
            list(&["alpha", "apple"]),
            // One left, and still a list: typing is not choosing.
            list(&["alpha"]),
            list(&["alpha", "apple"]),
        ]
    );
    assert_eq!(line_value(&app), "ls alpha/");
    assert_eq!(app.context.tree.modal(), None);
}

#[test]
fn a_blank_or_backspacing_past_the_word_closes_the_list() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    completing(&app, 3, &["alpha", "beta"]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut actions = typed("ls ");
    actions.push(key("tab").into());
    actions.extend(typed(" "));
    actions.push(note_list(&seen));
    run_app(&mut app, actions).unwrap();
    assert_eq!(*seen.lock().unwrap(), [None]);
    assert_eq!(app.context.tree.modal(), None);
    assert_eq!(line_value(&app), "ls  ");
}

#[test]
fn typing_what_nothing_starts_with_closes_the_list() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    completing(&app, 3, &["alpha", "beta"]);
    let mut actions = typed("ls ");
    actions.push(key("tab").into());
    actions.extend(typed("z"));
    run_app(&mut app, actions).unwrap();
    assert_eq!(app.context.tree.modal(), None);
    assert_eq!(line_value(&app), "ls z");
}

#[test]
fn the_completion_list_does_not_dim_the_line_being_typed() {
    let mut tree = Tree::new();
    let id = CompletionList::insert(&mut tree, Frame::default());
    assert!(!tree.get::<CompletionList>(id).unwrap().dims_beneath());
}

// -- Up, Down and Ctrl+R on the console ----------------------------------------

/// A running shell whose history is two entries and whose atuin searches
/// are recorded (Python's `shell_history` fixture); `atuin` binds Up and
/// Ctrl+R to it.
fn shell_history(app: &Application<Navigator>, atuin: bool) {
    let console = console(app);
    *console.history_entries.borrow_mut() =
        Some(vec!["echo second".to_string(), "echo first".to_string()]);
    *console.searches.borrow_mut() = Some(Vec::new());
    let mut subshell = console.subshell.borrow_mut();
    let binding = atuin.then(|| "atuin".to_string());
    subshell.up_binding = binding.clone();
    subshell.search_binding = binding;
}

fn searches(app: &Application<Navigator>) -> Vec<(String, Vec<String>)> {
    console(app).searches.borrow().clone().unwrap()
}

#[test]
fn up_and_down_on_the_console_walk_the_shell_s_history() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    shell_history(&app, false);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let note = || {
        let seen = seen.clone();
        Action::call(move |context| {
            let root = context.tree.root().unwrap();
            let line = context.tree.get::<Shell>(root).unwrap().command_line;
            let value = context.tree.get::<CommandLine>(line).unwrap().value();
            seen.lock().unwrap().push(value);
        })
    };
    let mut actions = vec![ctrl("o").into()];
    actions.extend(typed("ec"));
    for name in ["up", "up", "up", "down", "down"] {
        actions.extend([key(name).into(), note()]);
    }
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "echo second",
            "echo first",
            "echo first",
            "echo second",
            "ec"
        ]
    );
}

#[test]
fn up_with_the_panels_up_is_still_the_panel_s() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    shell_history(&app, false);
    run_app(&mut app, vec![key("down").into(), key("up").into()]).unwrap();
    assert_eq!(left(&app).cursor.get(), 0);
    assert_eq!(line_value(&app), "");
}

#[test]
fn up_runs_atuin_where_the_user_s_up_does() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    shell_history(&app, true);
    let mut actions = vec![ctrl("o").into()];
    actions.extend(typed("gi"));
    actions.extend([key("up").into(), ctrl("r").into()]);
    run_app(&mut app, actions).unwrap();
    let strings = |words: &[&str]| {
        words
            .iter()
            .map(|word| word.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        searches(&app),
        [
            (
                "gi".to_string(),
                strings(&["--shell-up-key-binding", "--keymap-mode=emacs"])
            ),
            ("gi".to_string(), strings(&["--keymap-mode=emacs"])),
        ]
    );
}

#[test]
fn ctrl_r_on_the_console_is_nothing_without_atuin() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    shell_history(&app, false);
    run_app(&mut app, vec![ctrl("o").into(), ctrl("r").into()]).unwrap();
    assert!(searches(&app).is_empty());
}

#[test]
fn what_atuin_chose_goes_on_the_line_or_runs() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    *console(&app).ran.borrow_mut() = Some(Vec::new());
    let tree = &mut app.context.tree;
    let id = tree.root().unwrap();
    let mut shell = tree.take_widget::<Shell>(id).unwrap();
    shell.history_chosen(tree, "git status");
    assert_eq!(
        tree.get::<CommandLine>(shell.command_line).unwrap().value(),
        "git status"
    );
    shell.history_chosen(tree, "__atuin_accept__:make test");
    tree.get::<CommandLine>(shell.command_line).unwrap().clear();
    shell.history_chosen(tree, ""); // cancelled
    assert_eq!(
        tree.get::<CommandLine>(shell.command_line).unwrap().value(),
        ""
    );
    tree.restore_widget(id, shell);
    let ran = console(&app).ran.borrow().clone().unwrap();
    assert_eq!(ran.len(), 1);
    assert_eq!(ran[0].0, "make test");
}

// -- the active panel while the focus is elsewhere ------------------------------

fn quiet_navigator_on_two(left: &Path, right: &Path) -> Application<Navigator> {
    let app = Navigator::application(left.to_path_buf(), right.to_path_buf(), default_scheme())
        .unwrap()
        .with_terminal(FakeTerminal::new(80, 24));
    console(&app).is_quiet.set(true);
    app
}

/// Right panel active, then Ctrl+O: the console has the keyboard now, and a
/// command still runs where the right panel is -- not back in the left.
#[test]
fn the_console_keeps_the_panel_that_was_active() {
    let (_directory, root) = fixture();
    let alpha = root.join("alpha");
    let mut app = quiet_navigator_on_two(&root, &alpha);
    *console(&app).synced.borrow_mut() = Some(Vec::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let focused = Arc::new(Mutex::new(Vec::new()));
    let (note, note_focus) = (seen.clone(), focused.clone());
    run_app(
        &mut app,
        vec![
            key("tab").into(),
            ctrl("o").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                let manager = tree.get::<Manager>(shell.manager).unwrap();
                note.lock().unwrap().push((
                    shell.command_directory(tree),
                    shell.command_prompt(tree),
                    manager.active_panel.get() == manager.right,
                ));
            }),
            ctrl("o").into(),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                let manager = tree.get::<Manager>(shell.manager).unwrap();
                note_focus
                    .lock()
                    .unwrap()
                    .push(tree.focused() == Some(manager.right));
            }),
        ],
    )
    .unwrap();
    assert_eq!(
        seen.lock().unwrap()[0],
        (Some(alpha.clone()), format!("{}$", alpha.display()), true)
    );
    assert_eq!(
        console(&app).synced.borrow().as_ref().unwrap().last(),
        Some(&alpha)
    );
    // And Ctrl+O again hands the keyboard back to the right panel.
    assert_eq!(*focused.lock().unwrap(), [true]);
}

#[test]
fn a_dialog_does_not_move_the_active_panel() {
    let (_directory, root) = fixture();
    let alpha = root.join("alpha");
    let mut app = quiet_navigator_on_two(&root, &alpha);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let note = seen.clone();
    run_app(
        &mut app,
        vec![
            key("tab").into(),
            // The focus goes somewhere else entirely.
            Action::call(|context| {
                let console = context
                    .tree
                    .get::<Shell>(context.tree.root().unwrap())
                    .unwrap()
                    .console;
                context.tree.focus(console);
            }),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                let manager = tree.get::<Manager>(shell.manager).unwrap();
                note.lock()
                    .unwrap()
                    .push(manager.active_panel.get() == manager.right);
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

// -- running a file, and putting its name on the command line -------------------

/// Put the left panel's cursor on `name`, from inside the loop.
fn on_entry(name: &'static str) -> Action {
    Action::call(move |context| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        let manager = tree.get::<Manager>(shell.manager).unwrap();
        let panel = tree.get::<Panel>(manager.left).unwrap();
        let at = panel
            .entries()
            .iter()
            .position(|entry| entry.name == name)
            .unwrap();
        panel.cursor.set(at as i32);
    })
}

/// The fixture with an executable script whose name has a blank in it.
fn runnable() -> (TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let (directory, root) = fixture();
    let script = root.join("run me.sh");
    fs::write(&script, "#!/bin/sh\necho ran\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    (directory, root)
}

/// The commands the quiet console was asked to run.
fn commands_ran(app: &Application<Navigator>) -> Vec<String> {
    console(app)
        .ran
        .borrow()
        .as_ref()
        .unwrap()
        .iter()
        .map(|(command, _)| command.clone())
        .collect()
}

#[test]
fn enter_on_an_executable_runs_it() {
    let (_directory, root) = runnable();
    let mut app = quiet_navigator(&root);
    *console(&app).ran.borrow_mut() = Some(Vec::new());
    run_app(&mut app, vec![on_entry("run me.sh"), key("enter").into()]).unwrap();
    assert_eq!(commands_ran(&app), ["./run\\ me.sh"]);
}

#[test]
fn enter_on_a_plain_file_runs_nothing() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    *console(&app).ran.borrow_mut() = Some(Vec::new());
    run_app(&mut app, vec![on_entry("one.txt"), key("enter").into()]).unwrap();
    assert!(commands_ran(&app).is_empty());
    assert_eq!(left(&app).path.get(), root);
}

#[test]
fn ctrl_enter_puts_the_name_on_the_command_line() {
    let alt_enter = KeyEvent {
        alt: true,
        ..key("enter")
    };
    for enter in [ctrl("enter"), alt_enter] {
        let (_directory, root) = runnable();
        let mut app = quiet_navigator(&root);
        let mut actions = typed("cat");
        actions.extend([
            on_entry("one.txt"),
            enter.clone().into(),
            on_entry("run me.sh"),
            enter.clone().into(),
        ]);
        run_app(&mut app, actions).unwrap();
        // A space before the first, because the caret was after a word; one
        // after each, so the next can follow; and the blank in a name escaped.
        assert_eq!(line_value(&app), "cat one.txt run\\ me.sh ", "{enter:?}");
    }
}

#[test]
fn ctrl_enter_on_dot_dot_is_the_directory_itself() {
    let (_directory, root) = fixture();
    let alpha = root.join("alpha");
    let mut app = quiet_navigator(&alpha);
    run_app(&mut app, vec![on_entry(".."), ctrl("enter").into()]).unwrap();
    assert_eq!(line_value(&app), format!("{}/", alpha.display()));
}

#[test]
fn ctrl_shift_enter_puts_the_whole_path() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let enter = KeyEvent {
        shift: true,
        ..ctrl("enter")
    };
    run_app(&mut app, vec![on_entry("one.txt"), enter.into()]).unwrap();
    assert_eq!(
        line_value(&app),
        format!("{} ", root.join("one.txt").display())
    );
}

#[test]
fn a_ctrl_double_click_is_ctrl_enter() {
    let (_directory, root) = fixture();
    let mut app = quiet_navigator(&root);
    let (x, y) = {
        let tree = &mut app.context.tree;
        let shell = tree.root().unwrap();
        tree.layout(shell, 80, 24);
        settle();
        let panel_id = manager_of(tree, shell).left;
        let panel = tree.get::<Panel>(panel_id).unwrap();
        let row = names(panel)
            .iter()
            .position(|name| name == "one.txt")
            .unwrap() as i32;
        let local = row - panel.scroll.get() + panel.inset.get() + panel.header.get();
        let (dx, dy) = tree.offset(panel_id);
        let frame = tree.frame(panel_id);
        (dx + frame.x + 2, dy + frame.y + local)
    };
    let click = DoubleClickEvent::of(&MouseClickEvent {
        ctrl: true,
        ..press(x, y, MouseButton::Left)
    });
    run_app(
        &mut app,
        vec![on_entry("one.txt"), Event::DoubleClick(click).into()],
    )
    .unwrap();
    assert_eq!(line_value(&app), "one.txt ");
}

// -- running as root ----------------------------------------------------------

/// Pretend to be the user `uid` until the guard drops (Python's
/// monkeypatched `os.geteuid`).
/// Every entry's owner reads `owner` until the guard drops: Python's
/// monkeypatched `DirEntry.display_owner`.
fn owner(owner: &'static str) -> impl Drop {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            panel_hooks::OWNER.with(|slot| slot.set(None));
        }
    }
    panel_hooks::OWNER.with(|slot| slot.set(Some(owner)));
    Restore
}

fn effective_uid(uid: u32) -> impl Drop {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            shell_hooks::EFFECTIVE_UID.with(|slot| slot.set(None));
        }
    }
    shell_hooks::EFFECTIVE_UID.with(|slot| slot.set(Some(uid)));
    Restore
}

/// A title's colours, as indices.
fn title_colors(geometry: &Geometry, states: &[(&str, bool)]) -> (Option<Color>, Option<Color>) {
    let style = geometry.part_style("title", &[], states);
    (style.fg, style.bg)
}

const ROOT_TITLE: (Option<Color>, Option<Color>) =
    (Some(Color::Indexed(15)), Some(Color::Indexed(1)));

#[test]
fn running_as_root_marks_every_title_dark_red() {
    let _root = effective_uid(0);
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let shell_id = app.context.tree.root().unwrap();
    assert!(
        app.context
            .tree
            .geometry(shell_id)
            .classes
            .get()
            .contains("root")
    );
    let tree = &app.context.tree;
    let manager_id = shell(&app).manager;
    assert_eq!(title_colors(&tree.geometry(manager_id), &[]), ROOT_TITLE);
    let manager = manager(&app);
    let active = manager.active_panel.get();
    let passive = if active == manager.left {
        manager.right
    } else {
        manager.left
    };
    assert_eq!(tree.focused(), Some(active));
    assert_eq!(title_colors(&tree.geometry(active), &[]), ROOT_TITLE);
    assert_ne!(title_colors(&tree.geometry(passive), &[]).1, ROOT_TITLE.1);
    let tree = &mut app.context.tree;
    let dialog = MkdirDialog::insert(tree, Frame::default());
    tree.overlay(dialog);
    settle();
    assert_eq!(title_colors(&tree.geometry(dialog), &[]), ROOT_TITLE);
}

#[test]
fn an_ordinary_user_s_titles_are_the_theme_s() {
    let _user = effective_uid(1000);
    let (_directory, root) = fixture();
    let app = navigator(&root);
    let tree = &app.context.tree;
    assert!(
        !tree
            .geometry(tree.root().unwrap())
            .classes
            .get()
            .contains("root")
    );
    assert_ne!(
        title_colors(&tree.geometry(shell(&app).manager), &[]).1,
        ROOT_TITLE.1
    );
}

// -- Panel is the file manager's own menu ---------------------------------------

/// What the main menu bar shows, the active window's menus spliced in.
fn bar_captions(tree: &Tree) -> Vec<String> {
    let menu = tree.get::<Shell>(tree.root().unwrap()).unwrap().menu;
    MenuBar::entries(tree, menu)
        .into_iter()
        .map(|entry| parse_shortcut(&sub_menu::text_of(tree, entry)).0)
        .collect()
}

#[test]
fn panel_is_on_the_bar_only_while_a_file_manager_is_active() {
    let (_directory, root) = fixture();
    fs::write(root.join("note.txt"), "hello\n").unwrap();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let bar = |seen: &Arc<Mutex<Vec<Vec<String>>>>| {
        let seen = seen.clone();
        Action::call(move |context| seen.lock().unwrap().push(bar_captions(&context.tree)))
    };
    let enabled = Arc::new(Mutex::new(None));
    let new_enabled = enabled.clone();
    run_app(
        &mut app,
        vec![
            bar(&seen),
            key("end").into(),
            key("f3").into(), // a viewer
            Action::call(|_| {}),
            bar(&seen),
            key("escape").into(),
            Action::call(|_| {}),
            Action::call(|context| {
                let tree = &mut context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                let (desktop, manager) = (shell.desktop, shell.manager);
                Desktop::with(tree, desktop, |on, tree| {
                    on.close_window(desktop, tree, manager)
                });
            }),
            Action::call(|_| {}),
            bar(&seen), // an empty desktop
            Action::call(move |context| {
                let tree = &context.tree;
                *new_enabled.lock().unwrap() = Some(tree.command_enabled_from(
                    &crate::widgets::shell::commands::NewManager,
                    tree.focused(),
                ));
            }),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
    assert_eq!(
        seen[0],
        names(&[
            "≡",
            "File",
            "Disk",
            "Utilities",
            "Panel",
            "Manager",
            "Options",
            "Window"
        ])
    );
    assert_eq!(
        seen[1],
        names(&[
            "≡",
            "File",
            "View",
            "Disk",
            "Utilities",
            "Manager",
            "Options",
            "Window"
        ])
    );
    assert_eq!(
        seen[2],
        names(&[
            "≡",
            "File",
            "Disk",
            "Utilities",
            "Manager",
            "Options",
            "Window"
        ])
    );
    assert_eq!(*enabled.lock().unwrap(), Some(true));
}

#[test]
fn the_panel_menu_holds_the_tree_info_and_quick_view_and_manager_does_not() {
    let (_directory, root) = fixture();
    let mut app = navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let tree_shown = Arc::new(Mutex::new(false));
    let shown = tree_shown.clone();
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                let tree = &context.tree;
                let menu = tree.get::<Shell>(tree.root().unwrap()).unwrap().menu;
                let names = |caption: &str| -> Vec<String> {
                    sub_menu::entries(tree, menu_entry(tree, menu, &[caption]))
                        .into_iter()
                        .map(|entry| parse_shortcut(&sub_menu::text_of(tree, entry)).0)
                        .collect()
                };
                look.lock()
                    .unwrap()
                    .extend([names("Panel"), names("Manager")]);
            }),
            alt_letter('p').into(),
            letter_key('y').into(),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let manager = tree.get::<Shell>(tree.root().unwrap()).unwrap().manager;
                let directory_tree = tree.get::<Manager>(manager).unwrap().directory_tree;
                *shown.lock().unwrap() = tree.geometry(directory_tree).visible.get();
            }),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    let (panel, manager) = (&seen[0], &seen[1]);
    for caption in ["Directory tree", "Info", "Quick view"] {
        assert!(panel.iter().any(|name| name == caption), "{caption}");
        assert!(!manager.iter().any(|name| name == caption), "{caption}");
    }
    assert_eq!(manager[0], "New");
    // Alt+P, then the entry's letter: the menu runs Ctrl+T's command.
    assert!(*tree_shown.lock().unwrap());
}
