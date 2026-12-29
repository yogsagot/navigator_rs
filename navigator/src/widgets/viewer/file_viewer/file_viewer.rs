//! F3's view: DOS Navigator's `TFileViewer`, painting what `crate::viewer` reads.
//!
//! **Written in Rust alone**, as Python's is in Python alone, because
//! everything it shows is painted -- rows of a file, in one of three modes --
//! and it declares nothing a document would place.  The window around it,
//! `FileWindow`, is the one with a markup half.
//!
//! **Its state is a handful of numbers.**  `top` is the byte offset of the
//! first row shown, `x_delta` how far the text is scrolled sideways, `cursor`
//! the byte the hex cursor is on; `mode`, `wrap` and `filter` are the three
//! switches the key bar flips.  Every one is reactive, so a key handler
//! assigns one and the frame follows -- nothing here paints on demand.  The
//! rows are not state: they are read from the source on every render, which
//! costs one `line()` per visible row and is what lets `top` be a plain
//! offset.  Every method takes `&self`, so the window, a task coming back
//! through the waker and the quick view all steer it through
//! `Tree::get`.
//!
//! The keys are `FVIEWER.PAS`'s `HandleEvent`, and they differ between text
//! and the two hex modes the way they did there: in text the arrows move the
//! *view*, in hex they move a *cursor* and the view follows it.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::events::{MouseAction, MouseButton, MouseClickEvent};
use navkit::reactive::{Computed, Reactive};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};

use crate::viewer::{
    DUMP_CHARS_AT, FILTER_TAGS, HEX_PAIRS_AT, Line, ViewSource, dump_row, dump_row_bytes,
    group_digits, hex_chars_at, hex_row, hex_row_bytes,
};

/// The three modes F4 cycles through, in DN's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Text,
    Hex,
    Dump,
}

impl ViewMode {
    /// Every mode, in F4's order: Python's `MODES`.
    pub const ALL: [ViewMode; 3] = [ViewMode::Text, ViewMode::Hex, ViewMode::Dump];

    /// The mode's name, as Python's `mode` strings spell it and the File
    /// View History stores it.
    pub fn name(self) -> &'static str {
        match self {
            ViewMode::Text => "text",
            ViewMode::Hex => "hex",
            ViewMode::Dump => "dump",
        }
    }

    /// The mode `name` spells, if any.
    pub fn named(name: &str) -> Option<ViewMode> {
        ViewMode::ALL.into_iter().find(|mode| mode.name() == name)
    }

    fn next(self) -> ViewMode {
        match self {
            ViewMode::Text => ViewMode::Hex,
            ViewMode::Hex => ViewMode::Dump,
            ViewMode::Dump => ViewMode::Text,
        }
    }
}

/// How many rows one wheel notch moves.
pub const WHEEL_ROWS: i32 = 3;

/// How far Ctrl+Left and Ctrl+Right move text sideways.
pub const BIG_STEP: i32 = 20;

/// A byte offset as a scroll bar's `i32` value, out of `size`.
///
/// Python's bar takes any int; Rust's takes an `i32`, so a file past 2 GiB is
/// counted in units of as many bytes as bring it under -- the thumb sits where
/// it would have, a gigabyte at a time or a byte at a time.
pub fn bar_units(offset: i64, size: i64) -> i32 {
    (offset / bar_scale(size)).clamp(0, i64::from(i32::MAX)) as i32
}

/// The byte offset a scroll bar's `value` stands for: [`bar_units`] undone.
pub fn bar_offset(value: i32, size: i64) -> i64 {
    i64::from(value) * bar_scale(size)
}

/// Bytes per bar unit: one, until the size passes what an `i32` counts.  Never
/// zero -- an empty viewer, which the quick view starts as, has size 0.
fn bar_scale(size: i64) -> i64 {
    ((size + i64::from(i32::MAX) - 1) / i64::from(i32::MAX)).max(1)
}

