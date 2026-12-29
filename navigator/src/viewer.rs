//! What F3 shows, before anything paints it: DOS Navigator's `TFileViewer` model.
//!
//! `FVIEWER.PAS` kept a 32K window onto the file and walked it with `Seek`,
//! `MakeLines`, `CountUp` and `CountDown`; this module is those four and
//! `SearchFileStr`, with no widget in it, so every rule about where a line
//! starts can be tested without a screen.
//!
//! **Positions are byte offsets**, as they were in DN: a view's top is the
//! offset of the first line it shows, never a line number, so opening a
//! gigabyte costs nothing and the scroll bar's value is simply how far into the
//! file the view is.  A line number would need the whole file counted first.
//! Offsets are `i64`, since the arithmetic steps back past the start and
//! clamps, as Python's ints do.
//!
//! **The file is read with `pread` (`FileExt::read_at`), not mapped.**  A
//! mapping would give a search the whole file for free, and a log truncated
//! while it is mapped then kills Navigator with `SIGBUS` on the next repaint.
//! A cache of fixed chunks costs a copy and cannot crash.
//!
//! **Text is UTF-8 and an undecodable byte is CP437.**  That is to say, a
//! byte that is not part of a valid sequence is drawn as the glyph DOS
//! Navigator would have drawn for it -- and so is a control character, which
//! DN drew from the same font -- so a binary looks the way it did in 1995 and
//! a UTF-8 file looks the way it does in a terminal.
//!
//! **The search is matched by hand.**  Python compiles a bytes regular
//! expression; no allowed crate has one, and the pattern is only ever a
//! sequence of per-character alternatives with an optional word boundary at
//! each end, which [`SearchPattern`] matches directly, finding what Python's
//! `re` finds (leftmost first, and non-overlapping going backward).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use navkit::screen::char_width;

/// How much the cache reads at once, and how many such chunks it keeps.
pub const CHUNK: i64 = 64 * 1024;
pub const CACHED_CHUNKS: usize = 32;

/// The longest line the viewer will look for the end of.  DN's
/// `Lines[].Len` was a byte, so an unwrapped line was cut into 255-byte
/// pieces; this is the same cut made for a modern screen, and what stops a
/// minified megabyte on one line from being scanned whole for every row
/// painted.
pub const LINE_LIMIT: i64 = 64 * 1024;

/// How far back a line start is looked for before giving up and cutting.
/// Past this a line longer than `LINE_LIMIT` is still cut into pieces, but
/// the pieces going up need not line up with the ones coming down.
pub const BACK_LIMIT: i64 = 16 * LINE_LIMIT;

/// How much a search reads between two looks at whether it should stop.
pub const SEARCH_WINDOW: i64 = 1024 * 1024;

/// What a regular file reporting size 0 -- `/proc`, `/sys` -- is read up to.
pub const UNSIZED_LIMIT: usize = 16 * 1024 * 1024;

/// Tabs stop every eight columns, as `MoveStr`'s `and dx,7` had them.
pub const TAB: usize = 8;

/// What DN's filter puts in place of a byte it hides.
pub const FILTERED: char = '·';

/// The three filters F6 cycles, by the tag the info line gives each.  DN's
/// third was `{32-255}`, every byte of a one-byte code page but the
/// controls; in UTF-8 that is every printable character, and says so.
pub const FILTER_TAGS: [&str; 3] = ["", "{ASCII}", "{Printable}"];

/// The glyphs code page 437 puts at 0x00 to 0x1F.  0x00 is a blank on a VGA.
const CP437_LOW: [char; 32] = [
    ' ', '☺', '☻', '♥', '♦', '♣', '♠', '•', '◘', '○', '◙', '♂', '♀', '♪', '♫', '☼', '►', '◄', '↕',
    '‼', '¶', '§', '▬', '↨', '↑', '↓', '→', '←', '∟', '↔', '▲', '▼',
];

/// Code page 437 from 0x80 up: Python's `cp437` codec.
const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

