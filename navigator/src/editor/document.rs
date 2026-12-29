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

use crate::job::{FileError, FileJob};

/// How much of a file is read at a time: large, so a read is a handful of
/// system calls, and the work per byte stays in tight loops.
pub const READ_CHUNK: usize = 4 << 20;

/// What a line costs in memory beyond its characters: its `Vec`'s header
/// and its slot in `endings`.  Python counts CPython's string headers.
pub const LINE_COST: u64 = 25;

/// What a character costs: a [`Code`] is four bytes.
pub const CODE_COST: u64 = 4;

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

/// The terminator used most; a tie goes to the one met first, as
/// `Counter.most_common` keeps insertion order.
fn most_used(counts: &[(Ending, usize)]) -> Ending {
    let mut newline = DEFAULT_NEWLINE;
    let mut most = 0;
    for &(ending, count) in counts {
        if count > most {
            (newline, most) = (ending, count);
        }
    }
    newline
}

/// Count `endings` into `counts`, in the order first met.
fn count_endings(counts: &mut Vec<(Ending, usize)>, endings: &[Ending]) {
    for &ending in endings.iter().filter(|&&ending| ending != Ending::Nothing) {
        match counts.iter_mut().find(|(seen, _)| *seen == ending) {
            Some((_, count)) => *count += 1,
            None => counts.push((ending, 1)),
        }
    }
}

/// A text read a chunk at a time into lines and their terminators.
///
/// Gives exactly what [`Document::from_bytes`] gives for the whole, however
/// the bytes are cut.  Each chunk is taken up to its last line break -- a CR
/// or LF byte is never part of a UTF-8 sequence, so a run of whole lines
/// decodes as its lines would one by one -- and what follows the break waits
/// for the next chunk.  **A CR at a chunk's very end waits too**, since the
/// LF that would make it one CRLF may be the next chunk's first byte: DN's
/// `ReadBlock` stepped its file back one byte for the same CR.
#[derive(Default)]
pub struct LineReader {
    lines: Vec<Text>,
    endings: Vec<Ending>,
    counts: Vec<(Ending, usize)>,
    /// Bytes after the last break taken, not yet decoded.
    pending: Vec<u8>,
    /// The decoded characters.
    codes: u64,
}

impl LineReader {
    pub fn new() -> LineReader {
        LineReader::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let end = chunk.len() - usize::from(chunk.ends_with(b"\r"));
        let Some(cut) = chunk[..end]
            .iter()
            .rposition(|&byte| byte == b'\n' || byte == b'\r')
        else {
            self.pending.extend_from_slice(chunk);
            return;
        };
        let mut head = std::mem::take(&mut self.pending);
        head.extend_from_slice(&chunk[..=cut]);
        self.pending = chunk[cut + 1..].to_vec();
        let (mut pieces, mut endings) = split_units(&head, b'\r', b'\n');
        // The empty piece after the break the head ends with.
        pieces.pop();
        endings.pop();
        self.take(pieces, endings);
    }

    /// The document, with whatever followed the last break as its last line.
    pub fn finish(mut self) -> Document {
        let pending = std::mem::take(&mut self.pending);
        let (pieces, endings) = split_units(&pending, b'\r', b'\n');
        self.take(pieces, endings);
        Document {
            newline: most_used(&self.counts),
            lines: self.lines,
            endings: self.endings,
        }
    }

    fn take(&mut self, pieces: Vec<&[u8]>, endings: Vec<Ending>) {
        for piece in pieces {
            let line = decode(piece);
            self.codes += line.len() as u64;
            self.lines.push(line);
        }
        count_endings(&mut self.counts, &endings);
        self.endings.extend(endings);
    }

    /// Roughly what the text read so far takes in memory, in bytes.
    pub fn estimate(&self) -> u64 {
        self.codes * CODE_COST + self.pending.len() as u64 + LINE_COST * self.lines.len() as u64
    }
}

