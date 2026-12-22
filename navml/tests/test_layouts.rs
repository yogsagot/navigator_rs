//! The layout containers: the hints a child gives, and the rectangles it gets.
//!
//! Python's `tests/test_layouts.py`.

use std::collections::BTreeSet;

use navkit::reactive::Reactive;
use navkit::stylesheet::{Declarations, parse};
use navkit::testing::settle;
use navkit::{Frame, Tree, Widget, WidgetId};
use navml::widgets::layout::layout::distribute;
use navml::widgets::{
    DockLayout, GridLayout, HorizontalLayout, StackLayout, VerticalLayout, register_properties,
};

/// A child that does nothing but take the rectangle it is given.
struct Plain;

impl Widget for Plain {}

/// A parent that does not cascade, the way a markup parent does not.
struct Root;

impl Widget for Root {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        let geometry = tree.geometry(id);
        geometry.width.set(width);
        geometry.height.set(height);
    }
}

/// The two sizes a hosted layout is bound to.
struct Host {
    tree: Tree,
    across: Reactive<i32>,
    down: Reactive<i32>,
}

impl Host {
    fn rect(&self, id: WidgetId) -> (i32, i32, i32, i32) {
        let frame = self.tree.frame(id);
        (frame.x, frame.y, frame.width, frame.height)
    }
}

/// `layout` under a non-cascading root, sized by bindings to it.
fn hosted(mut tree: Tree, layout: WidgetId) -> Host {
    let root = tree.insert(Root, Frame::default());
    tree.add(root, layout);
    let (across, down) = (Reactive::new(80), Reactive::new(24));
    let geometry = tree.geometry(layout);
    geometry.width.bind(move || across.get());
    geometry.height.bind(move || down.get());
    tree.set_root(Some(root));
    tree.layout(root, 80, 24);
    settle();
    Host { tree, across, down }
}

/// A [`Plain`] child of `parent`, with `style` inline.
fn child(tree: &mut Tree, parent: WidgetId, style: &str) -> WidgetId {
    register_properties();
    let id = tree.insert(Plain, Frame::default());
    if !style.is_empty() {
        tree.geometry(id)
            .inline_style
            .set(Declarations::parse(style).unwrap());
    }
    tree.add(parent, id);
    id
}

fn row(tree: &mut Tree) -> WidgetId {
    HorizontalLayout::insert(tree, Frame::default())
}

// -- distribute --------------------------------------------------------------

/// `W / 2` and `W - W / 2`: the panels' own arithmetic.
#[test]
fn the_remainder_goes_to_the_trailing_growers() {
    assert_eq!(distribute(80, &[0, 0], &[1, 1], 0), [40, 40]);
    assert_eq!(distribute(81, &[0, 0], &[1, 1], 0), [40, 41]);
    assert_eq!(distribute(10, &[0, 0, 0], &[1, 1, 1], 0), [3, 3, 4]);
}

#[test]
fn bases_are_granted_first_and_clamped_in_order() {
    assert_eq!(distribute(20, &[12, 0], &[0, 1], 0), [12, 8]);
    assert_eq!(distribute(10, &[6, 6, 6], &[0, 0, 0], 0), [6, 4, 0]);
    assert_eq!(distribute(20, &[4, 0, 0], &[0, 1, 3], 2), [4, 3, 9]);
}

// -- linear ------------------------------------------------------------------

#[test]
fn children_that_say_nothing_share_equally() {
    let mut tree = Tree::new();
    let row = row(&mut tree);
    let (left, right) = (child(&mut tree, row, ""), child(&mut tree, row, ""));
    let host = hosted(tree, row);
    assert_eq!(host.rect(left), (0, 0, 40, 24));
    assert_eq!(host.rect(right), (40, 0, 40, 24));
    host.across.set(81);
    settle();
    assert_eq!(host.rect(left), (0, 0, 40, 24));
    assert_eq!(host.rect(right), (40, 0, 41, 24));
}

#[test]
fn a_fixed_child_beside_a_growing_one() {
    let mut tree = Tree::new();
    let row = row(&mut tree);
    let label = child(&mut tree, row, "basis: 12; grow: 0");
    let entry = child(&mut tree, row, "");
    let host = hosted(tree, row);
    assert_eq!(host.rect(label), (0, 0, 12, 24));
    assert_eq!(host.rect(entry), (12, 0, 68, 24));
}

#[test]
fn a_vertical_layout_runs_down() {
    let mut tree = Tree::new();
    let column = VerticalLayout::insert(&mut tree, Frame::default());
    tree.get::<VerticalLayout>(column).unwrap().spacing.set(1);
    let top = child(&mut tree, column, "basis: 1; grow: 0");
    let rest = child(&mut tree, column, "");
    let host = hosted(tree, column);
    assert_eq!(host.rect(top), (0, 0, 80, 1));
    assert_eq!(host.rect(rest), (0, 2, 80, 22));
}