/// The glyph a VGA in code page 437 shows for `byte`.
pub fn cp437(byte: u8) -> char {
    match byte {
        0..0x20 => CP437_LOW[byte as usize],
        0x7F => '⌂',
        0x80.. => CP437_HIGH
            .chars()
            .nth((byte - 0x80) as usize)
            .expect("128 glyphs"),
        _ => byte as char,
    }
}

/// One screen row of text: its cells, the bytes it covers, and what follows.
///
/// `cells` is one entry per *column*: a character and the offset of the byte
/// it came from.  A wide character is followed by `(None, offset)`, the
/// column it covers (Python's `""`), and a tab by as many blanks as it
/// expands to -- so scrolling sideways is a slice, and a search hit is found
/// by offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub cells: Vec<(Option<char>, i64)>,
    pub start: i64,
    pub next: i64,
}

impl Line {
    /// What the row shows, a wide character's second column left out.
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.cells.iter().filter_map(|(char, _)| *char).collect()
    }
}

/// Where the cached chunks are kept, oldest first.
#[derive(Default)]
struct Chunks {
    order: VecDeque<(i64, Arc<[u8]>)>,
}

impl Chunks {
    fn get(&mut self, index: i64) -> Option<Arc<[u8]>> {
        let at = self.order.iter().position(|(i, _)| *i == index)?;
        let entry = self.order.remove(at).expect("found");
        let chunk = entry.1.clone();
        self.order.push_back(entry);
        Some(chunk)
    }

    fn put(&mut self, index: i64, chunk: Arc<[u8]>) {
        self.order.push_back((index, chunk));
        if self.order.len() > CACHED_CHUNKS {
            self.order.pop_front();
        }
    }
}

/// A file, read in cached chunks, and walked in lines.
///
/// Its methods take `&self`, since a widget paints from `&self`: the
/// descriptor, the cache and the remembered line end sit in cells.
pub struct ViewSource {
    pub path: PathBuf,
    pub size: i64,
    file: RefCell<Option<File>>,
    chunks: RefCell<Chunks>,
    /// The whole file, for one that reported no size.
    data: Option<Arc<Vec<u8>>>,
    eol_cache: Cell<Option<(i64, i64, i64)>>,
}

impl std::fmt::Debug for ViewSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ViewSource")
            .field("path", &self.path)
            .field("size", &self.size)
            .finish()
    }
}

impl ViewSource {
    /// Open `path`.  Anything but a regular file is refused: a fifo would
    /// block the loop on the first read, a device might never end, and DN
    /// refused anything that was not a file as well.
    pub fn new(path: impl AsRef<Path>) -> io::Result<ViewSource> {
        let path = path.as_ref().to_path_buf();
        let info = std::fs::metadata(&path)?;
        if !info.is_file() {
            let kind = if info.is_dir() {
                io::ErrorKind::IsADirectory
            } else {
                io::ErrorKind::InvalidInput
            };
            return Err(io::Error::new(kind, "Not a regular file"));
        }
        let mut source = ViewSource {
            path,
            size: info.len() as i64,
            file: RefCell::new(None),
            chunks: RefCell::new(Chunks::default()),
            data: None,
            eol_cache: Cell::new(None),
        };
        source.open()?;
        if source.size == 0 {
            // /proc and /sys report nothing and produce plenty.
            let data = source.read_all()?;
            source.size = data.len() as i64;
            source.data = Some(Arc::new(data));
        }
        Ok(source)
    }

    // -- reading ------------------------------------------------------------

    fn open(&self) -> io::Result<()> {
        let mut file = self.file.borrow_mut();
        if file.is_none() {
            *file = Some(File::open(&self.path)?);
        }
        Ok(())
    }

    /// Let the file go.  A later read opens it again.
    pub fn close(&self) {
        *self.file.borrow_mut() = None;
        *self.chunks.borrow_mut() = Chunks::default();
    }

    fn read_all(&self) -> io::Result<Vec<u8>> {
        self.open()?;
        let mut file = self.file.borrow_mut();
        let file = file.as_mut().expect("opened");
        let mut data = Vec::new();
        file.take(UNSIZED_LIMIT as u64).read_to_end(&mut data)?;
        Ok(data)
    }