/// `lines` and their `endings` as bytes, `step` lines to a chunk: a save's.
/// A `job` sees `position` as the lines done so far.
pub fn encode_lines<'a>(
    lines: &'a [Text],
    endings: &'a [Ending],
    job: Option<&'a FileJob>,
    step: usize,
) -> impl Iterator<Item = Vec<u8>> + 'a {
    let step = step.max(1);
    (0..lines.len()).step_by(step).map(move |start| {
        let stop = (start + step).min(lines.len());
        let mut out = Vec::new();
        for (line, ending) in lines[start..stop].iter().zip(&endings[start..stop]) {
            encode_into(line, &mut out);
            out.extend_from_slice(ending.bytes());
        }
        if let Some(job) = job {
            job.set_position(stop as i64);
        }
        out
    })
}

/// How many lines a save encodes at a time: Python's `step`.
pub const ENCODE_STEP: usize = 65536;

/// `path`'s text as one run, line breaks and all: ^K R's block.  Read as
/// [`read_document`] reads, a chunk at a time.
pub fn read_text(
    path: &Path,
    job: Option<&FileJob>,
    chunk: usize,
    budget: Option<u64>,
) -> Result<Text, FileError> {
    let document = read_document(path, job, chunk, budget)?;
    let mut out = Vec::new();
    for (line, ending) in document.lines.into_iter().zip(document.endings) {
        out.extend(line);
        out.extend(ending.text());
    }
    Ok(out)
}

/// Refuse anything that is not a regular file, before it is opened -- so a
/// FIFO cannot hang the reader on `open`.  Answers its size.
fn regular_size(path: &Path) -> io::Result<u64> {
    let info = std::fs::metadata(path)?;
    if !info.is_file() {
        let kind = if info.is_dir() {
            io::ErrorKind::IsADirectory
        } else {
            io::ErrorKind::InvalidInput
        };
        return Err(io::Error::new(kind, "Not a regular file"));
    }
    Ok(info.len())
}

/// Read `path` a chunk at a time, for a thread to do while the loop paints.
///
/// Refuses anything that is not a regular file.  A `job` sees `total` and
/// `position` as bytes, and a stop between two chunks ends the read as
/// [`FileError::Stopped`].  With a `budget` in bytes it answers
/// [`FileError::NotEnoughMemory`] rather than go past it, as DN's
/// `ReadBlock` checked `MemAvail`: at once, for a file larger than the
/// budget; after each chunk, for a text whose lines so far say the whole will
/// not fit; and for what was read, for a file whose size said nothing
/// (`/proc`) or whose tail is denser.
pub fn read_document(
    path: &Path,
    job: Option<&FileJob>,
    chunk: usize,
    budget: Option<u64>,
) -> Result<Document, FileError> {
    let size = regular_size(path)?;
    if budget.is_some_and(|budget| size > budget) {
        return Err(FileError::NotEnoughMemory);
    }
    if let Some(job) = job {
        job.set_total(size as i64);
        job.set_position(0);
    }
    let mut reader = LineReader::new();
    let mut done = 0u64;
    let mut file = File::open(path)?;
    let mut buffer = vec![0; chunk.max(1)];
    loop {
        if job.is_some_and(|job| job.is_stopped()) {
            return Err(FileError::Stopped);
        }
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        reader.feed(&buffer[..read]);
        done += read as u64;
        if let Some(job) = job {
            job.set_position(done as i64);
        }
        if let Some(budget) = budget {
            let estimate = reader.estimate();
            let projected = u128::from(estimate) * u128::from(size) / u128::from(done);
            if estimate > budget || (done < size && projected > u128::from(budget)) {
                return Err(FileError::NotEnoughMemory);
            }
        }
    }
    Ok(reader.finish())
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
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_bytes(data: &[u8]) -> Document {
        let (pieces, endings) = split_units(data, b'\r', b'\n');
        let lines = pieces.into_iter().map(decode).collect();
        let mut counts = Vec::new();
        count_endings(&mut counts, &endings);
        Document {
            lines,
            endings,
            newline: most_used(&counts),
        }
    }

    /// Read `path`.  Refuses anything that is not a regular file.
    ///
    /// A file that does not exist is not refused here in any special way:
    /// the caller decides whether an editor may start one, by its
    /// [`io::ErrorKind::NotFound`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load(path: &Path) -> io::Result<Document> {
        match read_document(path, None, READ_CHUNK, None) {
            Ok(document) => Ok(document),
            Err(FileError::Io(error)) => Err(error),
            // Neither comes without a job and a budget.
            Err(_) => Err(io::Error::other("not read")),
        }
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