/// Three 11-column buttons, two apart: 37 of 80, as the dialog lays them.
#[test]
fn justify_places_children_that_do_not_fill() {
    for (justify, start) in [("start", 0), ("center", 21), ("end", 43)] {
        let mut tree = Tree::new();
        let row = row(&mut tree);
        let layout = tree.get::<HorizontalLayout>(row).unwrap();
        layout.spacing.set(2);
        layout.justify.set(justify.to_string());
        let buttons: Vec<WidgetId> = (0..3)
            .map(|_| child(&mut tree, row, "basis: 11; grow: 0"))
            .collect();
        let host = hosted(tree, row);
        let xs: Vec<i32> = buttons.iter().map(|&b| host.rect(b).0).collect();
        assert_eq!(xs, [start, start + 13, start + 26], "{justify}");
        assert!(buttons.iter().all(|&b| host.rect(b).2 == 11));
    }
}

#[test]
#[should_panic(expected = "justify")]
fn an_unknown_justify_is_refused() {
    let mut tree = Tree::new();
    let row = row(&mut tree);
    tree.get::<HorizontalLayout>(row)
        .unwrap()
        .justify
        .set("middle".to_string());
    child(&mut tree, row, "");
    hosted(tree, row);
}

#[test]
fn a_hidden_child_gives_up_its_slot_and_gets_it_back() {
    let mut tree = Tree::new();
    let row = row(&mut tree);
    let layout = tree.get::<HorizontalLayout>(row).unwrap();
    layout.spacing.set(2);
    layout.justify.set("center".to_string());
    let [a, b, c] = [0; 3].map(|_| child(&mut tree, row, "basis: 11; grow: 0"));
    let host = hosted(tree, row);
    host.tree.geometry(b).visible.set(false);
    settle();
    assert_eq!(
        (host.rect(a).0, host.rect(c).0),
        ((80 - 24) / 2, (80 - 24) / 2 + 13)
    );
    host.tree.geometry(b).visible.set(true);
    settle();
    assert_eq!(
        (host.rect(a).0, host.rect(b).0, host.rect(c).0),
        (21, 34, 47)
    );
}

#[test]
fn a_restyled_child_rearranges_its_siblings() {
    let mut tree = Tree::new();
    let row = row(&mut tree);
    let (label, entry) = (child(&mut tree, row, ""), child(&mut tree, row, ""));
    let host = hosted(tree, row);
    host.tree
        .geometry(label)
        .merge_style(&Declarations::parse("basis: 20; grow: 0").unwrap());
    settle();
    assert_eq!(host.rect(entry), (20, 0, 60, 24));
}

#[test]
fn hints_come_from_a_sheet_rule_too() {
    register_properties();
    let mut tree = Tree::new();
    let row = row(&mut tree);
    tree.geometry(row)
        .set_stylesheet(parse(".fixed { basis: 5; grow: 0 }").unwrap());
    let fixed = child(&mut tree, row, "");
    tree.geometry(fixed)
        .classes
        .set(BTreeSet::from(["fixed".to_string()]));
    let rest = child(&mut tree, row, "");
    let host = hosted(tree, row);
    assert_eq!(host.rect(fixed), (0, 0, 5, 24));
    assert_eq!(host.rect(rest), (5, 0, 75, 24));
}

#[test]
fn a_bound_side_is_stepped_around() {
    let mut tree = Tree::new();
    let row = row(&mut tree);
    let short = child(&mut tree, row, "");
    tree.geometry(short).height.bind(|| 2);
    child(&mut tree, row, "");
    let host = hosted(tree, row);
    assert_eq!(host.rect(short), (0, 0, 40, 2));
}

#[test]
fn adding_and_removing_while_mounted_rearranges() {
    let mut tree = Tree::new();
    let row = row(&mut tree);
    let first = child(&mut tree, row, "");
    let mut host = hosted(tree, row);
    assert_eq!(host.rect(first).2, 80);
    let second = host.tree.insert(Plain, Frame::default());
    host.tree.add(row, second);
    assert_eq!(
        (host.rect(first).2, host.rect(second).0, host.rect(second).2),
        (40, 40, 40)
    );
    host.tree.remove(row, second);
    assert_eq!(host.rect(first).2, 80);
}

