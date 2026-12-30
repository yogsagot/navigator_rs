//! Alt+F7: finding files -- DOS Navigator's `FindFile` and `FindFiles`
//! (FILEFIND.PAS).
//!
//! What is found goes into the active panel as a *Find:* listing
//! (`TFindDrive`, [`FindListing`]): the panel shows the entries found
//! anywhere, each knowing its own directory, sorted and masked as the panel
//! sorts and masks, under `..` that goes back to where the panel was.
//!
//! **What matches** (`SearchData`): a name the *file mask* lets through
//! ([`crate::filetypes::in_filter`], so `*.c;*.h` and `-` work as in a
//! panel), passing *Advanced search*'s dates, sizes and kinds if it is
//! ticked, and holding the *text to find* if there is one -- a directory
//! then never matches.  A directory is walked into with *Recursive search*,
//! whatever its name; never through a symbolic link, and never onto another
//! file system when the scope is a disk.
//!
//! **The scope**, read for POSIX: *Current directory* is the active panel's;
//! *Entire disk* is the file system it is on, from where that is mounted --
//! as DN's was the current drive's root -- not crossing into what is mounted
//! inside it; *All drives* is every file system `/` and the drives under
//! `/mnt`, `/media` and `/run/media` hold, each one alone, so `/proc` and
//! `/sys` are never walked.
//!
//! Departures: the dialog opens on *Recursive search* and *Current
//! directory*, where DN's record started all zeros -- a one-level look at the
//! root; *Advanced search*'s dates are `YYYY-MM-DD [HH:MM]` rather than the
//! country's format, and its four kinds are POSIX's -- executable, symbolic
//! link, hidden (a dot-file) and read-only -- where DN's were the DOS
//! attributes; names are matched case and all, as everywhere in a panel.
//!
//! Python compiles the text into a bytes regex; here it is matched by hand,
//! as Python's `re` reads a bytes pattern: `IGNORECASE` folds ASCII letters
//! only, and a word character is ASCII `[A-Za-z0-9_]`.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use crate::filetypes;
use crate::job::Job;
use crate::widgets::manager::panel::DirEntry;

/// *Scope*'s three, in the dialog's order.
pub const SCOPES: &[&str] = &["disk", "directory", "drives"];

/// *Advanced search*'s kinds, in the dialog's order.
pub const KINDS: &[&str] = &["executable", "symlink", "hidden", "read_only"];

/// How much of a file is read at a time looking for the text.
pub const CHUNK: usize = 1 << 16;

/// `AdvanceSearchData`: limits a match has to be within.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Advanced {
    pub after: Option<f64>,
    pub before: Option<f64>,
    pub greater: Option<u64>,
    pub less: Option<u64>,
    pub kinds: BTreeSet<&'static str>,
}

/// `TFindRec`: what *Find File* asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct FindRequest {
    pub mask: String,
    pub text: String,
    pub advanced: bool,
    pub case: bool,
    pub recursive: bool,
    pub words: bool,
    /// One of [`SCOPES`].
    pub scope: &'static str,
    pub limits: Advanced,
}

impl Default for FindRequest {
    fn default() -> FindRequest {
        FindRequest {
            mask: filetypes::ALL_FILES.to_string(),
            text: String::new(),
            advanced: false,
            case: false,
            recursive: true,
            words: false,
            scope: "directory",
            limits: Advanced::default(),
        }
    }
}

/// `ParseTime`: `YYYY-MM-DD` or `YYYY-MM-DD HH:MM` as a local timestamp, or
/// None -- Python's `strptime(..).timestamp()`.
pub fn parse_time(text: &str) -> Option<f64> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for shape in ["%Y-%m-%d %H:%M", "%Y-%m-%d"] {
        if let Some((date, time)) = navml::datetime::parse(&text, shape) {
            return crate::fileattr::make_time(
                i64::from(date.year),
                i64::from(date.month),
                i64::from(date.day),
                i64::from(time.hour),
                i64::from(time.minute),
                0,
            )
            .map(|stamp| stamp as f64);
        }
    }
    None
}

