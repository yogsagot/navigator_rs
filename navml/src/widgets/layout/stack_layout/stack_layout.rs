//! Every child over the whole area, as layers.
//!
//! The order of the children is the whole of how they stack, as it is
//! anywhere in navkit: the first is painted first and hit-tested last.  Hints
//! are ignored -- a layer has no share to ask for.

use std::rc::Rc;

use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};

use crate::widgets::layout::layout::{Layout, Plan, Rect};

struct Layers;

impl Plan for Layers {
    fn plan(&self, width: i32, height: i32, children: &[Geometry]) -> Vec<Option<Rect>> {
        vec![Some((0, 0, width, height)); children.len()]
    }
}

/// Children one on top of another, each filling the layout.
pub struct StackLayout {
    pub layout: Layout,
}

impl StackLayout {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, StackLayout::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> StackLayout {
        StackLayout {
            layout: Layout::with_plan(tree, id, geometry, Rc::new(Layers)),
        }
    }
}

impl Widget for StackLayout {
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
        vec!["StackLayout", "Layout"]
    }
}
