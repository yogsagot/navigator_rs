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

use crate::editor::search::{self, SearchData, is_break};

use navkit::commands::{Binding, Command, binding};
use navkit::events::{
    CustomEvent, EventType, KeyEvent, MouseAction, MouseButton, MouseClickEvent, PasteEvent,
};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::reactive::{Computed, Reactive, untracked};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::editor::buffer::{EditBuffer, Listener, Merge, SavePoint};
use crate::editor::columns;
use crate::editor::document::{
    Code, DEFAULT_NEWLINE, Document, ENCODE_STEP, EditKind, Ending, Pos, Text, encode_lines,
    newline_named, shifted, string_of, text, with_breaks,
};
use crate::editor::linedraw;
use crate::editor::lock::{self, LockKey};
use crate::editor::paragraph::{self, Format};
use crate::editor::save::write_file;
use crate::fileattr::{DATE_FORMAT, TIME_FORMAT};
use crate::widgets::editor::commands::{
    AsciiTable, BlockEnd, BlockRead, BlockStart, BlockWrite, BracketPair, CalcBlock,
    CapitalizeBlock, Clear, ClipboardCopy, ClipboardCut, ClipboardPaste, CopyBlock, DeleteBack,
    DeleteChar, DeleteLine, DeleteToEnd, DeleteWordLeft, DeleteWordRight, DuplicateLine, FCenter,
    FJustify, FLeft, FRight, GotoLineNumber, GotoMarker, HideBlock, IndentBlock, InsertDate,
    InsertLine, InsertTime, LineEnd, LineStart, LowcaseBlock, MarkLine, MarkWord, MoveBlock,
    MoveBlockEnd, MoveBlockStart, MoveDown, MoveLeft, MoveRight, MoveUp, NewLine, PageDown, PageUp,
    PlaceMarker, PrintBlock, Replace, ReverseSearch, ScreenBottom, ScreenTop, ScrollDown, ScrollUp,
    SortBlock, StartSearch, SwitchBack, SwitchBlock, SwitchBrackets, SwitchDrawMode, SwitchIndent,
    SwitchInsert, SwitchSave, SwitchWrap, TabKey, TextEnd, TextStart, Undo, UnindentBlock,
    UpcaseBlock, WordLeft, WordRight, movement_extend,
};
use crate::widgets::editor::commands::{
    CapString, CapWord, LowString, LowWord, SwitchFill, SwitchHiColumn, SwitchHiLine, UpString,
    UpWord,
};
use navml::datetime;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::static_text::{StaticText, StaticTextMarkup};

/// How many lines one wheel notch moves the view.
pub const WHEEL_ROWS: i64 = 3;

/// The Editor setup's *Persistent blocks*: the block stays when the cursor
/// moves, and typing goes beside it rather than replacing it.
fn persistent_blocks() -> bool {
    crate::settings::shared()
        .editor
        .persistent_blocks
        .get_untracked()
}

/// DN's `EdOpt and (ebfPbl + ebfObl) = ebfObl`: *Overwrite blocks* on and
/// *Persistent blocks* off, the one pair under which an edit takes the block.
fn overwrites_blocks() -> bool {
    let editor = &crate::settings::shared().editor;
    editor.overwrite_blocks.get_untracked() && !persistent_blocks()
}

/// The Editor setup's *Line divisor*: what a text with no break yet types
/// for Enter, and what ^K W joins a block's lines with.
fn line_divisor() -> Ending {
    let divisor = crate::settings::shared()
        .editor
        .line_divisor
        .get_untracked();
    newline_named(&divisor).unwrap_or(DEFAULT_NEWLINE)
}

/// A marked block: its start, then its end.
pub type Block = Option<(Pos, Pos)>;

/// A column block's two opposite corners as screen cells `(line, col)`, the
/// one marking started from first.
pub type Corners = Option<((usize, usize), (usize, usize))>;

/// An end of a block of either kind: a place in the text for a stream
/// block, a screen cell for a column one.  Marking speaks of ends either
/// way, so Shift+movement, Shift+click and a drag are one code for both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum End {
    Place(Pos),
    Cell(usize, usize),
}

thread_local! {
    /// The text of the last column block copied, with the padded pieces it
    /// was copied from: a paste of exactly that text goes in as a rectangle.
    /// Shared by every editor, as the clipboard is, holding only the newest
    /// copy; the thread's, as the application runs on one.
    static COLUMN_CLIP: RefCell<Option<(String, Vec<Text>)>> = const { RefCell::new(None) };
}

/// What keeps the blocks on the text a buffer edits: Python's
/// `_follow_edit`.
///
/// A column block keeps its columns and moves only by whole lines, when an
/// edit adds or takes out line breaks above it.
fn follower(block: Reactive<Block>, column_block: Reactive<Corners>) -> Listener {
    Box::new(move |kind: EditKind, start: Pos, end: Pos| {
        if let Some((first, last)) = block.get_untracked() {
            let first = shifted(first, kind, start, end, false);
            let last = shifted(last, kind, start, end, true);
            block.set((first < last).then_some((first, last)));
        }
        if let Some((one, other)) = column_block.get_untracked()
            && end.line != start.line
        {
            // A break typed at a line's very start pushes it down, block and
            // all.
            let moved = |(line, col): (usize, usize)| {
                (
                    shifted(Pos::new(line, 0), kind, start, end, false).line,
                    col,
                )
            };
            column_block.set(Some((moved(one), moved(other))));
        }
    })
}

/// ^K B or ^K K pressed with no block marked: the end it set, and whether
/// it was the start, waiting for the other.  Any edit drops it.
type HalfMark = Rc<Cell<Option<(End, bool)>>>;

/// `buffer`, its blocks followed and any half-made mark dropped by an edit:
/// Python's `_use`.
fn followed(
    mut buffer: EditBuffer,
    block: Reactive<Block>,
    column_block: Reactive<Corners>,
    half_mark: HalfMark,
) -> EditBuffer {
    buffer.listeners.push(follower(block, column_block));
    buffer
        .listeners
        .push(Box::new(move |_, _, _| half_mark.set(None)));
    buffer
}

/// `prefix` then each key, and then each letter with Ctrl held too, as
/// WordStar took them: Python's `_wordstar`.  Every spelling is made by
/// `concat!`, since a key table's keys are `'static`; the Ctrl one is kept
/// for a letter only.
macro_rules! wordstar {
    ($prefix:literal { $($key:literal => $command:expr),* $(,)? }) => {{
        let mut table: Vec<(&'static str, Binding)> = Vec::new();
        $(
            table.push((concat!($prefix, " ", $key), binding($command)));
            if $key.len() == 1 && $key.chars().all(|letter| letter.is_ascii_alphabetic()) {
                table.push((concat!($prefix, " ctrl+", $key), binding($command)));
            }
        )*
        table
    }};
}

/// `text` with every run of real characters passed through `change`; an
/// undecodable byte stays as it was.
fn recased(original: &[Code], change: &dyn Fn(&str) -> String) -> Text {
    let mut out = Text::new();
    let mut run = String::new();
    for &code in original {
        match code.char() {
            Some(char) => run.push(char),
            _ => {
                out.extend(text(&change(&run)));
                run.clear();
                out.push(code);
            }
        }
    }
    out.extend(text(&change(&run)));
    out
}

/// What a drawing key does with the pen: `DrawLine`'s three ways.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pen {
    Draw,
    Erase,
    Move,
}

/// Which `FormatBlock` a paragraph command asks for, if `command` is one:
/// Python's `FORMATS`.
fn paragraph_format(command: &dyn Any) -> Option<Format> {
    if command.is::<FJustify>() {
        Some(Format::Justify)
    } else if command.is::<FRight>() {
        Some(Format::Right)
    } else if command.is::<FLeft>() {
        Some(Format::Left)
    } else if command.is::<FCenter>() {
        Some(Format::Center)
    } else {
        None
    }
}

