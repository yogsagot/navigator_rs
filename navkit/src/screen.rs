//! The screen buffer.
//!
//! Widgets never write to the terminal.  They paint cells into a
//! [`ScreenBuffer`], and once a frame is complete [`render_diff`] compares it
//! against the previously flushed buffer and emits only the escape sequences
//! needed to turn one into the other.

use std::fmt::Write;

use compact_str::CompactString;
use unicode_width::UnicodeWidthChar;

use crate::style::{DEFAULT_STYLE, RESET_SGR, Style};

/// A painted cell: the text it shows and the style it shows it in.  The text
/// is empty for the second half of a double-width character, which the owning
/// cell already emitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub text: CompactString,
    pub style: Style,
}

impl Cell {
    pub fn new(char: char, style: Style) -> Cell {
        let mut text = CompactString::const_new("");
        text.push(char);
        Cell { text, style }
    }

    /// The trailing half of a wide character.
    fn continuation(style: Style) -> Cell {
        Cell {
            text: CompactString::const_new(""),
            style,
        }
    }

    fn blank() -> Cell {
        Cell::new(' ', DEFAULT_STYLE)
    }
}

pub const SINGLE_BOX: [char; 6] = ['┌', '┐', '└', '┘', '─', '│'];
pub const DOUBLE_BOX: [char; 6] = ['╔', '╗', '╚', '╝', '═', '║'];

/// Return how many terminal cells `char` occupies (0, 1 or 2).
pub fn char_width(char: char) -> i32 {
    let code = char as u32;
    if code < 0x20 || (0x7F..0xA0).contains(&code) {
        return 0;
    }
    char.width().unwrap_or(0) as i32
}

/// The width of a cell's text: that of its first character.
fn text_width(text: &str) -> i32 {
    text.chars().next().map_or(0, char_width)
}

/// A grid of cells that widgets render into.
///
/// All drawing methods clip silently against the buffer's bounds, so a widget
/// may paint at negative or oversized coordinates without checking first.
#[derive(Debug, Clone)]
pub struct ScreenBuffer {
    pub width: i32,
    pub height: i32,
    cells: Vec<Cell>,
}

impl ScreenBuffer {
    pub fn new(width: i32, height: i32, style: Style) -> ScreenBuffer {
        let mut buffer = ScreenBuffer {
            width: 0,
            height: 0,
            cells: Vec::new(),
        };
        buffer.resize(width, height, style);
        buffer
    }

    /// Resize the buffer, discarding its contents.
    pub fn resize(&mut self, width: i32, height: i32, style: Style) {
        self.width = width.max(0);
        self.height = height.max(0);
        self.clear(style, ' ');
    }

    /// Fill the whole buffer with `char` in `style`.
    pub fn clear(&mut self, style: Style, char: char) {
        let blank = Cell::new(char, style);
        self.cells.clear();
        self.cells
            .resize((self.width * self.height) as usize, blank);
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if (0..self.width).contains(&x) && (0..self.height).contains(&y) {
            Some((y * self.width + x) as usize)
        } else {
            None
        }
    }

    /// Return the cell at `x`, `y`, or a blank cell if out of bounds.
    pub fn get(&self, x: i32, y: i32) -> Cell {
        match self.index(x, y) {
            Some(index) => self.cells[index].clone(),
            None => Cell::blank(),
        }
    }

    fn cell(&self, x: i32, y: i32) -> Option<&Cell> {
        self.index(x, y).map(|index| &self.cells[index])
    }

    /// Paint a single character and return how many cells it consumed.
    pub fn set_cell(&mut self, x: i32, y: i32, char: char, style: Style) -> i32 {
        let width = char_width(char);
        let Some(index) = self.index(x, y) else {
            return width.max(1);
        };
        if width == 0 {
            return 0;
        }
        self.cells[index] = Cell::new(char, style);
        if width == 2 {
            if x + 1 < self.width {
                self.cells[index + 1] = Cell::continuation(style);
            } else {
                // No room for the trailing half -- show a blank instead of
                // letting the terminal wrap it onto the next line.
                self.cells[index] = Cell::new(' ', style);
            }
        }
        width
    }

    /// Paint `text` starting at `x`, `y`; return the cells consumed.
    pub fn draw_text(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        style: Style,
        max_width: Option<i32>,
    ) -> i32 {
        let limit = match max_width {
            None => self.width - x,
            Some(max_width) => max_width.min(self.width - x),
        };
        let mut used = 0;
        for char in text.chars() {
            let width = char_width(char);
            if width == 0 {
                continue;
            }
            if used + width > limit {
                break;
            }
            self.set_cell(x + used, y, char, style);
            used += width;
        }
        used
    }

