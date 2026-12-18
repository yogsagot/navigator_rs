//! The F1..F10 hint bar across the bottom of the screen.
//!
//! Python's `navigator/widgets/keybar.py`.

use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};

use crate::widgets::char_count;

pub const FUNCTION_KEYS: [&str; 10] = [
    "Help", "Menu", "View", "Edit", "Copy", "RenMov", "Mkdir", "Delete", "PullDn", "Quit",
];

/// The F1..F10 hint bar across the bottom of the screen.
pub struct KeyBar {
    pub geometry: Geometry,
}

impl KeyBar {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| KeyBar { geometry })
    }
}

impl Widget for KeyBar {
    /// The digit in front of each label.
    fn parts(&self) -> &'static [&'static str] {
        &["number"]
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let label_style = frame.style;
        let number_style = self.geometry.part_style("number", &[], &[]);
        surface.fill(0, 0, frame.width, 1, ' ', label_style);
        let slot = (frame.width / FUNCTION_KEYS.len() as i32).max(3);
        for (index, label) in FUNCTION_KEYS.iter().enumerate() {
            let column = index as i32 * slot;
            if column >= frame.width {
                break;
            }
            let number = (index + 1).to_string();
            let number_width = char_count(&number);
            surface.draw_text(column, 0, &number, number_style, None);
            let label_width = (slot - number_width).max(0) as usize;
            surface.draw_text(
                column + number_width,
                0,
                &format!("{label:<label_width$}"),
                label_style,
                Some(slot - number_width),
            );
        }
    }
}
