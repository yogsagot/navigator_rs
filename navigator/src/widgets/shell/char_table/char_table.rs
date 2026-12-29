//! The grid inside *ASCII Chart*: DOS Navigator's `TTable` (`ASCIITAB.PAS`).
//!
//! All 256 characters of code page 437, 32 to a row and eight rows, each drawn
//! as a VGA drew it ([`crate::viewer::cp437`]).  The block cursor stands on the
//! character in hand, [`CharTable::code`]; the arrows move it a cell, Home and
//! End to the first and the last, and a press or a drag puts it under the
//! pointer.  A double click is Enter's (`ChosenEvent`, its node carrying the
//! code), as `TTable` put the character back as a key press.

use navkit::events::{
    DoubleClickEvent, EventType, KeyEvent, MouseAction, MouseButton, MouseClickEvent,
};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::tree_view::{ChosenEvent, TreeNode};

use crate::viewer::cp437;

/// Characters to a row.
pub const COLUMNS: i32 = 32;
/// Rows.
pub const ROWS: i32 = 8;

/// What the chart shows for `code`: the VGA's glyph, a blank for 0.
pub fn glyph(code: u8) -> char {
    cp437(code)
}

/// `TTable`: the characters, and the one the cursor is on.
pub struct CharTable {
    /// The character under the cursor, 0 to 255.
    pub code: Reactive<i32>,
}

impl CharTable {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, CharTable::new)
    }

    pub fn new(geometry: Geometry) -> CharTable {
        geometry.can_focus.set(true);
        CharTable {
            code: Reactive::new(112).named("CharTable.code"),
        }
    }

    /// The cell at `column`, `row`, each held to the grid.
    fn move_to(&self, column: i32, row: i32) {
        let column = column.clamp(0, COLUMNS - 1);
        let row = row.clamp(0, ROWS - 1);
        self.code.set(row * COLUMNS + column);
    }
}

impl Widget for CharTable {
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ChosenEvent>()]
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let style = frame.style;
        surface.fill(0, 0, frame.width, frame.height, ' ', style);
        for row in 0..ROWS.min(frame.height) {
            for column in 0..COLUMNS.min(frame.width) {
                let code = (row * COLUMNS + column) as u8;
                surface.set_cell(column, row, glyph(code), style);
            }
        }
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        let code = self.code.get_untracked();
        Some((code % COLUMNS, code / COLUMNS))
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        let code = self.code.get_untracked();
        let (column, row) = (code % COLUMNS, code / COLUMNS);
        if event.matches(&["home"]) {
            self.code.set(0);
        } else if event.matches(&["end"]) {
            self.code.set(COLUMNS * ROWS - 1);
        } else if event.matches(&["up"]) {
            self.move_to(column, row - 1);
        } else if event.matches(&["down"]) {
            self.move_to(column, row + 1);
        } else if event.matches(&["left"]) {
            self.move_to(column - 1, row);
        } else if event.matches(&["right"]) {
            self.move_to(column + 1, row);
        } else {
            return handled(false);
        }
        handled(true)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        let left = event.button == MouseButton::Left;
        if !left || !matches!(event.action, MouseAction::Press | MouseAction::Move) {
            return handled(left);
        }
        tree.focus(id);
        self.move_to(event.x, event.y);
        handled(true)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        if event.button != MouseButton::Left {
            return handled(false);
        }
        self.move_to(event.x, event.y);
        let code = self.code.get_untracked();
        Box::pin(async move {
            let node = TreeNode::new(&code.to_string(), Vec::new()).with_data(code);
            self.emit(id, tree, ChosenEvent { node }).await;
            true
        })
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["CharTable"]
    }
}

#[cfg(test)]
mod tests {
    use navkit::events::{DoubleClickEvent, MouseAction, MouseButton, MouseClickEvent};
    use navkit::style::DEFAULT_STYLE;
    use navkit::testing::awaited;
    use navkit::widget::find_mut;
    use navkit::{Frame, ScreenBuffer, Surface, Tree, Widget, WidgetId};

    use super::{COLUMNS, CharTable, ROWS};