/// The inside of a viewer window: a file's rows, and the keys that move them.
///
/// `Clone`, since every field is a handle: a clone steers the same viewer,
/// which is how an effect that cannot hold the tree -- the quick view
/// following a panel -- reaches it.
#[derive(Clone)]
pub struct FileViewer {
    pub geometry: Geometry,
    /// The file, once [`FileViewer::open`] has read it.  Shared with the
    /// `info_text` computed, which measures the end of the file through it.
    source: Rc<RefCell<Option<ViewSource>>>,
    /// The file's path, reactive so that the window's title can follow it;
    /// assigned only by `open`.
    pub path: Reactive<Option<PathBuf>>,
    /// How many bytes the file had when it was opened.
    pub size: Reactive<i64>,
    pub mode: Reactive<ViewMode>,
    pub wrap: Reactive<bool>,
    pub filter: Reactive<u8>,
    /// The offset of the first row shown.
    pub top: Reactive<i64>,
    /// Columns the text is scrolled to the left, in text mode.
    pub x_delta: Reactive<i32>,
    /// The byte the hex cursor is on, in hex mode.
    pub cursor: Reactive<i64>,
    /// The last search's hit, as `(offset, length)`, drawn until the next.
    pub hit: Reactive<Option<(i64, i64)>>,
    /// DN's `TViewInfo`: `[<=>][42% of 12,345 Bytes]{ASCII}`.
    pub info_text: Computed<String>,
}

/// The view's cells and its source, as `Copy` and `Clone` handles: what every
/// rule below reads, here so that the `info_text` computed shares them.
#[derive(Clone)]
struct State {
    geometry: Geometry,
    source: Rc<RefCell<Option<ViewSource>>>,
    size: Reactive<i64>,
    mode: Reactive<ViewMode>,
    wrap: Reactive<bool>,
    filter: Reactive<u8>,
    top: Reactive<i64>,
    cursor: Reactive<i64>,
}

impl State {
    fn wrap_width(&self) -> Option<usize> {
        (self.wrap.get() && self.mode.get() == ViewMode::Text)
            .then(|| self.geometry.width.get().max(1) as usize)
    }

    fn row_bytes(&self) -> i64 {
        let width = self.geometry.width.get();
        match self.mode.get() {
            ViewMode::Dump => dump_row_bytes(width),
            _ => hex_row_bytes(width),
        }
    }

    /// The first `count` text rows from `top`, fewer at the end of the file.
    fn text_rows(&self, count: i32, max_cols: Option<usize>) -> Vec<Line> {
        let source = self.source.borrow();
        let Some(source) = source.as_ref() else {
            return Vec::new();
        };
        let (width, filter) = (self.wrap_width(), self.filter.get());
        let (mut rows, mut offset) = (Vec::new(), self.top.get());
        for _ in 0..count.max(0) {
            let Some(row) = source.line(offset, width, filter, max_cols) else {
                break;
            };
            offset = row.next;
            rows.push(row);
        }
        rows
    }

    /// How far into the file the view is: 100 once the end is showing.
    fn percent(&self) -> i64 {
        let size = self.size.get();
        if size == 0 || self.end_showing() {
            return 100;
        }
        self.top.get() * 100 / size
    }

    fn end_showing(&self) -> bool {
        let height = self.geometry.height.get();
        if self.mode.get() == ViewMode::Text {
            let rows = self.text_rows(height, Some(1));
            return (rows.len() as i32) < height
                || rows.last().is_some_and(|row| row.next >= self.size.get());
        }
        self.top.get() + i64::from(height) * self.row_bytes() >= self.size.get()
    }

    /// `TViewInfo.Draw`: in hex mode the percentage gives way to the
    /// cursor's offset and a ruler of the row's columns.
    fn info_text(&self) -> String {
        let mut text = if self.mode.get() == ViewMode::Hex {
            let per = self.row_bytes();
            let phase = self.top.get().rem_euclid(per);
            let ruler: Vec<String> = (0..per)
                .map(|i| format!("{:02X}", (i + phase) % 256))
                .collect();
            format!(
                "[{:08X} {}",
                self.cursor.get() & 0xFFFF_FFFF,
                ruler.join("─")
            )
        } else {
            let mut text = String::from(if self.wrap.get() { "[>=<][" } else { "[<=>][" });
            text += &format!(
                "{}% of {} Bytes",
                self.percent(),
                group_digits(self.size.get())
            );
            text
        };
        text.push(']');
        text += FILTER_TAGS[self.filter.get() as usize];
        text
    }
}

