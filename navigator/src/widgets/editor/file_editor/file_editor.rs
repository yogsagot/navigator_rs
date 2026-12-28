//! F4's text: DOS Navigator's `TFileEditor`, editing what [`crate::editor`]
//! holds.  Python's `navigator/widgets/editor/file_editor/file_editor.py`.
//!
//! **Written in Rust alone**, as [`FileViewer`](crate::widgets::viewer::file_viewer)
//! is: everything it shows is painted, and the window around it,
//! `EditWindow`, is the half with markup.
//!
//! **Its state is the cursor, the view and one counter.**  `line` and `col` are
//! the cursor -- a line, and a *column* on screen, which may lie past the
//! line's end as it could in DN -- and `top` and `left` are the first line and
//! column shown.  The text itself is a great deal of mutable state that
//! changes together, so `revision` stands in for all of it, the way
//! `Console::revision` stands for a console's screen: every edit bumps it,
//! and everything painted from the text reads it.
//!
//! **Every key is a command**, bound in [`FileEditor`]'s `keys` from
//! `DN.DNR`'s `EDITOR COMMANDS` table and handled here under DN's own name.
//! The table is the editor's rather than the window's because DN's was too:
//! `LoadCommands` filled `TFileEditor`'s, and the window's status line only
//! captioned some.  What is left to `on_key` is what the table could not
//! name -- a printable character.
//!
//! Every field is a handle -- reactive cells, and the buffer behind an `Rc`
//! -- so the methods take `&self`, and the window reaches the editor's state
//! through `Copy` cells while either of them is out of the tree.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::commands::{Binding, Command, binding};
use navkit::events::{
    CustomEvent, EventType, KeyEvent, MouseAction, MouseButton, MouseClickEvent, PasteEvent,
};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::reactive::{Computed, Reactive, untracked};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::editor::buffer::{EditBuffer, Listener, Merge};
use crate::editor::columns;
use crate::editor::document::{
    Code, DEFAULT_NEWLINE, Document, EditKind, Ending, Pos, Text, newline_named, shifted,
    string_of, text, with_breaks,
};
use crate::editor::save::write_file;
use crate::widgets::editor::commands::{
    ClearBlock, ClipboardCopy, ClipboardCut, ClipboardPaste, DeleteBack, DeleteChar, DeleteLine,
    DeleteToEnd, DeleteWordLeft, DeleteWordRight, InsertLine, LineEnd, LineStart, MoveDown,
    MoveLeft, MoveRight, MoveUp, NewLine, PageDown, PageUp, ScreenBottom, ScreenTop, ScrollDown,
    ScrollUp, SwitchInsert, TabKey, TextEnd, TextStart, Undo, WordLeft, WordRight, movement_extend,
};

/// DN's `BreakChars` (`ADVANCE.PAS`): what ends a word for Ctrl+Left,
/// Ctrl+Right and the word deletes, less DOS's end-of-file mark `^Z`.
const BREAK_CHARS: &str = ", []{}():;.^&*!#$/\\'\"%><-+=|?\r\n\t\x0c";

/// How many lines one wheel notch moves the view.
pub const WHEEL_ROWS: i64 = 3;

fn is_break(code: Code) -> bool {
    code.char().is_some_and(|char| BREAK_CHARS.contains(char))
}

/// The Editor setup's *Persistent blocks*: the block stays when the cursor
/// moves, and typing goes beside it rather than replacing it.
fn persistent_blocks() -> bool {
    crate::settings::shared()
        .editor
        .persistent_blocks
        .get_untracked()
}

/// A marked block: its start, then its end.
pub type Block = Option<(Pos, Pos)>;

/// What keeps `block` on the text a buffer edits: Python's `_follow_edit`.
fn follower(block: Reactive<Block>) -> Listener {
    Box::new(move |kind: EditKind, start: Pos, end: Pos| {
        let Some((first, last)) = block.get_untracked() else {
            return;
        };
        let first = shifted(first, kind, start, end, false);
        let last = shifted(last, kind, start, end, true);
        block.set((first < last).then_some((first, last)));
    })
}

/// `buffer`, its block followed: Python's `_use`.
fn followed(mut buffer: EditBuffer, block: Reactive<Block>) -> EditBuffer {
    buffer.listeners.push(follower(block));
    buffer
}

/// The inside of an editor window: a text, its cursor, and the keys that
/// edit it.
#[derive(Clone)]
pub struct FileEditor {
    geometry: Geometry,
    /// The text and its undo; [`FileEditor::revision`] says when it changed.
    buffer: Rc<RefCell<EditBuffer>>,
    /// Where a Tab stops, and how far a tab character reaches.
    pub tab_size: usize,
    /// The file, or None for a text never saved.
    pub path: Reactive<Option<PathBuf>>,
    /// One counter standing for the whole text.
    pub revision: Reactive<u64>,
    /// The cursor: a line, and a column on screen.
    pub line: Reactive<usize>,
    pub col: Reactive<usize>,
    /// The first line and column shown.
    pub top: Reactive<usize>,
    pub left: Reactive<usize>,
    /// Overwrite rather than insert: the `:overwrite` state, which gives the
    /// caret DN's `BlockCursor`.
    pub overwrite: Reactive<bool>,
    /// Column blocks rather than stream ones: DN's `VertBlock`.  Read by
    /// [`FileEditor::info_text`]; nothing switches it until column blocks
    /// are written.
    #[allow(dead_code)]
    pub vertical_blocks: Reactive<bool>,
    /// The marked block, its start before its end, or None: a stream block,
    /// from one place in the text to another.  It stays when the cursor
    /// moves, as DN's *Persistent blocks* kept it, and follows the edits made
    /// around it ([`EditBuffer::listeners`]).
    pub block: Reactive<Block>,
    /// The block's fixed end while the left button drags, else None.
    drag_from: Rc<Cell<Option<Pos>>>,
    /// Whether the text differs from what was last saved.
    pub modified: Computed<bool>,
    pub line_count: Computed<usize>,
    /// `TInfoLine`: modified mark, line:column, the code under the cursor,
    /// block mode -- `☼══12:34 [065] (↔)`.
    pub info_text: Computed<String>,
}

