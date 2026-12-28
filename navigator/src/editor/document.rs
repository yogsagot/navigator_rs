//! The text an editor holds: lines, and the terminator each one ended with.
//!
//! **Every line keeps its own terminator**, so a file with CRLF in one half
//! and LF in the other is written back exactly as it was read.
//! `endings[i]` is what follows `lines[i]` -- CRLF, LF, CR, or nothing for the
//! last line, which a file ending in a newline leaves empty.  A line break
//! the user types takes [`Document::newline`], the ending the file uses most.
//!
//! Text crossing the model's boundary -- what an edit inserts, what a delete
//! returns -- is a plain [`Text`] whose line breaks are the terminators
//! themselves.  Deleting a range and inserting what came back therefore
//! restores the endings too, which is all undo needs.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// One unit of text: a code point, or a byte that was not UTF-8.
///
/// Python decodes a file with `surrogateescape`, which keeps an undecodable
/// byte `b` as the lone surrogate `U+DC00 + b`; a Rust `char` cannot be a
/// surrogate, so a line is a `Vec<Code>` holding the same numbers Python's
/// `str` does.  Only [`Code::escaped`] makes one in the surrogate range, and
/// only for a byte from `0x80` up, as `surrogateescape` only escapes those.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Code(u32);

impl Code {
    /// The code point `char`.
    pub const fn of(char: char) -> Code {
        Code(char as u32)
    }

    /// The byte `byte`, which was not UTF-8 where it stood.
    pub const fn escaped(byte: u8) -> Code {
        Code(0xDC00 + byte as u32)
    }

    /// The character, unless this is an escaped byte.
    pub fn char(self) -> Option<char> {
        char::from_u32(self.0)
    }

    /// The byte this stands for, if it is an escaped one: Python's
    /// `is_escaped`.
    pub fn escaped_byte(self) -> Option<u8> {
        (0xDC80..=0xDCFF)
            .contains(&self.0)
            .then(|| (self.0 - 0xDC00) as u8)
    }

    /// The number Python's `ord` gives.
    pub fn value(self) -> u32 {
        self.0
    }

    /// Whether this is `char`.
    pub fn is(self, char: char) -> bool {
        self.0 == char as u32
    }
}

impl std::fmt::Debug for Code {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.char() {
            Some(char) => write!(formatter, "{char:?}"),
            None => write!(formatter, "\\u{{{:x}}}", self.0),
        }
    }
}

/// A run of [`Code`]s: a line, or text crossing the model's boundary.
pub type Text = Vec<Code>;

/// `string` as text.
pub fn text(string: &str) -> Text {
    string.chars().map(Code::of).collect()
}

/// UTF-8, with every byte that is not kept as an escaped [`Code`]: Python's
/// `decode("utf-8", "surrogateescape")`.
pub fn decode(data: &[u8]) -> Text {
    let mut out = Vec::with_capacity(data.len());
    let mut rest = data;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                out.extend(valid.chars().map(Code::of));
                return out;
            }
            Err(error) => {
                let (valid, after) = rest.split_at(error.valid_up_to());
                // Checked by the error: everything before it is UTF-8.
                let valid = std::str::from_utf8(valid).unwrap_or_default();
                out.extend(valid.chars().map(Code::of));
                let bad = error.error_len().unwrap_or(after.len());
                out.extend(after[..bad].iter().map(|&byte| Code::escaped(byte)));
                rest = &after[bad..];
            }
        }
    }
}

/// The inverse of [`decode`], exactly: append `text`'s bytes to `out`.
pub fn encode_into(text: &[Code], out: &mut Vec<u8>) {
    let mut buffer = [0; 4];
    for &code in text {
        match (code.escaped_byte(), code.char()) {
            (Some(byte), _) => out.push(byte),
            (None, Some(char)) => out.extend_from_slice(char.encode_utf8(&mut buffer).as_bytes()),
            // Nothing else is made; were it, Python's encoder would raise.
            (None, None) => out.push(b'?'),
        }
    }
}

/// What follows a line: Python's `"\r\n"`, `"\n"`, `"\r"` or `""`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Ending {
    CarriageReturnLineFeed,
    LineFeed,
    CarriageReturn,
    /// After the last line.
    Nothing,
}

impl Ending {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Ending::CarriageReturnLineFeed => b"\r\n",
            Ending::LineFeed => b"\n",
            Ending::CarriageReturn => b"\r",
            Ending::Nothing => b"",
        }
    }

    /// The ending as text, for what crosses the model's boundary.
    pub fn text(self) -> Text {
        self.bytes()
            .iter()
            .map(|&byte| Code::of(char::from(byte)))
            .collect()
    }
}

