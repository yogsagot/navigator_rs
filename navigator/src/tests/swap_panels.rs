//! Ctrl+U: `cmSwapPanels`, the two sides change places -- Python's
//! `test_swap_panels.py`.

use std::fs;
use std::path::{Path, PathBuf};

use navkit::application::Application;
use navkit::testing::{Action, run_app};
use navkit::{Tree, WidgetId};
use tempfile::TempDir;

use super::{ctrl_key, manager, quiet_navigator_on_two};
use crate::Navigator;
use crate::widgets::manager::panel::Panel;

/// `west` and `east`, each with a.txt, b.txt and c.txt.
fn sides() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    for side in ["west", "east"] {
        fs::create_dir(root.join(side)).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(root.join(side).join(name), side).unwrap();
        }
    }
    (directory, root)
}

fn navigator(root: &Path) -> Application<Navigator> {
    quiet_navigator_on_two(&root.join("west"), &root.join("east"))
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn panel(app: &Application<Navigator>, id: WidgetId) -> &Panel {
    app.context.tree.get::<Panel>(id).unwrap()
}

fn path(app: &Application<Navigator>, id: WidgetId) -> PathBuf {
    panel(app, id).path.get_untracked()
}

fn x_of(tree: &Tree, id: WidgetId) -> i32 {
    tree.geometry(id).x.get_untracked()
}

#[test]
fn ctrl_u_swaps_the_panels_whole_and_the_keyboard_goes_with_its_panel() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    let (west, east) = (manager(&app).left, manager(&app).right);
    let before = Action::call(|context| {
        let tree = &context.tree;
        let shell = tree
            .get::<crate::widgets::Shell>(tree.root().unwrap())
            .unwrap();
        let manager = tree.get::<crate::widgets::Manager>(shell.manager).unwrap();
        let left = tree.get::<Panel>(manager.left).unwrap();
        left.cursor.set(2);
        left.marked.set(["a.txt".to_string()].into());
    });
    let places = (x_of(&app.context.tree, west), x_of(&app.context.tree, east));
    run_app(&mut app, vec![pause(), before, ctrl_key("u"), pause()]).unwrap();
    let m = manager(&app);
    assert_eq!((m.left, m.right), (east, west));
    assert_eq!(path(&app, m.right), root.join("west"));
    assert_eq!(path(&app, m.left), root.join("east"));
    let tree = &app.context.tree;
    assert_eq!((x_of(tree, m.left), x_of(tree, m.right)), places);
    assert_eq!(panel(&app, m.right).cursor.get_untracked(), 2);
    assert_eq!(
        panel(&app, m.right).marked.get_untracked(),
        ["a.txt".to_string()].into()
    );
    assert_eq!(tree.focused(), Some(m.right));
    assert_eq!(m.active_panel.get_untracked(), m.right);
}

#[test]
fn ctrl_u_twice_puts_everything_back() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![ctrl_key("u"), pause(), ctrl_key("u"), pause()],
    )
    .unwrap();
    let m = manager(&app);
    assert_eq!(path(&app, m.left), root.join("west"));
    assert_eq!(path(&app, m.right), root.join("east"));
    let tree = &app.context.tree;
    assert!(x_of(tree, m.left) < x_of(tree, m.right));
    assert_eq!(tree.focused(), Some(m.left));
}

#[test]
fn a_tree_standing_in_for_a_panel_goes_with_it() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![ctrl_key("t"), pause(), ctrl_key("u"), pause()],
    )
    .unwrap();
    let m = manager(&app);
    // The tree stood in for the passive east panel on the right: now on the
    // left.
    assert_eq!(m.replacement.get_untracked(), Some(m.directory_tree));
    assert_eq!(m.replaced.get_untracked(), Some(m.left));
    assert_eq!(path(&app, m.left), root.join("east"));
    let tree = &app.context.tree;
    assert!(x_of(tree, m.directory_tree) < x_of(tree, m.right));
    assert_eq!(tree.focused(), Some(m.right));
    assert_eq!(path(&app, m.right), root.join("west"));
}

#[test]
fn a_hidden_side_is_shown_and_the_panels_swap() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![ctrl_key("f2"), pause(), ctrl_key("u"), pause()],
    )
    .unwrap();
    let m = manager(&app);
    let tree = &app.context.tree;
    assert_eq!(m.hidden_side.get_untracked(), None);
    assert!(tree.geometry(m.left).visible.get_untracked());
    assert!(tree.geometry(m.right).visible.get_untracked());
    assert_eq!(path(&app, m.left), root.join("east"));
    assert_eq!(path(&app, m.right), root.join("west"));
    assert!(m.markup.base.zoomed.get_untracked());
}

#[test]
fn hide_left_hides_whatever_is_on_the_left_now() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![ctrl_key("u"), pause(), ctrl_key("f1"), pause()],
    )
    .unwrap();
    let m = manager(&app);
    assert_eq!(m.hidden_side.get_untracked(), Some(super::Side::Left));
    assert_eq!(path(&app, m.left), root.join("east"));
    assert!(!app.context.tree.geometry(m.left).visible.get_untracked());
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn manager_swap_panels_runs_the_command() {
    use navml::widgets::menu::sub_menu::{Anchor, item_for};
    let (_directory, root) = sides();
    let app = navigator(&root);
    let tree = &app.context.tree;
    let shell = tree
        .get::<crate::widgets::Shell>(tree.root().unwrap())
        .unwrap();
    let menu = tree
        .get::<crate::widgets::shell::main_menu::MainMenu>(shell.menu)
        .unwrap()
        .manager;
    let item = item_for(
        tree,
        menu,
        &Anchor::kind::<crate::widgets::manager::commands::SwapPanels>(),
    );
    assert!(item.is_some());
}

#[test]
fn a_tree_standing_in_for_the_left_panel_goes_to_the_right() {
    let (_directory, root) = sides();
    let mut app = navigator(&root);
    run_app(
        &mut app,
        vec![
            Action::call(|context| {
                let tree = &mut context.tree;
                let right = super::the_manager(tree).right;
                tree.focus(right);
            }),
            pause(),
            ctrl_key("t"),
            pause(),
            ctrl_key("u"),
            pause(),
        ],
    )
    .unwrap();
    let m = manager(&app);
    // The tree stood in for the passive west panel on the left: now on the
    // right, beside it.
    assert_eq!(m.replaced.get_untracked(), Some(m.right));
    assert_eq!(path(&app, m.right), root.join("west"));
    let tree = &app.context.tree;
    assert!(x_of(tree, m.left) < x_of(tree, m.directory_tree));
    assert_eq!(tree.focused(), Some(m.left));
}