/// A size in bytes, or None for an empty or unreadable one (DN's `StoI` 0).
/// Saturating past `u64`, where Python's integer has no end.
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let size = text.bytes().fold(0_u64, |size, digit| {
        size.saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'))
    });
    (size != 0).then_some(size)
}

/// What a file has to hold, as `SearchFileStr` looked for it.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPattern {
    needle: Vec<u8>,
    case: bool,
    words: bool,
}

/// A word character of a bytes pattern: `\w` without `re.UNICODE`.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

impl TextPattern {
    /// The bytes of `buffer` at `at` hold the text.
    fn matches_at(&self, buffer: &[u8], at: usize) -> bool {
        let piece = &buffer[at..at + self.needle.len()];
        let same = if self.case {
            piece == self.needle.as_slice()
        } else {
            piece.eq_ignore_ascii_case(&self.needle)
        };
        if !same || !self.words {
            return same;
        }
        // `(?<![\w])` and `(?![\w])`: the buffer's ends count as boundaries.
        let before = at == 0 || !is_word(buffer[at - 1]);
        let end = at + self.needle.len();
        let after = end == buffer.len() || !is_word(buffer[end]);
        before && after
    }

    /// Whether `buffer` holds the text anywhere: `re.search`.
    pub fn search(&self, buffer: &[u8]) -> bool {
        if self.needle.len() > buffer.len() {
            return false;
        }
        (0..=buffer.len() - self.needle.len()).any(|at| self.matches_at(buffer, at))
    }
}

/// What a file has to hold; None for no text.
pub fn text_pattern(text: &str, case: bool, words: bool) -> Option<TextPattern> {
    (!text.is_empty()).then(|| TextPattern {
        needle: text.as_bytes().to_vec(),
        case,
        words,
    })
}

/// Whether the file at `path` holds `pattern`: read a chunk at a time, each
/// overlapping the last by as much as a match and the byte before it span.
pub fn holds(path: &Path, pattern: &TextPattern, job: Option<&FindJob>) -> bool {
    holds_in_chunks(path, pattern, job, CHUNK)
}

/// [`holds`] reading `chunk` bytes at a time: Python's tests set `CHUNK`.
pub fn holds_in_chunks(
    path: &Path,
    pattern: &TextPattern,
    job: Option<&FindJob>,
    chunk: usize,
) -> bool {
    let overlap = pattern.needle.len() + 1;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buffer: Vec<u8> = Vec::new();
    let mut piece = vec![0_u8; chunk.max(1)];
    loop {
        if job.is_some_and(|job| job.is_stopped()) {
            return false;
        }
        let read = match file.read(&mut piece) {
            Ok(0) | Err(_) => return false,
            Ok(read) => read,
        };
        buffer.extend_from_slice(&piece[..read]);
        if pattern.search(&buffer) {
            return true;
        }
        let keep = buffer.len().saturating_sub(overlap);
        buffer.drain(..keep);
    }
}

/// A search under way: what it has found, and where it is looking.  Clones
/// share it; a thread runs the search, the loop reads it.
#[derive(Clone, Default)]
pub struct FindJob {
    job: Job<(), ()>,
    found: Arc<Mutex<Vec<DirEntry>>>,
    directory: Arc<Mutex<String>>,
}

impl std::ops::Deref for FindJob {
    type Target = Job<(), ()>;

    fn deref(&self) -> &Job<(), ()> {
        &self.job
    }
}

impl FindJob {
    pub fn new() -> FindJob {
        FindJob::default()
    }

    /// What has been found so far.
    pub fn found(&self) -> Vec<DirEntry> {
        self.found.lock().expect("the found list").clone()
    }

    pub fn found_count(&self) -> usize {
        self.found.lock().expect("the found list").len()
    }

    /// The directory being looked in.
    pub fn directory(&self) -> String {
        self.directory.lock().expect("the directory").clone()
    }

    fn add(&self, entry: DirEntry) {
        self.found.lock().expect("the found list").push(entry);
    }

    fn look_in(&self, directory: &Path) {
        *self.directory.lock().expect("the directory") = directory.to_string_lossy().into_owned();
    }
}

