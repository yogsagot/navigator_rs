//! A separator between two groups of entries, Turbo Vision's `MenuLine`.

use navkit::{Frame, Tree, Widget, WidgetId};

use crate::widgets::menu::menu_item::MenuNode;

/// A rule across a menu box.  Never selected, never chosen.
pub struct MenuLine {
    pub node: MenuNode,
}

impl MenuLine {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| MenuLine {
            node: MenuNode::new(geometry),
        })
    }
}

impl Widget for MenuLine {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn type_names(&self) -> Vec<&'static str> {
        vec!["MenuLine", "MenuNode"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.node)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.node)
    }
}