    fn chunk(&self, index: i64) -> Arc<[u8]> {
        if let Some(chunk) = self.chunks.borrow_mut().get(index) {
            return chunk;
        }
        let mut buffer = vec![0; CHUNK as usize];
        let count = if self.open().is_ok() {
            let file = self.file.borrow();
            let file = file.as_ref().expect("opened");
            file.read_at(&mut buffer, (index * CHUNK) as u64)
                .unwrap_or(0)
        } else {
            0
        };
        buffer.truncate(count);
        let chunk: Arc<[u8]> = buffer.into();
        self.chunks.borrow_mut().put(index, chunk.clone());
        chunk
    }

    /// Up to `count` bytes at `offset`, never past the size taken at open.
    ///
    /// Short if the file shrank since: a truncated log shows what is left
    /// rather than failing, which is the other half of not mapping it.
    pub fn read(&self, offset: i64, count: i64) -> Vec<u8> {
        let offset = offset.max(0);
        let count = count.min(self.size - offset);
        if count <= 0 {
            return Vec::new();
        }
        if let Some(data) = &self.data {
            let end = ((offset + count) as usize).min(data.len());
            return data[(offset as usize).min(end)..end].to_vec();
        }
        let (first, last) = (offset / CHUNK, (offset + count - 1) / CHUNK);
        let mut data = Vec::with_capacity(count as usize);
        for index in first..=last {
            data.extend_from_slice(&self.chunk(index));
        }
        let start = ((offset - first * CHUNK) as usize).min(data.len());
        let end = (start + count as usize).min(data.len());
        data[start..end].to_vec()
    }

    // -- lines --------------------------------------------------------------

    /// Where the line holding `offset` ends, and where the next one starts.
    ///
    /// The end is the terminator's offset, or `LINE_LIMIT` past the line's
    /// start, or the end of the file.  Remembered for the last line asked
    /// about, because a wrapped line asks once per row.
    fn eol(&self, offset: i64) -> (i64, i64) {
        // At the end itself only when a terminator is there: at a cut, the
        // end of one piece is the start of the next, which has its own end.
        if let Some((start, end, next)) = self.eol_cache.get()
            && start <= offset
            && (offset < end || (offset == end && next > end))
        {
            return (end, next);
        }
        let limit = self.size.min(offset + LINE_LIMIT);
        let mut position = offset;
        while position < limit {
            let block = self.read(position, 4096.min(limit - position));
            if block.is_empty() {
                break;
            }
            if let Some(at) = block.iter().position(|&b| b == b'\r' || b == b'\n') {
                let eol = position + at as i64;
                let follow = self.read(eol, 2);
                let next = eol + if follow == b"\r\n" { 2 } else { 1 };
                self.eol_cache.set(Some((offset, eol, next)));
                return (eol, next);
            }
            position += block.len() as i64;
        }
        self.eol_cache.set(Some((offset, limit, limit)));
        (limit, limit)
    }

    /// The row that starts at `offset`, or `None` past the end.
    ///
    /// With `width` the row is wrapped at that many columns; without, it runs
    /// to the end of its line, and `max_cols` stops the decoding once that
    /// many columns are known -- what a screen needs, when the rest would
    /// only be clipped.
    pub fn line(
        &self,
        offset: i64,
        width: Option<usize>,
        filter: u8,
        max_cols: Option<usize>,
    ) -> Option<Line> {
        if offset >= self.size {
            return None;
        }
        let (eol, next) = self.eol(offset);
        let data = self.read(offset, eol - offset);
        let mut cells = Vec::new();
        let max_cols = if width.is_some() { None } else { max_cols };
        let stop = decode_cells(&data, offset, &mut cells, filter, width, max_cols);
        if width.is_some() && stop < eol {
            // A character wider than the whole row still has to be passed,
            // or the viewer would stand on it forever.
            return Some(Line {
                cells,
                start: offset,
                next: stop.max(offset + 1),
            });
        }
        Some(Line {
            cells,
            start: offset,
            next: next.max(offset + 1),
        })
    }

