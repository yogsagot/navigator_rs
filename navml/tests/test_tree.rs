//! Trees: the library's `TreeView`.
//!
//! Python's `tests/test_tree.py`, its first part.  The directory tree in the
//! file manager is nav's, in `navigator/src/tests.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use navkit::events::{CustomEvent, Event, MouseAction, MouseButton, MouseClickEvent};
use navkit::style::DEFAULT_STYLE;
use navkit::stylesheet::parse;
use navkit::testing::{FakeTerminal, NoHooks, awaited, key, settle};
use navkit::{Application, KeyEvent, ScreenBuffer, Surface, Tree, Widget, WidgetId};
use navml::widgets::dialog::commands::QuickSearch;
use navml::widgets::dialog::tree_view::{ChosenEvent, TreeNode, TreeRow, TreeView};

fn node(name: &str, children: Vec<TreeNode>, expanded: bool) -> TreeNode {
    let made = TreeNode::new(name, children);
    made.set_expanded(expanded);
    made
}

fn leaf(name: &str) -> TreeNode {
    node(name, Vec::new(), false)
}

/// `/` with bin, usr (lib (x), share) and var; the root and usr open.
fn sample() -> TreeNode {
    node(
        "/",
        vec![
            leaf("bin"),
            node(
                "usr",
                vec![node("lib", vec![leaf("x")], false), leaf("share")],
                true,
            ),
            leaf("var"),
        ],
        true,
    )
}

/// Enough of a sheet that the cursor's style differs from a name's.
const SHEET: &str = "TreeView::node:selected { bg: red }";

struct Mounted {
    app: Application<NoHooks>,
    id: WidgetId,
}

impl Mounted {
    fn tree(&self) -> &Tree {
        &self.app.context.tree
    }

    fn view(&self) -> &TreeView {
        self.tree().get::<TreeView>(self.id).unwrap()
    }

    fn root(&self) -> TreeNode {
        self.view().root.get().unwrap()
    }

    fn names(&self) -> Vec<String> {
        self.view()
            .items
            .get()
            .iter()
            .map(|item| item.get::<TreeRow>().unwrap().node.name().to_string())
            .collect()
    }

    fn buffer(&self) -> ScreenBuffer {
        let frame = self.tree().frame(self.id);
        let mut buffer = ScreenBuffer::new(frame.width, frame.height, DEFAULT_STYLE);
        self.tree().render_tree(self.id, &mut buffer);
        buffer
    }

    /// Without the frame's right edge, so a row reads as what the tree drew.
    fn rows(&self) -> Vec<String> {
        let buffer = self.buffer();
        (0..buffer.height)
            .map(|y| {
                let row: String = (0..buffer.width - 1)
                    .map(|x| {
                        let text = buffer.get(x, y).text.to_string();
                        if text.is_empty() {
                            " ".to_string()
                        } else {
                            text
                        }
                    })
                    .collect();
                row.trim_end().to_string()
            })
            .collect()
    }

    fn press(&mut self, events: impl IntoIterator<Item = KeyEvent>) {
        for event in events {
            awaited(self.app.handle_now(Event::Key(event)));
            settle();
        }
    }
}

fn mounted_tree(root: Option<TreeNode>, width: i32, height: i32) -> Mounted {
    let mut app = Application::new(NoHooks)
        .with_terminal(FakeTerminal::new(width, height))
        .with_stylesheet(parse(SHEET).unwrap());
    let id = TreeView::insert(&mut app.context.tree, Default::default());
    app.context
        .tree
        .get::<TreeView>(id)
        .unwrap()
        .root
        .set(Some(root.unwrap_or_else(sample)));
    app.set_root(Some(id));
    let geometry = app.context.tree.geometry(id);
    geometry.x.set(0);
    geometry.y.set(0);
    geometry.width.set(width);
    geometry.height.set(height);
    app.context.tree.focus(id);
    settle();
    Mounted { app, id }
}

fn sample_tree() -> Mounted {
    mounted_tree(None, 30, 10)
}

fn child(node: &TreeNode, index: usize) -> TreeNode {
    node.children()[index].clone()
}

fn typed(char: char) -> KeyEvent {
    KeyEvent {
        char: Some(char),
        ..key(&char.to_string())
    }
}

// -- drawing, as TTreeView.Draw does -----------------------------------------