/// What a new file's line breaks are, unless the editor is told otherwise.
pub const DEFAULT_NEWLINE: Ending = Ending::LineFeed;

/// The Editor setup's *Line divisor* choices, as the terminators they name.
pub const NEWLINES: &[(&str, Ending)] = &[
    ("lf", Ending::LineFeed),
    ("crlf", Ending::CarriageReturnLineFeed),
    ("cr", Ending::CarriageReturn),
];

/// The terminator a *Line divisor* choice names, if it is one of [`NEWLINES`].
pub fn newline_named(name: &str) -> Option<Ending> {
    NEWLINES
        .iter()
        .find(|(choice, _)| *choice == name)
        .map(|&(_, ending)| ending)
}

/// A place in the text: a line, and an index into its [`Code`]s.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct Pos {
    pub line: usize,
    pub index: usize,
}

impl Pos {
    pub const fn new(line: usize, index: usize) -> Pos {
        Pos { line, index }
    }
}

/// What a primitive edit did: Python's `"insert"` or `"delete"`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditKind {
    Insert,
    Delete,
}

/// Where `pos` is after an edit: [`EditKind::Insert`] put text from `start`
/// to `end`, or [`EditKind::Delete`] took out what lay between them.
///
/// A place inside what was deleted closes up to `start`.  Text inserted
/// right at `pos` goes before it, unless `stay` -- a block's end, which
/// should not swallow what is typed after it.
pub fn shifted(pos: Pos, kind: EditKind, start: Pos, end: Pos, stay: bool) -> Pos {
    match kind {
        EditKind::Insert => {
            if pos < start || (stay && pos == start) {
                pos
            } else if pos.line == start.line {
                Pos::new(end.line, end.index + pos.index - start.index)
            } else {
                Pos::new(pos.line + end.line - start.line, pos.index)
            }
        }
        EditKind::Delete => {
            if pos <= start {
                pos
            } else if pos <= end {
                start
            } else if pos.line == end.line {
                Pos::new(start.line, start.index + pos.index - end.index)
            } else {
                Pos::new(pos.line - (end.line - start.line), pos.index)
            }
        }
    }
}