impl FileViewer {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, FileViewer::new)
    }

    pub fn new(geometry: Geometry) -> FileViewer {
        geometry.can_focus.set(true);
        let source = Rc::new(RefCell::new(None));
        let state = State {
            geometry,
            source: source.clone(),
            size: Reactive::new(0).named("FileViewer.size"),
            mode: Reactive::new(ViewMode::Text).named("FileViewer.mode"),
            wrap: Reactive::new(false).named("FileViewer.wrap"),
            filter: Reactive::new(0).named("FileViewer.filter"),
            top: Reactive::new(0).named("FileViewer.top"),
            cursor: Reactive::new(0).named("FileViewer.cursor"),
        };
        let path = Reactive::new(None).named("FileViewer.path");
        let info_text = {
            let state = state.clone();
            // The path is read so that opening another file of the same size
            // at the same place still recomputes.
            Computed::new(move || {
                path.get();
                state.info_text()
            })
            .named("FileViewer.info_text")
        };
        FileViewer {
            geometry,
            source,
            path,
            size: state.size,
            mode: state.mode,
            wrap: state.wrap,
            filter: state.filter,
            top: state.top,
            x_delta: Reactive::new(0).named("FileViewer.x_delta"),
            cursor: state.cursor,
            hit: Reactive::new(None).named("FileViewer.hit"),
            info_text,
        }
    }

    fn state(&self) -> State {
        State {
            geometry: self.geometry,
            source: self.source.clone(),
            size: self.size,
            mode: self.mode,
            wrap: self.wrap,
            filter: self.filter,
            top: self.top,
            cursor: self.cursor,
        }
    }

    /// Whether a file is showing.
    pub fn has_source(&self) -> bool {
        self.source.borrow().is_some()
    }

    /// What a search thread needs of the file showing.
    pub fn finder(&self) -> Option<crate::viewer::Finder> {
        self.source.borrow().as_ref().map(ViewSource::finder)
    }

    /// Show `path` from its start.  An error if it cannot be read, and then
    /// nothing changes.  Every window opens its file on a thread now
    /// ([`crate::viewer::opener`], then [`FileViewer::show`]); kept, as
    /// Python's is, for a caller with nothing to wait for.
    #[allow(dead_code)]
    pub fn open(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.show(ViewSource::new(path)?);
        Ok(())
    }

    /// Show `source`, already opened, from its start.
    pub fn show(&self, source: ViewSource) {
        if let Some(old) = self.source.borrow().as_ref() {
            old.close();
        }
        let (path, size) = (source.path.clone(), source.size);
        *self.source.borrow_mut() = Some(source);
        self.path.set(Some(path));
        self.size.set(size);
        self.reset();
    }

    /// Show nothing: what a quick view shows for a directory.
    pub fn close_file(&self) {
        if let Some(old) = self.source.borrow_mut().take() {
            old.close();
        }
        self.path.set(None);
        self.size.set(0);
        self.reset();
    }

    fn reset(&self) {
        self.top.set(0);
        self.x_delta.set(0);
        self.cursor.set(0);
        self.hit.set(None);
    }

    // -- geometry of the modes ------------------------------------------------

    /// The width rows are wrapped at, or `None` when they are not.
    pub fn wrap_width(&self) -> Option<usize> {
        self.state().wrap_width()
    }

    /// How many bytes one hex or dump row shows.
    pub fn row_bytes(&self) -> i64 {
        self.state().row_bytes()
    }

    fn height(&self) -> i32 {
        self.geometry.height.get()
    }

    fn width(&self) -> i32 {
        self.geometry.width.get()
    }

    /// The furthest `top` may go: the last row on the last screen row.
    fn last_top(&self) -> i64 {
        let source = self.source.borrow();
        let Some(source) = source.as_ref() else {
            return 0;
        };
        if self.mode.get() == ViewMode::Text {
            return source.last_page_top(self.height(), self.wrap_width());
        }
        let (per, size, top) = (self.row_bytes(), self.size.get(), self.top.get());
        if size == 0 {
            return 0;
        }
        // Keep the phase `top` has, so Ctrl+Left's shift survives the end.
        let phase = top.rem_euclid(per);
        let last_row = size - 1 - (size - 1 - phase).rem_euclid(per);
        phase
            .min(top)
            .max(last_row - i64::from(self.height().max(1) - 1) * per)
    }

    // -- moving ---------------------------------------------------------------

    /// Show the row holding `offset` at the top, as far as the end allows.
    ///
    /// What the scroll bar and a goto both call: DN's `Seek` followed by the
    /// `CountUp` that snaps it to a line start.
    pub fn seek(&self, offset: i64) {
        if !self.has_source() {
            return;
        }
        let offset = offset.min(self.size.get()).max(0);
        if self.mode.get() == ViewMode::Text {
            let start = self
                .source
                .borrow()
                .as_ref()
                .expect("a source")
                .line_start(offset, self.wrap_width());
            self.top.set(start.min(self.last_top()));
            return;
        }
        let per = self.row_bytes();
        let top = self.top.get();
        self.top
            .set((offset - (offset - top).rem_euclid(per)).max(0));
        self.top.set(self.top.get().min(self.last_top().max(0)));
        self.keep_cursor();
    }

    /// Move the view `count` rows, down for positive; the ends stop it.
    pub fn scroll_rows(&self, count: i32) {
        if !self.has_source() {
            return;
        }
        if self.mode.get() != ViewMode::Text {
            let per = self.row_bytes();
            let mut top = self.top.get() + i64::from(count) * per;
            if top < 0 {
                top = self.top.get().rem_euclid(per);
            }
            self.top.set(top.min(self.last_top()).max(0));
            self.keep_cursor();
            return;
        }
        let width = self.wrap_width();
        let mut top = self.top.get();
        if count < 0 {
            let source = self.source.borrow();
            let source = source.as_ref().expect("a source");
            for _ in 0..-count {
                if top <= 0 {
                    break;
                }
                top = source.prev_line_start(top, width);
            }
        } else {
            let last = self.last_top();
            let source = self.source.borrow();
            let source = source.as_ref().expect("a source");
            for _ in 0..count {
                if top >= last {
                    break;
                }
                let Some(row) = source.line(top, width, 0, Some(1)) else {
                    break;
                };
                top = row.next;
            }
        }
        self.top.set(top);
    }

    pub fn to_start(&self) {
        self.top.set(0);
        self.x_delta.set(0);
        self.cursor.set(0);
    }

    /// DN's `SeekEOF`: the last screenful.
    pub fn to_end(&self) {
        self.top.set(self.last_top());
        if self.mode.get() != ViewMode::Text {
            self.cursor.set((self.size.get() - 1).max(0));
        }
    }

    /// Pull the hex cursor back into the rows that show.
    fn keep_cursor(&self) {
        let size = self.size.get();
        if size == 0 {
            self.cursor.set(0);
            return;
        }
        let top = self.top.get();
        let last = (size - 1).min(top + i64::from(self.height()) * self.row_bytes() - 1);
        self.cursor
            .set(self.cursor.get().max(top).min(top.max(last)));
    }

    /// Move the hex cursor `delta` bytes, and the view after it.
    pub fn move_cursor(&self, delta: i64) {
        let size = self.size.get();
        if size == 0 {
            return;
        }
        self.cursor
            .set((self.cursor.get() + delta).max(0).min(size - 1));
        self.follow_cursor();
    }

    /// Scroll whole rows until the hex cursor is on screen.
    pub fn follow_cursor(&self) {
        let per = self.row_bytes();
        let rows = i64::from(self.height().max(1));
        let (cursor, mut top) = (self.cursor.get(), self.top.get());
        if cursor < top {
            top -= -((-(top - cursor)).div_euclid(per)) * per;
        } else if cursor >= top + rows * per {
            top += ((cursor - top).div_euclid(per) - rows + 1) * per;
        }
        self.top.set(top.max(0));
    }

    /// F4: text, hex, dump.  The offset shown on top stays on top.
    pub fn cycle_mode(&self) {
        self.set_mode(self.mode.get().next());
    }

    /// Show the file in `mode`.  The offset shown on top stays on top.
    ///
    /// Python refuses a mode it lacks with `ValueError`; a [`ViewMode`] has
    /// no other value.
    pub fn set_mode(&self, mode: ViewMode) {
        if mode == self.mode.get() {
            return;
        }
        let offset = self.top.get();
        self.mode.set(mode);
        match mode {
            // DN's cursor starts where the view does.
            ViewMode::Hex => self.cursor.set(offset),
            ViewMode::Text => {
                self.x_delta.set(0);
                self.seek(offset);
            }
            ViewMode::Dump => {}
        }
    }

    /// F2.  The row on top stays on top, cut where the new width cuts it.
    pub fn toggle_wrap(&self) {
        self.wrap.set(!self.wrap.get());
        self.x_delta.set(0);
        if self.mode.get() == ViewMode::Text
            && let Some(source) = self.source.borrow().as_ref()
        {
            self.top
                .set(source.line_start(self.top.get(), self.wrap_width()));
        }
    }

    /// F6: no filter, `{ASCII}`, `{Printable}`.
    pub fn cycle_filter(&self) {
        self.set_filter((self.filter.get() + 1) % FILTER_TAGS.len() as u8);
    }

    /// Filter by `FILTER_TAGS[filter]`.
    ///
    /// # Panics
    ///
    /// On an index past `FILTER_TAGS`, where Python raises `ValueError`.
    pub fn set_filter(&self, filter: u8) {
        assert!(
            usize::from(filter) < FILTER_TAGS.len(),
            "{filter} is not a viewer filter; there are {}",
            FILTER_TAGS.len()
        );
        self.filter.set(filter);
    }

    /// Put a search hit on screen and mark it.
    ///
    /// DN's `ContinueSearch`: the hit's row goes to the top unless it is
    /// already showing, and sideways the text is scrolled to centre it when
    /// it is off the edge.
    pub fn show_hit(&self, offset: i64, length: i64) {
        self.hit.set(Some((offset, length)));
        if !self.has_source() {
            return;
        }
        if self.mode.get() != ViewMode::Text {
            self.cursor.set(offset);
            let (per, top) = (self.row_bytes(), self.top.get());
            if !(top <= offset && offset < top + i64::from(self.height()) * per) {
                self.top
                    .set((offset - (offset - top).rem_euclid(per)).max(0));
            }
            return;
        }
        let rows = self.state().text_rows(self.height(), Some(1));
        let source = self.source.borrow();
        let source = source.as_ref().expect("a source");
        if !rows
            .iter()
            .any(|row| row.start <= offset && offset < row.next)
        {
            self.top.set(source.line_start(offset, self.wrap_width()));
        }
        if self.wrap_width().is_none() {
            let start = source.line_start(offset, None);
            let column = source
                .line(start, None, self.filter.get(), None)
                .and_then(|row| row.cells.iter().position(|(_, at)| *at >= offset))
                .unwrap_or(0) as i32;
            let (x_delta, width) = (self.x_delta.get(), self.width());
            if !(x_delta <= column && column < x_delta + width) {
                self.x_delta.set((column - width / 2).max(0));
            }
        }
    }

    // -- keys -----------------------------------------------------------------

    /// A key, by its full name: what `on_key` and a click both run.
    pub fn key(&self, name: &str) -> bool {
        if !self.has_source() {
            return false;
        }
        let rows = (self.height() - 1).max(1);
        match name {
            "ctrl+pageup" => self.to_start(),
            "ctrl+pagedown" => self.to_end(),
            _ if self.mode.get() == ViewMode::Text => return self.text_key(name, rows),
            _ => return self.hex_key(name, rows),
        }
        true
    }

    fn text_key(&self, name: &str, rows: i32) -> bool {
        let x_delta = self.x_delta.get();
        match name {
            "up" => self.scroll_rows(-1),
            "down" => self.scroll_rows(1),
            "pageup" => self.scroll_rows(-rows),
            "pagedown" => self.scroll_rows(rows),
            "ctrl+home" => self.to_start(),
            "ctrl+end" => self.to_end(),
            // Nothing is off the side of a wrapped row.
            "left" | "right" | "ctrl+left" | "ctrl+right" | "home" | "end" if self.wrap.get() => {}
            "left" => self.x_delta.set((x_delta - 1).max(0)),
            "right" => self.x_delta.set(x_delta + 1),
            "ctrl+left" => self.x_delta.set((x_delta - BIG_STEP).max(0)),
            "ctrl+right" => self.x_delta.set(x_delta + BIG_STEP),
            "home" => self.x_delta.set(0),
            "end" => {
                // CM_END: far enough to show the end of the longest row
                // showing.
                let longest = self
                    .state()
                    .text_rows(self.height(), None)
                    .iter()
                    .map(|row| row.cells.len() as i32)
                    .max()
                    .unwrap_or(0);
                self.x_delta.set((longest - self.width()).max(0));
            }
            _ => return false,
        }
        true
    }

    fn hex_key(&self, name: &str, rows: i32) -> bool {
        let per = self.row_bytes();
        let (size, top) = (self.size.get(), self.top.get());
        let cursor = self.cursor.get();
        let page = i64::from(rows) * per;
        match name {
            "up" => {
                if cursor >= per {
                    self.move_cursor(-per);
                }
            }
            "down" => {
                if cursor + per < size {
                    self.move_cursor(per);
                }
            }
            "pageup" => {
                self.scroll_rows(-rows);
                if self.cursor.get() >= page {
                    self.move_cursor(-page);
                }
                self.keep_cursor();
            }
            "pagedown" => {
                self.scroll_rows(rows);
                self.move_cursor(page);
                self.keep_cursor();
            }
            "left" => self.move_cursor(-1),
            "right" => self.move_cursor(1),
            "ctrl+left" => {
                // Shift the rows' start by a byte, as DN's did.
                if top > 0 {
                    self.top.set(top - 1);
                }
                self.keep_cursor();
            }
            "ctrl+right" => {
                if top + 1 < size {
                    self.top.set(top + 1);
                }
                self.keep_cursor();
            }
            "home" => self.cursor.set(cursor - (cursor - top).rem_euclid(per)),
            "end" => self
                .cursor
                .set((size - 1).min(cursor - (cursor - top).rem_euclid(per) + per - 1)),
            "ctrl+home" => self.cursor.set(top + (cursor - top).rem_euclid(per)),
            "ctrl+end" => {
                let column = (cursor - top).rem_euclid(per);
                let mut last_row = top + i64::from(self.height().max(1) - 1) * per;
                while last_row + column >= size && last_row > top {
                    last_row -= per;
                }
                self.cursor.set((size - 1).min(last_row + column));
            }
            _ => return false,
        }
        true
    }

    // -- painting -------------------------------------------------------------

    fn hit_covers(&self, offset: i64) -> bool {
        self.hit
            .get()
            .is_some_and(|(at, length)| at <= offset && offset < at + length)
    }

    fn render_text(&self, frame: &Frame, surface: &mut dyn Surface) {
        let (style, selected) = (frame.style, self.geometry.part_style("selected", &[], &[]));
        let width = self.width();
        let x_delta = if self.wrap.get() {
            0
        } else {
            self.x_delta.get()
        };
        let limit = (x_delta + width).max(0) as usize;
        let rows = self.state().text_rows(self.height(), Some(limit));
        for (y, row) in rows.iter().enumerate() {
            let (y, cells) = (y as i32, &row.cells);
            for x in 0..width {
                let column = (x + x_delta) as usize;
                let Some(&(char, at)) = cells.get(column) else {
                    break;
                };
                let look = if self.hit_covers(at) { selected } else { style };
                let Some(char) = char else {
                    if x == 0 {
                        surface.set_cell(x, y, ' ', look);
                    }
                    continue;
                };
                if x == width - 1 && cells.get(column + 1).is_some_and(|next| next.0.is_none()) {
                    // Half a wide character would spill past the edge.
                    surface.set_cell(x, y, ' ', look);
                    continue;
                }
                surface.set_cell(x, y, char, look);
            }
        }
    }

    fn render_hex(&self, frame: &Frame, surface: &mut dyn Surface) {
        let (style, selected) = (frame.style, self.geometry.part_style("selected", &[], &[]));
        let per = self.row_bytes();
        let source = self.source.borrow();
        let Some(source) = source.as_ref() else {
            return;
        };
        let (hex_mode, filter, size) = (
            self.mode.get() == ViewMode::Hex,
            self.filter.get(),
            self.size.get(),
        );
        let hit = self.hit.get();
        for y in 0..self.height() {
            let address = self.top.get() + i64::from(y) * per;
            if address >= size {
                break;
            }
            let data = source.read(address, per);
            let text = if hex_mode {
                hex_row(&data, address, per, filter)
            } else {
                dump_row(&data, address, filter)
            };
            surface.draw_text(0, y, &text, style, None);
            if hit.is_none() {
                continue;
            }
            let chars_at = if hex_mode {
                hex_chars_at(per)
            } else {
                DUMP_CHARS_AT
            };
            for (index, &byte) in data.iter().enumerate() {
                if !self.hit_covers(address + index as i64) {
                    continue;
                }
                let index = index as i32;
                let char = if hex_mode {
                    surface.draw_text(
                        HEX_PAIRS_AT + index * 3,
                        y,
                        &format!("{byte:02X}"),
                        selected,
                        None,
                    );
                    hex_row(&[byte], 0, 1, filter).chars().last()
                } else {
                    dump_row(&[byte], 0, filter).chars().last()
                };
                surface.set_cell(chars_at + index, y, char.unwrap_or(' '), selected);
            }
        }
    }
}