#[test]
fn branches_rails_and_markers_are_drawn_as_the_original_draws_them() {
    let tree = sample_tree();
    assert_eq!(
        tree.rows()[1..7],
        [
            "│  /",
            "│  ├───bin",
            "│  ├─[-] usr",
            "│  │  ├─[+] lib",
            "│  │  └───share",
            "│  └───var",
        ]
    );
}

#[test]
fn the_expanded_view_draws_a_junction_instead_of_a_marker() {
    let tree = sample_tree();
    tree.view().collapsible.set(false);
    settle();
    let rows = tree.rows();
    assert!(rows.contains(&"│  ├──┬usr".to_string()), "{rows:?}");
    assert!(rows.contains(&"│  │  │  └───x".to_string()), "{rows:?}"); // everything is shown
}

#[test]
fn the_cursor_marks_the_name_one_column_early_and_nothing_else() {
    let tree = sample_tree();
    tree.view().cursor.set(1); // bin
    settle();
    let buffer = tree.buffer();
    let selected = tree
        .tree()
        .geometry(tree.id)
        .part_style("node", &[], &[("selected", true)]);
    // " bin " begins on the last cell of "├───"
    let marked: Vec<bool> = (5..12)
        .map(|x| buffer.get(x, 2).style == selected)
        .collect();
    assert_eq!(marked, [false, true, true, true, true, true, false]);
}

// -- the node model and what the view does with it ---------------------------

#[test]
fn a_branch_opens_and_closes_and_the_cursor_follows_a_closed_one() {
    let tree = sample_tree();
    let cells = tree.view().cells();
    let usr = child(&tree.root(), 1);
    cells.toggle(&child(&usr, 0));
    settle();
    assert_eq!(
        tree.names(),
        ["/", "bin", "usr", "lib", "x", "share", "var"]
    );
    tree.view().cursor.set(4); // x
    settle();
    cells.toggle(&usr); // close usr, around the cursor
    settle();
    assert_eq!(tree.names(), ["/", "bin", "usr", "var"]);
    assert_eq!(tree.view().selected_node.get().unwrap().name(), "usr");
}

#[test]
fn children_are_read_only_when_a_branch_opens() {
    let calls: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let loader: navml::widgets::dialog::tree_view::Loader = Rc::new(move |parent: &TreeNode| {
        seen.borrow_mut().push(parent.name().to_string());
        Ok(vec![leaf("child")])
    });
    let root = TreeNode::lazy("/", loader.clone(), None);
    root.set_expanded(true);
    let lazy = TreeNode::lazy("lazy", loader, Some(Rc::new(|_: &TreeNode| Ok(true))));
    root.set_children(vec![lazy.clone()]);
    let tree = mounted_tree(Some(root), 30, 10);
    assert!(calls.borrow().is_empty());
    tree.view().cells().toggle(&lazy);
    settle();
    assert_eq!(*calls.borrow(), ["lazy"]);
    assert_eq!(tree.names(), ["/", "lazy", "child"]);
}

#[test]
fn a_probe_answers_for_an_unopened_branch_and_an_empty_one_loses_its_marker() {
    let empty = TreeNode::lazy("empty", Rc::new(|_: &TreeNode| Ok(Vec::new())), None);
    let root = node("/", Vec::new(), true);
    root.set_children(vec![empty.clone()]);
    let tree = mounted_tree(Some(root), 30, 10);
    // Unknown: assumed to have some.
    assert!(!tree.rows().concat().contains("├───empty"));
    tree.view().cells().toggle(&empty);
    settle();
    assert!(tree.rows().iter().any(|row| row.ends_with("└───empty")));
}

#[test]
fn locate_opens_every_branch_above_the_node_it_finds() {
    let tree = sample_tree();
    let cells = tree.view().cells();
    child(&tree.root(), 1).set_expanded(false);
    cells.refresh();
    settle();
    let found = cells.locate(&["/", "usr", "lib", "x", "missing"]).unwrap();
    settle();
    assert_eq!(found.name(), "x");
    assert_eq!(tree.view().selected_node.get(), Some(found));
    assert_eq!(
        tree.names(),
        ["/", "bin", "usr", "lib", "x", "share", "var"]
    );
}

// -- keys and the mouse --------------------------------------------------------

#[test]
fn right_opens_the_branch_and_moves_to_its_first_child() {
    let mut tree = sample_tree();
    tree.view().cursor.set(3); // lib, closed
    settle();
    tree.press([key("right")]);
    assert!(child(&child(&tree.root(), 1), 0).is_expanded());
    let selected = |tree: &Mounted| tree.view().selected_node.get().unwrap().name().to_string();
    assert_eq!(selected(&tree), "x");
    tree.press([key("right")]); // x has no children: down a row
    assert_eq!(selected(&tree), "share");
}