    /// Where the row before the one starting at `offset` starts.
    ///
    /// DN's `ScrollUp`: back past the terminator ending the previous line,
    /// back again to the one before *that*, and then -- when wrapping -- walk
    /// forward row by row from the hard line start and keep the last row
    /// that starts before `offset`.
    pub fn prev_line_start(&self, offset: i64, width: Option<usize>) -> i64 {
        if offset <= 0 {
            return 0;
        }
        let offset = offset.min(self.size);
        let mut end = offset;
        let tail = if end >= 2 {
            self.read(end - 2, 2)
        } else {
            self.read(0, end)
        };
        if tail.ends_with(b"\r\n") {
            end -= 2;
        } else if tail.ends_with(b"\n") || tail.ends_with(b"\r") {
            end -= 1;
        }
        let mut hard = self.hard_start(end);
        if end > hard {
            // Line up with the pieces a line longer than LINE_LIMIT was cut
            // into coming down.
            hard += (end - 1 - hard) / LINE_LIMIT * LINE_LIMIT;
        }
        let mut start = hard;
        loop {
            match self.line(start, width, 0, Some(1)) {
                Some(row) if row.next < offset && row.next > start => start = row.next,
                _ => return start,
            }
        }
    }

    /// The offset just after the last line break before `end`.
    fn hard_start(&self, end: i64) -> i64 {
        let low = (end - BACK_LIMIT).max(0);
        let mut position = end;
        while position > low {
            let begin = low.max(position - 4096);
            let block = self.read(begin, position - begin);
            if let Some(at) = block.iter().rposition(|&b| b == b'\n' || b == b'\r') {
                return begin + at as i64 + 1;
            }
            position = begin;
        }
        low
    }

    /// The start of the row holding the byte at `offset`.
    pub fn line_start(&self, offset: i64, width: Option<usize>) -> i64 {
        let offset = offset.min(self.size).max(0);
        if offset == 0 {
            return 0;
        }
        self.prev_line_start(offset + 1, width)
    }

    /// The top that puts the last row of the file on the last screen row.
    pub fn last_page_top(&self, rows: i32, width: Option<usize>) -> i64 {
        let mut top = self.size;
        for _ in 0..rows.max(1) {
            if top <= 0 {
                return 0;
            }
            top = self.prev_line_start(top, width);
        }
        top
    }

    // -- searching ----------------------------------------------------------

    /// What a search thread needs of this file: its path and size, or its
    /// bytes when it reported no size.  `Send`, where the source is not.
    pub fn finder(&self) -> Finder {
        Finder {
            path: self.path.clone(),
            size: self.size,
            data: self.data.clone(),
            #[cfg(test)]
            delay: SEARCH_DELAY.with(|slot| slot.borrow().clone()),
        }
    }

    /// The first match at or after `start`, or the last one before it: see
    /// [`Finder::find`].  What Python's tests call; the viewer searches
    /// through a [`Finder`], on a thread.
    #[cfg(test)]
    pub fn find(
        &self,
        pattern: &SearchPattern,
        start: i64,
        backward: bool,
        span: i64,
        job: Option<&SearchJob>,
    ) -> Option<(i64, i64)> {
        self.finder().find(pattern, start, backward, span, job)
    }
}

/// A file as a search reads it: on its own descriptor and with no cache,
/// since it runs on a thread while the loop goes on painting through the
/// viewer's.
#[derive(Clone)]
pub struct Finder {
    pub path: PathBuf,
    pub size: i64,
    data: Option<Arc<Vec<u8>>>,
    /// What the test that made it does before the search runs.
    #[cfg(test)]
    delay: Option<SearchDelay>,
}

/// A test's slow disk: run on the search's thread before it looks, with the
/// job and the file's size -- Python's tests monkeypatch `_find` instead.
#[cfg(test)]
pub type SearchDelay = Arc<dyn Fn(&SearchJob, i64) + Send + Sync>;