    /// Fill a rectangle with `char`.
    pub fn fill(&mut self, x: i32, y: i32, width: i32, height: i32, char: char, style: Style) {
        let cell = Cell::new(char, style);
        for row in y.max(0)..(y + height).min(self.height) {
            for col in x.max(0)..(x + width).min(self.width) {
                let index = (row * self.width + col) as usize;
                self.cells[index] = cell.clone();
            }
        }
    }

    /// Draw a box frame, optionally filling its interior with `fill`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_box(
        &mut self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        style: Style,
        double: bool,
        fill: Option<char>,
    ) {
        if width < 2 || height < 2 {
            return;
        }
        let [
            top_left,
            top_right,
            bottom_left,
            bottom_right,
            horizontal,
            vertical,
        ] = if double { DOUBLE_BOX } else { SINGLE_BOX };
        let right = x + width - 1;
        let bottom = y + height - 1;
        if let Some(fill) = fill {
            self.fill(x + 1, y + 1, width - 2, height - 2, fill, style);
        }
        for col in x + 1..right {
            self.set_cell(col, y, horizontal, style);
            self.set_cell(col, bottom, horizontal, style);
        }
        for row in y + 1..bottom {
            self.set_cell(x, row, vertical, style);
            self.set_cell(right, row, vertical, style);
        }
        self.set_cell(x, y, top_left, style);
        self.set_cell(right, y, top_right, style);
        self.set_cell(x, bottom, bottom_left, style);
        self.set_cell(right, bottom, bottom_right, style);
    }

    /// Make this buffer an independent copy of `other`.
    pub fn copy_from(&mut self, other: &ScreenBuffer) {
        self.width = other.width;
        self.height = other.height;
        self.cells.clone_from(&other.cells);
    }
}

/// Return the escape sequences turning `previous` into `current`.
///
/// Passing `None` -- or a buffer of a different size, as happens right after
/// a resize -- forces a full repaint.
pub fn render_diff(previous: Option<&ScreenBuffer>, current: &ScreenBuffer) -> String {
    let previous = previous
        .filter(|previous| previous.width == current.width && previous.height == current.height);
    let full = previous.is_none();
    let mut out = String::new();
    if full {
        out.push_str(RESET_SGR);
        out.push_str("\x1b[H\x1b[2J");
    }

    let mut style: Option<Style> = None;
    let mut cursor: Option<(i32, i32)> = None;

    for y in 0..current.height {
        let mut x = 0;
        while x < current.width {
            let cell = current.cell(x, y).expect("within bounds");
            if cell.text.is_empty() {
                // Trailing half of a wide character; its owner emitted it.
                x += 1;
                continue;
            }
            let width = text_width(&cell.text).max(1);
            if let Some(previous) = previous
                && previous.cell(x, y) == Some(cell)
            {
                x += width;
                continue;
            }
            if cursor != Some((x, y)) {
                let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
            }
            if style != Some(cell.style) {
                out.push_str(&cell.style.sgr());
                style = Some(cell.style);
            }
            out.push_str(&cell.text);
            cursor = Some((x + width, y));
            x += width;
        }
    }

    if !out.is_empty() {
        out.push_str(RESET_SGR);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_character_takes_two_cells() {
        let mut buffer = ScreenBuffer::new(4, 1, DEFAULT_STYLE);
        assert_eq!(buffer.draw_text(0, 0, "日本語", DEFAULT_STYLE, None), 4);
        assert_eq!(buffer.get(0, 0).text, "日");
        assert_eq!(buffer.get(1, 0).text, "");
        assert_eq!(buffer.get(2, 0).text, "本");
    }

    #[test]
    fn diff_of_identical_buffers_is_empty() {
        let mut buffer = ScreenBuffer::new(3, 2, DEFAULT_STYLE);
        buffer.draw_text(0, 0, "ab", DEFAULT_STYLE, None);
        assert_eq!(render_diff(Some(&buffer.clone()), &buffer), "");
        let mut next = buffer.clone();
        next.set_cell(1, 1, 'x', DEFAULT_STYLE);
        assert_eq!(
            render_diff(Some(&buffer), &next),
            "\x1b[2;2H\x1b[0mx\x1b[0m"
        );
    }
}
