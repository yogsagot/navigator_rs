//! The screen buffer and the views widgets paint through.
//!
//! Widgets never write to the terminal.  They paint cells into a
//! [`Surface`], and once a frame is complete [`render_diff`] compares the
//! finished [`ScreenBuffer`] against the previously flushed one and emits only
//! the escape sequences needed to turn one into the other.
//!
//! There are two kinds of surface.  [`ScreenBuffer`] owns a grid of cells; a
//! [`View`] owns nothing and forwards to another surface, shifting coordinates
//! and clipping to a rectangle.  A widget is handed a view of its own area, so
//! it paints from `0, 0` in its own size and physically cannot draw outside
//! itself -- no widget needs to know where on the screen it ended up, and none
//! can scribble on its neighbours.

use std::fmt::Write;

use compact_str::CompactString;
use unicode_width::UnicodeWidthChar;

use crate::capabilities::TerminalInfo;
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

// Re-exported so that a caller already holding a `Surface` need not reach for
// another module to name the commonest two.  They live in `crate::glyphs` with
// the rest of the vocabulary, because deciding *which* set to draw is a
// question about the terminal and this module is deliberately innocent of
// those.
pub use crate::glyphs::{BoxCharset, DOUBLE_BOX, SINGLE_BOX};

/// Return how many terminal cells `char` occupies (0, 1 or 2).
pub fn char_width(char: char) -> i32 {
    let code = char as u32;
    if code < 0x20 || (0x7F..0xA0).contains(&code) {
        return 0;
    }
    if code < 0x7F {
        // Printable ASCII is always one cell and never combining.  Worth
        // saying so: this runs for every character of every frame, and the
        // table lookup below is far from free.
        return 1;
    }
    // The Private Use Area measures one cell, which is what a Nerd Font
    // *Mono* build patches its icons to.  The plain build draws some of them
    // two cells wide and there is no table that would say so, which is why a
    // widget reserves the second cell rather than trusting this -- see the
    // navigator's icon gutter.
    char.width().unwrap_or(0) as i32
}

/// The width of a cell's text: that of its first character.
fn text_width(text: &str) -> i32 {
    text.chars().next().map_or(0, char_width)
}

/// Which part of a source surface a blit copies: from `x`, `y`, `width` by
/// `height`, where `None` means "to the source's edge".  The default is the
/// whole source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: Option<i32>,
    pub height: Option<i32>,
}

/// The source-relative rectangle a blit actually has to walk, as `(left,
/// top, right, bottom)`.
///
/// Clipped against both surfaces at once, so neither the loop nor the row
/// copy below it ever visits a cell that one of the two would throw away.
fn blit_bounds(
    target: &dyn Surface,
    source: &dyn Surface,
    x: i32,
    y: i32,
    region: Region,
) -> (i32, i32, i32, i32) {
    let span = region.width.unwrap_or(source.width() - region.x);
    let rows = region.height.unwrap_or(source.height() - region.y);
    let left = 0.max(-x).max(-region.x);
    let top = 0.max(-y).max(-region.y);
    let right = span.min(target.width() - x).min(source.width() - region.x);
    let bottom = rows
        .min(target.height() - y)
        .min(source.height() - region.y);
    (left, top, left.max(right), top.max(bottom))
}

/// Blit cell by cell, through [`Surface::get`] and [`Surface::put`]: what any
/// surface can do, and what [`ScreenBuffer`] improves on.
///
/// Both edges of a copy can fall in the middle of a double-width character.
/// A cell whose owner was clipped away, and a wide character whose trailing
/// half was, both become a blank -- the same bargain
/// [`ScreenBuffer::set_cell`] makes at the edge of the screen.
fn blit_cells(target: &mut dyn Surface, source: &dyn Surface, x: i32, y: i32, region: Region) {
    let (left, top, right, bottom) = blit_bounds(target, source, x, y, region);
    for row in top..bottom {
        for col in left..right {
            let cell = source.get(region.x + col, region.y + row);
            let is_cut = if cell.text.is_empty() {
                // The trailing half of a wide character, whose owner is the
                // cell just clipped off the left edge.
                col == left
            } else {
                // A wide character whose trailing half is off the right edge.
                text_width(&cell.text) == 2 && col + 1 >= right
            };
            if is_cut {
                target.put(x + col, y + row, Cell::new(' ', cell.style));
            } else {
                target.put(x + col, y + row, cell);
            }
        }
    }
}

