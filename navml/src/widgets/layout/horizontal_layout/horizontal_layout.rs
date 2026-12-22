//! Children side by side, left to right, each as tall as the layout.

//! A child's width is its `basis` plus its share of what is left by `grow`;
//! see [`crate::widgets::layout::layout`] for the hints and the rules they
//! follow.
//!
//! Python's `LinearLayout` base has no struct of its own here: what it says
//! is [`LinearPlan`], and `LinearLayout` is in [`Widget::type_names`], so a
//! sheet's `LinearLayout { }` still matches.

use std::rc::Rc;

use navkit::reactive::Reactive;
use navkit::stylesheet::StyleProperty;
use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};

use crate::widgets::layout::layout::{Layout, LinearPlan};

/// Children in a row.
pub struct HorizontalLayout {
    pub layout: Layout,
    /// Empty cells between two visible children.
    pub spacing: Reactive<i32>,
    /// `start`, `center` or `end`: where the children sit when they do not
    /// fill the axis, which is only ever when none of them grows.
    pub justify: Reactive<String>,
}

impl HorizontalLayout {
    /// The hints a child here carries -- [`crate::widgets::layout::BASIS`]
    /// and [`crate::widgets::layout::GROW`] again, spelled out so that a
    /// document importing this layout may name them in a `style:` block.
    pub const BASIS: StyleProperty = StyleProperty::number("basis", 0);
    pub const GROW: StyleProperty = StyleProperty::number("grow", 1);

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, HorizontalLayout::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> HorizontalLayout {
        let spacing = Reactive::new(0);
        let justify = Reactive::new("start".to_string());
        let plan = LinearPlan {
            horizontal: true,
            spacing,
            justify,
        };
        HorizontalLayout {
            layout: Layout::with_plan(tree, id, geometry, Rc::new(plan)),
            spacing,
            justify,
        }
    }
}

impl Widget for HorizontalLayout {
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
        vec!["HorizontalLayout", "LinearLayout", "Layout"]
    }
}