#[test]
fn left_and_backspace_move_to_the_parent() {
    for name in ["left", "backspace"] {
        let mut tree = sample_tree();
        tree.view().cursor.set(4); // share
        settle();
        let selected = |tree: &Mounted| tree.view().selected_node.get().unwrap().name().to_string();
        tree.press([key(name)]);
        assert_eq!(selected(&tree), "usr", "{name}");
        tree.press([key(name)]);
        assert_eq!(selected(&tree), "/", "{name}");
        tree.press([key(name)]); // the root has no parent
        assert_eq!(selected(&tree), "/", "{name}");
    }
}

#[test]
fn backspace_closes_the_parent_and_left_does_not() {
    let mut tree = sample_tree();
    let usr = child(&tree.root(), 1);
    tree.view().cursor.set(4); // share
    settle();
    tree.press([key("left")]);
    assert_eq!(tree.view().selected_node.get(), Some(usr.clone()));
    assert!(usr.is_expanded());
    tree.view().cursor.set(4);
    settle();
    tree.press([key("backspace")]);
    assert_eq!(tree.view().selected_node.get(), Some(usr.clone()));
    assert!(!usr.is_expanded());
    assert!(!tree.names().contains(&"share".to_string()));
}

#[test]
fn space_plus_and_minus_toggle_the_branch_under_the_cursor() {
    for event in [
        KeyEvent {
            char: Some(' '),
            ..key("space")
        },
        typed('+'),
        typed('-'),
    ] {
        let mut tree = sample_tree();
        tree.view().cursor.set(3); // lib, closed
        settle();
        tree.press([event.clone()]);
        assert!(
            child(&child(&tree.root(), 1), 0).is_expanded(),
            "{}",
            event.name()
        );
    }
}

#[test]
fn star_opens_every_branch_already_read() {
    let mut tree = sample_tree();
    child(&child(&tree.root(), 1), 0).children(); // lib is read, not open
    tree.press([typed('*')]);
    assert!(tree.names().contains(&"x".to_string()));
}

#[test]
fn typing_searches_forward_and_backspace_and_escape_end_it() {
    let mut tree = sample_tree();
    let selected = |tree: &Mounted| tree.view().selected_node.get().unwrap().name().to_string();
    tree.press([typed('s')]);
    assert_eq!(
        (selected(&tree), tree.view().search.get()),
        ("share".into(), Some("s".into()))
    );
    tree.press([typed('v')]); // no "sv": stays put
    assert_eq!(
        (selected(&tree), tree.view().search.get()),
        ("share".into(), Some("s".into()))
    );
    tree.press([key("backspace")]);
    assert_eq!(tree.view().search.get(), Some(String::new()));
    tree.press([typed('u'), key("escape")]);
    assert_eq!(
        (selected(&tree), tree.view().search.get()),
        ("usr".into(), None)
    );
}

// -- the quick search: a path, typed through the branches it opens ---------

fn ctrl_s() -> KeyEvent {
    KeyEvent {
        ctrl: true,
        ..key("s")
    }
}

type Read = Rc<RefCell<Vec<String>>>;

/// `/` with `usr/local/bin`, `usr/lib` and `var`, nothing read, and the
/// paths whose children have been read, in order.
fn counted() -> (TreeNode, Read) {
    fn lazy(name: &str, read: &Read) -> TreeNode {
        let read = read.clone();
        TreeNode::lazy(
            name,
            Rc::new(move |parent: &TreeNode| {
                read.borrow_mut().push(parent.name().to_string());
                let names: &[&str] = match parent.name() {
                    "/" => &["usr", "var"],
                    "usr" => &["lib", "local"],
                    "local" => &["bin", "share"],
                    _ => &[],
                };
                Ok(names.iter().map(|name| lazy(name, &read)).collect())
            }),
            None,
        )
    }
    let read: Read = Rc::new(RefCell::new(Vec::new()));
    let root = lazy("/", &read);
    root.set_expanded(true);
    (root, read)
}

impl Mounted {
    fn selected(&self) -> String {
        self.view().selected_node.get().unwrap().name().to_string()
    }

    fn type_text(&mut self, text: &str) {
        self.press(text.chars().map(typed));
    }
}