/// A panel's *Find:* listing (`TFindDrive`): the entries, and what to go
/// back to.
#[derive(Clone, Debug, PartialEq)]
pub struct FindListing {
    pub title: String,
    pub origin: PathBuf,
    pub entries: Vec<DirEntry>,
    /// While the search is still adding to `entries`: the panel shows them as
    /// they are, rather than asking the file system about each again.
    pub live: bool,
    /// The entry the cursor was on when the search began, to go back to.
    pub return_to: Option<String>,
}

/// A [`FindListing`] a panel shows: shared, and equal by identity, as
/// Python compares the object -- the search fills the one the panel holds.
#[derive(Clone, Debug)]
pub struct Found(pub Rc<RefCell<FindListing>>);

impl PartialEq for Found {
    fn eq(&self, other: &Found) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Found {
    pub fn new(listing: FindListing) -> Found {
        Found(Rc::new(RefCell::new(listing)))
    }

    /// Which listing this is, for telling a listing's own re-read from
    /// entering another: Python's `id(found)`.
    pub fn id(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }
}

/// Where a search of `scope` begins, from `start`.
pub fn roots(start: &Path, scope: &str, mounts: &[PathBuf]) -> Vec<PathBuf> {
    match scope {
        "directory" => vec![start.to_path_buf()],
        "disk" => vec![mount_point(start)],
        _ => {
            let mut found = vec![PathBuf::from("/")];
            for place in mounts {
                if !found.contains(place) {
                    found.push(place.clone());
                }
            }
            found
        }
    }
}

/// The directory `path`'s file system is mounted on.
pub fn mount_point(path: &Path) -> PathBuf {
    let Ok(mut path) = std::fs::canonicalize(path) else {
        return path.to_path_buf();
    };
    let Ok(device) = std::fs::metadata(&path).map(|metadata| metadata.dev()) else {
        return path;
    };
    while let Some(parent) = path.parent() {
        match std::fs::metadata(parent) {
            Ok(metadata) if metadata.dev() == device => path = parent.to_path_buf(),
            _ => break,
        }
    }
    path
}

/// Whether an entry is within `limits`.
fn passes(name: &str, info: &std::fs::Metadata, is_link: bool, limits: &Advanced) -> bool {
    let mtime = info.mtime() as f64 + f64::from(info.mtime_nsec() as u32) / 1e9;
    if limits.after.is_some_and(|after| mtime < after) {
        return false;
    }
    if limits.before.is_some_and(|before| mtime > before) {
        return false;
    }
    let is_dir = info.is_dir();
    let size = if is_dir { 0 } else { info.len() };
    if limits.greater.is_some_and(|greater| size < greater) {
        return false;
    }
    if limits.less.is_some_and(|less| size > less) {
        return false;
    }
    if !limits.kinds.is_empty() {
        let mode = info.permissions().mode();
        let mut kinds = BTreeSet::new();
        if !is_dir && info.is_file() && mode & 0o111 != 0 {
            kinds.insert("executable");
        }
        if is_link {
            kinds.insert("symlink");
        }
        if name.starts_with('.') {
            kinds.insert("hidden");
        }
        if mode & 0o200 == 0 {
            kinds.insert("read_only");
        }
        if kinds.is_disjoint(&limits.kinds) {
            return false;
        }
    }
    true
}

/// Walk the scope, adding to `job`'s found list every match, as `make`
/// makes it from `(directory, entry)`.  Ends early when `job` is stopped,
/// and answers what was found.  Touches only the file system: a thread runs
/// it.
pub fn search(
    request: &FindRequest,
    start: &Path,
    make: impl Fn(&Path, &std::fs::DirEntry) -> DirEntry,
    job: &FindJob,
    show_hidden: bool,
    mounts: &[PathBuf],
) -> Vec<DirEntry> {
    let pattern = text_pattern(&request.text, request.case, request.words);
    let none = Advanced::default();
    let limits = if request.advanced {
        &request.limits
    } else {
        &none
    };
    let one_device = request.scope != "directory";
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    for root in roots(start, request.scope, mounts) {
        let Ok(device) = std::fs::metadata(&root).map(|metadata| metadata.dev()) else {
            continue;
        };
        let mut pending = vec![root];
        while let Some(directory) = pending.pop() {
            if job.is_stopped() {
                return job.found();
            }
            job.look_in(&directory);
            let Ok(scan) = std::fs::read_dir(&directory) else {
                continue;
            };
            let mut subdirectories = Vec::new();
            for item in scan.flatten() {
                if job.is_stopped() {
                    return job.found();
                }
                let name = item.file_name().to_string_lossy().into_owned();
                if !show_hidden && name.starts_with('.') {
                    continue;
                }
                let Ok(own) = std::fs::symlink_metadata(item.path()) else {
                    continue;
                };
                let is_link = own.file_type().is_symlink();
                let info = if is_link {
                    std::fs::metadata(item.path()).unwrap_or_else(|_| own.clone())
                } else {
                    own.clone()
                };
                if own.is_dir() && request.recursive {
                    let key = (own.dev(), own.ino());
                    if !seen.contains(&key) && (!one_device || own.dev() == device) {
                        seen.insert(key);
                        subdirectories.push(item.path());
                    }
                }
                if !filetypes::in_filter(&name, &request.mask) {
                    continue;
                }
                if !passes(&name, &info, is_link, limits) {
                    continue;
                }
                if let Some(pattern) = &pattern
                    && (info.is_dir() || !holds(&item.path(), pattern, Some(job)))
                {
                    continue;
                }
                job.add(make(&directory, &item));
            }
            subdirectories.sort();
            pending.extend(subdirectories.into_iter().rev());
        }
    }
    job.found()
}

// -- Alt+V: Read file list ---------------------------------------------------------

/// Whether `c` is a line boundary of Python's `str.splitlines`.
fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r'
            | '\x0b'
            | '\x0c'
            | '\x1c'
            | '\x1d'
            | '\x1e'
            | '\u{85}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// Whether Python's `str.isspace` holds for `c`.
fn is_python_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Every piece of `bytes`, valid UTF-8 or not, with where it starts: what a
/// text read with `surrogateescape` holds, an undecodable byte being no
/// character at all.
fn pieces(bytes: &[u8]) -> Vec<(usize, Option<char>)> {
    let mut out = Vec::new();
    let mut at = 0;
    for chunk in bytes.utf8_chunks() {
        for (offset, c) in chunk.valid().char_indices() {
            out.push((at + offset, Some(c)));
        }
        at += chunk.valid().len();
        for _ in chunk.invalid() {
            out.push((at, None));
            at += 1;
        }
    }
    out
}

/// `bytes` cut into lines as Python's `str.splitlines` cuts the text
/// `surrogateescape` decoded from them (`\r\n` one break).
pub fn split_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut skip_newline = false;
    for (at, c) in pieces(bytes) {
        if skip_newline {
            skip_newline = false;
            if c == Some('\n') {
                start = at + 1;
                continue;
            }
        }
        if let Some(c) = c.filter(|&c| is_line_break(c)) {
            lines.push(&bytes[start..at]);
            start = at + c.len_utf8();
            skip_newline = c == '\r';
        }
    }
    if start < bytes.len() {
        lines.push(&bytes[start..]);
    }
    lines
}

