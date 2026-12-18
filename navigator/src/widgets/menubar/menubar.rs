//! The pull-down menu bar across the top of the screen.
//!
//! Python's `navigator/widgets/menubar.py`.

use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};

use crate::widgets::char_count;

pub const MENU_ITEMS: [&str; 5] = ["Left", "Files", "Commands", "Options", "Right"];

/// The pull-down menu bar across the top of the screen.
pub struct MenuBar {
    pub geometry: Geometry,
}

impl MenuBar {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| MenuBar { geometry })
    }
}

impl Widget for MenuBar {
    /// The highlighted letter in each name.
    fn parts(&self) -> &'static [&'static str] {
        &["hotkey"]
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let (label, hotkey_style) = (frame.style, self.geometry.part_style("hotkey", &[], &[]));
        surface.fill(0, 0, frame.width, 1, ' ', label);
        let mut column = 1;
        for item in MENU_ITEMS {
            let (hotkey, rest) = item.split_at(1);
            surface.draw_text(column, 0, hotkey, hotkey_style, None);
            surface.draw_text(column + 1, 0, rest, label, None);
            column += char_count(item) + 2;
        }
    }
}