/// Each word capitalised, the rest of it lowered: a word is a run of letters
/// and digits, not the underscore (Python's `[^\W_]+`, read as
/// [`char::is_alphanumeric`]).
fn capitalized(text: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(&chars.as_str().to_lowercase());
        }
        word.clear();
    };
    for char in text.chars() {
        if char.is_alphanumeric() {
            word.push(char);
        } else {
            flush(&mut word, &mut out);
            out.push(char);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// The default context's precision of Python's `decimal`, to which every
/// sum is rounded, half to even.
const SUM_DIGITS: usize = 28;

/// The largest exponent Python's default context allows, either way.  A
/// number past it counts as nothing here, where Python raises.
const SUM_EXPONENT: i64 = 999_999;

/// A decimal number exactly: `coefficient` (most significant digit first,
/// none for nought) times ten to `exponent`.  Python's `Decimal`, which no
/// allowed crate has.
#[derive(Clone, Debug, Default)]
struct Exact {
    negative: bool,
    coefficient: Vec<u8>,
    exponent: i64,
}

impl Exact {
    /// What Pascal's `Val` reads as a real -- a sign, digits with a point,
    /// an exponent (Python's `_NUMBER`, ASCII digits only) -- or None.
    fn parse(text: &str) -> Option<Exact> {
        let bytes = text.as_bytes();
        let mut at = 0;
        let negative = matches!(bytes.first(), Some(b'-'));
        if matches!(bytes.first(), Some(b'+' | b'-')) {
            at = 1;
        }
        let digits = |at: &mut usize| {
            let start = *at;
            while bytes.get(*at).is_some_and(u8::is_ascii_digit) {
                *at += 1;
            }
            &bytes[start..*at]
        };
        let whole = digits(&mut at);
        let mut fraction: &[u8] = &[];
        if bytes.get(at) == Some(&b'.') {
            at += 1;
            fraction = digits(&mut at);
        }
        if whole.is_empty() && fraction.is_empty() {
            return None;
        }
        let mut exponent: i64 = 0;
        if matches!(bytes.get(at), Some(b'e' | b'E')) {
            at += 1;
            let sign = match bytes.get(at) {
                Some(b'-') => {
                    at += 1;
                    -1
                }
                Some(b'+') => {
                    at += 1;
                    1
                }
                _ => 1,
            };
            let power = digits(&mut at);
            if power.is_empty() {
                return None;
            }
            let power = std::str::from_utf8(power).ok()?.trim_start_matches('0');
            exponent = if power.len() > 12 {
                return None;
            } else {
                sign * power.parse::<i64>().unwrap_or(0)
            };
        }
        if at != bytes.len() {
            return None;
        }
        let mut coefficient: Vec<u8> = whole.iter().chain(fraction).map(|b| b - b'0').collect();
        let leading = coefficient.iter().take_while(|&&digit| digit == 0).count();
        coefficient.drain(..leading);
        let exponent = exponent - fraction.len() as i64;
        let adjusted = exponent + coefficient.len() as i64 - 1;
        if !coefficient.is_empty() && !(-SUM_EXPONENT..=SUM_EXPONENT).contains(&adjusted) {
            return None;
        }
        Some(Exact {
            negative: negative && !coefficient.is_empty(),
            coefficient,
            exponent,
        })
    }

    /// The coefficient as digits at `exponent`, which is no greater than
    /// the number's own.
    fn digits_at(&self, exponent: i64) -> Vec<u8> {
        let mut digits = self.coefficient.clone();
        digits.resize(digits.len() + (self.exponent - exponent) as usize, 0);
        digits
    }

    /// `self + other`, exact, then rounded to [`SUM_DIGITS`] as Python's
    /// context rounds a sum.
    fn add(&self, other: &Exact) -> Exact {
        let exponent = self.exponent.min(other.exponent);
        let (a, b) = (self.digits_at(exponent), other.digits_at(exponent));
        let (coefficient, negative) = if self.negative == other.negative {
            (add_digits(&a, &b), self.negative)
        } else {
            match compare_digits(&a, &b) {
                std::cmp::Ordering::Less => (subtract_digits(&b, &a), other.negative),
                _ => (subtract_digits(&a, &b), self.negative),
            }
        };
        let mut sum = Exact {
            negative,
            coefficient,
            exponent,
        };
        sum.round();
        sum
    }

    /// Leading noughts away, then at most [`SUM_DIGITS`] digits, half to
    /// even.
    fn round(&mut self) {
        let leading = self
            .coefficient
            .iter()
            .take_while(|&&digit| digit == 0)
            .count();
        self.coefficient.drain(..leading);
        if self.coefficient.is_empty() {
            self.negative = false;
            return;
        }
        if self.coefficient.len() <= SUM_DIGITS {
            return;
        }
        let dropped = self.coefficient.split_off(SUM_DIGITS);
        self.exponent += dropped.len() as i64;
        let first = dropped[0];
        let rest = dropped[1..].iter().any(|&digit| digit != 0);
        let odd = self.coefficient[SUM_DIGITS - 1] % 2 == 1;
        if first > 5 || (first == 5 && (rest || odd)) {
            self.coefficient = add_digits(&self.coefficient, &[1]);
            if self.coefficient.len() > SUM_DIGITS {
                self.coefficient.pop();
                self.exponent += 1;
            }
        }
    }

    /// `format(total, "f")`: no exponent, the point where the digits say.
    fn fixed(&self) -> String {
        let mut digits: String = if self.coefficient.is_empty() {
            "0".to_string()
        } else {
            self.coefficient
                .iter()
                .map(|digit| char::from(b'0' + digit))
                .collect()
        };
        if self.exponent >= 0 {
            if !self.coefficient.is_empty() {
                digits.extend(std::iter::repeat_n('0', self.exponent as usize));
            }
        } else {
            let places = (-self.exponent) as usize;
            if digits.len() > places {
                digits.insert(digits.len() - places, '.');
            } else {
                digits = format!("0.{}{digits}", "0".repeat(places - digits.len()));
            }
        }
        if self.negative {
            format!("-{digits}")
        } else {
            digits
        }
    }
}

fn compare_digits(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    let strip = |digits: &[u8]| digits.iter().skip_while(|&&digit| digit == 0).count();
    let (a_len, b_len) = (strip(a), strip(b));
    a_len
        .cmp(&b_len)
        .then_with(|| a[a.len() - a_len..].cmp(&b[b.len() - b_len..]))
}

fn add_digits(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let (mut i, mut j, mut carry) = (a.len(), b.len(), 0);
    while i > 0 || j > 0 || carry > 0 {
        let mut digit = carry;
        if i > 0 {
            i -= 1;
            digit += a[i];
        }
        if j > 0 {
            j -= 1;
            digit += b[j];
        }
        out.push(digit % 10);
        carry = digit / 10;
    }
    out.reverse();
    out
}

/// `a - b`, `a` being the greater.
fn subtract_digits(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len());
    let (mut j, mut borrow) = (b.len(), 0i8);
    for i in (0..a.len()).rev() {
        let mut digit = a[i] as i8 - borrow;
        if j > 0 {
            j -= 1;
            digit -= b[j] as i8;
        }
        borrow = i8::from(digit < 0);
        out.push((digit + 10 * borrow) as u8);
    }
    out.reverse();
    out
}

/// `CalcBlock`'s sum of `pieces`, each with its blanks removed
/// (`DelSpaces`).
///
/// A piece that is not a number counts as nothing, as `Val`'s failure left
/// 0.  Written as `Str(R:0:20)` was, its trailing zeros and point cut -- but
/// added exactly, as Python's `Decimal` adds, where DN's 6-byte `Real` would
/// print 0.1 + 0.2 with its binary error.
pub fn block_sum(pieces: &[String]) -> String {
    let mut total = Exact::default();
    for piece in pieces {
        if let Some(number) = Exact::parse(&piece.replace(' ', "")) {
            total = total.add(&number);
        }
    }
    let mut written = total.fixed();
    if written.contains('.') {
        written = written
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string();
    }
    if written.is_empty() || written == "-0" {
        "0".to_string()
    } else {
        written
    }
}

/// Markers 1 to 9: `(line, col)` where set.
pub type Markers = [Option<(usize, usize)>; MARKERS];

/// A match shown, with the cursor's line and column and the text's revision
/// it was shown at.
type Found = ((Pos, Pos), (usize, usize, u64));

/// How many markers there are: ^K1 to ^K9.
pub const MARKERS: usize = 9;

/// The inside of an editor window: a text, its cursor, and the keys that
/// edit it.
#[derive(Clone)]
pub struct FileEditor {
    geometry: Geometry,
    /// The text and its undo; [`FileEditor::revision`] says when it changed.
    buffer: Rc<RefCell<EditBuffer>>,
    /// Where a Tab stops, and how far a tab character reaches.
    pub tab_size: usize,
    /// `LeftSide`, `RightSide` and `InSide`: this editor's margins and
    /// paragraph indent, seeded from the Editor setup and changed by *Format
    /// Margins* for this editor alone, as `SetFormat` did.
    pub margins: Rc<Cell<(i64, i64, i64)>>,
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
    /// Column blocks rather than stream ones: DN's `VertBlock`, switched by
    /// Editor > Options > *Vertical blocks*.
    pub vertical_blocks: Reactive<bool>,
    /// `AutoWrap`: a line typed past the right margin wraps; `AutoJustify`:
    /// the line it leaves is widened to the margin.  Seeded from the Editor
    /// setup, switched for this editor alone from Editor > Options.
    pub autowrap: Reactive<bool>,
    pub justify_on_wrap: Reactive<bool>,
    /// `AutoBrackets`: an opening bracket typed with its partner after it.
    pub auto_brackets: Reactive<bool>,
    /// `OptimalFill`: runs of blanks written to the file as tabs where they
    /// end on a tab stop ([`columns::optimal_fill`]); the text here keeps
    /// its blanks.  Seeded from the Editor setup, switched by Editor >
    /// Options.
    pub optimal_fill: Reactive<bool>,
    /// `HiliteLine`: the cursor's line in *Current line*; `HiliteColumn`: its
    /// column, on every row, in *Current column*.  Seeded from the Editor
    /// setup, switched by Editor > Options.
    pub highlight_line: Reactive<bool>,
    pub highlight_column: Reactive<bool>,
    /// `AutoIndent`: Enter indents the new line; `BackIndent`: Backspace on a
    /// line's first character goes back to an indent above.  Seeded from the
    /// Editor setup, switched for this editor alone from Editor > Options.
    pub auto_indent: Reactive<bool>,
    pub back_indent: Reactive<bool>,
    /// `DrawMode`: 0 off, 1 single lines, 2 double.  While on, the arrows
    /// draw (with Shift), erase (with Ctrl) or only move
    /// ([`FileEditor::draw_key`]).
    pub draw_mode: Reactive<u8>,
    /// `LastDir`: where the pen came into the cell it is on, or None.
    pen: Rc<Cell<Option<usize>>>,
    /// The marked stream block, its start before its end, or None: from one
    /// place in the text to another.  It stays when the cursor moves, as
    /// DN's *Persistent blocks* kept it, and follows the edits made around it
    /// ([`EditBuffer::listeners`]).
    pub block: Reactive<Block>,
    /// The marked column block, or None.  Columns, not indices, because a
    /// rectangle runs past short lines' ends and across tabs;
    /// [`FileEditor::rectangle`] is what it covers.  Only one of the two
    /// blocks is ever marked, the one [`FileEditor::vertical_blocks`] says.
    pub column_block: Reactive<Corners>,
    /// `not BlockVisible`: the block marked but hidden by ^K H / Alt+H.  It
    /// is neither painted nor acted on, follows the edits all the same, and
    /// shows again at a second ^K H or as soon as anything marks.
    pub block_hidden: Reactive<bool>,
    /// The block's fixed end while the left button drags, else None.
    drag_from: Rc<Cell<Option<End>>>,
    /// A block end ^K B or ^K K set with no block marked, waiting for the
    /// other.
    half_mark: HalfMark,
    /// DN's `MarkPos`: markers 1 to 9, each a `(line, col)` or None.  Fixed
    /// places, as DN's were -- an edit above one does not move it.
    markers: Rc<Cell<Markers>>,
    /// `Locker`: what [`lock::take`] gave while this editor holds its file
    /// (*Lock edited files*), else None.
    lock: Rc<Cell<Option<LockKey>>>,
    /// The match the last search showed, and the cursor and text it was shown
    /// for: `SearchActive`'s highlight lasts only while both stand.
    found: Rc<Cell<Option<Found>>>,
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
        let column_block = Reactive::new(None).named("FileEditor.column_block");
        let half_mark = HalfMark::default();
        let buffer = Rc::new(RefCell::new(followed(
            EditBuffer::default(),
            block,
            column_block,
            half_mark.clone(),
        )));
        let revision = Reactive::new(0).named("FileEditor.revision");
        let line = Reactive::new(0).named("FileEditor.line");
        let col = Reactive::new(0).named("FileEditor.col");
        let overwrite = Reactive::new(false).named("FileEditor.overwrite");
        // Seeded from Options > Configuration > Editor/Viewer, as DN's
        // editor took `EditorDefaults` when it opened.
        let settings = crate::settings::shared();
        let vertical_blocks = Reactive::new(settings.editor.vertical_blocks.get_untracked())
            .named("FileEditor.vertical_blocks");
        let draw_mode = Reactive::new(0).named("FileEditor.draw_mode");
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
                    block_mark(vertical_blocks.get(), draw_mode.get(), unicode),
                    unicode,
                ) + &pending_chord(&geometry.tree_chord())
            })
            .named("FileEditor.info_text")
        };
        let margins = Rc::new(Cell::new((
            i64::from(settings.editor.left_margin.get_untracked()),
            i64::from(settings.editor.right_margin.get_untracked()),
            i64::from(settings.editor.paragraph.get_untracked()),
        )));
        let autowrap =
            Reactive::new(settings.editor.autowrap.get_untracked()).named("FileEditor.autowrap");
        let justify_on_wrap = Reactive::new(settings.editor.justify_on_wrap.get_untracked())
            .named("FileEditor.justify_on_wrap");
        FileEditor {
            geometry,
            buffer,
            tab_size,
            margins,
            autowrap,
            justify_on_wrap,
            auto_brackets: Reactive::new(settings.editor.auto_brackets.get_untracked())
                .named("FileEditor.auto_brackets"),
            optimal_fill: Reactive::new(settings.editor.optimal_fill.get_untracked())
                .named("FileEditor.optimal_fill"),
            highlight_line: Reactive::new(settings.editor.highlight_line.get_untracked())
                .named("FileEditor.highlight_line"),
            highlight_column: Reactive::new(settings.editor.highlight_column.get_untracked())
                .named("FileEditor.highlight_column"),
            auto_indent: Reactive::new(settings.editor.auto_indent.get_untracked())
                .named("FileEditor.auto_indent"),
            back_indent: Reactive::new(settings.editor.backspace_unindents.get_untracked())
                .named("FileEditor.back_indent"),
            draw_mode,
            pen: Rc::default(),
            path: Reactive::new(None).named("FileEditor.path"),
            revision,
            line,
            col,
            top: Reactive::new(0).named("FileEditor.top"),
            left: Reactive::new(0).named("FileEditor.left"),
            overwrite,
            vertical_blocks,
            block,
            column_block,
            block_hidden: Reactive::new(false).named("FileEditor.block_hidden"),
            drag_from: Rc::default(),
            half_mark,
            markers: Rc::default(),
            lock: Rc::default(),
            found: Rc::default(),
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
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn open(&self, path: &Path, new: bool) -> io::Result<()> {
        let document = match Document::load(path) {
            Ok(document) => document,
            Err(error) if new && error.kind() == io::ErrorKind::NotFound => Document::default(),
            Err(error) => return Err(error),
        };
        self.use_document(path, document);
        Ok(())
    }

    /// Edit `document`, already read from `path`, from its start: what
    /// [`FileEditor::open`] does once the file is read -- for a caller that
    /// read it on a thread (`widgets::editor::loading`).
    pub fn use_document(&self, path: &Path, mut document: Document) {
        if document
            .endings
            .iter()
            .all(|&ending| ending == Ending::Nothing)
        {
            document.newline = line_divisor();
        }
        *self.buffer.borrow_mut() = followed(
            EditBuffer::new(document),
            self.block,
            self.column_block,
            self.half_mark.clone(),
        );
        self.unmark();
        self.markers.set([None; MARKERS]);
        self.path.set(Some(path.to_path_buf()));
        for cell in [self.line, self.col, self.top, self.left] {
            cell.set(0);
        }
        self.bump();
        self.lock_file();
    }

    /// `LockFile`: hold [`FileEditor::path`] against other programs, if the
    /// Editor setup's *Lock edited files* says so -- read now, as DN read
    /// `EditorDefaults` each time.  Whatever was held before is let go.
    pub fn lock_file(&self) {
        self.unlock_file();
        let wanted = crate::settings::shared().editor.lock_file.get_untracked();
        if wanted && let Some(path) = self.path.get_untracked() {
            self.lock.set(lock::take(&path));
        }
    }

    /// `UnLockFile`: let other programs at the file again.
    pub fn unlock_file(&self) {
        lock::release(self.lock.take());
    }

    // -- ^Q[: the bracket pair ----------------------------------------------

    /// What opens, and what closes it: `SearchFwd`'s three pairs.
    pub const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

    /// Where the bracket under the cursor is answered, or None.
    ///
    /// DN's `SearchFwd` and `SearchBwd`: an opening bracket looks forward and
    /// a closing one back, line after line, counting only brackets of its
    /// own kind -- strings and comments are not told apart, as they were not.
    pub fn bracket_pair(&self) -> Option<Pos> {
        let (index, past) = self.index();
        let text = self.current();
        if past > 0 || index >= text.len() {
            return None;
        }
        let char = text[index].char()?;
        let (opener, closer, step) =
            if let Some(&(opener, closer)) = Self::BRACKETS.iter().find(|pair| pair.0 == char) {
                (opener, closer, 1i64)
            } else {
                let &(opener, closer) = Self::BRACKETS.iter().find(|pair| pair.1 == char)?;
                (opener, closer, -1)
            };
        let (opener, closer) = (Code::of(opener), Code::of(closer));
        let buffer = self.buffer.borrow();
        let lines = &buffer.document.lines;
        let count = lines.len() as i64;
        let mut depth = 0i64;
        let (mut line, mut at) = (self.line.get_untracked() as i64, index as i64);
        while (0..count).contains(&line) {
            let row = &lines[line as usize];
            while (0..row.len() as i64).contains(&at) {
                let code = row[at as usize];
                if code == opener {
                    depth += step;
                } else if code == closer {
                    depth -= step;
                }
                if depth == 0 {
                    return Some(Pos::new(line as usize, at as usize));
                }
                at += step;
            }
            line += step;
            if (0..count).contains(&line) {
                at = if step > 0 {
                    0
                } else {
                    lines[line as usize].len() as i64 - 1
                };
            }
        }
        None
    }

    // -- F4: line drawing ----------------------------------------------------

    /// The keys `DrawLine` answered, and the direction each goes.
    const DRAW_KEYS: [(&'static str, usize); 8] = [
        ("up", linedraw::UP),
        ("right", linedraw::RIGHT),
        ("down", linedraw::DOWN),
        ("left", linedraw::LEFT),
        ("e", linedraw::UP),
        ("d", linedraw::RIGHT),
        ("x", linedraw::DOWN),
        ("s", linedraw::LEFT),
    ];

    /// A drawing key, drawn, erased or moved by: Shift draws, Ctrl erases,
    /// neither only moves.  A letter needs Ctrl; Alt is never one.
    fn draw_key(&self, event: &KeyEvent) -> bool {
        let key = event.key.as_str();
        let Some(&(_, direction)) = Self::DRAW_KEYS.iter().find(|(name, _)| *name == key) else {
            return false;
        };
        if event.alt || (key.chars().count() == 1 && !event.ctrl) {
            return false;
        }
        let how = if event.shift {
            Pen::Draw
        } else if event.ctrl {
            Pen::Erase
        } else {
            Pen::Move
        };
        self.draw_line(direction, how);
        true
    }

    /// The character in a cell, a blank past a line's end or outside the
    /// text (an undecodable byte is no line).
    fn cell(&self, line: i64, col: i64) -> char {
        if line < 0 || line as usize >= self.line_total() || col < 0 {
            return ' ';
        }
        let text = self.line_text(line as usize);
        let (index, past) = columns::index_at(&text, col as usize, self.tab_size);
        if past > 0 || index >= text.len() {
            return ' ';
        }
        text[index].char().unwrap_or(' ')
    }

    /// `char` into a cell, the line padded out to it with blanks if short.
    fn put(&self, line: usize, col: usize, char: char) {
        let text = self.line_text(line);
        let (index, past) = columns::index_at(&text, col, self.tab_size);
        if past > 0 || index >= text.len() {
            let mut padded = vec![Code::of(' '); past];
            padded.push(Code::of(char));
            self.insert_at(Pos::new(line, text.len()), &padded);
        } else if text[index] != Code::of(char) {
            self.delete_range(Pos::new(line, index), Pos::new(line, index + 1));
            self.insert_at(Pos::new(line, index), &[Code::of(char)]);
        }
    }

    /// `DrawLine`: draw, erase or only move one cell `direction` (0 up, 1
    /// right, 2 down, 3 left).
    ///
    /// Drawing or erasing is skipped going straight back the way the pen
    /// came; either way the cursor then moves, a line added below the last,
    /// and the pen remembers the side it came in by.  Each stroke is one undo
    /// step.
    fn draw_line(&self, direction: usize, how: Pen) {
        let (line, col) = (
            self.line.get_untracked() as i64,
            self.col.get_untracked() as i64,
        );
        let double = self.draw_mode.get_untracked() == 2;
        if how != Pen::Move && self.pen.get() != Some(direction) {
            let (up, down) = (self.cell(line - 1, col), self.cell(line + 1, col));
            let (left, right) = (self.cell(line, col - 1), self.cell(line, col + 1));
            self.moved();
            self.begin(None);
            let (row, column) = (line as usize, col as usize);
            if how == Pen::Draw {
                let char =
                    linedraw::drawn([up, right, down, left], double, direction, self.pen.get());
                self.put(row, column, char);
            } else {
                let total = self.line_total() as i64;
                for (y, x, char, arm) in [
                    (line - 1, col, up, 4),
                    (line + 1, col, down, 1),
                    (line, col - 1, left, 2),
                ] {
                    if (0..total).contains(&y)
                        && x >= 0
                        && let Some(new) = linedraw::without_arm(char, arm)
                    {
                        self.put(y as usize, x as usize, new);
                    }
                }
                self.put(row, column, ' ');
                if columns::width(&self.line_text(row), self.tab_size) > column + 1
                    && let Some(new) = linedraw::without_arm(right, 8)
                {
                    self.put(row, column + 1, new);
                }
            }
            self.end();
        }
        self.moved();
        match direction {
            linedraw::UP => self.go_column(line - 1, col),
            linedraw::DOWN => {
                if line as usize == self.line_total() - 1 {
                    self.begin(None);
                    let (end, newline) = {
                        let buffer = self.buffer.borrow();
                        (buffer.document.end(), buffer.document.newline)
                    };
                    self.insert_at(end, &newline.text());
                    self.end();
                }
                self.go_column(line + 1, col);
            }
            linedraw::RIGHT => self.go_column(line, col + 1),
            _ => self.go_column(line, (col - 1).max(0)),
        }
        if how != Pen::Move {
            self.pen.set(Some((direction + 2) % 4));
        }
    }

    // -- ^K1-9 and ^Q1-9 -----------------------------------------------------

    /// `cmPlaceMarker`: the cursor's place kept as marker `marker` (1 to 9;
    /// any other is ignored).
    pub fn place_marker(&self, marker: usize) {
        let mut markers = self.markers.get();
        if let Some(slot) = marker.checked_sub(1).and_then(|at| markers.get_mut(at)) {
            *slot = Some((self.line.get_untracked(), self.col.get_untracked()));
            self.markers.set(markers);
        }
    }

    /// `cmGotoMarker`: the cursor to a marker that is set, in the middle of
    /// the window (`Pos := Delta - Size div 2`, then `CenterScreen`).  A
    /// marker past a text that has since got shorter lands on its last line.
    pub fn goto_marker(&self, marker: usize) {
        let place = marker
            .checked_sub(1)
            .and_then(|at| self.markers.get().get(at).copied().flatten());
        let Some((line, col)) = place else {
            return;
        };
        self.moved();
        self.go_column(line as i64, col as i64);
        let (rows, cols) = (self.rows(), self.columns_shown());
        let last = self.line_total().saturating_sub(1);
        let line = self.line.get_untracked();
        self.top.set(line.saturating_sub(rows / 2).min(last));
        self.left
            .set(self.col.get_untracked().saturating_sub(cols / 2));
    }

    /// The markers as the edit history keeps them: `line:col` nine times,
    /// comma-separated, empty where unset.
    pub fn markers_text(&self) -> String {
        self.markers
            .get()
            .iter()
            .map(|marker| match marker {
                Some((line, col)) => format!("{line}:{col}"),
                None => String::new(),
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    /// [`FileEditor::markers_text`]'s form read back; anything unreadable is
    /// unset.
    pub fn restore_markers(&self, text: &str) {
        let mut markers = [None; MARKERS];
        for (slot, part) in markers.iter_mut().zip(text.split(',')) {
            let (line, col) = part.split_once(':').unwrap_or((part, ""));
            let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            if digits(line)
                && digits(col)
                && let (Ok(line), Ok(col)) = (line.parse(), col.parse())
            {
                *slot = Some((line, col));
            }
        }
        self.markers.set(markers);
    }

    /// Write the text to [`FileEditor::path`], here and now.  The window
    /// writes on a thread instead (`EditWindow`'s `write`), through
    /// [`FileEditor::snapshot`] and [`FileEditor::saved`].  Kept, as
    /// Python's is, for a caller with nothing to wait for.
    #[allow(dead_code)]
    pub fn save(&self) -> io::Result<()> {
        let Some(path) = self.path.get_untracked() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no file name"));
        };
        let (lines, endings, _) = self.snapshot();
        let data: Vec<u8> = encode_lines(&lines, &endings, None, ENCODE_STEP)
            .flatten()
            .collect();
        write_file(&path, &data)?;
        self.buffer.borrow_mut().mark_saved();
        self.bump();
        self.lock_file();
        Ok(())
    }

    /// The text as it is now, for a thread to write: lines, endings, and the
    /// point [`FileEditor::saved`] is to be given once it is written.
    /// Copies, which nothing typed next changes.
    pub fn snapshot(&self) -> (Vec<Text>, Vec<Ending>, SavePoint) {
        let mut buffer = self.buffer.borrow_mut();
        let point = buffer.save_point();
        let document = &buffer.document;
        let lines = self.filled(&document.lines);
        (lines, document.endings.clone(), point)
    }

    /// `lines` as they are written: through `CompressString` with *Optimal
    /// fill* on, a copy as they stand without.
    pub fn filled(&self, lines: &[Text]) -> Vec<Text> {
        if !self.optimal_fill.get_untracked() {
            return lines.to_vec();
        }
        lines
            .iter()
            .map(|line| columns::optimal_fill(line, self.tab_size))
            .collect()
    }

    /// The text as [`FileEditor::snapshot`] took it is on disk now.
    pub fn saved(&self, point: SavePoint) {
        self.buffer.borrow_mut().mark_saved_at(point);
        self.bump();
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

    /// The cursor as an end of the kind of block in force.
    fn here(&self) -> End {
        if self.vertical_blocks.get_untracked() {
            End::Cell(self.line.get_untracked(), self.col.get_untracked())
        } else {
            End::Place(self.mark_pos())
        }
    }

    /// The ends of the block of the kind in force, if one is marked.
    fn block_ends(&self) -> Option<(End, End)> {
        if self.vertical_blocks.get_untracked() {
            let ((a, x), (b, y)) = self.column_block.get_untracked()?;
            Some((End::Cell(a, x), End::Cell(b, y)))
        } else {
            let (first, last) = self.block.get_untracked()?;
            Some((End::Place(first), End::Place(last)))
        }
    }

    /// Whether a block is marked, shown or hidden; tracked.
    pub fn marked(&self) -> bool {
        self.block.get().is_some() || self.column_block.get().is_some()
    }

    /// DN's `BlockVisible and ValidBlock`: a block marked and shown, to act
    /// on; tracked, for `enables`.
    pub fn has_block(&self) -> bool {
        self.marked() && !self.block_hidden.get()
    }

    fn unmark(&self) {
        self.block.set(None);
        self.column_block.set(None);
        self.block_hidden.set(false);
        self.half_mark.set(None);
    }

    /// Mark from `anchor` to `here`; nothing, if the two enclose nothing.
    fn set_block(&self, anchor: End, here: End) {
        self.block_hidden.set(false);
        match (anchor, here) {
            (End::Cell(a, x), End::Cell(b, y)) => {
                self.column_block.set((x != y).then_some(((a, x), (b, y))));
            }
            (End::Place(anchor), End::Place(here)) => {
                self.block
                    .set((anchor != here).then(|| (anchor.min(here), anchor.max(here))));
            }
            // The kind switched between the two: start afresh.
            _ => self.unmark(),
        }
    }

    /// A Shift+movement from `before`: the block grows from wherever the
    /// cursor stood unless that was one of the block's ends, in which case
    /// the other end stays put -- Shift+Right then Shift+Left takes back what
    /// the first marked.
    fn extend_block(&self, before: End) {
        let anchor = match self.block_ends() {
            Some((first, last)) if before == first => last,
            Some((first, last)) if before == last => first,
            _ => before,
        };
        self.set_block(anchor, self.here());
    }

    /// The column block as `(top, left, bottom, right)`: lines inclusive,
    /// columns end-exclusive.
    pub fn rectangle(&self) -> Option<(usize, usize, usize, usize)> {
        let ((a, x), (b, y)) = self.column_block.get()?;
        Some((a.min(b), x.min(y), a.max(b), x.max(y)))
    }

    /// Each line's part of the column block, padded out to its width.
    fn column_pieces(&self) -> Vec<Text> {
        let Some((top, left, bottom, right)) = self.rectangle() else {
            return Vec::new();
        };
        let buffer = self.buffer.borrow();
        let lines = &buffer.document.lines;
        let tab = self.tab_size;
        let empty = Text::new();
        (top..=bottom)
            .map(|number| {
                let text = lines.get(number).unwrap_or(&empty);
                let (i, j) = columns::span(text, left, right, tab);
                let shown = columns::column_of(text, j, tab) - columns::column_of(text, i, tab);
                let mut piece = text[i..j].to_vec();
                piece.extend(vec![Code::of(' '); (right - left).saturating_sub(shown)]);
                piece
            })
            .collect()
    }

    fn mark_to(&self, anchor: End) {
        self.set_block(anchor, self.here());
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
        self.copy_block(tree, true);
    }

    /// A left press, move or release: place, drag and mark.
    fn left_button(&self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) -> bool {
        match event.action {
            MouseAction::Press => {
                tree.focus(id);
                self.moved();
                let before = self.here();
                self.point(event.x, event.y);
                let here = self.here();
                if event.shift {
                    // Shift+click: the block's far end stays, as
                    // Shift+movement keeps it.
                    self.extend_block(before);
                    let anchor = match self.block_ends() {
                        None => here,
                        Some((first, last)) if here == last => first,
                        Some((_, last)) => last,
                    };
                    self.drag_from.set(Some(anchor));
                } else {
                    self.unmark();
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

    /// Mark the word at the cursor, the run between two [`BREAK_CHARS`](crate::editor::search::BREAK_CHARS);
    /// false on none.
    fn mark_word(&self) -> bool {
        let at = self.mark_pos();
        let text = self.current();
        if at.index >= text.len() || is_break(text[at.index]) {
            return false;
        }
        let (mut start, mut stop) = (at.index, at.index);
        while start > 0 && !is_break(text[start - 1]) {
            start -= 1;
        }
        while stop < text.len() && !is_break(text[stop]) {
            stop += 1;
        }
        if self.vertical_blocks.get_untracked() {
            let tab = self.tab_size;
            let (from, to) = (
                columns::column_of(&text, start, tab),
                columns::column_of(&text, stop, tab),
            );
            self.column_block
                .set(Some(((at.line, from), (at.line, to))));
        } else {
            self.block
                .set(Some((Pos::new(at.line, start), Pos::new(at.line, stop))));
        }
        self.go(Pos::new(at.line, stop));
        true
    }

    /// What the block holds, its line breaks plain LF: what a copy hands out.
    ///
    /// A column block's lines lose the blanks that only padded them out.
    pub fn block_text(&self) -> String {
        if self.column_block.get_untracked().is_some() {
            let lines: Vec<String> = untracked(|| self.column_pieces())
                .iter()
                .map(|piece| string_of(piece).trim_end_matches(' ').to_string())
                .collect();
            return lines.join("\n");
        }
        let Some((first, last)) = self.block.get_untracked() else {
            return String::new();
        };
        let text = self.buffer.borrow().document.text(first, last);
        string_of(&with_breaks(&text, Ending::LineFeed))
    }

    /// Delete the block inside an open group; the cursor to where it began.
    fn take_block(&self) {
        if let Some((top, left, bottom, right)) = untracked(|| self.rectangle()) {
            let last = bottom.min(self.line_total() - 1);
            for number in top..=last {
                let (i, j) = columns::span(&self.line_text(number), left, right, self.tab_size);
                self.delete_range(Pos::new(number, i), Pos::new(number, j));
            }
            self.column_block.set(None);
            self.go_column(top as i64, left as i64);
            return;
        }
        if let Some((first, last)) = self.block.get_untracked() {
            self.delete_range(first, last);
            self.go(first);
        }
    }

    fn delete_block(&self) {
        if !untracked(|| self.has_block()) {
            return;
        }
        self.begin(None);
        self.take_block();
        self.end();
    }

    /// Hand the block to the clipboard; a column block is remembered as one,
    /// so pasting it back puts it in as a rectangle, as DN's clipboard knew a
    /// vertical block from a stream one.
    fn copy_block(&self, tree: &Tree, primary: bool) {
        if !untracked(|| self.has_block()) {
            return;
        }
        let text = self.block_text();
        if self.column_block.get_untracked().is_some() {
            let pieces = untracked(|| self.column_pieces());
            COLUMN_CLIP.with(|clip| *clip.borrow_mut() = Some((text.clone(), pieces)));
        }
        tree.copy_to_clipboard(&text, primary);
    }

    // -- the ^K and ^Q commands ------------------------------------------

    /// The block's start and end in the kind in force: places, or corner
    /// cells.
    fn ordered_ends(&self) -> Option<(End, End)> {
        if self.vertical_blocks.get_untracked() {
            let (top, left, bottom, right) = untracked(|| self.rectangle())?;
            Some((End::Cell(top, left), End::Cell(bottom, right)))
        } else {
            let (start, end) = self.block.get_untracked()?;
            Some((End::Place(start), End::Place(end)))
        }
    }

    fn set_ordered(&self, start: End, end: End) {
        self.block_hidden.set(false);
        match (start, end) {
            (End::Cell(a, x), End::Cell(b, y)) => {
                let fits = a <= b && x < y;
                self.column_block.set(fits.then_some(((a, x), (b, y))));
            }
            (End::Place(start), End::Place(end)) => {
                self.block.set((start < end).then_some((start, end)));
            }
            _ => self.unmark(),
        }
    }

    /// ^K B (`first`) or ^K K: one end of the block at the cursor.
    ///
    /// With a block marked, that end moves.  With none, the end waits for
    /// the other one, and the two make the block once both are set.
    fn mark_end(&self, first: bool) {
        let here = self.here();
        let Some((start, end)) = self.ordered_ends() else {
            match self.half_mark.get() {
                Some((other, was_first)) if was_first != first => {
                    self.half_mark.set(None);
                    if first {
                        self.set_ordered(here, other);
                    } else {
                        self.set_ordered(other, here);
                    }
                }
                _ => self.half_mark.set(Some((here, first))),
            }
            return;
        };
        if first {
            self.set_ordered(here, end);
        } else {
            self.set_ordered(start, here);
        }
    }

    /// ^K L: the cursor's line, its break included; as a column block, its
    /// width.
    fn mark_line(&self) {
        self.unmark();
        let (line, text) = (self.line.get_untracked(), self.current());
        if self.vertical_blocks.get_untracked() {
            let width = columns::width(&text, self.tab_size);
            if width > 0 {
                self.column_block.set(Some(((line, 0), (line, width))));
            }
        } else if line + 1 < self.line_total() {
            self.block
                .set(Some((Pos::new(line, 0), Pos::new(line + 1, 0))));
        } else if !text.is_empty() {
            self.block
                .set(Some((Pos::new(line, 0), Pos::new(line, text.len()))));
        }
    }

    /// ^Q B and ^Q K: the cursor to the block's start, or its end.
    fn go_block_end(&self, last: bool) {
        self.moved();
        let Some((start, end)) = self.ordered_ends() else {
            return;
        };
        match if last { end } else { start } {
            End::Cell(line, col) => self.go_column(line as i64, col as i64),
            End::Place(pos) => self.go(pos),
        }
    }

    /// ^K C: the block's text again at the cursor, and the copy marked.
    fn duplicate_block(&self) {
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        self.moved();
        self.begin(None);
        if let Some((_, left, _, right)) = untracked(|| self.rectangle()) {
            let pieces = untracked(|| self.column_pieces());
            self.put_rectangle(&pieces, line, col);
            self.column_block.set(Some((
                (line, col),
                (line + pieces.len() - 1, col + right - left),
            )));
            self.go_column(line as i64, col as i64);
        } else if let Some((start, end)) = self.block.get_untracked() {
            let text = self.buffer.borrow().document.text(start, end);
            let at = self.pad();
            let end = self.insert_at(at, &text);
            self.block.set(Some((at, end)));
            self.go(at);
        }
        self.end();
    }

    /// ^K V: the block taken out and put in at the cursor, still marked.
    ///
    /// Nothing happens with the cursor inside the block, where it would be
    /// put into itself.
    fn move_block(&self) {
        let (line, mut col) = (self.line.get_untracked(), self.col.get_untracked());
        if let Some((top, left, bottom, right)) = untracked(|| self.rectangle()) {
            if (top..=bottom).contains(&line) && (left..right).contains(&col) {
                return;
            }
            let pieces = untracked(|| self.column_pieces());
            self.moved();
            self.begin(None);
            self.take_block();
            if (top..=bottom).contains(&line) && col >= right {
                col -= right - left;
            }
            self.put_rectangle(&pieces, line, col);
            self.column_block.set(Some((
                (line, col),
                (line + pieces.len() - 1, col + right - left),
            )));
            self.go_column(line as i64, col as i64);
            self.end();
            return;
        }
        let Some((start, end)) = self.block.get_untracked() else {
            return;
        };
        let here = self.mark_pos();
        if start < here && here < end {
            return;
        }
        self.moved();
        self.begin(None);
        let at = self.pad();
        // Padding the cursor's line may have moved the block.
        let Some((start, end)) = self.block.get_untracked() else {
            self.end();
            return;
        };
        let text = self.buffer.borrow_mut().delete(start, end);
        let at = shifted(at, EditKind::Delete, start, end, false);
        let stop = self.insert_at(at, &text);
        self.block.set(Some((at, stop)));
        self.go(at);
        self.end();
    }

    /// The lines the block touches; a stream block ending at a line's start
    /// does not touch that line.
    fn block_line_range(&self) -> std::ops::Range<usize> {
        if let Some((top, _, bottom, _)) = untracked(|| self.rectangle()) {
            return top..bottom.min(self.line_total() - 1) + 1;
        }
        let Some((start, end)) = self.block.get_untracked() else {
            return 0..0;
        };
        let last = if end.index == 0 && end.line > start.line {
            end.line - 1
        } else {
            end.line
        };
        start.line..last + 1
    }

    /// The column a block's lines are indented and unindented at: its left
    /// one for a column block, else the margin.
    fn block_left(&self) -> usize {
        untracked(|| self.rectangle()).map_or(0, |(_, left, _, _)| left)
    }

    /// ^K I: a blank before each line of the block -- at its left column, for
    /// a column block.
    fn indent_block(&self) {
        let left = self.block_left();
        let block = self.block.get_untracked();
        self.moved();
        self.begin(None);
        for number in self.block_line_range() {
            let text = self.line_text(number);
            let (index, past) = columns::index_at(&text, left, self.tab_size);
            if past == 0 && index < text.len() {
                self.insert_at(Pos::new(number, index), &[Code::of(' ')]);
            }
        }
        if let Some((first, _)) = block
            && first.index == 0
            && let Some((_, last)) = self.block.get_untracked()
        {
            // The blank went before the block's first character, and into it.
            self.block.set(Some((Pos::new(first.line, 0), last)));
        }
        self.end();
    }

    /// ^K U: one blank out of each line of the block where one stands
    /// there; a leading tab gives way to one column fewer of spaces.
    fn unindent_block(&self) {
        let left = self.block_left();
        let tab = self.tab_size;
        self.moved();
        self.begin(None);
        for number in self.block_line_range() {
            let text = self.line_text(number);
            let (index, past) = columns::index_at(&text, left, tab);
            if past > 0 || index >= text.len() || !(text[index].is(' ') || text[index].is('\t')) {
                continue;
            }
            let width = columns::advance(text[index], columns::column_of(&text, index, tab), tab);
            self.delete_range(Pos::new(number, index), Pos::new(number, index + 1));
            if width > 1 {
                self.insert_at(Pos::new(number, index), &vec![Code::of(' '); width - 1]);
            }
        }
        self.end();
    }

    /// The block's text through `change`, the block kept where it is.
    fn recase(&self, change: &dyn Fn(&str) -> String) {
        self.moved();
        self.begin(None);
        if let Some((_, left, _, right)) = untracked(|| self.rectangle()) {
            let corners = self.column_block.get_untracked();
            for number in self.block_line_range() {
                let text = self.line_text(number);
                let (i, j) = columns::span(&text, left, right, self.tab_size);
                let new = recased(&text[i..j], change);
                if new[..] != text[i..j] {
                    self.delete_range(Pos::new(number, i), Pos::new(number, j));
                    self.insert_at(Pos::new(number, i), &new);
                }
            }
            self.column_block.set(corners);
        } else if let Some((start, end)) = self.block.get_untracked() {
            let old = self.buffer.borrow().document.text(start, end);
            let new = recased(&old, change);
            if new != old {
                self.delete_range(start, end);
                let end = self.insert_at(start, &new);
                self.block.set(Some((start, end)));
            }
        }
        self.end();
    }

    /// ^Q D and ^Q T: the date or time, in DN's `Date (D-M-Y)` and `Time
    /// (H:M:S)` forms -- the attributes dialog's -- inserted at the cursor,
    /// never typed over what is there even in overwrite, and the block left
    /// alone, as `InsertDateTime` left it.  The clock is navml's
    /// [`datetime::today`] and [`datetime::now`], which a test pins.
    fn insert_now(&self, stamp: &str) {
        self.moved();
        self.begin(None);
        let at = self.pad();
        let end = self.insert_at(at, &text(stamp));
        self.go(end);
        self.end();
    }

    // -- ^K R and ^K W: the window asks for the file; these are the text ----

    /// The block as ^K W writes it: DN's `BlockWrite`.
    ///
    /// Lines joined by the Editor setup's *Line divisor*, the file's own
    /// breaks notwithstanding, and none after the last.  A column block --
    /// or a stream block on one line, which is the same thing -- gives each
    /// line's columns as they stand, cut short where a line is, never padded.
    /// Text, not a string, so an undecodable byte is written back as it was
    /// read.
    pub fn block_file_text(&self) -> Text {
        let divisor = line_divisor().text();
        let mut out = Text::new();
        for (number, line) in self.filled(&self.block_lines()).into_iter().enumerate() {
            if number > 0 {
                out.extend(&divisor);
            }
            out.extend(line);
        }
        out
    }

    /// The block line by line, DN's `GetSelection`: a stream block's lines
    /// from its start to its end, a column block's columns of each line,
    /// unpadded.
    pub fn block_lines(&self) -> Vec<Text> {
        if let Some((top, left, bottom, right)) = untracked(|| self.rectangle()) {
            let buffer = self.buffer.borrow();
            let lines = &buffer.document.lines;
            let empty = Text::new();
            return (top..=bottom)
                .map(|number| {
                    let text = lines.get(number).unwrap_or(&empty);
                    let (i, j) = columns::span(text, left, right, self.tab_size);
                    text[i..j].to_vec()
                })
                .collect();
        }
        let Some((first, last)) = self.block.get_untracked() else {
            return Vec::new();
        };
        let text = self.buffer.borrow().document.text(first, last);
        let break_ = Code::of('\n');
        with_breaks(&text, Ending::LineFeed)
            .split(|&code| code == break_)
            .map(<[Code]>::to_vec)
            .collect()
    }

    /// Every line of the text as it stands, saved or not: DN's `FileLines`.
    pub fn text_lines(&self) -> Vec<Text> {
        self.buffer.borrow().document.lines.clone()
    }

    /// ^K R's text at the cursor: DN's `BlockRead`, which turned column
    /// blocks off (`VertBlock := Off`) and marked what it put in
    /// (`InsertBlock`).
    ///
    /// In the file's own line breaks; the cursor stays at the start.
    pub fn read_block(&self, read: &[Code]) {
        let inserted = with_breaks(read, self.buffer.borrow().document.newline);
        self.moved();
        self.begin(None);
        self.column_block.set(None);
        self.vertical_blocks.set(false);
        self.block_hidden.set(false);
        let at = self.pad();
        let end = self.insert_at(at, &inserted);
        self.block.set((at < end).then_some((at, end)));
        self.go(at);
        self.end();
    }

    /// The ^K and ^Q commands that need no tree; false for any other.
    fn block_command(&self, command: &dyn Any) -> bool {
        if command.is::<BlockStart>() {
            self.mark_end(true);
        } else if command.is::<BlockEnd>() {
            self.mark_end(false);
        } else if command.is::<HideBlock>() {
            // `BlockVisible := not BlockVisible`.
            self.block_hidden.update(|hidden| !hidden);
        } else if command.is::<MarkWord>() {
            self.unmark();
            self.mark_word();
        } else if command.is::<MarkLine>() {
            self.mark_line();
        } else if command.is::<MoveBlockStart>() {
            self.go_block_end(false);
        } else if command.is::<MoveBlockEnd>() {
            self.go_block_end(true);
        } else if command.is::<CopyBlock>() {
            self.duplicate_block();
        } else if command.is::<MoveBlock>() {
            self.move_block();
        } else if command.is::<IndentBlock>() {
            self.indent_block();
        } else if command.is::<UnindentBlock>() {
            self.unindent_block();
        } else if command.is::<UpcaseBlock>() {
            self.recase(&|text| text.to_uppercase());
        } else if command.is::<LowcaseBlock>() {
            self.recase(&|text| text.to_lowercase());
        } else if command.is::<CapitalizeBlock>() {
            self.recase(&capitalized);
        } else if let Some(format) = paragraph_format(command) {
            self.format_block(format);
        } else if command.is::<BracketPair>() {
            if let Some(found) = self.bracket_pair() {
                self.moved();
                self.go(found);
            }
        } else if let Some(&PlaceMarker(marker)) = command.downcast_ref() {
            self.place_marker(marker);
        } else if command.is::<InsertDate>() {
            self.insert_now(&datetime::format_date(DATE_FORMAT, datetime::today()));
        } else if command.is::<InsertTime>() {
            self.insert_now(&datetime::format_time(TIME_FORMAT, datetime::now()));
        } else {
            return false;
        }
        true
    }

    /// Switch between column and stream blocks; what is marked is unmarked.
    /// `cmSwitchBlock`: `VertBlock := not VertBlock`.
    ///
    /// DN's block was two points whichever kind it was, so the one marked
    /// stays and is read the other way: a stream block becomes the rectangle
    /// between its ends, a rectangle the stream from its top-left to its
    /// bottom-right.  One that would enclose nothing goes.  Hidden stays
    /// hidden.
    fn switch_vertical_blocks(&self) {
        let tab = self.tab_size;
        if let Some((start, end)) = self.block.get_untracked() {
            let first = (start.line, self.column(start));
            let last = (end.line, self.column(end));
            self.block.set(None);
            self.column_block
                .set((first.1 != last.1).then_some((first, last)));
        } else if let Some((top, left, bottom, right)) = untracked(|| self.rectangle()) {
            let bottom = bottom.min(self.line_total().saturating_sub(1));
            let place = |line: usize, col: usize| {
                let text = self.line_text(line);
                Pos::new(line, columns::index_at(&text, col, tab).0.min(text.len()))
            };
            let (start, end) = (place(top.min(bottom), left), place(bottom, right));
            self.column_block.set(None);
            self.block.set((start < end).then_some((start, end)));
        }
        if !untracked(|| self.marked()) {
            self.block_hidden.set(false);
        }
        self.vertical_blocks.update(|vertical| !vertical);
    }

    // -- ^K S and Alt+Ins: the column block's lines sorted, its numbers summed

    /// `dlED_VertNeed`, word for word.
    pub const VERTICAL_NEEDED: &'static str = "Vertical blocks need for this operation";

    /// `ErrMsg(dlED_VertNeed)`: Sort and Calculate refuse a stream block.
    fn vertical_needed(tree: &mut Tree) {
        let Some(waker) = tree.waker() else {
            return;
        };
        let _ = tree.spawn(async move {
            let _ = Dialog::execute(&waker, |tree| {
                let id = Dialog::insert(tree, Frame::default());
                let dialog = tree.get::<Dialog>(id).expect("a Dialog");
                dialog.modal().title.set("Error".to_string());
                dialog.prompt.set(FileEditor::VERTICAL_NEEDED.to_string());
                dialog.buttons.set("ok".to_string());
                id
            })
            .await;
        });
    }

    /// `SortBlock` (`EDITOR.PAS`): the lines the column block spans,
    /// ordered by what stands in its columns.
    ///
    /// The keys compare as code points, case and all, as Pascal's `<`
    /// compared them.  Each line keeps the ending of the place it lands in.
    /// Two departures: a stable sort, where DN's quicksort could swap lines
    /// whose keys are equal, and an undo, where DN threw its undo record
    /// away.
    /// `FormatBlock`: the stream block's whole lines as one paragraph, laid
    /// out between this editor's margins ([`crate::editor::paragraph`]).
    ///
    /// The lines go in one undo step, joined by the text's own line break;
    /// the block then covers the new lines, from the start of the first to
    /// the start of the line after them, and the cursor is at its start.
    pub fn format_block(&self, format: Format) {
        if self.block_hidden.get_untracked() {
            return;
        }
        let Some((start, end)) = self.block.get_untracked() else {
            return;
        };
        let last = if end.index == 0 && end.line > start.line {
            end.line - 1
        } else {
            end.line
        };
        let (left, right, indent) = self.margins.get();
        let (new, last_length, newline) = {
            let buffer = self.buffer.borrow();
            let document = &buffer.document;
            let lines = &document.lines[start.line..=last];
            (
                paragraph::format_lines(lines, format, left, right, indent),
                document.lines[last].len(),
                document.newline.text(),
            )
        };
        let mut joined = Text::new();
        for (number, line) in new.iter().enumerate() {
            if number > 0 {
                joined.extend(&newline);
            }
            joined.extend(line);
        }
        let first = Pos::new(start.line, 0);
        self.moved();
        self.begin(None);
        self.delete_range(first, Pos::new(last, last_length));
        self.insert_at(first, &joined);
        self.end();
        let (count, text_end) = {
            let buffer = self.buffer.borrow();
            (buffer.document.len(), buffer.document.end())
        };
        let after = start.line + new.len();
        let stop = if after < count {
            Pos::new(after, 0)
        } else {
            text_end
        };
        self.block.set((stop > first).then_some((first, stop)));
        self.go(first);
    }

    fn sort_block(&self) {
        let Some((top, left, bottom, right)) = untracked(|| self.rectangle()) else {
            return;
        };
        let (old, endings) = {
            let buffer = self.buffer.borrow();
            let document = &buffer.document;
            let bottom = bottom.min(document.lines.len().saturating_sub(1));
            if bottom <= top {
                return;
            }
            (
                document.lines[top..=bottom].to_vec(),
                document.endings[top..bottom].to_vec(),
            )
        };
        let bottom = top + old.len() - 1;
        let tab = self.tab_size;
        let key = |text: &Text| {
            let (i, j) = columns::span(text, left, right, tab);
            text[i..j].to_vec()
        };
        let mut new = old.clone();
        new.sort_by_key(key);
        if new == old {
            return;
        }
        let mut text = Text::new();
        for (line, ending) in new.iter().zip(&endings) {
            text.extend(line);
            text.extend(ending.text());
        }
        text.extend(new.last().expect("two lines at least"));
        let corners = self.column_block.get_untracked();
        self.moved();
        self.begin(None);
        self.delete_range(Pos::new(top, 0), Pos::new(bottom, old[old.len() - 1].len()));
        self.insert_at(Pos::new(top, 0), &text);
        self.column_block.set(corners);
        self.end();
    }

    /// `CalcBlock` (`EDITOR.PAS`): the numbers in the column block's
    /// columns, added up and put on the clipboard (`cmPutInClipboard`), the
    /// text untouched -- the sum is pasted where it is wanted.
    fn calc_block(&self, tree: &Tree) {
        let Some((top, left, bottom, right)) = untracked(|| self.rectangle()) else {
            return;
        };
        let pieces: Vec<String> = {
            let buffer = self.buffer.borrow();
            let lines = &buffer.document.lines;
            (top..=bottom.min(lines.len().saturating_sub(1)))
                .map(|number| {
                    let line = &lines[number];
                    let (i, j) = columns::span(line, left, right, self.tab_size);
                    string_of(&line[i..j])
                })
                .collect()
        };
        tree.copy_to_clipboard(&block_sum(&pieces), false);
    }

    /// Sort and Calculate: a column block, or the error box.
    fn column_command(&self, tree: &mut Tree, command: &dyn Any) -> bool {
        let sort = command.is::<SortBlock>();
        if !sort && !command.is::<CalcBlock>() {
            return false;
        }
        if self.column_block.get_untracked().is_none() {
            FileEditor::vertical_needed(tree);
        } else if sort {
            self.sort_block();
        } else {
            self.calc_block(tree);
        }
        true
    }

    /// `cmCut`, `cmCopy`, `cmPaste` and `cmClear`, which reach the
    /// clipboard through the tree; false for any other command.
    fn clipboard_command(&self, tree: &Tree, command: &dyn Any) -> bool {
        let copy = command.is::<ClipboardCopy>() || command.is::<ClipboardCut>();
        if copy {
            self.copy_block(tree, false);
        }
        if command.is::<ClipboardCut>() || command.is::<Clear>() {
            self.delete_block();
        } else if command.is::<ClipboardPaste>() {
            // It arrives as a paste, which `on_paste` types.
            tree.request_clipboard(false);
        } else if !copy {
            return false;
        }
        true
    }

    /// Where `line:column` stands in [`FileEditor::info_text`], in
    /// characters, end exclusive: what a click asks *Goto Line* of --
    /// `TInfoLine`'s `2 < X < Length(S)`.  It follows the mark and the two
    /// bars and runs to the first space.
    pub fn place_indicator(&self) -> (usize, usize) {
        let text = self.info_text.get_untracked();
        let length = text.chars().skip(3).take_while(|&char| char != ' ').count();
        (3, 3 + length)
    }

    /// Where `[nnn]` stands in [`FileEditor::info_text`], in characters, end
    /// exclusive: what a click asks *ASCII Chart* of -- `TInfoLine`'s
    /// `Length(S) < X <= Length(S)+5`.  One space after the place, to its
    /// closing bracket.
    pub fn code_indicator(&self) -> (usize, usize) {
        let text = self.info_text.get_untracked();
        let start = self.place_indicator().1 + 1;
        let length = text
            .chars()
            .skip(start)
            .take_while(|&char| char != ']')
            .count();
        (start, start + length + 1)
    }

    // -- the search ----------------------------------------------------------

    /// `StartSearch`'s first guess: the word the cursor is on, or nothing.
    pub fn word_at_cursor(&self) -> String {
        let text = self.current();
        let index = self.mark_pos().index;
        if index >= text.len() || is_break(text[index]) {
            return String::new();
        }
        let (mut start, mut stop) = (index, index);
        while start > 0 && !is_break(text[start - 1]) {
            start -= 1;
        }
        while stop < text.len() && !is_break(text[stop]) {
            stop += 1;
        }
        string_of(&text[start..stop])
    }

    /// The part of line `number` the block covers, as indices -- *Selected
    /// text*.
    fn search_bounds(&self, lines: &[Text], number: usize) -> Option<(usize, usize)> {
        let text = &lines[number];
        if let Some((top, left, bottom, right)) = self.rectangle() {
            if !(top..=bottom).contains(&number) {
                return None;
            }
            return Some(columns::span(text, left, right, self.tab_size));
        }
        let (start, end) = self.block.get_untracked()?;
        if !(start.line..=end.line).contains(&number) {
            return None;
        }
        Some((
            if number == start.line { start.index } else { 0 },
            if number == end.line {
                end.index
            } else {
                text.len()
            },
        ))
    }

    /// The next match of `data` from `at`: the whole text, or the block's
    /// part of it.
    pub fn find(&self, at: Pos, data: &SearchData, backward: bool) -> Option<(Pos, Pos)> {
        let lines = self.buffer.borrow().document.lines.clone();
        let bounds = |number: usize| self.search_bounds(&lines, number);
        let bounds: Option<search::Bounds<'_>> = if data.selected { Some(&bounds) } else { None };
        search::find(&lines, at, data, backward, bounds)
    }

    /// The cursor after the match -- before it, searching backward -- and the
    /// match lit (`SearchActive`) until the cursor or the text moves.
    pub fn show_found(&self, found: (Pos, Pos), backward: bool) {
        self.moved();
        self.go(if backward { found.0 } else { found.1 });
        self.found.set(Some((found, self.found_mark())));
    }

    fn found_mark(&self) -> (usize, usize, u64) {
        (
            self.line.get_untracked(),
            self.col.get_untracked(),
            self.revision.get_untracked(),
        )
    }

    /// `SearchOnDisplay`: the match still lit, if the cursor and text are as
    /// it left them.
    pub fn found_on_display(&self) -> Option<(Pos, Pos)> {
        let (found, mark) = self.found.get()?;
        (mark == self.found_mark()).then_some(found)
    }

    /// One replacement, an undo step of its own as DN's `udReplace`; where it
    /// ends.
    pub fn replace_found(&self, found: (Pos, Pos), new: &str) -> Pos {
        self.moved();
        self.begin(None);
        self.delete_range(found.0, found.1);
        let end = self.insert_at(found.0, &text(new));
        self.end();
        end
    }

    /// The columns the match lit on line `number` covers, or None.
    pub fn found_columns(&self, lines: &[Text], number: usize) -> Option<(usize, usize)> {
        let (found, mark) = self.found.get()?;
        if mark != self.found_mark() || found.0.line != number {
            return None;
        }
        let (text, tab) = (&lines[number], self.tab_size);
        Some((
            columns::column_of(text, found.0.index, tab),
            columns::column_of(text, found.1.index, tab),
        ))
    }

    /// The cursor on `pos`, an index, in view: Python's `_go`, which the
    /// window's search steps through.
    pub fn go_to(&self, pos: Pos) {
        self.go(pos);
    }

    /// Where the text ends: a backward search over the entire scope starts
    /// there.
    pub fn text_end(&self) -> Pos {
        self.buffer.borrow().document.end()
    }

    /// The cursor as a place in the text, past a line's end its end: the
    /// window's search starts there.
    pub fn place(&self) -> Pos {
        self.mark_pos()
    }

    /// SmartPad's `InsertInfo`: `line` after the text's end, an empty line
    /// under it, and the cursor there.
    ///
    /// DN put the two lines into the text without marking it modified, so a
    /// pad opened and closed untouched is not saved for the stamp alone; a
    /// text already changed stays changed.
    pub fn stamp(&self, line: &str) {
        let was_modified = self.modified.get_untracked();
        self.moved();
        self.begin(None);
        let (end, newline, lead) = {
            let buffer = self.buffer.borrow();
            let document = &buffer.document;
            let end = document.end();
            let lead = !document.lines[end.line].is_empty();
            (end, document.newline, lead)
        };
        let mut inserted = Text::new();
        if lead {
            inserted.extend(newline.text());
        }
        inserted.extend(text(line));
        inserted.extend(newline.text());
        self.insert_at(end, &inserted);
        self.end();
        if !was_modified {
            self.buffer.borrow_mut().mark_saved();
            self.bump();
        }
        let end = self.buffer.borrow().document.end();
        self.go(end);
        let rows = self.rows();
        self.top
            .set(self.line.get_untracked().saturating_sub(rows - 1));
    }

    /// `ScrollTo(Delta.X, I-1)`: line `number`, counted from 1, at the same
    /// column; past the end, the last line.
    pub fn go_to_line(&self, number: u64) {
        self.moved();
        let line = i64::try_from(number).unwrap_or(i64::MAX).saturating_sub(1);
        self.go_column(line, self.col.get_untracked() as i64);
    }

    /// Where `(↔)`/`(↕)` stands in [`FileEditor::info_text`], in characters,
    /// end exclusive: what a click switches -- `TInfoLine`'s `Length(S)+7 ..
    /// Length(S)+9`, worked out from the text itself because the code before
    /// it may be longer than three.  While drawing it is `{┼}`/`{╬}`, which
    /// stands in the same place.  Nothing before it is a parenthesis or a
    /// brace.
    pub fn block_indicator(&self) -> (usize, usize) {
        let text = self.info_text.get_untracked();
        let start = text
            .chars()
            .position(|char| char == '(' || char == '{')
            .unwrap_or(0);
        (start, start + 3)
    }

    /// [`FileEditor::block_columns`] of line `number`: what is painted
    /// marked on it.
    #[cfg(test)]
    pub fn painted_columns(&self, number: usize) -> Option<(usize, usize)> {
        let lines = self.buffer.borrow().document.lines.clone();
        untracked(|| self.block_columns(&lines, number))
    }

    /// The columns line `number` has in the block, end exclusive, or None.
    ///
    /// A line whose break is in the block gets one more, so an empty line
    /// inside it shows.
    fn block_columns(&self, lines: &[Text], number: usize) -> Option<(usize, usize)> {
        if self.block_hidden.get() {
            return None;
        }
        if let Some((top, left, bottom, right)) = self.rectangle() {
            return (top..=bottom).contains(&number).then_some((left, right));
        }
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

    /// [`FileEditor::begin`] what is typed or pasted: `InputChar`'s and
    /// `PasteBlock`'s `DeleteBlock` under [`overwrites_blocks`], then
    /// `BlockOff`.
    ///
    /// A block taken goes in the same undo group as what replaces it, and
    /// starts a group of its own rather than joining a run of typing before
    /// it.
    fn begin_typed(&self, merge: Option<Merge>) {
        if overwrites_blocks() && untracked(|| self.has_block()) {
            self.moved();
            self.begin(merge);
            self.take_block();
            return;
        }
        self.block_off();
        self.begin(merge);
    }

    /// `BlockOff`: with *Persistent blocks* off the block goes; on, it stays.
    fn block_off(&self) {
        if !persistent_blocks() {
            self.unmark();
        }
    }

    /// Del's `DeleteBlock` under [`overwrites_blocks`]: the block alone.
    /// Otherwise the block goes ([`FileEditor::block_off`], with *Persistent
    /// blocks* off) and Del deletes as ever.
    fn deleting_block(&self) -> bool {
        if overwrites_blocks() && untracked(|| self.has_block()) {
            self.delete_block();
            return true;
        }
        self.block_off();
        false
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
    ///
    /// Typed at or past the right margin with *Auto wrap* on, the line then
    /// wraps ([`FileEditor::wrap`]), as `InputChar` called `SplitString` once
    /// `LastX >= RightSide`.
    pub fn type_text(&self, typed: &[Code]) {
        let column = self.col.get_untracked();
        let pair = self.closing_pair(typed);
        self.begin_typed(Some(Merge::Type));
        let at = self.pad();
        if self.overwrite.get_untracked() {
            let stop = self.current().len().min(at.index + typed.len());
            self.delete_range(at, Pos::new(at.line, stop));
        }
        let end = self.insert_at(at, pair.as_deref().unwrap_or(typed));
        self.go(if pair.is_some() {
            Pos::new(at.line, at.index + 1)
        } else {
            end
        });
        self.end();
        let right = self.margins.get().1;
        if self.autowrap.get_untracked() && i64::try_from(column).unwrap_or(i64::MAX) >= right {
            self.wrap();
        }
    }

    /// The pair *AutoBrackets* types for `typed`, or None: `InputChar`'s
    /// three pairs.
    ///
    /// Only in insert mode -- overwrite put the character alone -- and only at
    /// the line's end or before a blank (`LastX >= WL` or a `' '` there), so a
    /// bracket typed in front of a word stays single.
    fn closing_pair(&self, typed: &[Code]) -> Option<Text> {
        if !self.auto_brackets.get_untracked() || self.overwrite.get_untracked() {
            return None;
        }
        let pair = match typed {
            [one] if one.is('(') => "()",
            [one] if one.is('{') => "{}",
            [one] if one.is('[') => "[]",
            _ => return None,
        };
        let (index, past) = self.index();
        let line = self.current();
        (past > 0 || index >= line.len() || line[index].is(' ')).then(|| text(pair))
    }

    /// `SplitString`: the cursor's line split at the margin, an undo step of
    /// its own.
    fn wrap(&self) {
        let (left, right, _) = self.margins.get();
        let text = self.current();
        let split = paragraph::wrap_line(
            &text,
            self.mark_pos().index,
            left,
            right,
            self.justify_on_wrap.get_untracked(),
        );
        let Some((head, tail, (down, index))) = split else {
            return;
        };
        let line = self.line.get_untracked();
        let mut joined = head;
        joined.extend(self.buffer.borrow().document.newline.text());
        joined.extend(tail);
        self.moved();
        self.begin(None);
        self.delete_range(Pos::new(line, 0), Pos::new(line, text.len()));
        self.insert_at(Pos::new(line, 0), &joined);
        self.end();
        self.go(Pos::new(line + down, index));
    }

    /// A paste: line breaks become the file's own.
    ///
    /// Text a column block was copied as goes back in as a rectangle
    /// ([`FileEditor::insert_rectangle`]).
    pub fn insert_text(&self, pasted: &str) {
        let plain = string_of(&with_breaks(&text(pasted), Ending::LineFeed));
        let pieces = COLUMN_CLIP.with(|clip| {
            clip.borrow()
                .as_ref()
                .filter(|(copied, _)| *copied == plain)
                .map(|(_, pieces)| pieces.clone())
        });
        if let Some(pieces) = pieces {
            self.insert_rectangle(&pieces);
            return;
        }
        let newline = self.buffer.borrow().document.newline;
        let inserted = with_breaks(&text(pasted), newline);
        self.begin_typed(None);
        let at = self.pad();
        let end = self.insert_at(at, &inserted);
        self.go(end);
        self.end();
    }

    /// Each piece at the cursor's column, one line under another.
    ///
    /// Short lines are padded out to the column and lines are added past the
    /// text's end; a piece with nothing after it loses its padding.  The
    /// cursor stays at the top-left corner.
    fn insert_rectangle(&self, pieces: &[Text]) {
        self.begin_typed(None);
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        self.put_rectangle(pieces, line, col);
        self.go_column(line as i64, col as i64);
        self.end();
    }

    /// [`FileEditor::insert_rectangle`]'s edits, inside a group the caller
    /// opened.
    fn put_rectangle(&self, pieces: &[Text], line: usize, col: usize) {
        for (offset, piece) in pieces.iter().enumerate() {
            let number = line + offset;
            if number >= self.line_total() {
                let (end, newline) = {
                    let buffer = self.buffer.borrow();
                    (buffer.document.end(), buffer.document.newline.text())
                };
                self.insert_at(end, &newline);
            }
            let text = self.line_text(number);
            let (mut index, past) = columns::index_at(&text, col, self.tab_size);
            let mut piece = piece.clone();
            if index >= text.len() {
                while piece.last().is_some_and(|code| code.is(' ')) {
                    piece.pop();
                }
                if piece.is_empty() {
                    continue;
                }
            }
            if past > 0 {
                self.insert_at(Pos::new(number, index), &vec![Code::of(' '); past]);
                index += past;
            }
            self.insert_at(Pos::new(number, index), &piece);
        }
    }

    /// `MakeEnter`.
    ///
    /// In overwrite, no split: the cursor to the next line's start, a line
    /// added past the last.  Inserting, the line is split at the cursor, the
    /// part kept losing its trailing blanks and the part moved down the line's
    /// last ones.  With *Autoindent* the moved part's leading blanks give way
    /// to the indent of the part kept -- of the whole line, if that part is
    /// blank -- and the cursor goes to it; without, it moves as it is and the
    /// cursor to its start.  A new line with nothing after its indent is left
    /// empty, the cursor waiting at the indent, as DN's trimmed it once left.
    fn new_line(&self) {
        let line = self.line.get_untracked();
        if self.overwrite.get_untracked() {
            self.moved();
            let (count, text_end, newline) = {
                let buffer = self.buffer.borrow();
                (
                    buffer.document.len(),
                    buffer.document.end(),
                    buffer.document.newline.text(),
                )
            };
            if line + 1 == count {
                self.begin(None);
                self.insert_at(text_end, &newline);
                self.end();
            }
            self.go_column(line as i64 + 1, 0);
            return;
        }
        self.block_off();
        self.begin(None);
        // Again: a block replaced has moved the cursor to where it began.
        let line = self.line.get_untracked();
        let (index, _) = self.index();
        let text = self.current();
        let at = index.min(text.len());
        let blank = |code: &Code| code.is(' ') || code.is('\t');
        let space = |code: &Code| code.is(' ');
        let trimmed = |part: &[Code]| {
            part.iter()
                .rposition(|code| !space(code))
                .map_or(0, |last| last + 1)
        };
        let kept = trimmed(&text[..at]);
        let mut moved = text[at..at + trimmed(&text[at..])].to_vec();
        let mut indent = Text::new();
        let mut lead = 0;
        if self.auto_indent.get_untracked() {
            lead = moved.iter().take_while(|code| blank(code)).count();
            moved.drain(..lead);
            let source: &[Code] = if text[..kept].iter().all(blank) {
                &text
            } else {
                &text[..kept]
            };
            indent = source.iter().copied().take_while(blank).collect();
        }
        // Right to left, so each edit leaves the places of the next alone.
        let end = trimmed(&text);
        let line_end = Pos::new(line, text.len());
        if end > at {
            self.delete_range(Pos::new(line, end), line_end);
        } else {
            self.delete_range(Pos::new(line, at), line_end);
        }
        if lead > 0 {
            self.delete_range(Pos::new(line, at), Pos::new(line, at + lead));
        }
        let mut inserted = self.buffer.borrow().document.newline.text();
        if !moved.is_empty() {
            inserted.extend(&indent);
        }
        self.insert_at(Pos::new(line, at), &inserted);
        if kept < at {
            self.delete_range(Pos::new(line, kept), Pos::new(line, at));
        }
        self.go_column(
            line as i64 + 1,
            columns::width(&indent, self.tab_size) as i64,
        );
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

    /// The case of the word at the cursor, or of the whole `line`: DN's
    /// `cmUpWord` .. `cmCapString`.
    ///
    /// Nothing on a blank line.  The line loses its trailing blanks either
    /// way.  The word runs back from the cursor to a `BREAK_CHARS` character
    /// and on to the next, so one just behind the cursor counts.  The cursor
    /// stays; one undo step.
    fn recase_here(&self, change: &dyn Fn(&str) -> String, line: bool) {
        let text = self.current();
        let space = Code::of(' ');
        let Some(last) = text.iter().rposition(|&code| code != space) else {
            return;
        };
        let kept = &text[..=last];
        let new: Text = if line {
            recased(kept, change)
        } else {
            let index = self.mark_pos().index.min(kept.len());
            let mut start = index;
            while start > 0 && !is_break(kept[start - 1]) {
                start -= 1;
            }
            let mut stop = start;
            while stop < kept.len() && !is_break(kept[stop]) {
                stop += 1;
            }
            let mut new = kept[..start].to_vec();
            new.extend(recased(&kept[start..stop], change));
            new.extend(&kept[stop..]);
            new
        };
        if new == text {
            return;
        }
        let (number, col) = (self.line.get_untracked(), self.col.get_untracked());
        self.moved();
        self.begin(None);
        self.delete_range(Pos::new(number, 0), Pos::new(number, text.len()));
        self.insert_at(Pos::new(number, 0), &new);
        self.end();
        self.go_column(number as i64, col as i64);
    }

    /// `cmDuplicateLine`: `FileLines^.AtInsert(LastY+1, GetLine(LastY))`, one
    /// undo step.  The copy is put after the line's own text, so the line
    /// keeps its ending and the copy takes the file's usual break before it.
    fn duplicate_line(&self) {
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        let text = self.current();
        self.moved();
        self.begin(None);
        let mut inserted = self.buffer.borrow().document.newline.text();
        inserted.extend(&text);
        self.insert_at(Pos::new(line, text.len()), &inserted);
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
        self.begin(Some(Merge::Type));
        // Again: a block replaced has moved the cursor to where it began.
        let col = self.col.get_untracked();
        let stop = (col / self.tab_size + 1) * self.tab_size;
        let line = self.line.get_untracked() as i64;
        let at = self.pad();
        self.insert_at(at, &vec![Code::of(' '); stop - col]);
        self.go_column(line, stop as i64);
        self.end();
    }

    /// `MakeBack`'s `BackIndent`: back to the indent of a line above.
    ///
    /// Only on a line's first character -- blanks before the cursor and none
    /// under it -- or anywhere on an all-blank line, and not on the first
    /// line.  The nearest line above with text and a narrower indent says how
    /// far; the blanks before the cursor become that many spaces, as DN wrote
    /// them.  No such line, and Backspace is the plain one.  A departure, as
    /// Python's: a tab counts as indentation by its width, where DN had
    /// expanded tabs on loading and met only spaces.
    fn unindent(&self) -> bool {
        let (line, col) = (self.line.get_untracked(), self.col.get_untracked());
        if !self.back_indent.get_untracked() || line == 0 {
            return false;
        }
        let blank = |code: &Code| code.is(' ') || code.is('\t');
        let text = self.current();
        let (index, past) = self.index();
        let before = &text[..index.min(text.len())];
        let blank_line = text.iter().all(blank);
        if !before.iter().all(blank) {
            return false;
        }
        if !blank_line && (past > 0 || index >= text.len() || blank(&text[index])) {
            return false;
        }
        if past == 0 && columns::column_of(&text, index, self.tab_size) != col {
            return false;
        }
        let mut target = None;
        for above in (0..line).rev() {
            let above = self.line_text(above);
            if !above.iter().all(blank) {
                let lead = above.iter().take_while(|code| blank(code)).count();
                let indent = columns::width(&above[..lead], self.tab_size);
                if indent < col {
                    target = Some(indent);
                    break;
                }
            }
        }
        let Some(target) = target else {
            return false;
        };
        self.begin(Some(Merge::Back));
        let cut = index.min(text.len());
        if cut > 0 {
            self.delete_range(Pos::new(line, 0), Pos::new(line, cut));
        }
        if target > 0 && !blank_line {
            self.insert_at(Pos::new(line, 0), &vec![Code::of(' '); target]);
        }
        self.go_column(line as i64, target as i64);
        self.end();
        true
    }

    /// `MakeBack`: the character before the cursor, or the line break.
    ///
    /// On a line's first character, under *Backspace indents*,
    /// [`FileEditor::unindent`] instead.  The block is never taken: with
    /// *Persistent blocks* off it only goes (`BlockOff; MakeBack`).
    fn delete_back(&self) {
        // `cmDelBackChar: BlockOff; MakeBack`: Backspace never takes the block.
        self.block_off();
        if self.unindent() {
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
    /// With *Overwrite blocks* on and *Persistent blocks* off, a marked block
    /// alone.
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
        let before = self.here();
        let done = self.run(command);
        // Going to a marker is a movement without Shift, as Python's
        // `_marking` reads a missing `extend`.
        let extend = movement_extend(command).or(command.is::<GotoMarker>().then_some(false));
        match extend {
            Some(true) => self.extend_block(before),
            Some(false) if !persistent_blocks() => self.unmark(),
            _ => {}
        }
        done
    }

    fn run(&self, command: &dyn Any) -> bool {
        if let Some(&GotoMarker(marker)) = command.downcast_ref() {
            self.goto_marker(marker);
        } else if command.is::<MoveLeft>() {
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
        } else if command.is::<SwitchBlock>() {
            self.switch_vertical_blocks();
        } else if command.is::<UpWord>() {
            self.recase_here(&|text| text.to_uppercase(), false);
        } else if command.is::<LowWord>() {
            self.recase_here(&|text| text.to_lowercase(), false);
        } else if command.is::<CapWord>() {
            self.recase_here(&capitalized, false);
        } else if command.is::<UpString>() {
            self.recase_here(&|text| text.to_uppercase(), true);
        } else if command.is::<LowString>() {
            self.recase_here(&|text| text.to_lowercase(), true);
        } else if command.is::<CapString>() {
            self.recase_here(&capitalized, true);
        } else if command.is::<DuplicateLine>() {
            self.duplicate_line();
        } else if command.is::<SwitchDrawMode>() {
            // `cmSwitchDrawMode`: off, single, double, off; the pen lifted.
            self.draw_mode.update(|mode| (mode + 1) % 3);
            self.pen.set(None);
        } else if command.is::<SwitchIndent>() {
            // `AutoIndent := not AutoIndent`.
            self.auto_indent.update(|on| !on);
        } else if command.is::<SwitchBack>() {
            // `BackIndent := not BackIndent`.
            self.back_indent.update(|on| !on);
        } else if command.is::<SwitchBrackets>() {
            // `AutoBrackets := not AutoBrackets`.
            self.auto_brackets.update(|on| !on);
        } else if command.is::<SwitchFill>() {
            // `OptimalFill := not OptimalFill`.
            self.optimal_fill.update(|on| !on);
        } else if command.is::<SwitchHiLine>() {
            // `HiliteLine := not HiliteLine`.
            self.highlight_line.update(|on| !on);
        } else if command.is::<SwitchHiColumn>() {
            // `HiliteColumn := not HiliteColumn`.
            self.highlight_column.update(|on| !on);
        } else if command.is::<SwitchSave>() {
            // `AutoWrap := not AutoWrap`.
            self.autowrap.update(|on| !on);
        } else if command.is::<SwitchWrap>() {
            // `AutoJustify := not AutoJustify`.
            self.justify_on_wrap.update(|on| !on);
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
    block: &str,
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
    format!(
        "{mark}{bar}{bar}{}:{} [{code:03}] {block}",
        line + 1,
        col + 1
    )
}

/// The info line's last mark: the block's kind, `(↔)` or `(↕)`, or while
/// drawing the pen's weight, `{┼}` or `{╬}`, where the block's kind was.
pub(crate) fn block_mark(vertical_blocks: bool, draw_mode: u8, unicode: bool) -> &'static str {
    match (draw_mode, vertical_blocks, unicode) {
        (0, true, true) => "(↕)",
        (0, true, false) => "(|)",
        (0, false, true) => "(↔)",
        (0, false, false) => "(-)",
        (1, _, true) => "{┼}",
        (_, _, true) => "{╬}",
        (1, _, false) => "{+}",
        (_, _, false) => "{#}",
    }
}

/// What the info line ends with while a chord waits for its last key
/// ([`navkit::Tree::chord`]): ` ^K` after Ctrl+K, nothing otherwise.  A
/// departure, so a key about to be swallowed is not a surprise.
fn pending_chord(chord: &str) -> String {
    chord
        .split_whitespace()
        .map(|key| match key.strip_prefix("ctrl+") {
            Some(letter) => format!(" ^{}", letter.to_uppercase()),
            None => format!(" {key}"),
        })
        .collect()
}

impl Widget for FileEditor {
    /// `CFileEditor`'s ten colours, by what they paint.  *selected* and the
    /// current line's and column's are drawn; the rest are named so a sheet
    /// can carry them.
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
        let mut keys = vec![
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
            ("ctrl+delete", binding(Clear)),
            ("alt+h", binding(HideBlock)),
            ("alt+t", binding(SortBlock)),
            ("alt+insert", binding(CalcBlock)),
            ("alt+g", binding(GotoLineNumber)),
            ("f4", binding(SwitchDrawMode)),
            ("f6", binding(DuplicateLine)),
            // `$1A1B`, `$1B1D`, `^\` and `kbAltSlash`; with Shift, the line.
            // Ctrl+[ is Esc's byte, so it and the Ctrl+Shift forms need the
            // kitty keyboard protocol to arrive as themselves.
            ("ctrl+[", binding(UpWord)),
            ("ctrl+]", binding(LowWord)),
            ("ctrl+\\", binding(CapWord)),
            ("alt+/", binding(CapWord)),
            ("ctrl+shift+[", binding(UpString)),
            ("ctrl+shift+]", binding(LowString)),
            ("ctrl+shift+\\", binding(CapString)),
            ("ctrl+p", binding(AsciiTable)),
            ("alt+left", binding(BracketPair)),
            ("alt+right", binding(BracketPair)),
        ];
        keys.extend([
            ("alt+j", binding(FJustify)),
            ("alt+r", binding(FRight)),
            ("alt+l", binding(FLeft)),
            ("alt+c", binding(FCenter)),
        ]);
        keys.extend(wordstar!("ctrl+b" {
            "v" => SwitchBlock,
            "j" => FJustify,
            "r" => FRight,
            "l" => FLeft,
            "c" => FCenter,
        }));
        // `EDITOR COMMANDS`' two-key half: WordStar's Ctrl+K and Ctrl+Q.
        keys.extend(wordstar!("ctrl+k" {
            "b" => BlockStart,
            "k" => BlockEnd,
            "h" => HideBlock,
            "c" => CopyBlock,
            "v" => MoveBlock,
            "y" => Clear,
            "i" => IndentBlock,
            "u" => UnindentBlock,
            "[" => UpcaseBlock,
            "]" => LowcaseBlock,
            "\\" => CapitalizeBlock,
            "t" => MarkWord,
            "l" => MarkLine,
            "s" => SortBlock,
            "p" => PrintBlock,
            "r" => BlockRead,
            "w" => BlockWrite,
            // ^K'1' to ^K'9': the digit alone, as DN's table has it.
            "1" => PlaceMarker(1),
            "2" => PlaceMarker(2),
            "3" => PlaceMarker(3),
            "4" => PlaceMarker(4),
            "5" => PlaceMarker(5),
            "6" => PlaceMarker(6),
            "7" => PlaceMarker(7),
            "8" => PlaceMarker(8),
            "9" => PlaceMarker(9),
        }));
        keys.extend(wordstar!("ctrl+q" {
            "b" => MoveBlockStart,
            "k" => MoveBlockEnd,
            "y" => DeleteToEnd,
            "l" => Undo,
            "d" => InsertDate,
            "t" => InsertTime,
            "f" => StartSearch,
            "a" => Replace,
            "r" => ReverseSearch,
            // ^Q'[' and ^Q^], as DN's table has them, neither with the
            // other's form.
            "[" => BracketPair,
            "m" => SwitchDrawMode,
            // ^Q^M: Ctrl+M is Enter on a terminal that cannot tell them apart.
            "enter" => SwitchDrawMode,
            "1" => GotoMarker(1),
            "2" => GotoMarker(2),
            "3" => GotoMarker(3),
            "4" => GotoMarker(4),
            "5" => GotoMarker(5),
            "6" => GotoMarker(6),
            "7" => GotoMarker(7),
            "8" => GotoMarker(8),
            "9" => GotoMarker(9),
        }));
        keys.push(("ctrl+q ctrl+]", binding(BracketPair)));
        keys
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<MoveLeft>(),
            EventType::of::<PlaceMarker>(),
            EventType::of::<GotoMarker>(),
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
            EventType::of::<Clear>(),
            EventType::of::<SwitchBlock>(),
            EventType::of::<SwitchSave>(),
            EventType::of::<SwitchBrackets>(),
            EventType::of::<SwitchFill>(),
            EventType::of::<SwitchHiLine>(),
            EventType::of::<SwitchHiColumn>(),
            EventType::of::<SwitchDrawMode>(),
            EventType::of::<DuplicateLine>(),
            EventType::of::<UpWord>(),
            EventType::of::<LowWord>(),
            EventType::of::<CapWord>(),
            EventType::of::<UpString>(),
            EventType::of::<LowString>(),
            EventType::of::<CapString>(),
            EventType::of::<SwitchIndent>(),
            EventType::of::<SwitchBack>(),
            EventType::of::<SwitchWrap>(),
            EventType::of::<SortBlock>(),
            EventType::of::<BracketPair>(),
            EventType::of::<CalcBlock>(),
            EventType::of::<BlockStart>(),
            EventType::of::<BlockEnd>(),
            EventType::of::<HideBlock>(),
            EventType::of::<CopyBlock>(),
            EventType::of::<MoveBlock>(),
            EventType::of::<IndentBlock>(),
            EventType::of::<UnindentBlock>(),
            EventType::of::<UpcaseBlock>(),
            EventType::of::<LowcaseBlock>(),
            EventType::of::<CapitalizeBlock>(),
            EventType::of::<MarkWord>(),
            EventType::of::<MarkLine>(),
            EventType::of::<MoveBlockStart>(),
            EventType::of::<MoveBlockEnd>(),
            EventType::of::<InsertDate>(),
            EventType::of::<InsertTime>(),
            EventType::of::<FJustify>(),
            EventType::of::<FRight>(),
            EventType::of::<FLeft>(),
            EventType::of::<FCenter>(),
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
        if command.is::<HideBlock>() {
            return self.marked();
        }
        if paragraph_format(command).is_some() {
            // `not (ValidBlock and BlockVisible) or VertBlock`: a stream block
            // only.
            return self.block.get().is_some() && !self.block_hidden.get();
        }
        let needs_block = command.is::<ClipboardCut>()
            || command.is::<ClipboardCopy>()
            || command.is::<Clear>()
            || command.is::<CopyBlock>()
            || command.is::<MoveBlock>()
            || command.is::<IndentBlock>()
            || command.is::<UnindentBlock>()
            || command.is::<UpcaseBlock>()
            || command.is::<LowcaseBlock>()
            || command.is::<CapitalizeBlock>()
            || command.is::<SortBlock>()
            || command.is::<CalcBlock>()
            || command.is::<MoveBlockStart>()
            || command.is::<MoveBlockEnd>();
        if needs_block {
            return self.has_block();
        }
        true
    }

    /// Editor > Options ticks *Vertical blocks* while column blocks are in
    /// force.
    /// Editor > Options ticks *Vertical blocks*, *Auto wrap*, *Justify on
    /// wrap*, *AutoBrackets*, *Autoindent* and *Backspace indents* while they
    /// are on (`SetM`).
    fn checks(&self, _id: WidgetId, _tree: &Tree, command: &dyn Command) -> Option<bool> {
        let command = command as &dyn Any;
        if command.is::<SwitchBlock>() {
            Some(self.vertical_blocks.get())
        } else if command.is::<SwitchSave>() {
            Some(self.autowrap.get())
        } else if command.is::<SwitchBrackets>() {
            Some(self.auto_brackets.get())
        } else if command.is::<SwitchFill>() {
            Some(self.optimal_fill.get())
        } else if command.is::<SwitchHiLine>() {
            Some(self.highlight_line.get())
        } else if command.is::<SwitchHiColumn>() {
            Some(self.highlight_column.get())
        } else if command.is::<SwitchIndent>() {
            Some(self.auto_indent.get())
        } else if command.is::<SwitchBack>() {
            Some(self.back_indent.get())
        } else if command.is::<SwitchWrap>() {
            Some(self.justify_on_wrap.get())
        } else {
            None
        }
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
        handled(
            self.clipboard_command(tree, command)
                || self.column_command(tree, command)
                || self.block_command(command)
                || self.command(command),
        )
    }

    /// While drawing, the arrows (and ^E ^D ^X ^S) are `DrawLine`'s before
    /// any command they are bound to: a key table hands a command on without
    /// the Shift or Ctrl that decide here between drawing, erasing and
    /// moving.  Python overrides `_run_key`.
    fn intercept_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(self.draw_mode.get_untracked() != 0 && self.draw_key(event))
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
        // The word under the pointer, marked.
        self.drag_from.set(None);
        self.point(event.x, event.y);
        if self.mark_word() {
            self.copy_primary(tree);
        }
        handled(true)
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        let x = self.col.get() as i64 - self.left.get() as i64;
        let y = self.line.get() as i64 - self.top.get() as i64;
        let (width, height) = (self.geometry.width.get(), self.geometry.height.get());
        ((0..i64::from(width)).contains(&x) && (0..i64::from(height)).contains(&y))
            .then_some((x as i32, y as i32))
    }

    /// The text, the block and the match lit -- and, as DN's `Draw` had them,
    /// the cursor's line in *Current line* (a block or match on it in
    /// *Current line selected*) and its column on every row in *Current
    /// column*, laid last.
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.revision.get();
        let normal = frame.style;
        let normal_selected = self.geometry.part_style("selected", &[], &[]);
        surface.fill(0, 0, frame.width, frame.height, ' ', normal);
        let (highlight_line, cursor_line) = (self.highlight_line.get(), self.line.get());
        let buffer = self.buffer.borrow();
        let lines = &buffer.document.lines;
        let (left, width) = (self.left.get(), frame.width.max(0) as usize);
        let top = self.top.get();
        for y in 0..frame.height.max(0) as usize {
            let Some(line) = lines.get(top + y) else {
                break;
            };
            let (mut style, mut selected) = (normal, normal_selected);
            if highlight_line && top + y == cursor_line {
                style = self.geometry.part_style("current_line", &[], &[]);
                selected = self.geometry.part_style("current_line_selected", &[], &[]);
                surface.fill(0, y as i32, width as i32, 1, ' ', style);
            }
            let span = self
                .block_columns(lines, top + y)
                .or_else(|| untracked(|| self.found_columns(lines, top + y)));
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
        let col = self.col.get();
        if self.highlight_column.get() && col >= left && col - left < width {
            // `WordRec(B[Delta.X - Pos.X]).Hi := CC[7]`: every row, text or not.
            let column_style = self.geometry.part_style("current_column", &[], &[]);
            let x = (col - left) as i32;
            for y in 0..frame.height {
                let char = surface.get(x, y).text.chars().next().unwrap_or(' ');
                surface.set_cell(x, y, char, column_style);
            }
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["FileEditor"]
    }
}

/// `TInfoLine`: the editor's line over the bottom frame, and what a click on
/// it asks.
///
/// DN gave it three places to click: the line and column
/// (`cmGotoLineNumber`), the character's code (`cmSpecChar`, *ASCII Chart*)
/// and the block indicator (`cmSwitchBlock`).  A press anywhere on the line
/// is the line's, as `ClearEvent` made it, so it never reaches the frame
/// beneath.  Python finds the editor as its
/// parent's `editor`; here the markup hands it over.
pub struct InfoLine {
    base: StaticText,
    /// The editor whose line this is (`file_editor`, since in markup a
    /// child block's `editor` would name this field, not the window's child).
    pub file_editor: Option<WidgetId>,
}

impl std::ops::Deref for InfoLine {
    type Target = StaticText;

    fn deref(&self) -> &StaticText {
        &self.base
    }
}

impl InfoLine {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, |tree, id, geometry| InfoLine {
            base: StaticText::build(tree, id, geometry),
            file_editor: None,
        })
    }
}

impl Widget for InfoLine {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.base.layout(id, tree, width, height);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.base.render(frame, surface);
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        let editor = self.file_editor;
        Box::pin(async move {
            if event.action != MouseAction::Press || event.button != MouseButton::Left {
                return true;
            }
            let Some(editor) = editor else {
                return true;
            };
            let Some(found) = tree.get::<FileEditor>(editor) else {
                return true;
            };
            let (block, place, code) = (
                found.block_indicator(),
                found.place_indicator(),
                found.code_indicator(),
            );
            let inside =
                |(start, end): (usize, usize)| (start as i32..end as i32).contains(&event.x);
            if inside(block) {
                tree.emit(editor, SwitchBlock).await;
            }
            if inside(place) {
                tree.emit(editor, GotoLineNumber).await;
            }
            if inside(code) {
                tree.emit(editor, AsciiTable).await;
            }
            true
        })
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["InfoLine"];
        names.extend(StaticTextMarkup::TYPE_NAMES);
        names
    }
}