/// `bytes` without the blanks round them, as Python's `str.strip`.
pub fn strip(bytes: &[u8]) -> &[u8] {
    let pieces = pieces(bytes);
    let kept = |piece: &&(usize, Option<char>)| !piece.1.is_some_and(is_python_space);
    let Some(first) = pieces.iter().find(kept) else {
        return &bytes[..0];
    };
    let last = pieces.iter().rev().find(kept).expect("a kept piece");
    let end = last.0 + last.1.map_or(1, char::len_utf8);
    &bytes[first.0..end]
}

/// Python's `glob.has_magic`.
fn has_magic(path: &Path) -> bool {
    path.as_os_str()
        .as_bytes()
        .iter()
        .any(|byte| matches!(byte, b'*' | b'?' | b'['))
}

/// Python's `glob.glob(pattern)` over an absolute `pattern`, sorted: every
/// path that matches, a component with no magic taken as it is, a magic one
/// against the names in its directory -- a dot-name only by a pattern that
/// begins with a dot.  Python's `dironly` for the components above the last
/// is left out: whatever matched there that is no directory holds nothing
/// for the next component to find.
pub fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut found = glob_in(pattern);
    found.sort_by(|a, b| a.as_os_str().as_bytes().cmp(b.as_os_str().as_bytes()));
    found
}