impl FileEditor {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, FileEditor::new)
    }

    pub fn new(geometry: Geometry) -> FileEditor {
        geometry.can_focus.set(true);
        let block = Reactive::new(None).named("FileEditor.block");
        let buffer = Rc::new(RefCell::new(followed(EditBuffer::default(), block)));
        let revision = Reactive::new(0).named("FileEditor.revision");
        let line = Reactive::new(0).named("FileEditor.line");
        let col = Reactive::new(0).named("FileEditor.col");
        let overwrite = Reactive::new(false).named("FileEditor.overwrite");
        // Seeded from Options > Configuration > Editor/Viewer, as DN's
        // editor took `EditorDefaults` when it opened.
        let settings = crate::settings::shared();
        let vertical_blocks = Reactive::new(settings.editor.vertical_blocks.get_untracked())
            .named("FileEditor.vertical_blocks");
        geometry.add_state("overwrite", overwrite);
        let modified = {
            let buffer = buffer.clone();
            Computed::new(move || {
                revision.get();
                buffer.borrow().modified()
            })
            .named("FileEditor.modified")
        };
        let line_count = {
            let buffer = buffer.clone();
            Computed::new(move || {
                revision.get();
                buffer.borrow().document.len()
            })
            .named("FileEditor.line_count")
        };
        // A tab of nought columns would never stop, which only a hand-edited
        // file can say: the dialog refuses it.
        let tab_size = usize::try_from(settings.editor.tab_size.get_untracked())
            .unwrap_or(columns::TAB)
            .max(1);
        let info_text = {
            let buffer = buffer.clone();
            Computed::new(move || {
                revision.get();
                let unicode = geometry.glyphs() >= GLYPHS_UNICODE;
                let buffer = buffer.borrow();
                info_line(
                    &buffer.document,
                    modified.get(),
                    line.get(),
                    col.get(),
                    tab_size,
                    vertical_blocks.get(),
                    unicode,
                )
            })
            .named("FileEditor.info_text")
        };
        FileEditor {
            geometry,
            buffer,
            tab_size,
            path: Reactive::new(None).named("FileEditor.path"),
            revision,
            line,
            col,
            top: Reactive::new(0).named("FileEditor.top"),
            left: Reactive::new(0).named("FileEditor.left"),
            overwrite,
            vertical_blocks,
            block,
            drag_from: Rc::default(),
            modified,
            line_count,
            info_text,
        }
    }

    // -- the file ------------------------------------------------------------

    /// Edit `path` from its start, or say why it cannot be read.
    ///
    /// With `new`, a file that does not exist is an empty text that saving
    /// will create -- Shift+F4's *Edit new file*. A text with no line break
    /// to follow, new or not, breaks lines as the Editor setup's *Line
    /// divisor* says.
    pub fn open(&self, path: &Path, new: bool) -> io::Result<()> {
        let mut document = match Document::load(path) {
            Ok(document) => document,
            Err(error) if new && error.kind() == io::ErrorKind::NotFound => Document::default(),
            Err(error) => return Err(error),
        };
        if document
            .endings
            .iter()
            .all(|&ending| ending == Ending::Nothing)
        {
            let divisor = crate::settings::shared()
                .editor
                .line_divisor
                .get_untracked();
            document.newline = newline_named(&divisor).unwrap_or(DEFAULT_NEWLINE);
        }
        *self.buffer.borrow_mut() = followed(EditBuffer::new(document), self.block);
        self.block.set(None);
        self.path.set(Some(path.to_path_buf()));
        for cell in [self.line, self.col, self.top, self.left] {
            cell.set(0);
        }
        self.bump();
        Ok(())
    }

    /// Write the text to [`FileEditor::path`].
    pub fn save(&self) -> io::Result<()> {
        let Some(path) = self.path.get_untracked() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no file name"));
        };
        let data = self.buffer.borrow().document.encode();
        write_file(&path, &data)?;
        self.buffer.borrow_mut().mark_saved();
        self.bump();
        Ok(())
    }

    /// The line break the document types for Enter.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn newline(&self) -> Ending {
        self.buffer.borrow().document.newline
    }

    /// The document's bytes as they stand: what saving would write.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn encode(&self) -> Vec<u8> {
        self.buffer.borrow().document.encode()
    }

    fn bump(&self) {
        self.revision.update(|revision| revision + 1);
    }

    /// The undo buffer, for the window's scroll bars: a movement seals it.
    pub fn seal(&self) {
        self.buffer.borrow_mut().seal();
    }

    // -- the cursor ----------------------------------------------------------

    fn line_text(&self, line: usize) -> Text {
        self.buffer.borrow().document.lines[line].clone()
    }

    fn current(&self) -> Text {
        self.line_text(self.line.get_untracked())
    }

    fn line_total(&self) -> usize {
        self.buffer.borrow().document.len()
    }

    fn rows(&self) -> usize {
        self.geometry.height.get_untracked().max(1) as usize
    }

    fn columns_shown(&self) -> usize {
        self.geometry.width.get_untracked().max(1) as usize
    }

    /// The cursor as an index, and the blanks it lies past the end.
    fn index(&self) -> (usize, usize) {
        columns::index_at(&self.current(), self.col.get_untracked(), self.tab_size)
    }

    fn pos(&self) -> Pos {
        Pos::new(self.line.get_untracked(), self.index().0)
    }

    fn column(&self, pos: Pos) -> usize {
        columns::column_of(&self.line_text(pos.line), pos.index, self.tab_size)
    }

    /// Put the cursor on `pos`, an index, and bring it into view.
    fn go(&self, pos: Pos) {
        self.line.set(pos.line);
        self.col.set(self.column(pos));
        self.follow();
    }

    /// Put the cursor on `line` and column `col`, both clamped.
    pub fn go_column(&self, line: i64, col: i64) {
        let last = self.line_total() as i64 - 1;
        self.line.set(line.clamp(0, last.max(0)) as usize);
        self.col.set(col.max(0) as usize);
        self.follow();
    }

    /// Scroll so the cursor is on screen: DN's `ScrollTo`.
    pub fn follow(&self) {
        untracked(|| {
            let (rows, cols) = (self.rows(), self.columns_shown());
            let (line, col) = (self.line.get(), self.col.get());
            if line < self.top.get() {
                self.top.set(line);
            } else if line >= self.top.get() + rows {
                self.top.set(line + 1 - rows);
            }
            if col < self.left.get() {
                self.left.set(col);
            } else if col >= self.left.get() + cols {
                self.left.set(col + 1 - cols);
            }
        });
    }

    /// A movement ends the typing run an undo would take back together.
    fn moved(&self) {
        self.seal();
    }

    // -- movements -----------------------------------------------------------

    /// One column left; over a tab or a wide character, to its start.
    fn move_left(&self) {
        self.moved();
        let (index, past) = self.index();
        let text = self.current();
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        if past > 0 || index >= text.len() {
            self.go_column(line as i64, col as i64 - 1);
        } else if columns::column_of(&text, index, self.tab_size) < col {
            self.go(Pos::new(line, index));
        } else if index > 0 {
            self.go(Pos::new(line, index - 1));
        }
    }

    fn move_right(&self) {
        self.moved();
        let (index, past) = self.index();
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        if past > 0 || index >= self.current().len() {
            self.go_column(line as i64, col as i64 + 1);
        } else {
            self.go(Pos::new(line, index + 1));
        }
    }

    fn move_lines(&self, delta: i64) {
        self.moved();
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        self.go_column(line as i64 + delta, col as i64);
    }

    /// `cmEnd`: after the last character that is not a blank.
    fn line_end(&self) {
        self.moved();
        let text = self.current();
        let length = text.len() - text.iter().rev().take_while(|code| code.is(' ')).count();
        self.go(Pos::new(self.line.get_untracked(), length));
    }

    fn page_up(&self) {
        self.moved();
        let rows = self.rows();
        self.top.set(self.top.get_untracked().saturating_sub(rows));
        self.move_lines(-(rows as i64));
    }

    fn page_down(&self) {
        self.moved();
        let rows = self.rows() as i64;
        let last = self.line_total() as i64 - 1;
        let top = (self.top.get_untracked() as i64 + rows).min(last - rows + 1);
        self.top.set(top.max(0) as usize);
        self.move_lines(rows);
    }

    fn screen_line(&self, line: usize) {
        self.moved();
        self.go_column(line as i64, self.col.get_untracked() as i64);
    }

    /// `cmScrollUp`: the view a line up; the cursor moves only to stay on it.
    fn scroll_up(&self) {
        let top = self.top.get_untracked();
        if top > 0 {
            self.moved();
            self.top.set(top - 1);
            if self.line.get_untracked() >= top - 1 + self.rows() {
                self.line.update(|line| line - 1);
            }
        }
    }

    fn scroll_down(&self) {
        let top = self.top.get_untracked();
        if top + 1 < self.line_total() {
            self.moved();
            self.top.set(top + 1);
            if self.line.get_untracked() < top + 1 {
                self.line.set(top + 1);
            }
        }
    }

    /// DN's `WordLeft`: to the start of this word or the one before.
    fn word_left(&self, pos: Pos) -> Pos {
        let buffer = self.buffer.borrow();
        let lines = &buffer.document.lines;
        let mut line = pos.line;
        let mut index = pos.index.min(lines[line].len());
        loop {
            let text = &lines[line];
            if index > 0 {
                while index > 0 && is_break(text[index - 1]) {
                    index -= 1;
                }
                while index > 0 && !is_break(text[index - 1]) {
                    index -= 1;
                }
                if index < text.len() && !is_break(text[index]) {
                    return Pos::new(line, index);
                }
            }
            if line == 0 {
                return Pos::new(0, 0);
            }
            line -= 1;
            index = lines[line].len();
        }
    }

    /// DN's `WordRight`: to the start of the next word.
    fn word_right(&self, pos: Pos) -> Pos {
        let buffer = self.buffer.borrow();
        let lines = &buffer.document.lines;
        let (mut line, mut index) = (pos.line, pos.index);
        let mut text = &lines[line];
        let started_inside = index < text.len();
        while index < text.len() && !is_break(text[index]) {
            index += 1;
        }
        while index < text.len() && is_break(text[index]) {
            index += 1;
        }
        if index < text.len() || (started_inside && index == text.len()) {
            return Pos::new(line, index);
        }
        while line + 1 < lines.len() {
            line += 1;
            text = &lines[line];
            index = 0;
            if !text.is_empty() && !is_break(text[0]) {
                return Pos::new(line, 0);
            }
            while index < text.len() && is_break(text[index]) {
                index += 1;
            }
            if index < text.len() {
                return Pos::new(line, index);
            }
        }
        Pos::new(line, text.len())
    }

    // -- the block -----------------------------------------------------------

    /// The cursor as a place a block can end at: past a line's end, its end.
    fn mark_pos(&self) -> Pos {
        let (index, _) = self.index();
        Pos::new(self.line.get_untracked(), index.min(self.current().len()))
    }

    /// A Shift+movement from `before`: the block grows from wherever the
    /// cursor stood unless that was one of the block's ends, in which case
    /// the other end stays put -- Shift+Right then Shift+Left takes back what
    /// the first marked.
    fn extend_block(&self, before: Pos) {
        let here = self.mark_pos();
        let anchor = match self.block.get_untracked() {
            Some((first, last)) if before == first => last,
            Some((first, last)) if before == last => first,
            _ => before,
        };
        self.block
            .set((anchor != here).then(|| (anchor.min(here), anchor.max(here))));
    }

    fn mark_to(&self, anchor: Pos) {
        let here = self.mark_pos();
        self.block
            .set((anchor != here).then(|| (anchor.min(here), anchor.max(here))));
    }

    /// The cursor to the cell under `(x, y)`, held inside the text's rows.
    fn point(&self, x: i32, y: i32) {
        let y = y.clamp(0, (self.geometry.height.get_untracked() - 1).max(0));
        self.go_column(
            self.top.get_untracked() as i64 + i64::from(y),
            self.left.get_untracked() as i64 + i64::from(x.max(0)),
        );
    }

    /// A block marked by the mouse is the primary selection, as a drag
    /// elsewhere is.
    fn copy_primary(&self, tree: &Tree) {
        if self.block.get_untracked().is_some() {
            tree.copy_to_clipboard(&self.block_text(), true);
        }
    }

    /// A left press, move or release: place, drag and mark.
    fn left_button(&self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) -> bool {
        match event.action {
            MouseAction::Press => {
                tree.focus(id);
                self.moved();
                let before = self.mark_pos();
                self.point(event.x, event.y);
                let here = self.mark_pos();
                if event.shift {
                    // Shift+click: the block's far end stays, as
                    // Shift+movement keeps it.
                    self.extend_block(before);
                    let anchor = match self.block.get_untracked() {
                        None => here,
                        Some((first, last)) if here == last => first,
                        Some((_, last)) => last,
                    };
                    self.drag_from.set(Some(anchor));
                } else {
                    self.block.set(None);
                    self.drag_from.set(Some(here));
                }
                tree.capture_mouse(id);
            }
            MouseAction::Move => {
                let Some(anchor) = self.drag_from.get() else {
                    return false;
                };
                // Past the top or bottom row the text scrolls a line at a time.
                let top = self.top.get_untracked();
                if event.y < 0 && top > 0 {
                    self.top.set(top - 1);
                } else if event.y >= self.geometry.height.get_untracked()
                    && top + 1 < self.line_total()
                {
                    self.top.set(top + 1);
                }
                self.point(event.x, event.y);
                self.mark_to(anchor);
            }
            MouseAction::Release if self.drag_from.get().is_some() => {
                self.drag_from.set(None);
                self.copy_primary(tree);
            }
            _ => return false,
        }
        true
    }

    /// The word under the pointer, marked: the run between two
    /// [`BREAK_CHARS`].
    fn mark_word(&self, tree: &Tree, x: i32, y: i32) {
        self.drag_from.set(None);
        self.point(x, y);
        let at = self.mark_pos();
        let text = self.current();
        if at.index >= text.len() || is_break(text[at.index]) {
            return;
        }
        let (mut start, mut stop) = (at.index, at.index);
        while start > 0 && !is_break(text[start - 1]) {
            start -= 1;
        }
        while stop < text.len() && !is_break(text[stop]) {
            stop += 1;
        }
        self.block
            .set(Some((Pos::new(at.line, start), Pos::new(at.line, stop))));
        self.go(Pos::new(at.line, stop));
        self.copy_primary(tree);
    }

    /// What the block holds, its line breaks plain LF: what a copy hands out.
    pub fn block_text(&self) -> String {
        let Some((first, last)) = self.block.get_untracked() else {
            return String::new();
        };
        let text = self.buffer.borrow().document.text(first, last);
        string_of(&with_breaks(&text, Ending::LineFeed))
    }

    fn delete_block(&self) {
        let Some((first, last)) = self.block.get_untracked() else {
            return;
        };
        self.begin(None);
        self.delete_range(first, last);
        self.go(first);
        self.end();
    }

    /// `cmCut`, `cmCopy`, `cmPaste` and `cmClear`, which reach the
    /// clipboard through the tree; false for any other command.
    fn clipboard_command(&self, tree: &Tree, command: &dyn Any) -> bool {
        let copy = command.is::<ClipboardCopy>() || command.is::<ClipboardCut>();
        if copy && self.block.get_untracked().is_some() {
            tree.copy_to_clipboard(&self.block_text(), false);
        }
        if command.is::<ClipboardCut>() || command.is::<ClearBlock>() {
            self.delete_block();
        } else if command.is::<ClipboardPaste>() {
            // It arrives as a paste, which `on_paste` types.
            tree.request_clipboard(false);
        } else if !copy {
            return false;
        }
        true
    }

    /// The columns line `number` has in the block, end exclusive, or None.
    ///
    /// A line whose break is in the block gets one more, so an empty line
    /// inside it shows.
    fn block_columns(&self, lines: &[Text], number: usize) -> Option<(usize, usize)> {
        let (first, last) = self.block.get()?;
        if !(first.line..=last.line).contains(&number) {
            return None;
        }
        let (text, tab) = (&lines[number], self.tab_size);
        let start = if number == first.line {
            columns::column_of(text, first.index, tab)
        } else {
            0
        };
        let stop = if number == last.line {
            columns::column_of(text, last.index, tab)
        } else {
            columns::width(text, tab) + 1
        };
        (start < stop).then_some((start, stop))
    }

    // -- edits ---------------------------------------------------------------

    fn begin(&self, merge: Option<Merge>) {
        let cursor = (self.line.get_untracked(), self.col.get_untracked());
        self.buffer.borrow_mut().begin(cursor, merge);
    }

    /// [`FileEditor::begin`] an edit that, with *Persistent blocks* off,
    /// replaces the block.
    ///
    /// The block goes in the same undo group as what replaces it, and starts
    /// a group of its own rather than joining a run of typing before it.
    fn begin_replacing(&self, merge: Option<Merge>) {
        let block = self.block.get_untracked();
        let Some((first, last)) = block.filter(|_| !persistent_blocks()) else {
            self.begin(merge);
            return;
        };
        self.moved();
        self.begin(merge);
        self.delete_range(first, last);
        self.go(first);
    }

    /// Backspace and Del with *Persistent blocks* off: the block, if any,
    /// and nothing else.
    fn deleting_block(&self) -> bool {
        if persistent_blocks() || self.block.get_untracked().is_none() {
            return false;
        }
        self.delete_block();
        true
    }

    fn end(&self) {
        self.buffer.borrow_mut().end();
        self.bump();
        self.follow();
    }

    fn insert_at(&self, at: Pos, text: &[Code]) -> Pos {
        self.buffer.borrow_mut().insert(at, text)
    }

    fn delete_range(&self, start: Pos, end: Pos) {
        self.buffer.borrow_mut().delete(start, end);
    }

    /// The cursor as a place in the text, blanks written up to it first.
    ///
    /// Turbo Vision's cursor may stand past a line's end; typing there fills
    /// the gap with blanks, which is what DN's `WorkString` held anyway.
    fn pad(&self) -> Pos {
        let (mut index, past) = self.index();
        let line = self.line.get_untracked();
        if past > 0 {
            self.insert_at(Pos::new(line, index), &vec![Code::of(' '); past]);
            index += past;
        }
        Pos::new(line, index)
    }

    /// Characters typed at the cursor, inserted or over what is there.
    pub fn type_text(&self, typed: &[Code]) {
        self.begin_replacing(Some(Merge::Type));
        let at = self.pad();
        if self.overwrite.get_untracked() {
            let stop = self.current().len().min(at.index + typed.len());
            self.delete_range(at, Pos::new(at.line, stop));
        }
        let end = self.insert_at(at, typed);
        self.go(end);
        self.end();
    }

    /// A paste: line breaks become the file's own.
    pub fn insert_text(&self, pasted: &str) {
        let newline = self.buffer.borrow().document.newline;
        let inserted = with_breaks(&text(pasted), newline);
        self.begin_replacing(None);
        let at = self.pad();
        let end = self.insert_at(at, &inserted);
        self.go(end);
        self.end();
    }

    /// `MakeEnter`: split the line, and indent the new one as this one is.
    ///
    /// The indent only under the Editor setup's *Auto indent*.
    fn new_line(&self) {
        self.begin_replacing(None);
        let (index, _) = self.index();
        let text = self.current();
        let at = Pos::new(self.line.get_untracked(), index.min(text.len()));
        let blank = |code: &Code| code.is(' ') || code.is('\t');
        let mut indent: Text = text.iter().copied().take_while(blank).collect();
        let tail = &text[at.index..];
        let tail_blank = tail
            .iter()
            .all(|code| code.char().is_some_and(char::is_whitespace));
        let auto_indent = crate::settings::shared().editor.auto_indent.get_untracked();
        if at.index <= indent.len() || !auto_indent {
            indent.clear();
        }
        let mut inserted = self.buffer.borrow().document.newline.text();
        if !tail_blank {
            inserted.extend(&indent);
        }
        let end = self.insert_at(at, &inserted);
        self.go(end);
        if tail_blank && !indent.is_empty() {
            // Nothing follows: the new line stays empty and the cursor waits
            // at the indent, as DN's did, rather than leaving blanks behind.
            self.col.set(columns::width(&indent, self.tab_size));
            self.follow();
        }
        self.end();
    }

    /// `cmInsLine`: a break after the cursor, which stays where it was.
    fn insert_line(&self) {
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        self.begin(None);
        let (index, _) = self.index();
        let at = Pos::new(line, index.min(self.current().len()));
        let newline = self.buffer.borrow().document.newline.text();
        self.insert_at(at, &newline);
        self.end();
        self.go_column(line as i64, col as i64);
    }

    /// `MakeTab`: blanks to the next stop, or over them in overwrite.
    fn tab_key(&self) {
        let col = self.col.get_untracked();
        let stop = (col / self.tab_size + 1) * self.tab_size;
        let line = self.line.get_untracked() as i64;
        if self.overwrite.get_untracked() {
            self.moved();
            self.go_column(line, stop as i64);
            return;
        }
        self.begin_replacing(Some(Merge::Type));
        // Again: a block replaced has moved the cursor to where it began.
        let col = self.col.get_untracked();
        let stop = (col / self.tab_size + 1) * self.tab_size;
        let line = self.line.get_untracked() as i64;
        let at = self.pad();
        self.insert_at(at, &vec![Code::of(' '); stop - col]);
        self.go_column(line, stop as i64);
        self.end();
    }

    /// *Backspace unindents*: back to the indent of the line above that is
    /// shallower.
    ///
    /// Only with nothing but blanks before the cursor, and the cursor on a
    /// character's start rather than inside a tab.  The nearest line above
    /// with text and an indent narrower than the cursor's column says where
    /// to go, or column 0 if none does; the blanks between are deleted, and
    /// spaces make up the width where a tab would overshoot.  Past the end of
    /// an all-blank line it is the same; past the end of one with text it is
    /// not this.  The Borland IDEs' option: DN's source was not to hand.
    fn unindent(&self) -> bool {
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        let enabled = crate::settings::shared()
            .editor
            .backspace_unindents
            .get_untracked();
        if !enabled || col == 0 {
            return false;
        }
        let blank = |code: &Code| code.is(' ') || code.is('\t');
        let text = self.current();
        let (index, past) = self.index();
        let index = index.min(text.len());
        let before = &text[..index];
        if !before.iter().all(blank) || (past > 0 && !text.iter().all(blank)) {
            return false;
        }
        if past == 0 && columns::column_of(&text, index, self.tab_size) != col {
            return false;
        }
        let mut target = 0;
        for above in (0..line).rev() {
            let above = self.line_text(above);
            if !above.iter().all(blank) {
                let lead = above.iter().take_while(|code| blank(code)).count();
                let indent = columns::width(&above[..lead], self.tab_size);
                if indent < col {
                    target = indent;
                    break;
                }
            }
        }
        if columns::width(before, self.tab_size) <= target {
            // Only blanks past the end of the line: nothing to delete.
            self.moved();
            self.go_column(line as i64, target as i64);
            return true;
        }
        let mut keep = 0;
        while keep < index && columns::width(&before[..keep + 1], self.tab_size) <= target {
            keep += 1;
        }
        let pad = target - columns::width(&before[..keep], self.tab_size);
        self.begin(Some(Merge::Back));
        self.delete_range(Pos::new(line, keep), Pos::new(line, index));
        if pad > 0 {
            self.insert_at(Pos::new(line, keep), &vec![Code::of(' '); pad]);
        }
        self.go_column(line as i64, target as i64);
        self.end();
        true
    }

    /// `MakeBack`: the character before the cursor, or the line break.
    ///
    /// In the line's leading blanks, under the Editor setup's *Backspace
    /// unindents*, [`FileEditor::unindent`] instead; with *Persistent
    /// blocks* off and a block marked, the block alone.
    fn delete_back(&self) {
        if self.deleting_block() || self.unindent() {
            return;
        }
        let (index, past) = self.index();
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        if past > 0 {
            self.moved();
            self.go_column(line as i64, col as i64 - 1);
            return;
        }
        let text = self.current();
        let at_boundary = columns::column_of(&text, index, self.tab_size) == col;
        if at_boundary && index == 0 {
            if line == 0 {
                return;
            }
            self.begin(Some(Merge::Back));
            let previous = Pos::new(line - 1, self.line_text(line - 1).len());
            self.delete_range(previous, Pos::new(line, 0));
            self.go(previous);
            self.end();
            return;
        }
        let start = if at_boundary { index - 1 } else { index };
        self.begin(Some(Merge::Back));
        self.delete_range(Pos::new(line, start), Pos::new(line, start + 1));
        self.go(Pos::new(line, start));
        self.end();
    }

    /// `MakeDel`: the character under the cursor, or join the next line.
    ///
    /// With *Persistent blocks* off and a block marked, the block alone.
    fn delete_char(&self) {
        if self.deleting_block() {
            return;
        }
        let (index, past) = self.index();
        let line = self.line.get_untracked();
        if index < self.current().len() && past == 0 {
            self.begin(Some(Merge::Delete));
            self.delete_range(Pos::new(line, index), Pos::new(line, index + 1));
            self.end();
            return;
        }
        if line + 1 >= self.line_total() {
            return;
        }
        self.begin(Some(Merge::Delete));
        let at = self.pad();
        self.delete_range(at, Pos::new(line + 1, 0));
        self.end();
    }

    fn delete_word_left(&self) {
        let (mut index, past) = self.index();
        let line = self.line.get_untracked();
        if past > 0 {
            index = self.current().len();
        }
        let start = self.word_left(Pos::new(line, index));
        if start == Pos::new(line, index) {
            self.delete_back();
            return;
        }
        self.begin(None);
        self.delete_range(start, Pos::new(line, index));
        self.go(start);
        self.end();
    }

    /// `cmDelWordRight`: the word and the blanks after it, or the line break.
    fn delete_word_right(&self) {
        let (index, past) = self.index();
        let text = self.current();
        if past > 0 || index >= text.len() {
            self.delete_char();
            return;
        }
        let mut stop = index;
        if is_break(text[stop]) && !text[stop].is(' ') {
            stop += 1;
        } else {
            while stop < text.len() && !is_break(text[stop]) {
                stop += 1;
            }
            while stop < text.len() && text[stop].is(' ') {
                stop += 1;
            }
        }
        let line = self.line.get_untracked();
        self.begin(None);
        self.delete_range(Pos::new(line, index), Pos::new(line, stop));
        self.end();
    }

    /// `cmDeleteLine`: the whole line, and the cursor to its start.
    fn delete_line(&self) {
        self.begin(None);
        let last = self.line_total() - 1;
        let line = self.line.get_untracked();
        if line < last {
            self.delete_range(Pos::new(line, 0), Pos::new(line + 1, 0));
        } else if line > 0 {
            let previous = self.line_text(line - 1).len();
            let length = self.current().len();
            self.delete_range(Pos::new(line - 1, previous), Pos::new(line, length));
            self.line.set(line - 1);
        } else {
            let length = self.current().len();
            self.delete_range(Pos::new(0, 0), Pos::new(0, length));
        }
        self.go_column(self.line.get_untracked() as i64, 0);
        self.end();
    }

    fn delete_to_end(&self) {
        let (index, past) = self.index();
        let text = self.current();
        if past > 0 || index >= text.len() {
            return;
        }
        let line = self.line.get_untracked();
        self.begin(None);
        self.delete_range(Pos::new(line, index), Pos::new(line, text.len()));
        self.end();
    }

    fn undo(&self) {
        let before = self.buffer.borrow_mut().undo();
        if let Some((line, col)) = before {
            self.bump();
            self.go_column(line as i64, col as i64);
        }
    }

    /// Run `command` if it is one of the editor's; false if it is not.
    ///
    /// A movement with its `extend` (Shift) drags the block along: Python's
    /// `_marking`.  Without Shift, and with the Editor setup's *Persistent
    /// blocks* off, the block goes.
    fn command(&self, command: &dyn Any) -> bool {
        let before = self.mark_pos();
        let done = self.run(command);
        match movement_extend(command) {
            Some(true) => self.extend_block(before),
            Some(false) if !persistent_blocks() => self.block.set(None),
            _ => {}
        }
        done
    }

    fn run(&self, command: &dyn Any) -> bool {
        if command.is::<MoveLeft>() {
            self.move_left();
        } else if command.is::<MoveRight>() {
            self.move_right();
        } else if command.is::<MoveUp>() {
            self.move_lines(-1);
        } else if command.is::<MoveDown>() {
            self.move_lines(1);
        } else if command.is::<WordLeft>() {
            self.moved();
            self.go(self.word_left(self.pos()));
        } else if command.is::<WordRight>() {
            self.moved();
            self.go(self.word_right(self.pos()));
        } else if command.is::<LineStart>() {
            self.moved();
            self.go_column(self.line.get_untracked() as i64, 0);
        } else if command.is::<LineEnd>() {
            self.line_end();
        } else if command.is::<PageUp>() {
            self.page_up();
        } else if command.is::<PageDown>() {
            self.page_down();
        } else if command.is::<ScreenTop>() {
            self.screen_line(self.top.get_untracked());
        } else if command.is::<ScreenBottom>() {
            self.screen_line(self.top.get_untracked() + self.rows() - 1);
        } else if command.is::<TextStart>() {
            self.moved();
            self.go_column(0, 0);
        } else if command.is::<TextEnd>() {
            self.moved();
            let end = self.buffer.borrow().document.end();
            self.go(end);
        } else if command.is::<ScrollUp>() {
            self.scroll_up();
        } else if command.is::<ScrollDown>() {
            self.scroll_down();
        } else if command.is::<NewLine>() {
            self.new_line();
        } else if command.is::<InsertLine>() {
            self.insert_line();
        } else if command.is::<TabKey>() {
            self.tab_key();
        } else if command.is::<DeleteBack>() {
            self.delete_back();
        } else if command.is::<DeleteChar>() {
            self.delete_char();
        } else if command.is::<DeleteWordLeft>() {
            self.delete_word_left();
        } else if command.is::<DeleteWordRight>() {
            self.delete_word_right();
        } else if command.is::<DeleteLine>() {
            self.delete_line();
        } else if command.is::<DeleteToEnd>() {
            self.delete_to_end();
        } else if command.is::<SwitchInsert>() {
            self.overwrite.update(|overwrite| !overwrite);
        } else if command.is::<Undo>() {
            self.undo();
        } else {
            return false;
        }
        true
    }
}

