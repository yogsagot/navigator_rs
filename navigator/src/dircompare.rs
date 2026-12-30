//! Which files one panel has that the other lacks: DN's `CM_CompareDirs`.
//!
//! A file *matches* when the other panel lists a file of the same name that
//! passes every check asked for -- the size the same, this one no newer, the
//! same permissions, the same bytes.  So *Select* tags, on each side, what is
//! missing from the other or newer than its copy there: what a copy across
//! would bring up to date.  Directories are never compared, and never tagged.
//!
//! `TFilesCollection.Compare` with `SortMode` 5 and up, read for POSIX:
//!
//! - **Names match exactly**, case and all, as two files differing in case are
//!   two files here.
//! - **Time is to the second**: DOS kept two, and a file copied without its
//!   time kept, or across file systems, is not newer for a fraction.
//! - **Attributes are the permission bits**, what the panel's attribute column
//!   shows where DN's showed the four DOS ones.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::job::FileJob;
use crate::widgets::manager::panel::DirEntry;

/// What *Compare directories* asked: `dlgCompareDirs`' boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompareRequest {
    pub size: bool,
    pub time: bool,
    pub attributes: bool,
    pub contents: bool,
    /// *Select* (true) tags what differs, after untagging everything;
    /// *Unselect* (false) only untags what differs.
    pub select: bool,
}

impl Default for CompareRequest {
    fn default() -> CompareRequest {
        CompareRequest {
            size: true,
            time: true,
            attributes: false,
            contents: false,
            select: true,
        }
    }
}

/// The names of the files in `mine` with no match in `theirs`.
///
/// `directories` -- here and there -- are needed only to compare contents,
/// which reads both files (`CompareFiles`), and comparing contents without
/// them panics, where Python raises `ValueError`; a `job` stopped meanwhile
/// ends it with None.
pub fn differing(
    mine: &[DirEntry],
    theirs: &[DirEntry],
    request: CompareRequest,
    directories: Option<(&Path, &Path)>,
    job: Option<&FileJob>,
) -> Option<BTreeSet<String>> {
    let others: HashMap<&str, &DirEntry> = theirs
        .iter()
        .filter(|entry| !entry.is_dir)
        .map(|entry| (entry.name.as_str(), entry))
        .collect();
    let mut found = BTreeSet::new();
    for entry in mine {
        if entry.is_dir {
            continue;
        }
        if job.is_some_and(|job| job.is_stopped()) {
            return None;
        }
        let matched = others
            .get(entry.name.as_str())
            .is_some_and(|other| matches(entry, other, request, directories));
        if !matched {
            found.insert(entry.name.clone());
        }
    }
    Some(found)
}

fn matches(
    entry: &DirEntry,
    other: &DirEntry,
    request: CompareRequest,
    directories: Option<(&Path, &Path)>,
) -> bool {
    if request.size && entry.size != other.size {
        return false;
    }
    if request.time && entry.mtime.trunc() > other.mtime.trunc() {
        return false;
    }
    if request.attributes && entry.mode & 0o7777 != other.mode & 0o7777 {
        return false;
    }
    if request.contents {
        let (here, there) = directories.expect("comparing contents needs both directories");
        // One that cannot be read is not shown to be the same.
        return same_bytes(&here.join(&entry.name), &there.join(&other.name)).unwrap_or(false);
    }
    true
}

/// Whether the two files hold the same bytes: Python's `filecmp.cmp(..,
/// shallow=False)`, which tells two sizes apart before reading.
fn same_bytes(one: &Path, two: &Path) -> io::Result<bool> {
    let (mut first, mut second) = (File::open(one)?, File::open(two)?);
    if first.metadata()?.len() != second.metadata()?.len() {
        return Ok(false);
    }
    const CHUNK: usize = 8 * 1024;
    let (mut left, mut right) = (vec![0; CHUNK], vec![0; CHUNK]);
    loop {
        let read = fill(&mut first, &mut left)?;
        if read != fill(&mut second, &mut right)? || left[..read] != right[..read] {
            return Ok(false);
        }
        if read == 0 {
            return Ok(true);
        }
    }
}

/// As much of `buffer` as `file` fills before it ends.
fn fill(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

/// A panel's tags once compared: *Select* tags exactly what was `found`,
/// *Unselect* takes it out of what was tagged.
pub fn tagged(
    marked: &BTreeSet<String>,
    found: &BTreeSet<String>,
    request: CompareRequest,
) -> BTreeSet<String> {
    if request.select {
        return found.clone();
    }
    marked.difference(found).cloned().collect()
}

/// What a test puts in a contents comparison's way, on its own thread --
/// read on the loop's when the comparison starts, so the worker gets it.
pub mod hooks {
    use std::cell::RefCell;
    use std::sync::Arc;

    /// Run on the worker before the files' contents are compared.
    pub type BeforeCompare = Arc<dyn Fn() + Send + Sync>;

    thread_local! {
        pub static BEFORE_COMPARE: RefCell<Option<BeforeCompare>> = const { RefCell::new(None) };
    }

    /// The hook a comparison started now runs.
    pub fn before_compare() -> Option<BeforeCompare> {
        BEFORE_COMPARE.with(|hook| hook.borrow().clone())
    }
}