/// `text` as a string, an escaped byte as U+FFFD: what leaves the editor
/// for the clipboard.
pub fn string_of(text: &[Code]) -> String {
    text.iter()
        .map(|code| code.char().unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// The line break starting at `at` in `units`, and how long it is: `\r\n`,
/// `\r` or `\n`, longest first so CRLF is one break and not two.
fn break_at<T: Copy + PartialEq>(units: &[T], at: usize, cr: T, lf: T) -> Option<(Ending, usize)> {
    match units[at] {
        unit if unit == cr => Some(if units.get(at + 1) == Some(&lf) {
            (Ending::CarriageReturnLineFeed, 2)
        } else {
            (Ending::CarriageReturn, 1)
        }),
        unit if unit == lf => Some((Ending::LineFeed, 1)),
        _ => None,
    }
}

/// `units` cut at every line break: the pieces, and the terminators between
/// them; the last has [`Ending::Nothing`].
fn split_units<T: Copy + PartialEq>(units: &[T], cr: T, lf: T) -> (Vec<&[T]>, Vec<Ending>) {
    let (mut pieces, mut endings) = (Vec::new(), Vec::new());
    let (mut start, mut at) = (0, 0);
    while at < units.len() {
        match break_at(units, at, cr, lf) {
            Some((ending, length)) => {
                pieces.push(&units[start..at]);
                endings.push(ending);
                at += length;
                start = at;
            }
            None => at += 1,
        }
    }
    pieces.push(&units[start..]);
    endings.push(Ending::Nothing);
    (pieces, endings)
}

/// `text` as lines and the terminators between them; the last has
/// [`Ending::Nothing`].
pub fn split_text(text: &[Code]) -> (Vec<Text>, Vec<Ending>) {
    let (pieces, endings) = split_units(text, Code::of('\r'), Code::of('\n'));
    (pieces.into_iter().map(<[Code]>::to_vec).collect(), endings)
}

/// Every line break in `text` made `newline`: what a paste brings in.
pub fn with_breaks(text: &[Code], newline: Ending) -> Text {
    let (lines, endings) = split_text(text);
    let mut out = Vec::with_capacity(text.len());
    for (line, ending) in lines.into_iter().zip(endings) {
        out.extend(line);
        if ending != Ending::Nothing {
            out.extend(newline.text());
        }
    }
    out
}

/// Lines of text, their terminators, and the terminator new lines take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub lines: Vec<Text>,
    pub endings: Vec<Ending>,
    pub newline: Ending,
}

impl Default for Document {
    fn default() -> Document {
        Document {
            lines: vec![Vec::new()],
            endings: vec![Ending::Nothing],
            newline: DEFAULT_NEWLINE,
        }
    }
}

impl Document {
    pub fn from_bytes(data: &[u8]) -> Document {
        let (pieces, endings) = split_units(data, b'\r', b'\n');
        let lines = pieces.into_iter().map(decode).collect();
        // The ending used most, the first seen winning a tie, as
        // `Counter.most_common` keeps insertion order.
        let mut counts: Vec<(Ending, usize)> = Vec::new();
        for &ending in endings.iter().filter(|&&ending| ending != Ending::Nothing) {
            match counts.iter_mut().find(|(seen, _)| *seen == ending) {
                Some((_, count)) => *count += 1,
                None => counts.push((ending, 1)),
            }
        }
        let mut newline = DEFAULT_NEWLINE;
        let mut most = 0;
        for (ending, count) in counts {
            if count > most {
                (newline, most) = (ending, count);
            }
        }
        Document {
            lines,
            endings,
            newline,
        }
    }

    /// Read `path`.  Refuses anything that is not a regular file.
    ///
    /// A file that does not exist is not refused here in any special way:
    /// the caller decides whether an editor may start one, by its
    /// [`io::ErrorKind::NotFound`].
    pub fn load(path: &Path) -> io::Result<Document> {
        let info = std::fs::metadata(path)?;
        if !info.is_file() {
            let kind = if info.is_dir() {
                io::ErrorKind::IsADirectory
            } else {
                io::ErrorKind::InvalidInput
            };
            return Err(io::Error::new(kind, "Not a regular file"));
        }
        let mut data = Vec::new();
        File::open(path)?.read_to_end(&mut data)?;
        Ok(Document::from_bytes(&data))
    }

    /// The bytes this document is: exactly what it was read from, if
    /// unedited.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (line, ending) in self.lines.iter().zip(&self.endings) {
            encode_into(line, &mut out);
            out.extend_from_slice(ending.bytes());
        }
        out
    }

    // -- reading -------------------------------------------------------------

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Never: a document always has a line, if an empty one.  Beside `len`,
    /// as clippy asks.
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn end(&self) -> Pos {
        let last = self.lines.len() - 1;
        Pos::new(last, self.lines[last].len())
    }

    /// `pos` moved inside the text.  Python's, which nothing calls yet.
    #[allow(dead_code)]
    pub fn clamp(&self, pos: Pos) -> Pos {
        let line = pos.line.min(self.lines.len() - 1);
        Pos::new(line, pos.index.min(self.lines[line].len()))
    }

    /// What lies between `start` and `end`, terminators included.
    pub fn text(&self, start: Pos, end: Pos) -> Text {
        if start.line == end.line {
            return self.lines[start.line][start.index..end.index].to_vec();
        }
        let mut out = self.lines[start.line][start.index..].to_vec();
        out.extend(self.endings[start.line].text());
        for line in start.line + 1..end.line {
            out.extend_from_slice(&self.lines[line]);
            out.extend(self.endings[line].text());
        }
        out.extend_from_slice(&self.lines[end.line][..end.index]);
        out
    }

    // -- the two edits everything else is made of ----------------------------

    /// Put `text` at `at` and return where it ends.
    pub fn insert(&mut self, at: Pos, text: &[Code]) -> Pos {
        let (mut new, mut breaks) = split_text(text);
        let line = &self.lines[at.line];
        let (head, tail) = (line[..at.index].to_vec(), line[at.index..].to_vec());
        if new.len() == 1 {
            let length = new[0].len();
            self.lines[at.line].splice(at.index..at.index, new.remove(0));
            return Pos::new(at.line, at.index + length);
        }
        let last_ending = self.endings[at.line];
        let count = new.len();
        let end = Pos::new(at.line + count - 1, new[count - 1].len());
        new[0].splice(0..0, head);
        new[count - 1].extend(tail);
        breaks[count - 1] = last_ending;
        self.lines.splice(at.line..=at.line, new);
        self.endings.splice(at.line..=at.line, breaks);
        end
    }

    /// Take out what lies between `start` and `end`, and return it.
    pub fn delete(&mut self, start: Pos, end: Pos) -> Text {
        let removed = self.text(start, end);
        if start.line == end.line {
            self.lines[start.line].drain(start.index..end.index);
            return removed;
        }
        let mut joined = self.lines[start.line][..start.index].to_vec();
        joined.extend_from_slice(&self.lines[end.line][end.index..]);
        let ending = self.endings[end.line];
        self.lines.splice(start.line..=end.line, [joined]);
        self.endings.splice(start.line..=end.line, [ending]);
        removed
    }
}