impl Widget for FileViewer {
    /// A search hit, drawn in *Selected text* \[118\].
    fn parts(&self) -> &'static [&'static str] {
        &["selected"]
    }

    fn unmounting(&mut self, _id: WidgetId, _tree: &mut Tree) {
        // Let the file go with the window.  A read reopens it, so a viewer
        // that is put back somewhere still works.
        if let Some(source) = self.source.borrow().as_ref() {
            source.close();
        }
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(self.key(&event.name()))
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if !self.has_source() {
            return handled(false);
        }
        if event.is_wheel() {
            let step = match event.button {
                MouseButton::WheelUp => -WHEEL_ROWS,
                MouseButton::WheelDown => WHEEL_ROWS,
                _ => return handled(false),
            };
            self.scroll_rows(step);
            return handled(true);
        }
        if event.action != MouseAction::Press || event.button != MouseButton::Left {
            return handled(false);
        }
        tree.focus(id);
        // DN's viewer had no row to point at: the outer quarters are Left and
        // Right, and the rest is Up above the middle and Down below it.
        let (width, height) = (self.width(), self.height());
        let key = if event.x < width / 4 {
            "left"
        } else if event.x >= width - width / 4 {
            "right"
        } else if event.y < height / 2 {
            "up"
        } else {
            "down"
        };
        self.key(key);
        handled(true)
    }

    /// The hardware cursor on the hex pair under `cursor`, as DN put it.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        if self.mode.get() != ViewMode::Hex || self.size.get() == 0 {
            return None;
        }
        let per = self.row_bytes();
        let index = self.cursor.get() - self.top.get();
        if !(0..i64::from(self.height()) * per).contains(&index) {
            return None;
        }
        Some((
            HEX_PAIRS_AT + (index % per) as i32 * 3,
            (index / per) as i32,
        ))
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
        if !self.has_source() {
            return;
        }
        if self.mode.get() == ViewMode::Text {
            self.render_text(frame, surface);
        } else {
            self.render_hex(frame, surface);
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["FileViewer"]
    }
}