    fn frame(width: i32, height: i32) -> Frame {
        Frame {
            width,
            height,
            ..Frame::default()
        }
    }

    fn table() -> (Tree, WidgetId) {
        let mut tree = Tree::new();
        let id = CharTable::insert(&mut tree, frame(COLUMNS, ROWS));
        tree.set_root(Some(id));
        (tree, id)
    }

    fn mouse(button: MouseButton, action: MouseAction, x: i32, y: i32) -> MouseClickEvent {
        MouseClickEvent {
            x,
            y,
            button,
            action,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    /// `event` offered to the table's own handler, and what it answered.
    fn click(tree: &mut Tree, id: WidgetId, event: MouseClickEvent) -> bool {
        let mut taken = tree.lift_widget(id).unwrap();
        let table = find_mut::<CharTable>(&mut *taken).unwrap();
        let answer = awaited(table.on_mouse_click(id, tree, &event));
        tree.restore_widget(id, taken);
        answer
    }

    #[test]
    fn the_edges_hold_the_cursor() {
        let (tree, id) = table();
        let found = tree.get::<CharTable>(id).unwrap();
        found.code.set(255);
        found.move_to(COLUMNS, ROWS);
        assert_eq!(found.code.get_untracked(), 255);
    }

    #[test]
    fn the_caret_stands_on_the_code() {
        let (tree, id) = table();
        let found = tree.get::<CharTable>(id).unwrap();
        assert_eq!(found.cursor_position(), Some((16, 3)));
    }

    #[test]
    fn a_left_press_and_a_drag_put_the_cursor_under_the_pointer_and_focus() {
        let (mut tree, id) = table();
        assert!(click(
            &mut tree,
            id,
            mouse(MouseButton::Left, MouseAction::Press, 5, 1)
        ));
        assert_eq!(tree.get::<CharTable>(id).unwrap().code.get_untracked(), 37);
        assert_eq!(tree.focused(), Some(id));
        assert!(click(
            &mut tree,
            id,
            mouse(MouseButton::Left, MouseAction::Move, 6, 1)
        ));
        assert_eq!(tree.get::<CharTable>(id).unwrap().code.get_untracked(), 38);
        // A release is the table's, and moves nothing.
        assert!(click(
            &mut tree,
            id,
            mouse(MouseButton::Left, MouseAction::Release, 9, 1)
        ));
        assert_eq!(tree.get::<CharTable>(id).unwrap().code.get_untracked(), 38);
        // Another button is not.
        assert!(!click(
            &mut tree,
            id,
            mouse(MouseButton::Right, MouseAction::Press, 1, 1)
        ));
        assert_eq!(tree.get::<CharTable>(id).unwrap().code.get_untracked(), 38);
    }

    #[test]
    fn a_right_double_click_is_not_the_tables() {
        let (mut tree, id) = table();
        let mut taken = tree.lift_widget(id).unwrap();
        let table = find_mut::<CharTable>(&mut *taken).unwrap();
        let event = DoubleClickEvent(mouse(MouseButton::Right, MouseAction::Press, 3, 3));
        assert!(!awaited(table.on_double_click(id, &mut tree, &event)));
        assert_eq!(table.code.get_untracked(), 112);
        tree.restore_widget(id, taken);
    }

    #[test]
    fn what_lies_past_the_grid_is_blank() {
        let (tree, id) = table();
        let mut buffer = ScreenBuffer::new(COLUMNS + 2, ROWS + 1, DEFAULT_STYLE);
        buffer.fill(0, 0, COLUMNS + 2, ROWS + 1, 'x', DEFAULT_STYLE);
        let frame = frame(COLUMNS + 2, ROWS + 1);
        tree.get::<CharTable>(id)
            .unwrap()
            .render(&frame, &mut buffer);
        assert_eq!(buffer.get(COLUMNS + 1, 0).text.as_str(), " ");
        assert_eq!(buffer.get(0, ROWS).text.as_str(), " ");
        assert_eq!(buffer.get(1, 0).text.as_str(), "☺");
    }
}