#[test]
fn ctrl_s_starts_the_search_and_again_finds_the_next() {
    let mut tree = sample_tree();
    tree.press([ctrl_s()]);
    assert_eq!(tree.view().search.get(), Some(String::new()));
    assert_eq!(tree.selected(), "/");
    tree.press([typed('*'), typed('r')]); // a wildcard, then r
    assert_eq!(tree.selected(), "usr");
    assert_eq!(tree.view().search.get(), Some("*r".into()));
    tree.press([ctrl_s()]); // sha-r-e
    assert_eq!(tree.selected(), "share");
    tree.press([ctrl_s()]);
    assert_eq!(tree.selected(), "var");
    tree.press([ctrl_s()]); // wrapping round
    assert_eq!(tree.selected(), "usr");
}

#[test]
fn a_slash_opens_the_match_and_confines_the_search_to_its_children() {
    let (root, read) = counted();
    let mut tree = mounted_tree(Some(root), 30, 10);
    tree.type_text("us/l");
    assert_eq!(tree.selected(), "lib");
    assert_eq!(tree.view().search_path.get(), "us/l");
    tree.type_text("o/b");
    assert_eq!(
        tree.view().selected_node.get().unwrap().names(),
        ["/", "usr", "local", "bin"]
    );
    assert_eq!(tree.view().search_path.get(), "us/lo/b");
    // Only the branches the path went through were read.
    assert_eq!(*read.borrow(), ["/", "usr", "local"]);
    // "v" names var, but var is not inside local: refused.
    tree.type_text("v");
    assert_eq!(tree.selected(), "bin");
    assert_eq!(tree.view().search.get(), Some("b".into()));
    // Nor does a fresh segment leave the branch: "l" names lib and local,
    // outside it, and only bin and share are in scope.  (Python's "v" above
    // matches nothing anywhere, so it does not tell the scope's rule apart.)
    tree.press([key("backspace"), typed('l')]);
    assert_eq!(tree.selected(), "bin");
    assert_eq!(tree.view().search.get(), Some(String::new()));
}

#[test]
fn backspace_climbs_back_out_through_a_slash() {
    let (root, _) = counted();
    let mut tree = mounted_tree(Some(root), 30, 10);
    tree.type_text("us/lo/");
    assert_eq!(tree.selected(), "bin");
    tree.press([key("backspace")]);
    assert_eq!(tree.selected(), "local");
    assert_eq!(tree.view().search_path.get(), "us/lo");
    // "us/l", then "us/", then the slash itself: back out of usr, onto it.
    tree.press([key("backspace"), key("backspace"), key("backspace")]);
    assert_eq!(tree.view().search_path.get(), "us");
    assert_eq!(tree.view().search_scope.get(), None);
    assert_eq!(tree.selected(), "usr");
    tree.press([key("backspace"), key("backspace"), typed('v')]);
    assert_eq!(tree.selected(), "var"); // every row is in scope again
}

#[test]
fn a_slash_first_searches_from_the_root_and_a_leaf_takes_none() {
    let (root, _) = counted();
    let mut tree = mounted_tree(Some(root.clone()), 30, 10);
    tree.press([ctrl_s(), typed('/')]);
    assert_eq!(tree.view().search_scope.get(), Some(root));
    assert_eq!(tree.selected(), "usr");
    tree.press([typed('v'), typed('/')]); // var is empty
    assert_eq!(tree.view().search_path.get(), "/v");
    assert_eq!(tree.selected(), "var");
}

#[test]
fn any_other_key_ends_the_search_and_does_its_job() {
    let mut tree = sample_tree();
    tree.press([typed('b'), key("down")]);
    assert_eq!(tree.view().search.get(), None);
    assert_eq!(tree.selected(), "usr");
}

#[test]
fn enter_ends_the_search_and_chooses_as_dns_did() {
    let mut tree = sample_tree();
    let seen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let probe = seen.clone();
    tree.app
        .context
        .tree
        .set_handler::<ChosenEvent, _>(tree.id, move |_tree, event| {
            probe.borrow_mut().push(event.node.name().to_string());
            Box::pin(async { true })
        });
    tree.press([typed('v'), key("enter")]);
    assert_eq!(tree.view().search.get(), None);
    assert_eq!(*seen.borrow(), ["var"]);
}

