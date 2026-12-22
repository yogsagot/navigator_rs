//! Children docked against the edges, and the rest of the area filled.
//!
//! Each child says where with its `dock` hint and how thick with its `basis`.
//! The edge children carve their strips off what is left, **in the order they
//! come**, so the first `top` is the topmost and a `left` after it starts
//! below it.  Every `fill` child then gets **the same** leftover rectangle --
//! which layers them, the way Navigator's console and desktop share the band
//! between its bars -- and they are placed after every edge whatever their
//! position among the children, so the child order stays free to say what
//! paints over what.  `none` leaves a child's geometry entirely alone, for
//! something that floats over the rest, like the clock over the menu bar.

use std::rc::Rc;

use navkit::stylesheet::{StyleProperty, Value};
use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};

use crate::widgets::layout::layout::{BASIS, Layout, Plan, Rect, hint};

/// Where a child of a dock layout may say it goes.
pub const DOCK_VALUES: [&str; 6] = ["fill", "top", "bottom", "left", "right", "none"];

/// Which edge a child goes against.  Read off the *child*.
pub const DOCK: StyleProperty = StyleProperty::keyword("dock", "fill", &DOCK_VALUES);

struct Edges;

impl Plan for Edges {
    fn plan(&self, width: i32, height: i32, children: &[Geometry]) -> Vec<Option<Rect>> {
        let (mut x, mut y, mut width, mut height) = (0, 0, width, height);
        let mut plan = vec![None; children.len()];
        let mut fills = Vec::new();
        for (index, child) in children.iter().enumerate() {
            let place = match child.property(&DOCK) {
                Value::Keyword(place) => place,
                _ => "fill".to_string(),
            };
            match place.as_str() {
                "fill" => fills.push(index),
                "none" => {}
                "top" | "bottom" => {
                    let thickness = hint(child, &BASIS).max(0).min(height);
                    let top = if place == "top" {
                        y
                    } else {
                        y + height - thickness
                    };
                    plan[index] = Some((x, top, width, thickness));
                    height -= thickness;
                    if place == "top" {
                        y += thickness;
                    }
                }
                _ => {
                    let thickness = hint(child, &BASIS).max(0).min(width);
                    let left = if place == "left" {
                        x
                    } else {
                        x + width - thickness
                    };
                    plan[index] = Some((left, y, thickness, height));
                    width -= thickness;
                    if place == "left" {
                        x += thickness;
                    }
                }
            }
        }
        for index in fills {
            plan[index] = Some((x, y, width, height));
        }
        plan
    }
}

/// Children against the edges, and the middle filled.
pub struct DockLayout {
    pub layout: Layout,
}

impl DockLayout {
    /// The hints a child here carries, spelled out so that a document
    /// importing this layout may name them in a `style:` block.
    pub const DOCK: StyleProperty = StyleProperty::keyword(
        "dock",
        "fill",
        &["fill", "top", "bottom", "left", "right", "none"],
    );
    pub const BASIS: StyleProperty = StyleProperty::number("basis", 0);

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, DockLayout::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> DockLayout {
        DOCK.register();
        DockLayout {
            layout: Layout::with_plan(tree, id, geometry, Rc::new(Edges)),
        }
    }
}

impl Widget for DockLayout {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.layout.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.layout.mounted(id, tree);
    }

    fn children_changed(&mut self, id: WidgetId, tree: &mut Tree) {
        self.layout.children_changed(id, tree);
    }

    fn render(&self, _frame: &Frame, _surface: &mut dyn Surface) {}

    fn type_names(&self) -> Vec<&'static str> {
        vec!["DockLayout", "Layout"]
    }
}