/// Somewhere a widget can paint, in its own coordinates.
///
/// Implementations provide [`Surface::get`], [`Surface::set_cell`] and
/// [`Surface::fill`]; the rest is written in terms of those, so it works the
/// same whether the cells are really there or the calls are being forwarded
/// to a parent.
///
/// All drawing clips silently against `width` x `height`, so a widget may
/// paint at negative or oversized coordinates without checking first.
pub trait Surface {
    /// The width of the area available, starting at `0`.
    fn width(&self) -> i32;

    /// The height of the area available, starting at `0`.
    fn height(&self) -> i32;

    /// Return the cell at `x`, `y`, or a blank cell if out of bounds.
    fn get(&self, x: i32, y: i32) -> Cell;

    /// Paint a single character and return how many cells it consumed.
    fn set_cell(&mut self, x: i32, y: i32, char: char, style: Style) -> i32;

    /// Fill a rectangle with `char`.
    fn fill(&mut self, x: i32, y: i32, width: i32, height: i32, char: char, style: Style);

    /// Store `cell` at `x`, `y` exactly as it is -- several characters, or the
    /// empty trailing half of a wide one.  What a copy of cells needs, where
    /// [`Surface::set_cell`] is what painting needs.  Out of bounds, nothing.
    fn put(&mut self, x: i32, y: i32, cell: Cell);

    /// Copy `region` of `source` into this surface at `x`, `y`, clipped to
    /// both.
    ///
    /// The generic version goes cell by cell; [`ScreenBuffer`] and [`View`]
    /// override it with something that moves whole rows.
    fn blit(&mut self, source: &dyn Surface, x: i32, y: i32, region: Region) {
        blit_cells(self.as_surface(), source, x, y, region);
    }

    /// This surface as the grid it is, if it is one -- what lets a blit
    /// between two of them copy rows rather than cells.
    fn as_screen_buffer(&self) -> Option<&ScreenBuffer> {
        None
    }

    /// Restyle every cell of the grid this surface paints into -- the whole
    /// of it, not only this surface's own area -- keeping each character.
    ///
    /// What dims a frame behind a modal ([`crate::Tree::set_dim_modal`]): the
    /// modal paints through a view, and what it blocks is everything painted
    /// so far, wherever it is.  A [`View`] forwards to its target; a surface
    /// that is no grid has nothing painted to restyle, and does nothing.
    fn restyle_whole(&mut self, transform: &mut dyn FnMut(Style) -> Style) {
        let _ = transform;
    }