#[test]
fn without_type_to_search_typing_is_declined_and_ctrl_s_searches() {
    let mut tree = sample_tree();
    tree.view().type_to_search.set(false);
    let id = tree.id;
    assert!(!awaited(
        tree.app.context.tree.dispatch_key(id, &typed('v'))
    ));
    assert_eq!(tree.view().search.get(), None);
    tree.press([ctrl_s(), typed('v')]);
    assert_eq!(tree.selected(), "var");
    assert!(tree.tree().edits_text(id));
}

#[test]
fn the_footer_shows_the_path_typed_and_the_caret_follows_it() {
    let (root, _) = counted();
    let mut tree = mounted_tree(Some(root), 30, 10);
    tree.type_text("us/l");
    let footer = tree.rows().last().unwrap().clone();
    assert!(footer.contains(" Search: us/l "), "{footer}");
    let (x, y) = tree
        .tree()
        .get::<TreeView>(tree.id)
        .unwrap()
        .cursor_position()
        .unwrap();
    assert_eq!(y, 9);
    let cells: Vec<char> = footer.chars().collect();
    let before: String = cells[(x as usize - 4)..x as usize].iter().collect();
    assert_eq!(before, "us/l");
}

#[test]
fn the_search_ends_when_the_keyboard_leaves_the_tree() {
    let mut tree = sample_tree();
    tree.press([typed('v')]);
    tree.app.context.tree.set_focused(None);
    settle();
    assert_eq!(tree.view().search.get(), None);
}

#[test]
fn a_press_ends_the_search_and_a_wheel_does_not() {
    let mut tree = sample_tree();
    let at = |button, action| MouseClickEvent {
        x: 10,
        y: 2,
        button,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    };
    tree.press([typed('v')]);
    awaited(tree.app.handle_now(Event::MouseClick(at(
        MouseButton::WheelDown,
        MouseAction::Press,
    ))));
    settle();
    assert_eq!(tree.view().search.get(), Some("v".into()));
    awaited(
        tree.app
            .handle_now(Event::MouseClick(at(MouseButton::Left, MouseAction::Press))),
    );
    settle();
    assert_eq!(tree.view().search.get(), None);
}

#[test]
fn a_disabled_tree_does_not_search() {
    let tree = sample_tree();
    assert!(tree.tree().command_enabled(&QuickSearch));
    tree.tree().geometry(tree.id).disabled.set(true);
    settle();
    assert!(!tree.tree().command_enabled(&QuickSearch));
}

#[test]
fn a_new_root_ends_the_search() {
    let mut tree = sample_tree();
    tree.press([typed('v')]);
    tree.view().root.set(Some(sample()));
    settle();
    assert_eq!(tree.view().search.get(), None);
}

#[test]
fn enter_emits_chosen_with_the_node() {
    let mut tree = sample_tree();
    let seen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let probe = seen.clone();
    // Python's `Host(TreeView)` with an `on_chosen`: an instance handler.
    tree.app
        .context
        .tree
        .set_handler::<ChosenEvent, _>(tree.id, move |_tree, event| {
            probe.borrow_mut().push(event.node.name().to_string());
            Box::pin(async { true })
        });
    tree.view().cursor.set(1);
    settle();
    tree.press([key("enter")]);
    assert_eq!(*seen.borrow(), ["bin"]);
}

#[test]
fn a_click_on_a_marker_opens_the_branch() {
    let mut tree = sample_tree();
    // lib is row 4 of the widget; its "[+]" is DOS Navigator columns 6-8.
    let press = MouseClickEvent {
        x: 1 + 6,
        y: 4,
        button: MouseButton::Left,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    };
    awaited(tree.app.handle_now(Event::MouseClick(press)));
    settle();
    assert!(child(&child(&tree.root(), 1), 0).is_expanded());
}

/// What `ChosenEvent` is: a custom event, reaching `on_chosen`.
#[test]
fn chosen_reaches_on_chosen() {
    let event = ChosenEvent { node: leaf("x") };
    assert_eq!(event.handler(), "on_chosen");
}

// -- a list without its frame ------------------------------------------------

#[test]
fn a_list_without_its_frame_gives_the_frame_cells_to_its_rows() {
    let tree = sample_tree();
    tree.view().framed.set(false);
    settle();
    let (view, width, height) = (tree.view(), 30, 10);
    assert_eq!(
        (view.inset.get(), view.inner_width.get(), view.rows.get()),
        (0, width - 1, height)
    );
    assert_eq!(tree.rows()[0], "  /"); // the root at DOS Navigator's column 2
    let bar = tree.tree().frame(view.bar);
    assert_eq!((bar.x, bar.y), (width - 1, 0));
}
