//! Children in cells, a fixed number of columns wide, filled row by row.
//!
//! Every column is as wide as every other and every row as tall, give or take
//! the one cell the trailing-remainder rule in
//! [`crate::widgets::layout::layout::distribute`] hands out, and there are as many
//! rows as the visible children need.  **There are no spans and no per-track
//! sizes yet**: a grid of equal cells is what a table of buttons or of check
//! boxes wants.  Hints on the children are ignored.

use std::rc::Rc;

use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};

use crate::widgets::layout::layout::{Layout, Plan, Rect, distribute};

struct Cells {
    columns: Reactive<i32>,
    spacing: Reactive<i32>,
}

impl Plan for Cells {
    fn plan(&self, width: i32, height: i32, children: &[Geometry]) -> Vec<Option<Rect>> {
        let columns = self.columns.get().max(1);
        let rows = (children.len() as i32 + columns - 1) / columns;
        let spacing = self.spacing.get().max(0);
        let widths = distribute(
            width,
            &vec![0; columns as usize],
            &vec![1; columns as usize],
            spacing,
        );
        let heights = distribute(
            height,
            &vec![0; rows as usize],
            &vec![1; rows as usize],
            spacing,
        );
        let (lefts, tops) = (starts(&widths, spacing), starts(&heights, spacing));
        (0..children.len())
            .map(|index| {
                let (row, column) = (index / columns as usize, index % columns as usize);
                Some((lefts[column], tops[row], widths[column], heights[row]))
            })
            .collect()
    }
}

fn starts(sizes: &[i32], spacing: i32) -> Vec<i32> {
    let mut position = 0;
    sizes
        .iter()
        .map(|size| {
            let start = position;
            position += size + spacing;
            start
        })
        .collect()
}

/// Children in equal cells, row-major.
pub struct GridLayout {
    pub layout: Layout,
    /// How many cells to a row.
    pub columns: Reactive<i32>,
    /// Empty cells between two columns, and between two rows.
    pub spacing: Reactive<i32>,
}

impl GridLayout {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, GridLayout::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> GridLayout {
        let (columns, spacing) = (Reactive::new(1), Reactive::new(0));
        GridLayout {
            layout: Layout::with_plan(tree, id, geometry, Rc::new(Cells { columns, spacing })),
            columns,
            spacing,
        }
    }
}

impl Widget for GridLayout {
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
        vec!["GridLayout", "Layout"]
    }
}