#[cfg(test)]
thread_local! {
    static SEARCH_DELAY: RefCell<Option<SearchDelay>> = const { RefCell::new(None) };
}

/// Slow every search a viewer on this thread starts from now on.
#[cfg(test)]
pub fn slow_searches(delay: SearchDelay) {
    SEARCH_DELAY.with(|slot| *slot.borrow_mut() = Some(delay));
}

impl Finder {
    /// The first match at or after `start`, or the last one before it.
    ///
    /// `span` is the longest a match can be, which is how far consecutive
    /// windows overlap so that none is missed across a boundary.  A byte
    /// before each window is read too, for a whole-word lookbehind to see.
    ///
    /// `job`, when given, is told where the search has got to after every
    /// window and asked whether to stop -- `SearchFileStr`'s gauge and its
    /// `CancelSearch`.  A stopped search answers `None`, and the job says it
    /// was stopped.
    pub fn find(
        &self,
        pattern: &SearchPattern,
        start: i64,
        backward: bool,
        span: i64,
        job: Option<&SearchJob>,
    ) -> Option<(i64, i64)> {
        let own = SearchJob::new();
        let job = job.unwrap_or(&own);
        #[cfg(test)]
        if let Some(delay) = &self.delay {
            delay(job, self.size);
        }
        let file = match &self.data {
            Some(_) => None,
            None => Some(File::open(&self.path).ok()?),
        };
        let size = self.size;
        let read = |offset: i64, count: i64| -> Vec<u8> {
            let offset = offset.max(0);
            match (&self.data, &file) {
                (Some(data), _) => {
                    let start = (offset as usize).min(data.len());
                    let end = (start + count.max(0) as usize).min(data.len());
                    data[start..end].to_vec()
                }
                (None, Some(file)) => {
                    let count = count.min(size - offset).max(0) as usize;
                    let mut buffer = vec![0; count];
                    let read = file.read_at(&mut buffer, offset as u64).unwrap_or(0);
                    buffer.truncate(read);
                    buffer
                }
                (None, None) => Vec::new(),
            }
        };
        self.find_with(&read, pattern, start, backward, span, job)
    }

    /// Python's `_find`: the windows, over whatever `read` reads.  A test
    /// slows it down by wrapping it.
    pub fn find_with(
        &self,
        read: &dyn Fn(i64, i64) -> Vec<u8>,
        pattern: &SearchPattern,
        start: i64,
        backward: bool,
        span: i64,
        job: &SearchJob,
    ) -> Option<(i64, i64)> {
        let window = SEARCH_WINDOW;
        if !backward {
            let mut position = start.max(0);
            while position < self.size {
                job.set_position(position);
                if job.is_stopped() {
                    return None;
                }
                let lead = i64::from(position > 0);
                let data = read(position - lead, window + span + lead);
                if let Some((at, length)) = pattern.search(&data, lead as usize)
                    && (at as i64) - lead < window
                {
                    return Some((position - lead + at as i64, length as i64));
                }
                position += window;
            }
            return None;
        }
        let mut position = start.min(self.size);
        while position > 0 {
            job.set_position(position);
            if job.is_stopped() {
                return None;
            }
            let low = (position - window).max(0);
            let lead = i64::from(low > 0);
            let data = read(low - lead, position - low + span + lead);
            let mut found = None;
            for (at, length) in pattern.find_iter(&data, lead as usize) {
                if low - lead + at as i64 >= position {
                    break;
                }
                found = Some((at, length));
            }
            if let Some((at, length)) = found {
                return Some((low - lead + at as i64, length as i64));
            }
            position = low;
        }
        None
    }
}

/// A running search, as the loop and the thread doing it both see it.
///
/// The thread writes `position` and reads `stopped`; the loop does the
/// reverse.  Two atomics are all that cross, so there is nothing to lock --
/// and nothing reactive, which is the loop's alone.  Clones share them.
#[derive(Debug, Clone, Default)]
pub struct SearchJob {
    position: Arc<AtomicI64>,
    stop: Arc<AtomicBool>,
}