fn glob_in(pattern: &Path) -> Vec<PathBuf> {
    let there = |path: &Path| std::fs::symlink_metadata(path).is_ok();
    if !has_magic(pattern) {
        return if there(pattern) {
            vec![pattern.to_path_buf()]
        } else {
            Vec::new()
        };
    }
    let (Some(parent), Some(name)) = (pattern.parent(), pattern.file_name()) else {
        return Vec::new();
    };
    let parents = if has_magic(parent) {
        glob_in(parent)
    } else {
        vec![parent.to_path_buf()]
    };
    let name_text = name.to_string_lossy();
    let magic = has_magic(Path::new(name));
    let mut found = Vec::new();
    for directory in parents {
        if !magic {
            let path = directory.join(name);
            if there(&path) {
                found.push(path);
            }
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let text = file_name.to_string_lossy();
            if text.starts_with('.') && !name_text.starts_with('.') {
                continue;
            }
            if navml::fnmatch::fnmatch_case(&text, &name_text) {
                found.push(directory.join(&file_name));
            }
        }
    }
    found
}

/// Python's `Path(name).expanduser()`: a leading `~` alone or before a `/`
/// is the home directory.
fn expand_home(name: &[u8]) -> PathBuf {
    let path = Path::new(std::ffi::OsStr::from_bytes(name));
    match std::str::from_utf8(name) {
        Ok(text) if text.starts_with('~') => PathBuf::from(crate::filecopy::expand_user(text)),
        _ => path.to_path_buf(),
    }
}

/// Alt+V: the files a list file names, as DN's `ReadList` read them.
///
/// A line each, blanks round it dropped; relative to `here`, the panel's
/// directory, as `FExpand` read it, `~` a home; a line with `*`, `?` or `[`
/// a mask, every file it matches.  A name not there is passed over, `..`
/// too, and a file named twice is listed once (by its path with `..` read
/// away, Python's `os.path.normpath`).  `make_entry` makes the entry for a
/// path that is there, or None.  A departure, as Python's: DN cut a line at
/// its first blank, which no 8.3 name had; a POSIX name may, so the whole
/// line is the name.  An error reading the list is the answer.  A thread
/// runs it.
pub fn read_list(
    list_file: &Path,
    here: &Path,
    make_entry: impl Fn(&Path) -> Option<DirEntry>,
) -> std::io::Result<Vec<DirEntry>> {
    let text = std::fs::read(list_file)?;
    let mut found = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for line in split_lines(&text) {
        let name = strip(line);
        if name.is_empty() {
            continue;
        }
        let path = expand_home(name);
        let path = if path.is_absolute() {
            path
        } else {
            here.join(path)
        };
        // As pathlib spells it: no `.` component, no trailing slash.
        let path: PathBuf = path.components().collect();
        let paths = if has_magic(&path) {
            glob(&path)
        } else {
            vec![path]
        };
        for each in paths {
            if matches!(each.components().next_back(), Some(Component::ParentDir)) {
                continue;
            }
            let key = crate::filelink::absolute(&each);
            if seen.contains(&key) {
                continue;
            }
            if let Some(entry) = make_entry(&key) {
                seen.insert(key);
                found.push(entry);
            }
        }
    }
    Ok(found)
}

/// What a test sets to slow a search down.
pub mod hooks {
    use std::cell::RefCell;
    use std::sync::Arc;

    /// Run on the worker before Alt+F7's search begins.
    pub type BeforeSearch = Arc<dyn Fn() + Send + Sync>;

    thread_local! {
        pub static BEFORE_SEARCH: RefCell<Option<BeforeSearch>> = const { RefCell::new(None) };
    }

    /// The hook a search started now runs.
    pub fn before_search() -> Option<BeforeSearch> {
        BEFORE_SEARCH.with(|hook| hook.borrow().clone())
    }
}