/// `TInfoLine`'s text.
///
/// The code is the character's own number, which was a byte in DN and is a
/// code point here -- three digits until it needs more -- and a byte that was
/// not UTF-8 gives the byte.
fn info_line(
    document: &Document,
    modified: bool,
    line: usize,
    col: usize,
    tab_size: usize,
    vertical_blocks: bool,
    unicode: bool,
) -> String {
    let bar = if unicode { "═" } else { "=" };
    let mark = match (modified, unicode) {
        (true, true) => "☼",
        (true, false) => "*",
        (false, _) => bar,
    };
    let empty = Vec::new();
    let text = document.lines.get(line).unwrap_or(&empty);
    let (index, past) = columns::index_at(text, col, tab_size);
    let code = match text.get(index) {
        Some(&code) if past == 0 => code.escaped_byte().map_or(code.value(), u32::from),
        _ => 0,
    };
    let block = match (vertical_blocks, unicode) {
        (true, true) => "(↕)",
        (true, false) => "(|)",
        (false, true) => "(↔)",
        (false, false) => "(-)",
    };
    format!(
        "{mark}{bar}{bar}{}:{} [{code:03}] {block}",
        line + 1,
        col + 1
    )
}

impl Widget for FileEditor {
    /// `CFileEditor`'s ten colours, by what they paint.  Only *selected* is
    /// drawn yet; the rest are named so a sheet can carry them.
    fn parts(&self) -> &'static [&'static str] {
        &[
            "selected",
            "comment",
            "symbol",
            "string",
            "number",
            "current_line",
            "current_line_selected",
            "current_line_comment",
            "current_column",
        ]
    }

    /// `EDITOR COMMANDS`, the keys that need no second one.  A binding with
    /// Shift is the same movement dragging a block along.
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        vec![
            ("left", binding(MoveLeft::default())),
            ("ctrl+s", binding(MoveLeft::default())),
            ("shift+left", binding(MoveLeft::EXTEND)),
            ("right", binding(MoveRight::default())),
            ("ctrl+d", binding(MoveRight::default())),
            ("shift+right", binding(MoveRight::EXTEND)),
            ("up", binding(MoveUp::default())),
            ("ctrl+e", binding(MoveUp::default())),
            ("shift+up", binding(MoveUp::EXTEND)),
            ("down", binding(MoveDown::default())),
            ("ctrl+x", binding(MoveDown::default())),
            ("shift+down", binding(MoveDown::EXTEND)),
            ("ctrl+left", binding(WordLeft::default())),
            ("ctrl+a", binding(WordLeft::default())),
            ("ctrl+shift+left", binding(WordLeft::EXTEND)),
            ("ctrl+right", binding(WordRight::default())),
            ("ctrl+f", binding(WordRight::default())),
            ("ctrl+shift+right", binding(WordRight::EXTEND)),
            ("home", binding(LineStart::default())),
            ("shift+home", binding(LineStart::EXTEND)),
            ("end", binding(LineEnd::default())),
            ("shift+end", binding(LineEnd::EXTEND)),
            ("pageup", binding(PageUp::default())),
            ("ctrl+r", binding(PageUp::default())),
            ("shift+pageup", binding(PageUp::EXTEND)),
            ("pagedown", binding(PageDown::default())),
            ("ctrl+c", binding(PageDown::default())),
            ("shift+pagedown", binding(PageDown::EXTEND)),
            ("ctrl+home", binding(ScreenTop::default())),
            ("ctrl+shift+home", binding(ScreenTop::EXTEND)),
            ("ctrl+end", binding(ScreenBottom::default())),
            ("ctrl+shift+end", binding(ScreenBottom::EXTEND)),
            ("ctrl+pageup", binding(TextStart::default())),
            ("ctrl+shift+pageup", binding(TextStart::EXTEND)),
            ("ctrl+pagedown", binding(TextEnd::default())),
            ("ctrl+shift+pagedown", binding(TextEnd::EXTEND)),
            ("ctrl+w", binding(ScrollUp)),
            ("ctrl+z", binding(ScrollDown)),
            ("enter", binding(NewLine)),
            ("ctrl+enter", binding(NewLine)),
            ("ctrl+m", binding(NewLine)),
            ("ctrl+n", binding(InsertLine)),
            ("tab", binding(TabKey)),
            ("ctrl+i", binding(TabKey)),
            ("backspace", binding(DeleteBack)),
            ("ctrl+h", binding(DeleteBack)),
            ("delete", binding(DeleteChar)),
            ("ctrl+g", binding(DeleteChar)),
            ("ctrl+backspace", binding(DeleteWordLeft)),
            ("ctrl+t", binding(DeleteWordRight)),
            ("ctrl+y", binding(DeleteLine)),
            ("insert", binding(SwitchInsert)),
            ("ctrl+v", binding(SwitchInsert)),
            ("alt+backspace", binding(Undo)),
            // `cmCut`, `cmCopy`, `cmPaste` and `cmClear`: Turbo Vision's
            // keys, since Ctrl+C and Ctrl+V are WordStar's here.
            ("shift+delete", binding(ClipboardCut)),
            ("ctrl+insert", binding(ClipboardCopy)),
            ("shift+insert", binding(ClipboardPaste)),
            ("ctrl+delete", binding(ClearBlock)),
        ]
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<MoveLeft>(),
            EventType::of::<MoveRight>(),
            EventType::of::<MoveUp>(),
            EventType::of::<MoveDown>(),
            EventType::of::<WordLeft>(),
            EventType::of::<WordRight>(),
            EventType::of::<LineStart>(),
            EventType::of::<LineEnd>(),
            EventType::of::<PageUp>(),
            EventType::of::<PageDown>(),
            EventType::of::<ScreenTop>(),
            EventType::of::<ScreenBottom>(),
            EventType::of::<TextStart>(),
            EventType::of::<TextEnd>(),
            EventType::of::<ScrollUp>(),
            EventType::of::<ScrollDown>(),
            EventType::of::<NewLine>(),
            EventType::of::<InsertLine>(),
            EventType::of::<TabKey>(),
            EventType::of::<DeleteBack>(),
            EventType::of::<DeleteChar>(),
            EventType::of::<DeleteWordLeft>(),
            EventType::of::<DeleteWordRight>(),
            EventType::of::<DeleteLine>(),
            EventType::of::<DeleteToEnd>(),
            EventType::of::<SwitchInsert>(),
            EventType::of::<Undo>(),
            EventType::of::<ClipboardCut>(),
            EventType::of::<ClipboardCopy>(),
            EventType::of::<ClipboardPaste>(),
            EventType::of::<ClearBlock>(),
        ]
    }

    /// What typing reaches: the command line's Enter, Home, End and Tab step
    /// aside while this holds the keyboard.  See `Shell::enables`.
    fn edits_text(&self) -> bool {
        true
    }

    fn enables(&self, _id: WidgetId, _tree: &Tree, command: &dyn Command) -> bool {
        if (command as &dyn Any).is::<Undo>() {
            self.revision.get();
            return self.buffer.borrow().can_undo();
        }
        let command = command as &dyn Any;
        if command.is::<ClipboardCut>()
            || command.is::<ClipboardCopy>()
            || command.is::<ClearBlock>()
        {
            return self.block.get().is_some();
        }
        true
    }

    /// Re-follow the cursor when the size changes, as Python's `layout`
    /// does; registered here since the size is bound from the markup.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        let editor = self.clone();
        let geometry = self.geometry;
        tree.effect(id, move || {
            geometry.width.get();
            geometry.height.get();
            editor.follow();
        });
    }

    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        let command = event as &dyn Any;
        handled(self.clipboard_command(tree, command) || self.command(command))
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        match event.char {
            Some(char) if event.is_printable() => {
                self.type_text(&[Code::of(char)]);
                handled(true)
            }
            _ => handled(false),
        }
    }

    fn on_paste<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a PasteEvent,
    ) -> Handled<'a> {
        if !event.text.is_empty() {
            self.insert_text(&event.text);
        }
        handled(true)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if event.is_wheel() {
            let step = match event.button {
                MouseButton::WheelUp => -WHEEL_ROWS,
                MouseButton::WheelDown => WHEEL_ROWS,
                _ => return handled(false),
            };
            let last = (self.line_total() as i64 - 1).max(0);
            let top = (self.top.get_untracked() as i64 + step).clamp(0, last);
            self.top.set(top as usize);
            return handled(true);
        }
        match event.button {
            MouseButton::Middle if event.action == MouseAction::Press => {
                // The primary selection, as the console and the input lines
                // paste it.
                tree.request_clipboard(true);
                handled(true)
            }
            MouseButton::Left => handled(self.left_button(id, tree, event)),
            _ => handled(false),
        }
    }

    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        if event.button != MouseButton::Left {
            return handled(false);
        }
        self.mark_word(tree, event.x, event.y);
        handled(true)
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        let x = self.col.get() as i64 - self.left.get() as i64;
        let y = self.line.get() as i64 - self.top.get() as i64;
        let (width, height) = (self.geometry.width.get(), self.geometry.height.get());
        ((0..i64::from(width)).contains(&x) && (0..i64::from(height)).contains(&y))
            .then_some((x as i32, y as i32))
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.revision.get();
        let style = frame.style;
        let selected = self.geometry.part_style("selected", &[], &[]);
        surface.fill(0, 0, frame.width, frame.height, ' ', style);
        let buffer = self.buffer.borrow();
        let lines = &buffer.document.lines;
        let (left, width) = (self.left.get(), frame.width.max(0) as usize);
        let top = self.top.get();
        for y in 0..frame.height.max(0) as usize {
            let Some(line) = lines.get(top + y) else {
                break;
            };
            let span = self.block_columns(lines, top + y);
            if let Some((start, stop)) = span {
                let (start, stop) = (start.max(left), stop.min(left + width));
                if start < stop {
                    let (x, length) = ((start - left) as i32, (stop - start) as i32);
                    surface.fill(x, y as i32, length, 1, ' ', selected);
                }
            }
            let row = columns::cells(line, self.tab_size, Some(left + width));
            for x in 0..width {
                let column = x + left;
                let Some(&(char, _)) = row.get(column) else {
                    break;
                };
                let style = match span {
                    Some((start, stop)) if (start..stop).contains(&column) => selected,
                    _ => style,
                };
                let (x, y) = (x as i32, y as i32);
                let Some(char) = char else {
                    // The second half of a wide character whose first half
                    // is scrolled off: a blank.
                    if x == 0 {
                        surface.set_cell(x, y, ' ', style);
                    }
                    continue;
                };
                // A wide character the right edge would cut: a blank.
                let cut = x as usize == width - 1
                    && row.get(column + 1).is_some_and(|(next, _)| next.is_none());
                surface.set_cell(x, y, if cut { ' ' } else { char }, style);
            }
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["FileEditor"]
    }
}