impl SearchJob {
    pub fn new() -> SearchJob {
        SearchJob::default()
    }

    pub fn position(&self) -> i64 {
        self.position.load(Ordering::Relaxed)
    }

    pub fn set_position(&self, position: i64) {
        self.position.store(position, Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// Append the columns `data` paints to `cells`; return the offset reached.
///
/// `base` is the offset of `data[0]` in the file.  Decoding stops early --
/// and the offset returned says where -- when the next character would not
/// fit in `width` columns, or once `max_cols` columns are known.
pub fn decode_cells(
    data: &[u8],
    base: i64,
    cells: &mut Vec<(Option<char>, i64)>,
    filter: u8,
    width: Option<usize>,
    max_cols: Option<usize>,
) -> i64 {
    let (mut i, n) = (0usize, data.len());
    while i < n {
        let column = cells.len();
        if max_cols.is_some_and(|most| column >= most) {
            break;
        }
        let at = base + i as i64;
        let byte = data[i];
        if byte < 0x80 {
            if byte == 0x09 {
                let mut count = TAB - column % TAB;
                if let Some(width) = width {
                    count = count.min(width.saturating_sub(column).max(1));
                    if column >= width {
                        break;
                    }
                }
                cells.extend(std::iter::repeat_n((Some(' '), at), count));
            } else {
                let control = byte < 0x20 || byte == 0x7F;
                let mut char = if control { cp437(byte) } else { byte as char };
                if filter != 0 && control {
                    char = FILTERED;
                }
                if width.is_some_and(|width| column + 1 > width) {
                    break;
                }
                cells.push((Some(char), at));
            }
            i += 1;
            continue;
        }
        let length = match byte {
            0xF0.. => 4,
            0xE0.. => 3,
            0xC0.. => 2,
            _ => 1,
        };
        let decoded = if length > 1 {
            data.get(i..i + length)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .and_then(|text| text.chars().next())
        } else {
            None
        };
        let (char, columns, length) = match decoded {
            // Not UTF-8: the byte on its own, as DN's font drew it.
            None => (if filter == 1 { FILTERED } else { cp437(byte) }, 1, 1),
            Some(_) if filter == 1 => (FILTERED, 1, length),
            Some(char) => match char_width(char) {
                // A C1 control has no column and is no accent: DN's dot.
                0 if (0x80..0xA0).contains(&(char as u32)) => (FILTERED, 1, length),
                // No column of its own, and navkit paints one character
                // per cell: the accent is dropped rather than given a
                // column it never had.
                0 => {
                    i += length;
                    continue;
                }
                columns => (char, columns as usize, length),
            },
        };
        if width.is_some_and(|width| column + columns > width) {
            break;
        }
        cells.push((Some(char), at));
        if columns == 2 {
            cells.push((None, at));
        }
        i += length;
    }
    base + i as i64
}

// -- hex and dump -----------------------------------------------------------

/// Bytes per row in hex mode: DN's `HexPos := (Size.X-12) div 4`.
pub fn hex_row_bytes(width: i32) -> i64 {
    i64::from((width - 12).div_euclid(4)).max(1)
}

/// Bytes per row in dump mode: `((Size.X-9) div 16)*16`, and 16 at least.
pub fn dump_row_bytes(width: i32) -> i64 {
    (i64::from((width - 9).div_euclid(16)) * 16).max(16)
}

/// The character column of a hex row: `DumpStr`'s rules.
pub fn hex_char(byte: u8, filter: u8) -> char {
    if byte == 0 {
        return '.';
    }
    if filter != 0 && (byte < 0x20 || (filter == 1 && byte >= 0x80)) {
        return FILTERED;
    }
    cp437(byte)
}

/// A dump row's character: `XDumpStr`, which leaves 0 to the font.
pub fn dump_char(byte: u8, filter: u8) -> char {
    if filter != 0 && (byte < 0x20 || (filter == 1 && byte >= 0x80)) {
        return FILTERED;
    }
    cp437(byte)
}

/// `AAAAAAAA: 4F 5A ... │ OZ...` -- `DumpStr`, padded to a full row.
pub fn hex_row(data: &[u8], address: i64, per_row: i64, filter: u8) -> String {
    let pairs: String = data.iter().map(|byte| format!("{byte:02X} ")).collect();
    let chars: String = data.iter().map(|&byte| hex_char(byte, filter)).collect();
    format!(
        "{:08X}: {pairs:<width$}│ {chars}",
        address & 0xFFFF_FFFF,
        width = (per_row * 3).max(0) as usize
    )
}

/// `AAAAAAAA text...` -- `XDumpStr`.
pub fn dump_row(data: &[u8], address: i64, filter: u8) -> String {
    let chars: String = data.iter().map(|&byte| dump_char(byte, filter)).collect();
    format!("{:08X} {chars}", address & 0xFFFF_FFFF)
}

/// Where the hex pairs of a row begin.
pub const HEX_PAIRS_AT: i32 = 10;

/// Where the characters of a hex row begin.
pub fn hex_chars_at(per_row: i64) -> i32 {
    HEX_PAIRS_AT + per_row as i32 * 3 + 2
}

/// Where the characters of a dump row begin.
pub const DUMP_CHARS_AT: i32 = 9;

// -- the search pattern -------------------------------------------------------

/// What is part of a word, for *Whole words*: an ASCII letter, digit or
/// underscore, or any byte of a UTF-8 sequence.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// Where Python's `str.casefold` gives a single character that `lower`
/// does not.  The Cherokee letters fold to their capitals, which `upper`
/// already adds, so only these are left.
const CASEFOLD: [(char, char); 21] = [
    ('µ', 'μ'),
    ('ſ', 's'),
    ('\u{345}', 'ι'),
    ('ς', 'σ'),
    ('ϐ', 'β'),
    ('ϑ', 'θ'),
    ('ϕ', 'φ'),
    ('ϖ', 'π'),
    ('ϰ', 'κ'),
    ('ϱ', 'ρ'),
    ('ϵ', 'ε'),
    ('ᲀ', 'в'),
    ('ᲁ', 'д'),
    ('ᲂ', 'о'),
    ('ᲃ', 'с'),
    ('ᲄ', 'т'),
    ('ᲅ', 'т'),
    ('ᲆ', 'ъ'),
    ('ᲇ', 'ѣ'),
    ('ᲈ', 'ꙋ'),
    ('ẛ', 'ṡ'),
];

/// The single character a case mapping gives, or none when it gives more.
fn single(mut mapped: impl Iterator<Item = char>) -> Option<char> {
    let first = mapped.next()?;
    mapped.next().is_none().then_some(first)
}

/// A search for one text in UTF-8 bytes: per character, the encodings it may
/// take, and whether the match must stand alone as a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPattern {
    parts: Vec<Vec<Vec<u8>>>,
    words: bool,
}

impl SearchPattern {
    /// The length of a match at `at`, if one starts there.
    ///
    /// The encodings of one character are distinct UTF-8 sequences, and no
    /// such sequence is a prefix of another, so at most one of them matches
    /// and there is nothing to backtrack over.
    fn match_at(&self, data: &[u8], at: usize) -> Option<usize> {
        if self.words && at > 0 && is_word(data[at - 1]) {
            return None;
        }
        let mut position = at;
        for part in &self.parts {
            let encoded = part
                .iter()
                .find(|encoded| data[position..].starts_with(encoded))?;
            position += encoded.len();
        }
        if self.words && position < data.len() && is_word(data[position]) {
            return None;
        }
        Some(position - at)
    }

    /// The first match from `from` on, as `(start, length)`: `re.search`.
    pub fn search(&self, data: &[u8], from: usize) -> Option<(usize, usize)> {
        (from..=data.len()).find_map(|at| self.match_at(data, at).map(|length| (at, length)))
    }

    /// Every match from `from` on, none overlapping the one before:
    /// `re.finditer`.
    pub fn find_iter<'a>(
        &'a self,
        data: &'a [u8],
        from: usize,
    ) -> impl Iterator<Item = (usize, usize)> + 'a {
        let mut position = from;
        std::iter::from_fn(move || {
            if position > data.len() {
                return None;
            }
            let (at, length) = self.search(data, position)?;
            position = at + length.max(1);
            Some((at, length))
        })
    }
}