    /// A surface onto the `width` x `height` area at `x`, `y`.
    ///
    /// Painting through it is offset by `x`, `y` and clipped to the
    /// rectangle, so what the caller sees is a surface of its own.  Views
    /// nest: taking a view of a view intersects the two clips.
    fn view(&mut self, x: i32, y: i32, width: i32, height: i32) -> View<'_> {
        View::new(self.as_surface(), x, y, width, height)
    }

    /// This surface as a trait object; every implementation returns `self`.
    /// It is what lets [`Surface::view`] work on a `&mut dyn Surface` too,
    /// which is how every widget receives one.
    fn as_surface(&mut self) -> &mut dyn Surface;

    /// Paint `text` starting at `x`, `y`; return the cells consumed.
    fn draw_text(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        style: Style,
        max_width: Option<i32>,
    ) -> i32 {
        let limit = match max_width {
            None => self.width() - x,
            Some(max_width) => max_width.min(self.width() - x),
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

    /// Draw a box frame, optionally filling its interior with `fill`.
    ///
    /// `charset` is the six characters themselves -- top-left, top-right,
    /// bottom-left, bottom-right, horizontal, vertical -- and not a name for
    /// them.  Which set a widget asks for is a question about the stylesheet
    /// and the terminal's font, and both are answered before this is called;
    /// see [`crate::glyphs::charset`].
    #[allow(clippy::too_many_arguments)]
    fn draw_box(
        &mut self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        style: Style,
        charset: BoxCharset,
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
        ] = charset;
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
}

/// A shifted, clipped window onto another surface.
///
/// It holds no cells of its own, so handing one to every widget on every
/// frame costs a borrow and nothing else -- there is no second copy of the
/// screen to composite afterwards.
pub struct View<'a> {
    target: &'a mut dyn Surface,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl<'a> View<'a> {
    pub fn new(target: &'a mut dyn Surface, x: i32, y: i32, width: i32, height: i32) -> View<'a> {
        View {
            target,
            x,
            y,
            // The declared size, not what survives clipping against the
            // target: a widget hanging off the edge of the screen should
            // still lay its own contents out as though it were whole.
            width: width.max(0),
            height: height.max(0),
        }
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        (0..self.width).contains(&x) && (0..self.height).contains(&y)
    }
}

impl Surface for View<'_> {
    fn as_surface(&mut self) -> &mut dyn Surface {
        self
    }

    fn restyle_whole(&mut self, transform: &mut dyn FnMut(Style) -> Style) {
        self.target.restyle_whole(transform);
    }

    fn width(&self) -> i32 {
        self.width
    }

    fn height(&self) -> i32 {
        self.height
    }

    fn get(&self, x: i32, y: i32) -> Cell {
        if !self.contains(x, y) {
            return Cell::blank();
        }
        self.target.get(self.x + x, self.y + y)
    }

    fn set_cell(&mut self, x: i32, y: i32, char: char, style: Style) -> i32 {
        if !self.contains(x, y) {
            return char_width(char).max(1);
        }
        if char_width(char) == 2 && x + 1 >= self.width {
            // The trailing half would land on whatever is beside this
            // widget, so show a blank rather than let it escape -- the same
            // bargain ScreenBuffer makes at the edge of the screen.
            self.target.set_cell(self.x + x, self.y + y, ' ', style);
            return 2;
        }
        self.target.set_cell(self.x + x, self.y + y, char, style)
    }

    fn put(&mut self, x: i32, y: i32, cell: Cell) {
        if self.contains(x, y) {
            self.target.put(self.x + x, self.y + y, cell);
        }
    }

    fn blit(&mut self, source: &dyn Surface, x: i32, y: i32, region: Region) {
        // Clip here, then hand the whole rectangle to the target in one call.
        // Forwarding rather than looping is what lets a widget -- which only
        // ever sees a view -- reach ScreenBuffer's row copy underneath.
        let (left, top, right, bottom) = blit_bounds(self, source, x, y, region);
        if right <= left || bottom <= top {
            return;
        }
        self.target.blit(
            source,
            self.x + x + left,
            self.y + y + top,
            Region {
                x: region.x + left,
                y: region.y + top,
                width: Some(right - left),
                height: Some(bottom - top),
            },
        );
    }

    fn fill(&mut self, x: i32, y: i32, width: i32, height: i32, char: char, style: Style) {
        let (left, top) = (x.max(0), y.max(0));
        let (right, bottom) = ((x + width).min(self.width), (y + height).min(self.height));
        if right > left && bottom > top {
            self.target.fill(
                self.x + left,
                self.y + top,
                right - left,
                bottom - top,
                char,
                style,
            );
        }
    }
}

/// A grid of cells: the surface a whole frame is composed in.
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

    fn cell(&self, x: i32, y: i32) -> Option<&Cell> {
        self.index(x, y).map(|index| &self.cells[index])
    }

    /// Replace every cell's style with `transform(style)`, keeping its
    /// character.
    ///
    /// `transform` is called once per distinct style rather than once per
    /// cell, since a frame holds a few dozen styles over thousands of cells.
    pub fn restyle(&mut self, mut transform: impl FnMut(Style) -> Style) {
        let mut seen: Vec<(Style, Style)> = Vec::new();
        for cell in &mut self.cells {
            let new = match seen.iter().find(|(old, _)| *old == cell.style) {
                Some(&(_, new)) => new,
                None => {
                    let new = transform(cell.style);
                    seen.push((cell.style, new));
                    new
                }
            };
            cell.style = new;
        }
    }

    /// Make this buffer an independent copy of `other`.
    pub fn copy_from(&mut self, other: &ScreenBuffer) {
        self.width = other.width;
        self.height = other.height;
        self.cells.clone_from(&other.cells);
    }

    /// The cells of row `y`.
    fn row(&self, y: i32) -> &[Cell] {
        let start = (y * self.width) as usize;
        &self.cells[start..start + self.width as usize]
    }
}

impl Surface for ScreenBuffer {
    fn restyle_whole(&mut self, transform: &mut dyn FnMut(Style) -> Style) {
        self.restyle(transform);
    }

    fn as_surface(&mut self) -> &mut dyn Surface {
        self
    }

    fn width(&self) -> i32 {
        self.width
    }

    fn height(&self) -> i32 {
        self.height
    }

    /// Return the cell at `x`, `y`, or a blank cell if out of bounds.
    fn get(&self, x: i32, y: i32) -> Cell {
        match self.index(x, y) {
            Some(index) => self.cells[index].clone(),
            None => Cell::blank(),
        }
    }