/// A hand-written parent calls `layout()`, and that arranges too.
#[test]
fn a_cascading_parent_arranges_through_layout() {
    let mut tree = Tree::new();
    let root = tree.insert(Plain, Frame::default());
    let row = row(&mut tree);
    tree.add(root, row);
    let (left, right) = (child(&mut tree, row, ""), child(&mut tree, row, ""));
    tree.layout(root, 30, 3);
    let rect = |id| {
        let frame = tree.frame(id);
        (frame.x, frame.y, frame.width, frame.height)
    };
    assert_eq!((rect(left), rect(right)), ((0, 0, 15, 3), (15, 0, 15, 3)));
}

#[test]
fn layouts_nest() {
    let mut tree = Tree::new();
    let column = VerticalLayout::insert(&mut tree, Frame::default());
    let bar = child(&mut tree, column, "basis: 1; grow: 0");
    let row = row(&mut tree);
    tree.add(column, row);
    let (left, right) = (child(&mut tree, row, ""), child(&mut tree, row, ""));
    let host = hosted(tree, column);
    assert_eq!(host.rect(bar), (0, 0, 80, 1));
    assert_eq!(
        (host.rect(left), host.rect(right)),
        ((0, 0, 40, 23), (40, 0, 40, 23))
    );
    host.down.set(10);
    settle();
    assert_eq!(host.rect(right), (40, 0, 40, 9));
}

// -- grid --------------------------------------------------------------------

#[test]
fn a_grid_fills_row_by_row() {
    let mut tree = Tree::new();
    let grid = GridLayout::insert(&mut tree, Frame::default());
    let layout = tree.get::<GridLayout>(grid).unwrap();
    layout.columns.set(3);
    layout.spacing.set(1);
    let cells: Vec<WidgetId> = (0..5).map(|_| child(&mut tree, grid, "")).collect();
    let host = hosted(tree, grid);
    host.across.set(32);
    host.down.set(9);
    settle();
    // 32 - 2 = 30 across three columns, 9 - 1 = 8 down two rows.
    let rects: Vec<_> = cells.iter().map(|&c| host.rect(c)).collect();
    assert_eq!(
        rects,
        [
            (0, 0, 10, 4),
            (11, 0, 10, 4),
            (22, 0, 10, 4),
            (0, 5, 10, 4),
            (11, 5, 10, 4),
        ]
    );
}

// -- dock --------------------------------------------------------------------

/// Navigator's own screen: two bars and two layers between them.
#[test]
fn edges_carve_in_order_and_fills_share_the_rest() {
    let mut tree = Tree::new();
    let dock = DockLayout::insert(&mut tree, Frame::default());
    let menu = child(&mut tree, dock, "dock: top; basis: 1");
    let clock = tree.insert(
        Plain,
        Frame {
            x: 75,
            width: 5,
            height: 1,
            ..Frame::default()
        },
    );
    tree.geometry(clock)
        .inline_style
        .set(Declarations::parse("dock: none").unwrap());
    tree.add(dock, clock);
    let console = child(&mut tree, dock, "");
    let desktop = child(&mut tree, dock, "dock: fill");
    let keybar = child(&mut tree, dock, "dock: bottom; basis: 1");
    let host = hosted(tree, dock);
    assert_eq!(host.rect(menu), (0, 0, 80, 1));
    assert_eq!(host.rect(clock), (75, 0, 5, 1));
    assert_eq!(host.rect(console), (0, 1, 80, 22));
    assert_eq!(host.rect(desktop), (0, 1, 80, 22));
    assert_eq!(host.rect(keybar), (0, 23, 80, 1));
}

#[test]
fn left_and_right_take_what_top_left() {
    let mut tree = Tree::new();
    let dock = DockLayout::insert(&mut tree, Frame::default());
    let top = child(&mut tree, dock, "dock: top; basis: 2");
    let left = child(&mut tree, dock, "dock: left; basis: 10");
    let right = child(&mut tree, dock, "dock: right; basis: 5");
    let middle = child(&mut tree, dock, "");
    let host = hosted(tree, dock);
    assert_eq!(host.rect(top), (0, 0, 80, 2));
    assert_eq!(host.rect(left), (0, 2, 10, 22));
    assert_eq!(host.rect(right), (75, 2, 5, 22));
    assert_eq!(host.rect(middle), (10, 2, 65, 22));
}

#[test]
fn an_unknown_dock_is_refused_by_the_sheet() {
    register_properties();
    assert!(Declarations::parse("dock: centre").is_err());
}

// -- stack -------------------------------------------------------------------

#[test]
fn every_layer_fills_a_stack() {
    let mut tree = Tree::new();
    let stack = StackLayout::insert(&mut tree, Frame::default());
    let (under, over) = (child(&mut tree, stack, ""), child(&mut tree, stack, ""));
    let host = hosted(tree, stack);
    assert_eq!(host.rect(under), (0, 0, 80, 24));
    assert_eq!(host.rect(over), (0, 0, 80, 24));
}