/// A pattern finding `text` in UTF-8, and the longest match it can make.
///
/// Each character becomes the alternation of its case variants' encodings,
/// so *Case sensitive* off finds `Ä` for `ä` too -- which a case-blind
/// comparison of bytes would not, knowing only ASCII.
pub fn compile_search(text: &str, case: bool, words: bool) -> (SearchPattern, i64) {
    let mut parts = Vec::new();
    let mut span = 0;
    for char in text.chars() {
        let mut variants = vec![char];
        if !case {
            let folded = CASEFOLD
                .iter()
                .find(|(from, _)| *from == char)
                .map(|(_, to)| *to)
                .or_else(|| single(char.to_lowercase()));
            variants.extend(single(char.to_lowercase()));
            variants.extend(single(char.to_uppercase()));
            variants.extend(folded);
        }
        let mut encoded: Vec<Vec<u8>> = variants
            .iter()
            .map(|variant| variant.to_string().into_bytes())
            .collect();
        encoded.sort();
        encoded.dedup();
        span += encoded.iter().map(Vec::len).max().unwrap_or(0) as i64;
        parts.push(encoded);
    }
    (SearchPattern { parts, words }, span.max(1))
}

/// `12,345`: DN's `FStr`.
pub fn group_digits(number: i64) -> String {
    let digits = number.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if number < 0 {
        out.insert(0, '-');
    }
    out
}