    /// Paint a single character and return how many cells it consumed.
    fn set_cell(&mut self, x: i32, y: i32, char: char, style: Style) -> i32 {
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

    fn fill(&mut self, x: i32, y: i32, width: i32, height: i32, char: char, style: Style) {
        let (left, right) = (x.max(0), (x + width).min(self.width));
        if right <= left {
            return;
        }
        let cell = Cell::new(char, style);
        for row in y.max(0)..(y + height).min(self.height) {
            let start = (row * self.width) as usize;
            self.cells[start + left as usize..start + right as usize].fill(cell.clone());
        }
    }

    fn put(&mut self, x: i32, y: i32, cell: Cell) {
        if let Some(index) = self.index(x, y) {
            self.cells[index] = cell;
        }
    }

    fn as_screen_buffer(&self) -> Option<&ScreenBuffer> {
        Some(self)
    }

    fn blit(&mut self, source: &dyn Surface, x: i32, y: i32, region: Region) {
        let Some(grid) = source.as_screen_buffer() else {
            blit_cells(self, source, x, y, region);
            return;
        };
        let (left, top, right, bottom) = blit_bounds(self, source, x, y, region);
        if right <= left || bottom <= top {
            return;
        }
        // Both grids hold cells in the same representation, so a row is a
        // slice copy rather than a call per cell.  This is the path a console
        // screen full of output takes every frame, which is the whole reason
        // for the override.
        let span = (right - left) as usize;
        for row in top..bottom {
            let from = grid
                .index(region.x + left, region.y + row)
                .expect("clipped to the source");
            let to = self
                .index(x + left, y + row)
                .expect("clipped to the target");
            self.cells[to..to + span].clone_from_slice(&grid.cells[from..from + span]);
            if self.cells[to].text.is_empty() {
                // Its owner was clipped off the left edge.
                self.cells[to].text = CompactString::const_new(" ");
            }
            let last = to + span - 1;
            if text_width(&self.cells[last].text) == 2 {
                // Its trailing half was clipped off the right edge.
                self.cells[last].text = CompactString::const_new(" ");
            }
        }
    }
}

/// Return the escape sequences turning `previous` into `current`.
///
/// Passing `None` -- or a buffer of a different size, as happens right after
/// a resize -- forces a full repaint.
///
/// `info` is where a colour the terminal cannot name is quantised to one it
/// can: this is the last place a [`Style`] exists before it becomes bytes, so
/// it is the only place that decision belongs.  `None` means emit what the
/// styles say, which is what a caller rendering to a string rather than to a
/// tty wants.
///
/// Most frames change a handful of rows, so each row is first compared whole:
/// one slice comparison rules out a row that nobody touched, and only the
/// survivors are walked cell by cell.
pub fn render_diff(
    previous: Option<&ScreenBuffer>,
    current: &ScreenBuffer,
    info: Option<&TerminalInfo>,
) -> String {
    let previous = previous
        .filter(|previous| previous.width == current.width && previous.height == current.height);
    let full = previous.is_none();
    let mut out = String::new();
    if full {
        out.push_str(RESET_SGR);
        out.push_str("\x1b[H\x1b[2J");
    }

    let mut style: Option<Style> = None;
    let mut link: Option<&str> = None;
    let mut cursor: Option<(i32, i32)> = None;

    for y in 0..current.height {
        if let Some(previous) = previous
            && previous.row(y) == current.row(y)
        {
            // Nothing on this row moved.  Skipping it is safe: emitting
            // nothing leaves the terminal's cursor and pending SGR exactly
            // where the rows above left them.
            continue;
        }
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
                match info {
                    Some(info) => out.push_str(&info.sgr(&cell.style)),
                    None => out.push_str(&cell.style.sgr()),
                }
                style = Some(cell.style);
                // A link is an attribute the terminal keeps like SGR's, so it
                // is switched only where it changes; a cursor jump does not
                // end it, which is why every cell written is compared.
                let target = cell
                    .style
                    .link
                    .filter(|_| info.is_none_or(|info| info.hyperlinks));
                if target != link {
                    out.push_str(&hyperlink(target));
                    link = target;
                }
            }
            out.push_str(&cell.text);
            cursor = Some((x + width, y));
            x += width;
        }
    }

    if link.is_some() {
        out.push_str(&hyperlink(None));
    }
    if !out.is_empty() {
        out.push_str(RESET_SGR);
    }
    out
}

/// OSC 8: the cells written next link to `url`, or to nothing.
///
/// The URL is written as given apart from the control characters, which
/// would end the sequence early and leave the rest of it on the screen.
pub fn hyperlink(url: Option<&str>) -> String {
    match url {
        None => "\x1b]8;;\x1b\\".to_string(),
        Some(url) => {
            let safe: String = url.chars().filter(|c| !c.is_control()).collect();
            format!("\x1b]8;;{safe}\x1b\\")
        }
    }
}