// -- the last search ----------------------------------------------------------

/// What the *Find* dialog asked for: DN's `TViewSearch` record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewSearch {
    pub what: String,
    pub case: bool,
    pub words: bool,
    pub backward: bool,
}

impl ViewSearch {
    /// Looking for `what`, every switch off.
    #[cfg(test)]
    pub fn new(what: impl Into<String>) -> ViewSearch {
        ViewSearch {
            what: what.into(),
            ..ViewSearch::default()
        }
    }

    pub fn compile(&self) -> (SearchPattern, i64) {
        compile_search(&self.what, self.case, self.words)
    }
}

thread_local! {
    static LAST_SEARCH: RefCell<Option<ViewSearch>> = const { RefCell::new(None) };
}

/// Run on the opening thread before a file is opened for a viewer, with its
/// path: a test's slow disk, where Python's tests monkeypatch `ViewSource`.
pub type BeforeOpen = Arc<dyn Fn(&Path) + Send + Sync>;

thread_local! {
    static BEFORE_OPEN: RefCell<Option<BeforeOpen>> = const { RefCell::new(None) };
}

/// Slow every opening a viewer on this thread starts from now on.
#[cfg(test)]
pub fn slow_openings(before: BeforeOpen) {
    BEFORE_OPEN.with(|slot| *slot.borrow_mut() = Some(before));
}

/// What opens `path` as a [`ViewSource`] on another thread: taken on the
/// loop's, where a test's [`BeforeOpen`] is, and run on the thread that
/// waits for the disk.
pub fn opener(path: &Path) -> impl FnOnce() -> io::Result<ViewSource> + Send + 'static {
    let before = BEFORE_OPEN.with(|slot| slot.borrow().clone());
    let path = path.to_path_buf();
    move || {
        if let Some(before) = before {
            before(&path);
        }
        ViewSource::new(path)
    }
}

/// The last search, shared by every viewer as DN's `SearchString` was, so
/// Shift+F7 in a new viewer finds what F7 asked for in the last one.
///
/// Python's module-level `last_search`.  The thread's, as `history::shared`
/// is: the application runs on one thread, and each test has its own.
pub fn last_search() -> Option<ViewSearch> {
    LAST_SEARCH.with(|last| last.borrow().clone())
}

pub fn set_last_search(search: Option<ViewSearch>) {
    LAST_SEARCH.with(|last| *last.borrow_mut() = search);
}
