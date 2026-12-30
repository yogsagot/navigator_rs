//! The file listing panel, and the entries it lists.
//!
//! Everything here is about *files*.  Everything about *a list* -- the
//! cursor, the scroll, the two invariants that keep them honest, the framed
//! container, the row painting and the keys that move through it -- is
//! navml's [`ListViewer`]'s, which was extracted from this file because this
//! file was the only place in the repository that had it.
//!
//! What is left is the four things a file manager adds to a list: where it
//! is (`path`), how it reads a directory (the rescan), what it does when you
//! press Enter on one (`enter`), and how a row of it looks -- the gutter (an
//! icon, or Midnight Commander's type mark), the name, and the size column
//! the original draws on the right.
//! The last is a [`ListPainter`], which is how a Rust list built on
//! `ListViewer` says what Python's overriding methods say.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use navkit::events::{CustomEvent, EventType, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs;
use navkit::glyphs::{GLYPHS_ASCII, GLYPHS_NERD};
use navkit::reactive::{Computed, Reactive};
use navkit::screen::char_width;
use navkit::style::Style;
use navkit::stylesheet::{StyleProperty, Value};
use navkit::timers::{Repeat, Repeats};
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Surface, Tree, Widget, WidgetId, handled};
use navml::background::Background;
use navml::quick_search;
use navml::widgets::dialog::list_viewer::{Item, ListKey, ListPainter, ListViewer, follow_rows};

use crate::bookmarks;
use crate::filefind::Found;
use crate::filetypes;
use crate::icons;
use crate::widgets::char_count;
use crate::widgets::shell::commands::{InsertName, InsertPath};

/// Enter on an executable: run it.
///
/// Raised by the panel, which knows the file and not the shell, and taken by
/// whoever runs commands -- `Shell`, in Navigator.  DOS Navigator ran an
/// `.EXE`, `.COM` or `.BAT` the same way, through `cmExecString`; here
/// "executable" is what the file system says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecuteFile {
    pub path: PathBuf,
}

impl CustomEvent for ExecuteFile {}

/// What a re-read of the same directory puts back: the directory, the entry
/// under the cursor, the cursor and the scroll.
type Kept = (PathBuf, String, i32, i32);

/// The names a panel has tagged: Python's `frozenset[str]`.
pub type Marked = BTreeSet<String>;

/// One line in a panel: a name, whether it is a directory, its size, its
/// permission bits, when it was last modified, who owns it and whether it is
/// a symlink.
///
/// A directory's `size` is 0 until Alt+G counts it (`counted`, DN's `Attr or
/// $80`): the bytes beneath it, shown in the size column in place of `DIR`.
/// A re-read makes new entries, and the count goes with the old ones, as it
/// did in DN.
///
/// `mode` is the link's *target*'s, except for a link pointing nowhere,
/// where there is no target to describe and it is the link's own.
/// `link_target` is what a link says it points at, as `readlink` gives it,
/// read with the directory so that painting it costs no system call.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// `st_mode`: the type and permission bits.  0 when it could not be read.
    pub mode: u32,
    /// The modification time in seconds since the epoch, as Python's
    /// `st_mtime`.  0 when it could not be read.
    pub mtime: f64,
    /// Whether the name is a symbolic link.
    pub is_link: bool,
    /// What the link holds, if it is one and could be read: shown, not
    /// followed, so a name that is not UTF-8 is shown with `�`.
    pub link_target: Option<String>,
    /// `st_uid` and `st_gid`; `None` for an entry that could not be read.
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    /// Whether Alt+G has counted this directory's bytes into `size`.
    pub counted: bool,
    /// Where the entry is, for one listed away from the panel's own
    /// directory -- a *Find:* listing's (DN's per-file `Owner`); None for one
    /// in the directory the panel shows.
    pub directory: Option<PathBuf>,
}

impl DirEntry {
    /// What tags and the cursor know the entry by: its name, or, for one from
    /// elsewhere, its whole path -- a *Find:* listing may hold two `README`s.
    pub fn key(&self) -> String {
        match &self.directory {
            None => self.name.clone(),
            Some(directory) => directory.join(&self.name).to_string_lossy().into_owned(),
        }
    }

    /// The entry's path, in the panel showing `here`.
    pub fn path_in(&self, here: &Path) -> PathBuf {
        self.directory.as_deref().unwrap_or(here).join(&self.name)
    }
}

/// A user's or group's name by id, asked once per id rather than once per row
/// painted (Python's `lru_cache`): the password and group databases do not
/// change under a running listing often enough to matter.  The thread's, as
/// the application runs on one.
fn cached_name(kind: char, id: u32) -> String {
    thread_local! {
        static NAMES: std::cell::RefCell<std::collections::HashMap<(char, u32), String>> =
            std::cell::RefCell::default();
    }
    NAMES.with(|names| {
        names
            .borrow_mut()
            .entry((kind, id))
            .or_insert_with(|| {
                if kind == 'u' {
                    crate::fileattr::user_name(id)
                } else {
                    crate::fileattr::group_name(id)
                }
            })
            .clone()
    })
}

/// Stand-ins for what a test cannot change in the process.
pub(crate) mod hooks {
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    /// Run on the scanning thread before a directory is read: a test's
    /// slow disk, where Python's tests monkeypatch `scan_directory`.
    pub type BeforeScan = Arc<dyn Fn(&Path) + Send + Sync>;

    thread_local! {
        pub static BEFORE_SCAN: RefCell<Option<BeforeScan>> = const { RefCell::new(None) };
        /// [`super::SCAN_GRACE`], unless a test says otherwise.
        pub static SCAN_GRACE: Cell<Option<Duration>> = const { Cell::new(None) };
        /// What [`super::DirEntry::display_owner`] answers for every entry,
        /// if set: the owner column is as wide as the longest owner, so
        /// whoever runs the suite would otherwise decide whether it fits.
        pub static OWNER: Cell<Option<&'static str>> = const { Cell::new(None) };
    }
}

impl DirEntry {
    /// A regular file someone may run: DN's `ttExec`, read off the mode.
    pub fn is_executable(&self) -> bool {
        !self.is_dir && self.mode & libc::S_IFMT == libc::S_IFREG && self.mode & 0o111 != 0
    }

    pub fn display_size(&self) -> String {
        if self.is_dir && !self.counted {
            return if self.name == ".." {
                " UP--DIR".to_string()
            } else {
                "     DIR".to_string()
            };
        }
        let mut size = self.size as f64;
        for unit in ["", "K", "M", "G", "T"] {
            if size < 1024.0 || unit == "T" {
                return if unit.is_empty() {
                    format!("{:>8}", self.size)
                } else {
                    format!("{size:>7.0}{unit}")
                };
            }
            size /= 1024.0;
        }
        format!("{:>8}", self.size)
    }

    /// `rwxr-xr-x`: `ls -l`'s permission string, less the type letter --
    /// Python's `stat.filemode(mode)[1:]`.
    ///
    /// DOS Navigator showed the four DOS attributes here; a POSIX file has
    /// permissions instead, and the type is already the size column's.
    /// Midnight Commander's one-character file type, for the gutter without
    /// an icon: `/` directory, `*` executable, `@` symlink, `~` symlink to a
    /// directory, `!` stale symlink, `=` socket, `-` character device, `+`
    /// block device, `|` FIFO, and a blank for a plain file.
    ///
    /// Read off the mode bits rather than `access`, so painting a row costs
    /// no system call.
    pub fn type_mark(&self) -> char {
        let kind = self.mode & libc::S_IFMT;
        if self.is_link {
            if kind == libc::S_IFLNK {
                return '!';
            }
            return if self.is_dir { '~' } else { '@' };
        }
        if self.is_dir {
            return '/';
        }
        match kind {
            libc::S_IFSOCK => '=',
            libc::S_IFCHR => '-',
            libc::S_IFBLK => '+',
            libc::S_IFIFO => '|',
            libc::S_IFREG if self.mode & 0o111 != 0 => '*',
            _ => ' ',
        }
    }

    pub fn display_attributes(&self) -> String {
        let mode = self.mode;
        let bit = |mask: u32, letter: char| if mode & mask != 0 { letter } else { '-' };
        // The execute place, which setuid, setgid or sticky turn into a
        // letter: lower case over an execute bit, upper case without one.
        let special =
            |execute: u32, flag: u32, set: char| match (mode & flag != 0, mode & execute != 0) {
                (true, true) => set,
                (true, false) => set.to_ascii_uppercase(),
                (false, true) => 'x',
                (false, false) => '-',
            };
        [
            bit(0o400, 'r'),
            bit(0o200, 'w'),
            special(0o100, 0o4000, 's'),
            bit(0o040, 'r'),
            bit(0o020, 'w'),
            special(0o010, 0o2000, 's'),
            bit(0o004, 'r'),
            bit(0o002, 'w'),
            special(0o001, 0o1000, 't'),
        ]
        .into_iter()
        .collect()
    }

    /// The modification time, `DD-MM-YYYY hh:mm`, in the user's timezone --
    /// the edge where a time is shown.
    ///
    /// DN's default country order, with a four-digit year -- a departure from
    /// its `YY`, which on DOS could not reach past 2107 anyway and here would
    /// make 1999 and 2099 one.  Modification, not creation: a DOS directory
    /// entry held one date, and Linux cannot report a creation time portably.
    pub fn display_date(&self) -> String {
        let Some(local) = local_time(self.mtime.floor() as i64) else {
            return String::new();
        };
        format!(
            "{:02}-{:02}-{:04} {:02}:{:02}",
            local.tm_mday,
            local.tm_mon + 1,
            local.tm_year + 1900,
            local.tm_hour,
            local.tm_min
        )
    }

    /// `user:group`, as `ls -l` names them, a number where no name is
    /// known, and blank for an entry that could not be read.
    ///
    /// DOS had no owners, so DN had no such column; this is the detailed
    /// mode's one addition beyond reading DN's columns for POSIX.  A test
    /// pins every entry's through [`hooks::OWNER`], where Python
    /// monkeypatches the property.
    pub fn display_owner(&self) -> String {
        if let Some(owner) = hooks::OWNER.with(Cell::get) {
            return owner.to_string();
        }
        match (self.uid, self.gid) {
            (Some(uid), Some(gid)) => {
                format!("{}:{}", cached_name('u', uid), cached_name('g', gid))
            }
            _ => String::new(),
        }
    }

    /// What one detailed-mode column shows of this entry.
    fn column_text(&self, column: Column) -> String {
        match column {
            Column::Name => self.name.clone(),
            Column::Size => self.display_size(),
            Column::Attributes => self.display_attributes(),
            Column::Owner => self.display_owner(),
            Column::Date => self.display_date(),
        }
    }
}

/// `seconds` since the epoch in the user's timezone: Python's
/// `time.localtime`.  std has no local time, hence libc's `localtime_r`, as
/// the clock's.
pub(crate) fn local_time(seconds: i64) -> Option<libc::tm> {
    let time = libc::time_t::try_from(seconds).ok()?;
    // SAFETY: `localtime_r` reads `time` and writes into `local`, both ours.
    unsafe {
        let mut local: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&time, &mut local).is_null()).then_some(local)
    }
}

/// An entry for `name` from what `stat` said of it.
fn entry_of(name: String, metadata: &std::fs::Metadata) -> DirEntry {
    use std::os::unix::fs::MetadataExt;
    let is_dir = metadata.is_dir();
    DirEntry {
        name,
        is_dir,
        size: if is_dir { 0 } else { metadata.len() },
        mode: metadata.mode(),
        mtime: metadata.mtime() as f64 + f64::from(metadata.mtime_nsec() as u32) / 1e9,
        is_link: false,
        link_target: None,
        uid: Some(metadata.uid()),
        gid: Some(metadata.gid()),
        counted: false,
        directory: None,
    }
}

/// `item` as a [`DirEntry`]: its target's facts, or a dangling link's own,
/// and what a link says it points at.  `directory` for an entry listed away
/// from its own directory (a *Find:* listing's).
pub(crate) fn make_entry(item: &std::fs::DirEntry, directory: Option<PathBuf>) -> DirEntry {
    let name = item.file_name().to_string_lossy().into_owned();
    // Follow symbolic links, as os.scandir's stat() does; a dangling link
    // describes the link itself.
    let metadata =
        std::fs::metadata(item.path()).or_else(|_| std::fs::symlink_metadata(item.path()));
    let is_link = item
        .file_type()
        .is_ok_and(|file_type| file_type.is_symlink());
    let link_target = is_link
        .then(|| std::fs::read_link(item.path()).ok())
        .flatten()
        .map(|target| target.to_string_lossy().into_owned());
    match metadata {
        Ok(metadata) => DirEntry {
            is_link,
            link_target,
            directory,
            ..entry_of(name, &metadata)
        },
        Err(_) => DirEntry {
            name,
            is_link,
            link_target,
            directory,
            ..DirEntry::default()
        },
    }
}

/// The entry for `path` as it is now, or None if it is gone.
pub(crate) fn entry_at(path: &Path, directory: Option<PathBuf>) -> Option<DirEntry> {
    let own = std::fs::symlink_metadata(path).ok()?;
    let is_link = own.file_type().is_symlink();
    let link_target = is_link
        .then(|| std::fs::read_link(path).ok())
        .flatten()
        .map(|target| target.to_string_lossy().into_owned());
    let metadata = if is_link {
        std::fs::metadata(path).unwrap_or(own)
    } else {
        own
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(DirEntry {
        is_link,
        link_target,
        directory,
        ..entry_of(name, &metadata)
    })
}

/// A *Find:* listing re-read (`DosReread`): each entry as it is now, the gone
/// ones dropped, under a `..` that leads back.  A thread runs it.
pub(crate) fn restat_found(
    entries: &[DirEntry],
    show_hidden: bool,
    sort: &str,
    first: KindsFirst,
    mask: &str,
) -> (Vec<DirEntry>, Option<String>) {
    let trimmed = mask.trim();
    let filtered = !trimmed.is_empty() && trimmed != filetypes::ALL_FILES;
    let mut found = vec![up_entry()];
    for entry in entries {
        if entry.name == ".." || (!show_hidden && entry.name.starts_with('.')) {
            continue;
        }
        let Some(fresh) = entry_at(&entry.path_in(Path::new("/")), entry.directory.clone()) else {
            continue;
        };
        if filtered && !fresh.is_dir && !filetypes::in_filter(&fresh.name, mask) {
            continue;
        }
        found.push(fresh);
    }
    (order_entries(found, sort, first), None)
}

/// A *Find:* listing's `..`, leading back out of it.
fn up_entry() -> DirEntry {
    DirEntry {
        name: "..".to_string(),
        is_dir: true,
        ..DirEntry::default()
    }
}

/// How a panel lays its listing out: DN's `ShowFlags`, which Ctrl+Y
/// (`cmToggleShowMode`) steps through.  Python's `view_mode` strings; named
/// for the command, since the file viewer's `ViewMode` is another thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShowMode {
    /// Name and size: the panel as it always was.
    #[default]
    Simple,
    /// Name, size, permissions and date, in columns.
    Detailed,
    /// Names alone, in as many columns as fit.
    List,
}

impl ShowMode {
    /// Every mode, in the order Ctrl+Y steps through them: Python's
    /// `VIEW_MODES`.
    pub const ALL: [ShowMode; 3] = [ShowMode::Simple, ShowMode::Detailed, ShowMode::List];

    /// The mode after this one, the last wrapping to the first.
    pub fn next(self) -> ShowMode {
        let at = ShowMode::ALL
            .iter()
            .position(|&mode| mode == self)
            .unwrap_or(0);
        ShowMode::ALL[(at + 1) % ShowMode::ALL.len()]
    }
}

/// A detailed-mode column: Python's keys into `DETAIL_COLUMNS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Name,
    Size,
    Attributes,
    Owner,
    Date,
}

impl Column {
    /// The heading over the column.
    pub fn heading(self) -> &'static str {
        match self {
            Column::Name => "Name",
            Column::Size => "Size",
            Column::Attributes => "Attr",
            Column::Owner => "Owner",
            Column::Date => "Date",
        }
    }

    /// How wide the column is; the name's takes what is left, and the
    /// owner's is measured off the listing ([`owner_width`]), so `None`.
    pub fn width(self) -> Option<i32> {
        match self {
            Column::Name => Some(0),
            Column::Size => Some(8),
            Column::Attributes => Some(9),
            Column::Owner => None,
            Column::Date => Some(16),
        }
    }
}

/// The detailed mode's columns after the name, left to right.
pub const DETAIL_ORDER: [Column; 4] = [
    Column::Size,
    Column::Attributes,
    Column::Owner,
    Column::Date,
];

/// The columns given up, in this order, when the name would get too narrow.
pub const DROP_ORDER: [Column; 3] = [Column::Owner, Column::Attributes, Column::Date];

/// The widest the owner column grows; a longer `user:group` ends in `...`.
pub const MAX_OWNER_WIDTH: i32 = 17;

/// The owner column's width: its longest `user:group`, never narrower than
/// its heading nor wider than [`MAX_OWNER_WIDTH`].
pub fn owner_width(items: &[Item]) -> i32 {
    let longest = items
        .iter()
        .filter_map(|item| item.get::<DirEntry>())
        .map(|entry| text_width(&entry.display_owner()))
        .max()
        .unwrap_or(0);
    (Column::Owner.heading().len() as i32).max(longest.min(MAX_OWNER_WIDTH))
}

/// The narrowest the detailed mode lets the name column get before it gives
/// up a column to widen it.
pub const MIN_NAME_WIDTH: i32 = 12;

/// `(column, x, width)` for every detailed-mode column, the name's first.
///
/// Each column after the name has a divider in the cell before it.  The name
/// takes whatever is left; when that is under [`MIN_NAME_WIDTH`], the owner
/// goes, then the attributes, and then the date.  The owner column is
/// `owner` wide: [`owner_width`] of the listing.
pub fn detail_columns(inset: i32, inner: i32, owner: i32) -> Vec<(Column, i32, i32)> {
    let mut shown = DETAIL_ORDER.to_vec();
    let width = |column: Column| column.width().unwrap_or(owner);
    let rest =
        |shown: &[Column]| inner - shown.iter().map(|&column| width(column) + 1).sum::<i32>();
    for column in DROP_ORDER {
        if rest(&shown) >= MIN_NAME_WIDTH {
            break;
        }
        shown.retain(|&kept| kept != column);
    }
    let name_width = rest(&shown).max(1);
    let mut columns = vec![(Column::Name, inset, name_width)];
    let mut x = inset + name_width + 1;
    for column in shown {
        columns.push((column, x, width(column)));
        x += width(column) + 1;
    }
    columns
}

/// `(first index, x, width)` for every list-mode column on show, from
/// `scroll`.
///
/// Columns hold `rows` items each; each is as wide as its longest name (and
/// the icon gutter), capped at half the panel so that a long name cannot push
/// the second column off it.  The last may run past the right edge and be
/// clipped.  A name's length is its characters, as Python's `len`.
pub fn list_columns(
    names: &[usize],
    scroll: i32,
    rows: i32,
    inset: i32,
    inner: i32,
    gutter: i32,
) -> Vec<(usize, i32, i32)> {
    if rows <= 0 || inner <= 0 {
        return Vec::new();
    }
    let (count, scroll, step) = (names.len(), scroll.max(0) as usize, rows as usize);
    let cap = if count.saturating_sub(scroll) <= step {
        inner
    } else {
        ((inner - 1).div_euclid(2)).max(1)
    };
    let mut columns = Vec::new();
    let (mut first, mut x) = (scroll, inset);
    while first < count && x < inset + inner {
        let longest = names[first..(first + step).min(count)]
            .iter()
            .copied()
            .max()
            .unwrap_or(0) as i32;
        let width = cap.min(gutter + longest.max(1));
        columns.push((first, x, width));
        first += step;
        x += width + 1;
    }
    columns
}

/// The text of an I/O error without Rust's " (os error N)" suffix.
pub(crate) fn error_text(error: &std::io::Error) -> String {
    let text = error.to_string();
    match text.find(" (os error") {
        Some(end) => text[..end].to_string(),
        None => text,
    }
}

/// Whether `path` lists a ".." to climb out by: Python's `path.parent !=
/// path`.  False at "/", and also for a bare ".", whose parent pathlib gives
/// as "." itself -- where Rust's `Path::parent` says "" and would offer a
/// ".." that `Panel::enter` turns into the real parent.  "a" keeps its "..",
/// as pathlib gives it the parent ".".
fn has_parent(path: &Path) -> bool {
    path.parent().is_some()
        && !path
            .components()
            .all(|component| component == std::path::Component::CurDir)
}

/// How long a rescan may hold the frame up before it is left to finish on
/// its own: long enough for any local directory, short enough not to be
/// felt.
pub const SCAN_GRACE: Duration = Duration::from_millis(50);

/// How often a rescan left to finish on its own is looked at.
const SCAN_POLL: Duration = Duration::from_millis(10);

/// The threads directories are read on.  More than one, so a read stuck on
/// a dead mount does not hold up the other panel's.
static SCANNER: Background = Background::new("nav-scan", 4);

/// One read of a directory, and where its cursor is to go once it lands.
#[derive(Clone)]
struct ScanRequest {
    path: PathBuf,
    return_to: Option<String>,
    keep: Option<Kept>,
    /// What is listed: the path, or the *Find:* listing shown at it -- so a
    /// listing's own re-reads keep tags and cursor, and entering one does not.
    place: Place,
}

/// What a panel lists: its path, and which *Find:* listing, if one.
type Place = (PathBuf, Option<usize>);

/// What a read found: the listing, and why not if it could not be read.
type Scanned = (Vec<DirEntry>, Option<String>);

/// DN's sort modes (`psm*`, `SortMode`), named as the *New Manager
/// defaults* name them; "type" is DN's *Group*.
pub const SORT_MODES: &[&str] = crate::settings::PanelDefaultsData::SORT_BY;

/// The *New Manager defaults*' two flags a listing is ordered by
/// (`fmiExeFirst`, `fmiArchivesFirst`): Python's keyword arguments.
#[derive(Clone, Copy, Debug, Default)]
pub struct KindsFirst {
    pub executables: bool,
    pub archives: bool,
}

/// Whether *Display* box `option` is on, given a panel's own boxes or None
/// for the *New Manager defaults*' (read, so a binding follows them).
fn shows_in(own: Option<&Marked>, option: &str) -> bool {
    match own {
        Some(own) => own.contains(option),
        None => {
            let defaults = crate::settings::shared().panel_defaults;
            match option {
                "directory_length" => defaults.directory_length.get(),
                "current_file" => defaults.current_file.get(),
                "selected_files" => defaults.selected_files.get(),
                "totals" => defaults.totals.get(),
                "free_space" => defaults.free_space.get(),
                "files_highlight" => defaults.files_highlight.get(),
                "executables_first" => defaults.executables_first.get(),
                "archives_first" => defaults.archives_first.get(),
                _ => panic!("no Display box {option:?}"),
            }
        }
    }
}

/// What *Extension* sorts by: after the last dot, and none for a dot-file.
fn extension_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
        _ => String::new(),
    }
}

/// `GetFileType`'s number for `entry`, with no type (0) taken as 100.
fn group_rank(entry: &DirEntry) -> usize {
    if entry.is_dir {
        return 0;
    }
    if entry.is_executable() {
        return 1;
    }
    crate::filetypes::group_of(&entry.name)
        .and_then(|group| {
            crate::filetypes::GROUPS
                .iter()
                .position(|&known| known == group)
        })
        .unwrap_or(100)
}

/// `entries` in a panel's order: `TFilesCollection.Compare`.
///
/// `..` comes first whatever the mode.  *Name*, *Extension*, *Size* and
/// *Time* put the directories before the files; size and time go largest
/// and newest first.  *Type* is DN's *Group*: directories, executables,
/// archives, the custom groups, then the rest, each by name.  Names compare
/// without regard to case, as DOS's upper-cased ones did, the exact name
/// breaking a tie.
///
/// `first` holds the panel flags: among the files, those kinds first, except
/// when sorting by size or time, as DN skipped them there.  *Unsorted* is the
/// directory's own order, and a departure in leaving the two flags out: DN's
/// compare applied them to some pairs and not to others, which is no order at
/// all.  A mode it does not know sorts by name.
pub fn order_entries(entries: Vec<DirEntry>, sort: &str, first: KindsFirst) -> Vec<DirEntry> {
    use std::cmp::Ordering;
    let (mut up, mut rest): (Vec<DirEntry>, Vec<DirEntry>) =
        entries.into_iter().partition(|entry| entry.name == "..");
    if sort == "unsorted" {
        up.extend(rest);
        return up;
    }
    let kinds = !matches!(sort, "size" | "time");
    let leading = |entry: &DirEntry| -> (bool, bool) {
        if !kinds || entry.is_dir {
            return (false, false);
        }
        (
            first.executables && !entry.is_executable(),
            first.archives && crate::filetypes::group_of(&entry.name) != Some("archive"),
        )
    };
    let by_name = |a: &DirEntry, b: &DirEntry| -> Ordering {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    };
    rest.sort_by(|a, b| {
        let files_last = (!a.is_dir).cmp(&!b.is_dir);
        match sort {
            "extension" => files_last
                .then_with(|| leading(a).cmp(&leading(b)))
                .then_with(|| extension_of(&a.name).cmp(&extension_of(&b.name)))
                .then_with(|| by_name(a, b)),
            "size" => files_last
                .then_with(|| b.size.cmp(&a.size))
                .then_with(|| by_name(a, b)),
            "time" => files_last
                .then_with(|| b.mtime.total_cmp(&a.mtime))
                .then_with(|| by_name(a, b)),
            "type" => group_rank(a)
                .cmp(&group_rank(b))
                .then_with(|| leading(a).cmp(&leading(b)))
                .then_with(|| by_name(a, b)),
            _ => files_last
                .then_with(|| leading(a).cmp(&leading(b)))
                .then_with(|| by_name(a, b)),
        }
    });
    up.extend(rest);
    up
}

/// Read `path` as a panel lists it: ".." first, then in `sort`'s order
/// ([`order_entries`]); an error replaces the listing but keeps "..".  A
/// name starting with `.` only if `show_hidden`.  Python's
/// `scan_directory`: it touches nothing but the file system, so a thread may
/// run it.
///
/// A file `mask` ([`filetypes::in_filter`]) leaves out the files it does not
/// let through; every directory is listed whatever it says, as DN's
/// `GetDirectory` listed them.
pub(crate) fn read_directory(
    path: &Path,
    show_hidden: bool,
    sort: &str,
    first: KindsFirst,
    mask: &str,
) -> (Vec<DirEntry>, Option<String>) {
    let mut entries = Vec::new();
    let mut error = None;
    let trimmed = mask.trim();
    let filtered = !trimmed.is_empty() && trimmed != filetypes::ALL_FILES;
    if has_parent(path) {
        // pathlib's parent of a relative name is ".", where Rust's is "".
        let parent = match path.parent() {
            Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
            Some(parent) => parent,
            None => path,
        };
        let up = std::fs::metadata(parent).map_or_else(
            |_| DirEntry {
                name: "..".to_string(),
                is_dir: true,
                ..DirEntry::default()
            },
            |metadata| DirEntry {
                is_dir: true,
                size: 0,
                ..entry_of("..".to_string(), &metadata)
            },
        );
        entries.push(up);
    }
    match std::fs::read_dir(path) {
        Ok(scan) => {
            for item in scan.flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                if !show_hidden && name.starts_with('.') {
                    continue;
                }
                // `os.DirEntry.is_dir()` follows a link, and an error leaves
                // the name out.
                if filtered
                    && !filetypes::in_filter(&name, mask)
                    && !std::fs::metadata(item.path()).is_ok_and(|metadata| metadata.is_dir())
                {
                    continue;
                }
                entries.push(make_entry(&item, None));
            }
        }
        Err(problem) => error = Some(error_text(&problem)),
    }
    (order_entries(entries, sort, first), error)
}

/// What ends a name cut short to fit its column.
pub const ELLIPSIS: &str = "...";

/// [`ELLIPSIS`]'s cells.
const MARKER: i32 = ELLIPSIS.len() as i32;

/// The cells `text` takes on the terminal.
pub fn text_width(text: &str) -> i32 {
    text.chars().map(char_width).sum()
}

/// `text` less its first `cells` cells; half a wide character is a blank.
pub fn skip_cells(text: &str, cells: i32) -> String {
    if cells <= 0 {
        return text.to_string();
    }
    let mut skipped = 0;
    for (index, char) in text.char_indices() {
        if skipped >= cells {
            return text[index..].to_string();
        }
        skipped += char_width(char);
        if skipped > cells {
            return format!(" {}", &text[index + char.len_utf8()..]);
        }
    }
    String::new()
}

/// `text` in `room` cells, ending in [`ELLIPSIS`] if it had to be cut.
///
/// With no room for the marker and a character beside it, just cut.
pub fn fit_text(text: &str, room: i32) -> String {
    if text_width(text) <= room {
        return text.to_string();
    }
    let keep = if room > MARKER { room - MARKER } else { room };
    let mut used = 0;
    let mut head = text;
    for (index, char) in text.char_indices() {
        used += char_width(char);
        if used > keep {
            head = &text[..index];
            break;
        }
    }
    if room > MARKER {
        format!("{head}{ELLIPSIS}")
    } else {
        head.to_string()
    }
}

/// Cells `offset` to `offset + room` of `text`, marked where it is cut.
///
/// Scrolled at all, the first cells of the window are [`ELLIPSIS`] rather
/// than a marker pushed in front, so the window does not move -- a name
/// shows its end exactly when it would have without the marker.  A name
/// scrolled wholly out of the window leaves the marker alone, saying there
/// is a name there.  With no room for the marker and a character beside it,
/// the text is just cut.
pub fn window_text(text: &str, offset: i32, room: i32) -> String {
    if offset <= 0 || room <= MARKER {
        return fit_text(&skip_cells(text, offset), room);
    }
    format!(
        "{ELLIPSIS}{}",
        fit_text(&skip_cells(text, offset + MARKER), room - MARKER)
    )
}

/// `number` with a comma between each group of three digits: Python's
/// `f"{number:,}"`.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

impl fmt::Display for DirEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name)
    }
}

/// One side of the desktop: a directory, listed.
///
/// The model is the one [`ListViewer`] defines -- assign `path` and the
/// listing, the cursor and the scroll all follow -- with one effect of its
/// own in front of the two it inherits: re-read the directory.  The ordering
/// matters and is guaranteed: effects flush in the order they were made, so
/// a rescan runs, then the cursor is clamped onto the new listing, then the
/// scroll follows it.
pub struct Panel {
    pub base: ListViewer,
    pub path: Reactive<PathBuf>,
    /// Bumped to re-read a directory whose path has not changed.
    pub reload_token: Reactive<u64>,
    /// Columns the title keeps clear at each end of the top edge, so that a
    /// long path is not clipped under a window icon painted there -- the
    /// file manager's close and zoom icons sit on its panels' frames.  Kept
    /// at both ends because the title is centred.
    pub title_margin: Reactive<i32>,
    /// How much of a listing line is left once the size column is taken.
    pub name_width: Computed<i32>,
    /// How the listing is laid out; Ctrl+Y steps through the modes.  Per
    /// panel, as DN's `ShowFlags` were.
    pub view_mode: Reactive<ShowMode>,
    /// Whether names starting with `.` are listed.  Ctrl+H flips it, per
    /// panel like `view_mode`; `..` is always listed.
    pub show_hidden: Reactive<bool>,
    /// How the listing is ordered, one of [`SORT_MODES`]: DN's `SortMode`,
    /// per panel, seeded from the *New Manager defaults* and changed by
    /// Alt+B.
    pub sort_mode: Reactive<String>,
    /// The *Display* boxes this panel has: `PanelDefaultsData::DISPLAY`'s
    /// names that are on.  None while it follows the *New Manager defaults*,
    /// read live; Alt+S's *Panel Options* gives it its own (DN's per-panel
    /// `PanelFlags`).  Ask [`Panel::shows`].
    pub display: Reactive<Option<Marked>>,
    /// Which files are listed (DN's `FileMask`): `;`-separated patterns, `-`
    /// to leave out ([`filetypes::in_filter`]).  Per panel, set by Alt+S;
    /// directories are always listed.
    pub file_mask: Reactive<String>,
    /// A *Find:* listing shown in place of the directory (Alt+F7, DN's
    /// `TFindDrive`, [`crate::filefind::FindListing`]), or None.  It belongs to the directory it
    /// was shown at: going anywhere else drops it.
    pub found: Reactive<Option<Found>>,
    /// The icon gutter's width, as [`Panel::gutter`] says, read reactively.
    pub gutter_width: Computed<i32>,
    /// `(column, x, width)` for every detailed-mode column; see
    /// [`detail_columns`].
    pub detail_columns: Computed<Vec<(Column, i32, i32)>>,
    /// `(first index, x, width)` for every list-mode column on show; see
    /// [`list_columns`].
    pub list_columns: Computed<Vec<(usize, i32, i32)>>,
    /// The names tagged with Insert -- DN's `TFileRec.Selected`, held here
    /// rather than on the entry because a rescan builds new entries.  Kept
    /// across a re-read of the same directory, less the names that went,
    /// and cleared by a change of directory.
    pub marked: Reactive<Marked>,
    /// What Ctrl+S's quick search has typed so far, or `None` when the panel
    /// is not searching -- `Some("")` is searching with nothing typed yet.
    /// Every character kept names at least one entry: one that would name
    /// none is refused, as Midnight Commander refuses it.
    pub quick_search: Reactive<Option<String>>,
    /// Whether the quick search runs: what [`Widget::edits_text_now`] hands
    /// the tree, so the command line's Enter, Home, End and Tab step aside.
    searching: Computed<bool>,
    /// How many cells every name is scrolled left by, in the simple and the
    /// detailed modes: Left and Right move it, so the end of a name too long
    /// for its column can be read.  What is shown is
    /// [`Panel::name_offset`], this clamped to what the longest name needs.
    /// Back to 0 on a change of directory or of mode.
    pub name_scroll: Reactive<i32>,
    /// How far the names can scroll: until the longest one ends in view.
    /// None at all in the list mode, whose columns are laid out to the names.
    pub max_name_scroll: Computed<i32>,
    /// [`Panel::name_scroll`], as far as there is anything to scroll.
    pub name_offset: Computed<i32>,
    /// The directory the last rescan read, which tells a re-read (keep the
    /// tags) from a move (drop them).
    listed: Rc<RefCell<Option<Place>>>,
    /// Set by [`Panel::enter`] for the rescan that is about to happen, so
    /// the cursor can land on the directory we just climbed out of.
    pub return_to: Rc<RefCell<Option<String>>>,
    /// Set by [`Panel::reload`]: for a re-read of *that* directory to put
    /// back.  Ignored if the panel has gone somewhere else meanwhile.
    keep: Rc<RefCell<Option<Kept>>>,
    /// Set while a directory the panel has moved to is still being read on
    /// its thread, which takes a slow disk or a dead network mount longer
    /// than a frame: the rows say *Reading directory...* meanwhile.
    pub scanning: Reactive<bool>,
    /// Counts the reads started, so one that lands after a later one was
    /// asked for is dropped; the read still on its thread, if any; and the
    /// repeat waiting for it.
    generation: Rc<Cell<u64>>,
    pending: Rc<RefCell<Option<ScanRequest>>>,
    waiting: Rc<RefCell<Option<Repeat>>>,
}

impl std::ops::Deref for Panel {
    type Target = ListViewer;

    fn deref(&self) -> &ListViewer {
        &self.base
    }
}

impl Panel {
    /// Whether a listing shows a Nerd Font glyph beside each name.  `auto`
    /// means "whenever the terminal can draw one" and `none` refuses even
    /// then, which is what a sheet aiming at strict DOS fidelity sets.  The
    /// application's to declare rather than the kit's: navkit draws box
    /// frames and knows nothing about icons.
    pub const ICONS: StyleProperty = StyleProperty::keyword("icons", "auto", &["auto", "none"]);

    /// What stands in the gutter of a tagged entry: DN's default
    /// `FMSetup.TagChar`, CP437's `$FB`.
    pub const TAG_CHAR: char = '√';
    /// [`Panel::TAG_CHAR`] where the terminal draws ASCII only.
    pub const TAG_CHAR_ASCII: char = '+';

    /// A panel on the current directory: what markup constructs, with
    /// nothing but the tree and a frame.  The desktop seeds the real path.
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        Panel::on(tree, PathBuf::from("."), frame)
    }

    /// A panel listing `path`.
    ///
    /// The path is *seeded* rather than bound, which is the rule a panel is
    /// the reason for: [`Panel::enter`] assigns `path` on every descent, and
    /// a bound cell would have its binding replaced by the first one.
    pub fn on(tree: &mut Tree, path: PathBuf, frame: Frame) -> WidgetId {
        tree.insert_building(frame, move |tree, id, geometry| {
            Panel::build(tree, id, geometry, path)
        })
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry, path: PathBuf) -> Panel {
        let base = ListViewer::build(tree, id, geometry);
        let view_mode = Reactive::new(ShowMode::Simple).named("Panel.view_mode");
        let gutter_width = Computed::new(move || gutter_of(&geometry)).named("Panel.gutter_width");
        let (inset, inner) = (base.inset, base.inner_width);
        let (items, scroll, rows) = (base.items, base.scroll, base.rows);
        let detail = Computed::new(move || {
            let owner = items.with(|items| owner_width(items));
            detail_columns(inset.get(), inner.get(), owner)
        })
        .named("Panel.detail_columns");
        let listed = Computed::new(move || {
            let names = items.with(|items| name_lengths(items));
            list_columns(
                &names,
                scroll.get(),
                rows.get(),
                inset.get(),
                inner.get(),
                gutter_width.get(),
            )
        })
        .named("Panel.list_columns");
        // In the list mode, the items in every column shown whole: Python's
        // `capacity` override, rebinding the list's markup property.
        base.capacity.bind(move || {
            if view_mode.get() != ShowMode::List {
                return rows.get();
            }
            let right = inset.get() + inner.get();
            let whole = listed.with(|columns| {
                columns
                    .iter()
                    .filter(|column| column.1 + column.2 <= right)
                    .count()
            });
            rows.get() * (whole.max(1) as i32)
        });
        let quick_search: Reactive<Option<String>> =
            Reactive::new(None).named("Panel.quick_search");
        let name_width =
            Computed::new(move || (geometry.width.get() - 12).max(1)).named("Panel.name_width");
        // The cells a name has in the simple and the detailed modes, less
        // the gutter.
        let name_room = Computed::new(move || {
            let width = if view_mode.get() == ShowMode::Detailed {
                detail.with(|columns| columns.first().map_or(0, |column| column.2))
            } else {
                name_width.get().max(1)
            };
            (width - gutter_width.get()).max(0)
        })
        .named("Panel.name_room");
        let max_name_scroll = Computed::new(move || {
            if view_mode.get() == ShowMode::List {
                return 0;
            }
            let longest = items.with(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get::<DirEntry>())
                    .map(|entry| text_width(&entry.name))
                    .max()
            });
            longest.map_or(0, |longest| (longest - name_room.get()).max(0))
        })
        .named("Panel.max_name_scroll");
        let name_scroll = Reactive::new(0).named("Panel.name_scroll");
        let name_offset =
            Computed::new(move || name_scroll.get().min(max_name_scroll.get()).max(0))
                .named("Panel.name_offset");
        Panel {
            base,
            path: Reactive::new(path).named("Panel.path"),
            reload_token: Reactive::new(0_u64).named("Panel.reload_token"),
            title_margin: Reactive::new(0).named("Panel.title_margin"),
            name_width,
            view_mode,
            // Seeded, not bound: Ctrl+H toggles it per panel.
            show_hidden: Reactive::new(
                crate::settings::shared().system.show_hidden.get_untracked(),
            )
            .named("Panel.show_hidden"),
            sort_mode: Reactive::new(
                crate::settings::shared()
                    .panel_defaults
                    .sort_by
                    .get_untracked(),
            )
            .named("Panel.sort_mode"),
            display: Reactive::new(None).named("Panel.display"),
            file_mask: Reactive::new(filetypes::ALL_FILES.to_string()).named("Panel.file_mask"),
            found: Reactive::new(None).named("Panel.found"),
            gutter_width,
            detail_columns: detail,
            list_columns: listed,
            marked: Reactive::new(Marked::new()).named("Panel.marked"),
            quick_search,
            searching: Computed::new(move || quick_search.with(Option::is_some))
                .named("Panel.searching"),
            name_scroll,
            max_name_scroll,
            name_offset,
            listed: Rc::new(RefCell::new(None)),
            return_to: Rc::new(RefCell::new(None)),
            keep: Rc::new(RefCell::new(None)),
            scanning: Reactive::new(false).named("Panel.scanning"),
            generation: Rc::default(),
            pending: Rc::default(),
            waiting: Rc::default(),
        }
    }

    // -- the listing --------------------------------------------------------

    /// Re-read the directory, whenever the path or the token changes.
    ///
    /// **Read on a thread** ([`read_directory`]), so a directory on a slow
    /// disk or a hung network mount does not stop the screen.  One read
    /// within [`SCAN_GRACE`] -- which is nearly every one -- is shown in this
    /// same frame, as it always was; a slower one is shown when it is done,
    /// unless the panel has moved on by then.  With no application running (a
    /// test driving the model), the read is waited for.
    ///
    /// Python's effect spawns a task to await the read; an effect cannot
    /// reach the tree to spawn, so it registers a repeat on `repeats` that
    /// looks for the answer and ends itself, as the manager's locate does.
    fn rescan(&self, repeats: Repeats) -> impl Fn() + 'static {
        let (path, reload_token, note) = (self.path, self.reload_token, self.return_to.clone());
        let (show_hidden, keep, listed) =
            (self.show_hidden, self.keep.clone(), self.listed.clone());
        let sort_mode = self.sort_mode;
        let (display, file_mask, found) = (self.display, self.file_mask, self.found);
        let (items, error, scanning) = (self.items, self.error, self.scanning);
        let (generation, pending, waiting) = (
            self.generation.clone(),
            self.pending.clone(),
            self.waiting.clone(),
        );
        let apply = Rc::new(self.applier());
        move || {
            reload_token.get(); // read for the dependency; this is what Ctrl+R moves
            let shown = show_hidden.get();
            let sort = sort_mode.get();
            let mask = file_mask.get();
            // Alt+S re-reads, as DN's `Setup` did (`RereadDir`).  The
            // defaults are read at each read, not followed: changing them
            // re-sorts a panel following them at its next read.
            let own = display.get();
            let first = navkit::reactive::untracked(|| KindsFirst {
                executables: shows_in(own.as_ref(), "executables_first"),
                archives: shows_in(own.as_ref(), "archives_first"),
            });
            let here = path.get();
            let mut listing = found.get();
            if listing
                .as_ref()
                .is_some_and(|listing| listing.0.borrow().origin != here)
            {
                // The panel went somewhere: the *Find:* listing is left behind.
                // An effect's own write does not wake it again.
                found.set(None);
                listing = None;
            }
            // Taken now, for this read: a later move or reload sets its own.
            let mut request = ScanRequest {
                path: here.clone(),
                return_to: note.borrow_mut().take(),
                keep: keep.borrow_mut().take(),
                place: (here.clone(), listing.as_ref().map(Found::id)),
            };
            if let Some(superseded) = pending.borrow().as_ref()
                && superseded.path == here
                && request.return_to.is_none()
                && request.keep.is_none()
            {
                // A read superseded before it landed hands on where the
                // cursor was to go, unless the new one says otherwise.
                request.return_to = superseded.return_to.clone();
                request.keep = superseded.keep.clone();
            }
            generation.set(generation.get() + 1);
            let current = generation.get();
            if let Some(old) = waiting.borrow_mut().take() {
                old.cancel();
            }
            let restat = match &listing {
                Some(listing) if listing.0.borrow().live => {
                    // Still being searched: the entries as found, only ordered.
                    let mut entries = vec![up_entry()];
                    entries.extend(
                        listing
                            .0
                            .borrow()
                            .entries
                            .iter()
                            .filter(|entry| shown || !entry.name.starts_with('.'))
                            .cloned(),
                    );
                    apply(request, order_entries(entries, &sort, first), None);
                    return;
                }
                Some(listing) => Some(listing.0.borrow().entries.clone()),
                None => None,
            };
            let (sender, receiver) = mpsc::channel::<Scanned>();
            let before = hooks::BEFORE_SCAN.with(|hook| hook.borrow().clone());
            let scanned = here.clone();
            SCANNER.spawn(move || {
                if let Some(before) = before {
                    before(&scanned);
                }
                let _ = sender.send(match restat {
                    Some(entries) => restat_found(&entries, shown, &sort, first, &mask),
                    None => read_directory(&scanned, shown, &sort, first, &mask),
                });
            });
            if !repeats.is_running() {
                if let Ok((listing, problem)) = receiver.recv() {
                    apply(request, listing, problem);
                }
                return;
            }
            let grace = hooks::SCAN_GRACE.with(Cell::get).unwrap_or(SCAN_GRACE);
            match receiver.recv_timeout(grace) {
                Ok((listing, problem)) => apply(request, listing, problem),
                Err(mpsc::RecvTimeoutError::Disconnected) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if listed.borrow().as_ref() != Some(&request.place) {
                        // Somewhere new: its rows are not the last directory's.
                        items.set(Vec::new());
                        error.set(None);
                        scanning.set(true);
                    }
                    *pending.borrow_mut() = Some(request.clone());
                    let (apply, generation, waiting_slot) =
                        (apply.clone(), generation.clone(), waiting.clone());
                    let request = RefCell::new(Some(request));
                    let repeat = repeats.call_every(SCAN_POLL, move |_tree| {
                        let landed = match receiver.try_recv() {
                            Ok(scanned) => Some(Some(scanned)),
                            Err(mpsc::TryRecvError::Empty) => None,
                            Err(mpsc::TryRecvError::Disconnected) => Some(None),
                        };
                        if let Some(scanned) = landed {
                            if let Some(repeat) = waiting_slot.borrow_mut().take() {
                                repeat.cancel();
                            }
                            // Unless the panel has been somewhere else, or
                            // re-read, since.
                            if let (Some((listing, problem)), Some(request)) =
                                (scanned, request.borrow_mut().take())
                                && generation.get() == current
                            {
                                apply(request, listing, problem);
                            }
                        }
                        Box::pin(async {})
                    });
                    *waiting.borrow_mut() = Some(repeat);
                }
            }
        }
    }

    /// What shows a read of a request's path: Python's `_apply`.
    fn applier(&self) -> impl Fn(ScanRequest, Vec<DirEntry>, Option<String>) + 'static {
        let (quick_search, name_scroll) = (self.quick_search, self.name_scroll);
        let (listed, marked, pending, scanning) = (
            self.listed.clone(),
            self.marked,
            self.pending.clone(),
            self.scanning,
        );
        let (items, error, cursor, scroll) = (self.items, self.error, self.cursor, self.scroll);
        move |request, listing, problem| {
            *pending.borrow_mut() = None;
            scanning.set(false);
            let here = request.path;
            // Peeked, not read: the rescan must not depend on the tags, or
            // every Insert would re-read the directory.
            let mut tags = marked.get_untracked();
            if listed.borrow().as_ref() != Some(&request.place) {
                tags.clear();
                quick_search.set(None);
                name_scroll.set(0);
            } else if !tags.is_empty() {
                tags.retain(|key| listing.iter().any(|entry| &entry.key() == key));
            }
            marked.set(tags);
            *listed.borrow_mut() = Some(request.place);
            let target = request.return_to;
            if let Some((directory, name, at, scrolled)) = request.keep
                && target.is_none()
                && here == directory
            {
                // A re-read of the same directory: the cursor stays on its
                // entry, or where the entry was if it went, and the view does
                // not jump.
                let found = listing.iter().position(|item| item.key() == name);
                let last = (listing.len() as i32 - 1).max(0);
                let index = found.map_or(at.min(last), |found| found as i32);
                items.set(listing.into_iter().map(Item::new).collect());
                error.set(problem);
                cursor.set(index);
                scroll.set(scrolled);
                return;
            }
            let index = target
                .and_then(|target| listing.iter().position(|item| item.name == target))
                .unwrap_or(0);
            items.set(listing.into_iter().map(Item::new).collect());
            error.set(problem);
            cursor.set(index as i32);
            scroll.set(0);
        }
    }

    /// What the panel lists, as entries.
    pub fn entries(&self) -> Vec<DirEntry> {
        self.items
            .get()
            .iter()
            .filter_map(|item| item.get::<DirEntry>().cloned())
            .collect()
    }

    /// The entry under the cursor, if the listing has one.
    /// Which read the listing is from: bumped each time the panel starts
    /// reading its directory, so work done for its rows can tell whether
    /// they are still the ones shown.
    pub fn listing(&self) -> u64 {
        self.generation.get()
    }

    pub fn selected_entry(&self) -> Option<DirEntry> {
        self.selected.get()?.get::<DirEntry>().cloned()
    }

    /// Re-read the directory this panel shows, keeping the cursor on its
    /// entry.
    ///
    /// DOS Navigator's re-read after a command left the cursor where it was;
    /// this one used to send it back to the top, so the file just run, or
    /// just renamed by a command, was lost.
    pub fn reload(&self) {
        self.reload_at(None);
    }

    /// [`Panel::reload`], the cursor going to `key` ([`DirEntry::key`])
    /// instead if it is there: the entry just renamed.
    ///
    /// A plain re-read leaves a re-read already pending for this directory
    /// where it said the cursor goes: Alt+F6's rename asks for one on the new
    /// name and then raises `FileSaved`, whose re-read of every panel on the
    /// directory comes before the first has run (Python emits first).
    pub fn reload_at(&self, key: Option<String>) {
        let path = self.path.get_untracked();
        let pending = self
            .keep
            .borrow()
            .as_ref()
            .is_some_and(|kept| kept.0 == path);
        let entry = self
            .selected
            .get_untracked()
            .and_then(|item| item.get::<DirEntry>().cloned())
            .filter(|_| key.is_some() || !pending);
        if let Some(entry) = entry {
            *self.keep.borrow_mut() = Some((
                path,
                key.unwrap_or_else(|| entry.key()),
                self.cursor.get_untracked(),
                self.scroll.get_untracked(),
            ));
        }
        self.reload_token.update(|token| token + 1);
    }

    /// Ctrl+H: hide the dot-files, or show them again.
    ///
    /// A re-read like [`Panel::reload`]'s, so the cursor stays on its entry,
    /// or where it was if that entry is the one just hidden.  A tag on a name
    /// that goes is dropped with it, so nothing unseen stays selected.
    /// Order the listing by `mode`: what Alt+B's choice does (`CM_SortBy`).
    ///
    /// A re-read, as DN's `RereadDir` was, keeping the cursor on its entry;
    /// the mode it already has changes nothing.  Panics on a mode not in
    /// [`SORT_MODES`], where Python raises `ValueError`.
    pub fn sort_by(&self, mode: &str) {
        assert!(SORT_MODES.contains(&mode), "unknown sort mode {mode:?}");
        if self.sort_mode.get_untracked() == mode {
            return;
        }
        if let Some(entry) = self.selected_entry() {
            *self.keep.borrow_mut() = Some((
                self.path.get_untracked(),
                entry.key(),
                self.cursor.get_untracked(),
                self.scroll.get_untracked(),
            ));
        }
        self.sort_mode.set(mode.to_string());
    }

    /// Whether *Display* box `option` is on for this panel: its own, once
    /// Alt+S has set them, else the *New Manager defaults*' -- read live, a
    /// departure: DN copied the defaults into each manager it made, and only
    /// *Panel Options* changed one.
    pub fn shows(&self, option: &str) -> bool {
        shows_in(self.display.get().as_ref(), option)
    }

    /// Alt+S's answer (DN's `Setup`): this panel's order, *Display* boxes and
    /// file mask, and one re-read keeping the cursor on its entry.  Panics on
    /// a mode not in [`SORT_MODES`], where Python raises `ValueError`.
    pub fn set_options(&self, sort: &str, display: Marked, mask: &str) {
        assert!(SORT_MODES.contains(&sort), "unknown sort mode {sort:?}");
        if let Some(entry) = self.selected_entry() {
            *self.keep.borrow_mut() = Some((
                self.path.get_untracked(),
                entry.key(),
                self.cursor.get_untracked(),
                self.scroll.get_untracked(),
            ));
        }
        let mask = mask.trim();
        // Effects run once the handler returns, so the three are one re-read.
        self.sort_mode.set(sort.to_string());
        self.display.set(Some(display));
        self.file_mask.set(if mask.is_empty() {
            filetypes::ALL_FILES.to_string()
        } else {
            mask.to_string()
        });
    }

    pub fn toggle_hidden(&self) {
        if let Some(entry) = self.selected_entry() {
            *self.keep.borrow_mut() = Some((
                self.path.get_untracked(),
                entry.key(),
                self.cursor.get_untracked(),
                self.scroll.get_untracked(),
            ));
        }
        self.show_hidden.update(|shown| !shown);
    }

    /// `(x, y, width)` of the name at the cursor, past its gutter, in this
    /// panel's own cells; None when it is not on show.  Where Alt+F6's line
    /// goes, as DN put `TInputFName` over `LastCurPos`.
    pub fn name_cell(&self) -> Option<(i32, i32, i32)> {
        let index = self.cursor.get_untracked();
        let count = navkit::reactive::untracked(|| self.items.with(Vec::len)) as i32;
        if !(0..count).contains(&index) {
            return None;
        }
        let gutter = self.gutter_width.get_untracked();
        let top = self.inset.get_untracked() + self.header.get_untracked();
        let rows = self.rows.get_untracked();
        match self.view_mode.get_untracked() {
            ShowMode::List => {
                let right = self.inset.get_untracked() + self.inner_width.get_untracked();
                self.list_columns
                    .get_untracked()
                    .into_iter()
                    .find(|&(first, _, _)| (first as i32) <= index && index < first as i32 + rows)
                    .map(|(first, x, width)| {
                        (
                            x + gutter,
                            top + index - first as i32,
                            (width.min(right - x) - gutter).max(1),
                        )
                    })
            }
            mode => {
                let row = index - self.scroll.get_untracked();
                if !(0..rows).contains(&row) {
                    return None;
                }
                let (x, width) = if mode == ShowMode::Detailed {
                    let (_, x, width) = *self.detail_columns.get_untracked().first()?;
                    (x, width)
                } else {
                    (1, self.name_width.get_untracked().max(1))
                };
                Some((x + gutter, top + row, (width - gutter).max(1)))
            }
        }
    }

    /// Show `listing` in place of the directory, the cursor at its top.
    pub fn show_found(&self, listing: Found) {
        *self.keep.borrow_mut() = None;
        self.found.set(Some(listing));
    }

    /// `..` in a *Find:* listing: `ChangeUp`, back to the directory it was
    /// shown at, the cursor where the panel had left it.
    pub fn leave_found(&self) {
        if let Some(listing) = self.found.get_untracked() {
            *self.return_to.borrow_mut() = listing.0.borrow().return_to.clone();
            self.found.set(None);
        }
    }

    /// A found entry's own directory, the cursor on it: DN's `_CtrlPgDn` on a
    /// *Find:* listing (`GotoFile`).
    pub fn go_to_entry(&self, entry: &DirEntry) {
        let Some(directory) = entry.directory.clone() else {
            return;
        };
        *self.return_to.borrow_mut() = Some(entry.name.clone());
        self.found.set(None);
        self.path.set(directory);
    }

    /// Descend into the selected directory -- or, in a *Find:* listing, go
    /// back (`..`) or go to the entry, as DN's Enter did there.
    pub fn enter(&self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        if self.found.get_untracked().is_some() {
            if entry.name == ".." {
                self.leave_found();
            } else {
                self.go_to_entry(&entry);
            }
            return;
        }
        if !entry.is_dir {
            return;
        }
        let path = self.path.get();
        // The rescan is deferred, so the cursor we want afterwards has to be
        // left behind as a note rather than applied on the next line.
        *self.return_to.borrow_mut() = if entry.name == ".." {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        } else {
            None
        };
        let target = path.join(&entry.name);
        self.path
            .set(std::fs::canonicalize(&target).unwrap_or(target));
    }

    /// Go to the parent directory, the cursor on the one just left.
    ///
    /// DN's `_CtrlPgUp`: what choosing `..` does, from anywhere in the
    /// listing.  At the root there is nowhere to go and nothing happens.
    pub fn go_up(&self) {
        if self.found.get_untracked().is_some() {
            self.leave_found();
            return;
        }
        let path = self.path.get_untracked();
        let parent = std::fs::canonicalize(path.join("..")).unwrap_or_else(|_| path.clone());
        if parent == path {
            return;
        }
        *self.return_to.borrow_mut() = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        self.path.set(parent);
    }

    // -- tagging ------------------------------------------------------------

    /// The type mark of a bookmarked directory, in place of `/`: CP437's
    /// `$04`, a character DN could have drawn.  The ASCII tier keeps `/`.
    pub const BOOKMARK_MARK: char = '♦';

    /// Whether `entry` is a directory on the Alt+F1/Alt+F2 list.
    ///
    /// Asked of every directory row painted, through the cached
    /// [`bookmarks::bookmarked_paths`]; a database error panics, as the
    /// histories' do.  The panel's path is joined as it is, not resolved
    /// again, as Python's `os.path.join`.
    pub fn is_bookmarked(&self, entry: &DirEntry) -> bool {
        if !entry.is_dir || entry.name == ".." {
            return false;
        }
        let path = entry.path_in(&self.path.get_untracked());
        bookmarks::bookmarked_paths()
            .expect("the bookmarks")
            .contains(path.to_string_lossy().as_ref())
    }

    /// Whether `entry` is tagged.
    pub fn is_marked(&self, entry: &DirEntry) -> bool {
        self.marked.with(|marked| marked.contains(&entry.key()))
    }

    /// Take the tags off the entries at `paths`: what a copy, a move or an
    /// erase leaves of the ones it finished.
    pub fn untag_paths(&self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let here = self.path.get_untracked();
        let done: Vec<DirEntry> = navkit::reactive::untracked(|| self.entries())
            .into_iter()
            .filter(|entry| paths.contains(&entry.path_in(&here)))
            .collect();
        self.untag(&done);
    }

    /// Take `entries`' tags off: what an operation done on them leaves.
    pub fn untag(&self, entries: &[DirEntry]) {
        let keys: Marked = entries.iter().map(DirEntry::key).collect();
        let marked = self.marked.get_untracked();
        if !keys.is_disjoint(&marked) {
            self.marked.set(marked.difference(&keys).cloned().collect());
        }
    }

    /// Insert: tag or untag the entry under the cursor, and step down.
    ///
    /// DN's `kbIns` in `TFilePanel.HandleEvent`: `..` is never tagged -- DN
    /// refused any name starting with a dot, which in DOS meant only `.` and
    /// `..` -- and the cursor moves down one either way, so holding Insert
    /// tags a run.
    pub fn toggle_mark(&self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        if entry.name != ".." {
            self.marked.update(|marked| {
                let mut marked = marked.clone();
                let key = entry.key();
                if !marked.remove(&key) {
                    marked.insert(key);
                }
                marked
            });
        }
        self.move_cursor(1);
    }

    /// Gray `+` and `-`: tag, or untag, every entry `mask` matches.
    ///
    /// DN's `SelectFiles`: selecting passes directories over and unselecting
    /// does not, `invert` is *Except mask* (the entries the mask does **not**
    /// match), and `..` is never tagged.  `mask` is one or more shell
    /// patterns joined by `;`, matched as a POSIX glob -- case counting, and
    /// `*.*` needing a dot ([`filetypes::matches`]).
    pub fn select_group(&self, mask: &str, select: bool, invert: bool) {
        let patterns = filetypes::patterns(mask);
        if patterns.is_empty() {
            return;
        }
        let matched: Marked = self
            .entries()
            .into_iter()
            .filter(|entry| {
                entry.name != ".."
                    && (!select || !entry.is_dir)
                    && filetypes::matches(&entry.name, &patterns) != invert
            })
            .map(|entry| entry.key())
            .collect();
        self.marked.update(|marked| {
            if select {
                marked.union(&matched).cloned().collect()
            } else {
                marked.difference(&matched).cloned().collect()
            }
        });
    }

    /// Gray `*`: DN's `InvertSelection`.
    ///
    /// Every file's tag flips; a directory's flips only with `directories`
    /// (Ctrl+Gray `*`) and otherwise keeps whatever it had.  `..` is never
    /// tagged.
    pub fn invert_marks(&self, directories: bool) {
        let flipped: Marked = self
            .entries()
            .into_iter()
            .filter(|entry| entry.name != ".." && (directories || !entry.is_dir))
            .map(|entry| entry.key())
            .collect();
        self.marked
            .update(|marked| marked.symmetric_difference(&flipped).cloned().collect());
    }

    /// The tagged entries, in listing order.
    pub fn marked_entries(&self) -> Vec<DirEntry> {
        let marked = self.marked.get();
        self.entries()
            .into_iter()
            .filter(|entry| marked.contains(&entry.key()))
            .collect()
    }

    /// The tag sign on this terminal, or none with File Manager Setup's
    /// *Tag character* off: the colour alone.
    ///
    /// The sign is *Tag sign*'s first character, [`Panel::TAG_CHAR`] where it
    /// is empty; [`Panel::TAG_CHAR_ASCII`] where the terminal draws ASCII only
    /// and the sign is not ASCII.  Python answers `""` for none.
    pub fn tag_char(&self) -> Option<char> {
        let setup = crate::settings::shared().file_manager;
        if !setup.tag_character.get() {
            return None;
        }
        let sign = setup
            .tag_sign
            .with(|sign| sign.chars().next())
            .unwrap_or(Panel::TAG_CHAR);
        if self.geometry.glyphs() <= GLYPHS_ASCII && !sign.is_ascii() {
            return Some(Panel::TAG_CHAR_ASCII);
        }
        Some(sign)
    }

    // -- painting -----------------------------------------------------------

    /// Whether to reserve the icon gutter.
    ///
    /// Both halves have to agree, the way a terminal's mouse support and the
    /// caller's wish for it do: the sheet says whether icons are wanted and
    /// the terminal says whether its font could draw one.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show_icons(&self) -> bool {
        show_icons_of(&self.geometry)
    }

    /// Columns held back at the left of a row, for the icon or the type mark.
    ///
    /// Two with an icon, not one.  A Nerd Font *Mono* build patches its icons
    /// to a single cell but the plain build does not, and the difference is
    /// invisible until a name starts one column late on somebody else's
    /// terminal.  Without one it is a single cell holding
    /// [`DirEntry::type_mark`] -- and always kept, because a tagged entry's
    /// [`Panel::tag_char`] is drawn there too.
    pub fn gutter(&self) -> i32 {
        gutter_of(&self.geometry)
    }

    // -- show modes ---------------------------------------------------------

    /// Ctrl+Y: the next of [`ShowMode::ALL`], the last wrapping to the first.
    ///
    /// The heading row comes and goes with it: the simple mode is the panel
    /// as it always was, and the other two title their columns.
    pub fn cycle_view_mode(&self) {
        let mode = self.view_mode.get_untracked().next();
        self.view_mode.set(mode);
        follow_column_titles(self.view_mode, self.base.header);
        self.name_scroll.set(0);
    }

    // -- scrolling the names ------------------------------------------------

    /// Whether the names can scroll by `step`'s sign.
    pub fn can_scroll_names(&self, step: i32) -> bool {
        let offset = self.name_offset.get();
        if step < 0 {
            offset > 0
        } else {
            offset < self.max_name_scroll.get()
        }
    }

    /// Left and Right in the simple and detailed modes: every name a cell
    /// along (`step` cells).
    pub fn scroll_names(&self, step: i32) {
        let limit = self.max_name_scroll.get_untracked();
        self.name_scroll
            .set((self.name_offset.get_untracked() + step).clamp(0, limit.max(0)));
    }

    /// How far PageUp and PageDown move: a screenful of columns in the list
    /// mode, a screen less a row otherwise.
    pub fn page(&self) -> i32 {
        if self.view_mode.get() == ShowMode::List {
            self.capacity.get().max(1)
        } else {
            self.base.page()
        }
    }

    // -- quick search -------------------------------------------------------

    /// What the footer says before what the search has typed.
    pub const SEARCH_LABEL: &'static str = " Search: ";

    /// Ctrl+S: start searching, with nothing typed yet.
    pub fn start_quick_search(&self) {
        if self.quick_search.get_untracked().is_none() {
            self.quick_search.set(Some(String::new()));
        }
    }

    /// The first entry from `start` on, wrapping, whose name `text` begins.
    ///
    /// Case folded, and `*` and `?` are wildcards, as they are in Midnight
    /// Commander's; everything else is literal (navml's
    /// [`quick_search::begins_with`], which the tree shares).  `..` is never
    /// found: it is not a name anybody searches for.
    fn find(&self, text: &str, start: usize) -> Option<usize> {
        let names: Vec<String> = self.entries().into_iter().map(|entry| entry.name).collect();
        (0..names.len())
            .map(|step| (start + step) % names.len())
            .find(|&index| {
                let name = &names[index];
                name != ".." && quick_search::begins_with(name, text)
            })
    }

    /// A key while searching: true if the search took it.
    ///
    /// Enter and Esc end the search where it stands.  Any other key that is
    /// not the search's ends it too and is declined, so it goes on to do
    /// what it always does -- Down moves, F3 views.
    fn search_key(&self, event: &KeyEvent) -> bool {
        let text = self.quick_search.get_untracked().unwrap_or_default();
        let cursor = self.cursor.get_untracked().max(0) as usize;
        if event.is_printable()
            && let Some(char) = event.char
        {
            let typed = format!("{text}{char}");
            if let Some(found) = self.find(&typed, cursor) {
                self.cursor.set(found as i32);
                self.quick_search.set(Some(typed));
            }
            return true;
        }
        if event.matches(&["backspace"]) {
            let mut shorter = text;
            shorter.pop();
            self.quick_search.set(Some(shorter));
            return true;
        }
        if event.matches(&["ctrl+s"]) {
            if !text.is_empty()
                && let Some(found) = self.find(&text, cursor + 1)
            {
                self.cursor.set(found as i32);
            }
            return true;
        }
        self.quick_search.set(None);
        event.matches(&["enter", "escape"])
    }

    /// In the list mode Left and Right move a column, as DN's `kbLeft` and
    /// `kbRight` did.  Otherwise they are declined, and reach the command
    /// line.
    fn column_key(&self, event: &KeyEvent) -> bool {
        let rows = self.rows.get();
        if self.view_mode.get() != ShowMode::List || self.geometry.inert.get() || rows == 0 {
            return false;
        }
        let cursor = self.cursor.get();
        let last = self.items.with(Vec::len) as i32 - 1;
        match event.key.as_str() {
            "left" => self.move_cursor(-rows.min(cursor)),
            "right" => self.move_cursor(rows.min(last - cursor)),
            _ => return false,
        }
        true
    }

    /// The follow-the-cursor effect: the list's, unless in the list mode,
    /// which scrolls a whole column at a time.
    ///
    /// `scroll` then stays a multiple of `rows`, so a column's contents --
    /// and so its width -- do not change as the cursor moves through it.
    /// Python's override of `_follow_cursor`.
    fn follow(&self) -> impl Fn() + 'static {
        let (view_mode, cursor, scroll, rows) =
            (self.view_mode, self.cursor, self.scroll, self.rows);
        let (items, inset, inner, gutter) =
            (self.items, self.inset, self.inner_width, self.gutter_width);
        move || {
            if view_mode.get() != ShowMode::List {
                follow_rows(cursor, scroll, rows);
                return;
            }
            let rows = rows.get();
            if rows <= 0 {
                return;
            }
            let current = cursor.get();
            let names = items.with(|items| name_lengths(items));
            let (inset, inner, gutter) = (inset.get(), inner.get(), gutter.get());
            let right = inset + inner;
            let mut offset = scroll.get_untracked();
            offset -= offset.rem_euclid(rows);
            if current < offset {
                offset = current - current.rem_euclid(rows);
            }
            // Advance a column at a time until the cursor's is shown whole.
            // The columns depend on the scroll, so each step lays them out
            // again.
            let within = |first: usize| (first as i32) <= current && current < first as i32 + rows;
            loop {
                let columns = list_columns(&names, offset, rows, inset, inner, gutter);
                if columns.is_empty()
                    || columns
                        .iter()
                        .any(|&(first, x, width)| within(first) && x + width <= right)
                    || within(columns[0].0)
                {
                    break;
                }
                offset += rows;
            }
            scroll.set(offset);
        }
    }

    /// The divider between columns: always single, whatever the frame, as
    /// DN's were.
    pub(crate) fn divider_glyph(&self) -> String {
        glyphs::charset("single", self.geometry.glyphs())[5].to_string()
    }

    /// The tag, the icon or the type mark, and the name, in `width` cells.
    ///
    /// A tag takes the gutter over whichever of the other two it would hold:
    /// the colour says *tagged* too, but not on a monochrome terminal.
    #[allow(clippy::too_many_arguments)] // Python's signature, `offset` included
    fn draw_name(
        &self,
        surface: &mut dyn Surface,
        x: i32,
        y: i32,
        width: i32,
        entry: &DirEntry,
        style: Style,
        offset: i32,
    ) {
        let gutter = self.gutter().min(width);
        if gutter > 0 {
            let tag = self.tag_char().filter(|_| self.is_marked(entry));
            let mark = if let Some(tag) = tag {
                tag.to_string()
            } else if show_icons_of(&self.geometry) {
                let bookmarked = self.is_bookmarked(entry);
                icons::icon_for(&entry.name, entry.is_dir, entry.type_mark(), bookmarked)
                    .to_string()
            } else if self.geometry.glyphs() > GLYPHS_ASCII && self.is_bookmarked(entry) {
                Panel::BOOKMARK_MARK.to_string()
            } else {
                entry.type_mark().to_string()
            };
            surface.draw_text(x, y, &mark, style, Some(gutter));
        }
        if width > gutter {
            let room = width - gutter;
            let name = window_text(&entry.name, offset, room);
            surface.draw_text(x + gutter, y, &name, style, Some(room));
        }
    }

    /// `(heading, x, width)` for the columns of the current mode.
    pub(crate) fn column_spans(&self) -> Vec<(&'static str, i32, i32)> {
        match self.view_mode.get() {
            ShowMode::Simple => Vec::new(),
            ShowMode::Detailed => self
                .detail_columns
                .get()
                .into_iter()
                .map(|(column, x, width)| (column.heading(), x, width))
                .collect(),
            ShowMode::List => {
                let columns = self.list_columns.get();
                if columns.is_empty() {
                    return vec![("Name", self.inset.get(), self.inner_width.get())];
                }
                columns
                    .into_iter()
                    .map(|(_, x, width)| ("Name", x, width))
                    .collect()
            }
        }
    }

    /// The path across the top frame, clipped to fit.
    pub fn title_text(&self) -> String {
        // A *Find:* listing is titled with what it was found by (DN's drive
        // name, `Find: *.c`).
        let mut title = match self.found.get() {
            Some(listing) => listing.0.borrow().title.clone(),
            None => self.path.with(|path| path.to_string_lossy().into_owned()),
        };
        let room = (self.geometry.width.get() - 4 - 2 * self.title_margin.get()).max(4);
        if char_count(&title) > room {
            let keep = (room - 3).max(0) as usize;
            let skip = title.chars().count() - keep;
            title = format!("...{}", title.chars().skip(skip).collect::<String>());
        }
        format!(" {title} ")
    }

    /// The selected name, or an item count when there is nothing to name --
    /// or, with entries tagged, how much they hold.
    ///
    /// While searching, what the search has typed instead.
    ///
    /// A symlink is named `name -> target`, as `ls -l` shows it.
    pub fn footer_text(&self) -> String {
        if let Some(text) = self.quick_search.get() {
            return format!("{}{text} ", Panel::SEARCH_LABEL);
        }
        // *Selected files* and *Current file* say which of the two the line
        // may show; with neither it is empty ([`Panel::shows`]).
        let marked = if self.shows("selected_files") {
            self.marked_entries()
        } else {
            Vec::new()
        };
        let summary = if !marked.is_empty() {
            // DN's info line: `dlBytesIn` and `dlSelectedFiles`.
            let size: u64 = marked.iter().map(|entry| entry.size).sum();
            format!(
                " {} bytes in {} selected files ",
                grouped(size),
                marked.len()
            )
        } else if !self.shows("current_file") {
            return String::new();
        } else {
            match self.selected_entry() {
                Some(entry) if entry.directory.is_some() => {
                    // DN's find panel gave the file's directory a row of its
                    // own; here it is the whole path, its start cut as the
                    // title's is.
                    let text = entry
                        .path_in(&self.path.get())
                        .to_string_lossy()
                        .into_owned();
                    let room = (self.geometry.width.get() - 6).max(4);
                    let text = if char_count(&text) > room {
                        let keep = (room - 3) as usize;
                        let skip = text.chars().count() - keep;
                        format!("...{}", text.chars().skip(skip).collect::<String>())
                    } else {
                        text
                    };
                    format!(" {text} ")
                }
                Some(DirEntry {
                    name,
                    link_target: Some(target),
                    ..
                }) => format!(" {name} -> {target} "),
                Some(entry) => format!(" {} ", entry.name),
                None => format!(" {} items ", self.items.with(Vec::len)),
            }
        };
        let room = (self.geometry.width.get() - 4).max(1);
        if char_count(&summary) > room {
            summary
                .chars()
                .take((room - 1) as usize)
                .collect::<String>()
                + " "
        } else {
            summary
        }
    }

    /// What Enter and a double click mean here: descend, or run.
    ///
    /// A directory is descended into.  A file the user may execute is run --
    /// [`ExecuteFile`], emitted up to whoever runs commands.  Anything else
    /// is left alone.
    async fn choose(&self, id: WidgetId, tree: &mut Tree, answer: ListKey) -> bool {
        match answer {
            ListKey::Declined => false,
            ListKey::Taken => true,
            ListKey::Choose => {
                if self.found.get_untracked().is_some() {
                    self.enter();
                    return true;
                }
                if let Some(entry) = self.selected_entry()
                    && !entry.is_dir
                {
                    let path = entry.path_in(&self.path.get_untracked());
                    if path.is_file() && is_executable(&path) {
                        tree.emit_above(id, ExecuteFile { path }).await;
                    }
                    return true;
                }
                self.enter();
                true
            }
        }
    }
}

/// The heading row: the detailed and list modes', under File Manager Setup's
/// *Column titles*; also an effect, so unticking it takes the row away at
/// once.  The dividers stay either way.
fn follow_column_titles(view_mode: Reactive<ShowMode>, header: Reactive<i32>) {
    let titled = view_mode.get() != ShowMode::Simple
        && crate::settings::shared().file_manager.column_titles.get();
    header.set(if titled { 1 } else { 0 });
}

impl ListPainter for Panel {
    fn title_text(&self, _list: &ListViewer) -> String {
        Panel::title_text(self)
    }

    fn footer_text(&self, _list: &ListViewer) -> String {
        Panel::footer_text(self)
    }

    fn row_style(&self, list: &ListViewer, index: usize, item: &Item) -> Style {
        let entry = item.get::<DirEntry>();
        let mut classes = Vec::new();
        if entry.is_some_and(|entry| entry.is_dir) {
            classes.push("directory");
        }
        // *Files highlight*: off, every file is coloured alike.
        let highlight = self.shows("files_highlight");
        if let Some(category) = entry
            .filter(|_| highlight)
            .and_then(|entry| filetypes::category_of(&entry.name, entry.is_dir, entry.type_mark()))
        {
            classes.push(category);
        }
        if entry.is_some_and(|entry| self.is_marked(entry)) {
            classes.push("marked");
        }
        self.geometry
            .part_style("row", &classes, &[("selected", list.row_selected(index))])
    }

    fn render_row(
        &self,
        list: &ListViewer,
        frame: &Frame,
        surface: &mut dyn Surface,
        y: i32,
        index: usize,
        item: &Item,
    ) {
        let Some(entry) = item.get::<DirEntry>() else {
            return;
        };
        let style = self.row_style(list, index, item);
        if self.view_mode.get() == ShowMode::Detailed {
            let selected = self.row_selected(list, index);
            for (column, x, width) in self.detail_columns.get() {
                if column == Column::Name {
                    self.draw_name(surface, x, y, width, entry, style, self.name_offset.get());
                    continue;
                }
                if selected {
                    // The cursor bar covers the dividers; draw them back in it.
                    surface.draw_text(x - 1, y, &self.divider_glyph(), style, Some(1));
                }
                let text = fit_text(&entry.column_text(column), width);
                surface.draw_text(x, y, &text, style, Some(width));
            }
            return;
        }
        // Still an explicit limit: the name stops where the size column
        // begins, which is nearer than the edge the surface would clip at.
        self.draw_name(
            surface,
            1,
            y,
            self.name_width.get().max(1),
            entry,
            style,
            self.name_offset.get(),
        );
        surface.draw_text(frame.width - 9, y, &entry.display_size(), style, Some(8));
    }

    fn index_at(&self, list: &ListViewer, x: i32, y: i32) -> Option<usize> {
        if self.view_mode.get() != ShowMode::List {
            return list.row_at(y);
        }
        let row = y - list.inset.get() - list.header.get();
        if !(0..list.rows.get()).contains(&row) {
            return None;
        }
        let count = list.items.with(Vec::len);
        self.list_columns
            .get()
            .into_iter()
            .find(|&(_, left, width)| left <= x && x < left + width)
            .map(|(first, _, _)| first + row as usize)
            .filter(|&index| index < count)
    }

    fn render_items(&self, list: &ListViewer, frame: &Frame, surface: &mut dyn Surface) {
        if self.scanning.get() {
            let inset = list.inset.get();
            surface.draw_text(
                inset + 1,
                inset + list.header.get(),
                "Reading directory...",
                frame.style,
                Some((frame.width - 4).max(0)),
            );
            return;
        }
        if self.view_mode.get() != ShowMode::List {
            list.render_rows(frame, surface, self);
            return;
        }
        let top = list.inset.get() + list.header.get();
        let right = list.inset.get() + list.inner_width.get();
        let items = list.items.get();
        for (first, x, width) in self.list_columns.get() {
            // The last column may run past the edge: end its names at the
            // edge, so the marker is shown rather than clipped.
            let width = width.min(right - x);
            for row in 0..list.rows.get() {
                let index = first + row as usize;
                let Some(item) = items.get(index) else {
                    break;
                };
                let Some(entry) = item.get::<DirEntry>() else {
                    continue;
                };
                let style = self.row_style(list, index, item);
                if self.row_selected(list, index) {
                    surface.fill(x, top + row, width, 1, ' ', style);
                }
                self.draw_name(surface, x, top + row, width, entry, style, 0);
            }
        }
    }

    /// The column titles, and the dividers from them down to the last row.
    ///
    /// Drawn before the rows, so the cursor bar covers a divider it crosses
    /// -- DN's did.  Nothing in the simple mode, and nothing over an error;
    /// the dividers alone with *Column titles* off.
    /// A divider meets the frame in a tee at each end, `┬`/`┴` or `╤`/`╧` as
    /// the frame is single or double, except where the title or the footer
    /// already stands on that cell.
    fn render_header(&self, list: &ListViewer, frame: &Frame, surface: &mut dyn Surface) {
        if self.view_mode.get() == ShowMode::Simple || list.error.get().is_some() {
            return;
        }
        let top = list.inset.get();
        let bottom = top + list.header.get() + list.rows.get();
        let right = list.inset.get() + list.inner_width.get();
        let glyph = self.divider_glyph();
        let heading = self.geometry.part_style("heading", &[], &[]);
        let divider = self.geometry.part_style("divider", &[], &[]);
        let horizontal = self.geometry.box_charset()[4];
        let [_, _, top_tee, bottom_tee, _] = self.geometry.box_joins();
        let spans = self.column_spans();
        for (index, &(text, x, width)) in spans.iter().enumerate() {
            let shown = width.min(right - x);
            if shown <= 0 {
                break;
            }
            if list.header.get() > 0 {
                let text: String = text.chars().take(shown as usize).collect();
                let length = text.chars().count() as i32;
                surface.draw_text(
                    x + (shown - length).div_euclid(2),
                    top,
                    &text,
                    heading,
                    Some(shown),
                );
            }
            // Dividers go between columns: none after the last one.
            let edge = x + width;
            if index + 1 < spans.len() && edge < right {
                for y in top..bottom {
                    surface.draw_text(edge, y, &glyph, divider, Some(1));
                }
                if list.framed.get() {
                    for (y, tee) in [(0, top_tee), (frame.height - 1, bottom_tee)] {
                        let cell = surface.get(edge, y);
                        if cell.text.chars().eq([horizontal]) {
                            surface.set_cell(edge, y, tee, cell.style);
                        }
                    }
                }
            }
        }
    }
}

impl Widget for Panel {
    /// The column-titles row the detailed and list modes draw; the rules
    /// between their columns are the list's `divider`.
    fn parts(&self) -> &'static [&'static str] {
        &["heading"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    /// `ListViewer`'s, as Python's `Panel` inherits it: the size alone, so
    /// the scrollbar the list's markup placed keeps its own width.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.base.layout(id, tree, width, height);
    }

    /// The rescan before `ListViewer`'s two, because a rescan replaces the
    /// very list they are about to clamp a cursor onto.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        tree.effect(id, self.rescan(tree.repeats()))
            .named("Panel.rescan");
        self.base.declare_clamp(id, tree);
        tree.effect(id, self.follow()).named("Panel.follow_cursor");
        // The search ends when the keyboard leaves the panel.
        let (geometry, quick_search) = (self.geometry, self.quick_search);
        tree.effect(id, move || {
            if !geometry.focus_within.get() && quick_search.get_untracked().is_some() {
                quick_search.set(None);
            }
        })
        .named("Panel.end_search_unfocused");
        let (view_mode, header) = (self.view_mode, self.base.header);
        tree.effect(id, move || follow_column_titles(view_mode, header))
            .named("Panel.follow_column_titles");
    }

    fn edits_text_now(&self) -> Option<Computed<bool>> {
        Some(self.searching)
    }

    /// While searching, the caret after what has been typed, on the footer.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        let text = self.quick_search.get()?;
        if !self.base.framed.get() {
            return None;
        }
        let width = self.geometry.width.get();
        let x = ListViewer::label_x(width, &self.footer_text())
            + char_count(Panel::SEARCH_LABEL)
            + char_count(&text);
        Some((x.min(width - 2), self.geometry.height.get() - 1))
    }

    /// Enter on an executable, going up to whoever runs commands.
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ExecuteFile>()]
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if self.quick_search.get_untracked().is_some()
                && !self.geometry.inert.get()
                && self.search_key(event)
            {
                return true;
            }
            if self.column_key(event) {
                return true;
            }
            let answer = self.base.take_key_paging(event, self.page());
            self.choose(id, tree, answer).await
        })
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if event.action == MouseAction::Press && !event.is_wheel() {
            self.quick_search.set(None);
        }
        handled(self.base.take_press_with(id, tree, event, self))
    }

    /// Ctrl+double click is Ctrl+Enter, as in DOS Navigator; a plain one
    /// opens.
    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if event.ctrl
                && event.button == MouseButton::Left
                && self.index_at(&self.base, event.x, event.y).is_some()
            {
                if event.shift {
                    tree.emit_above(id, InsertPath).await;
                } else {
                    tree.emit_above(id, InsertName).await;
                }
                return true;
            }
            let answer = self.base.take_double_click_with(event, self);
            self.choose(id, tree, answer).await
        })
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.base.paint(frame, surface, self);
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["Panel"];
        names.extend(self.base.type_names());
        names
    }
}

/// Whether `geometry`'s panel shows a Nerd Font glyph beside each name: the
/// sheet wants icons and the terminal's font can draw one.
pub(crate) fn show_icons_of(geometry: &Geometry) -> bool {
    geometry.property(&Panel::ICONS) != Value::Keyword("none".to_string())
        && geometry.glyphs() >= GLYPHS_NERD
}

/// Columns held back for the icon: see [`Panel::gutter`].
fn gutter_of(geometry: &Geometry) -> i32 {
    if show_icons_of(geometry) { 2 } else { 1 }
}

/// Each item's name length in characters, as Python's `len(item.name)`.
fn name_lengths(items: &[Item]) -> Vec<usize> {
    items
        .iter()
        .map(|item| {
            item.get::<DirEntry>().map_or_else(
                || item.to_string().chars().count(),
                |entry| entry.name.chars().count(),
            )
        })
        .collect()
}

/// Whether the user may execute `path`: Python's `os.access(path, os.X_OK)`.
fn is_executable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `name` is a NUL-terminated string that outlives the call.
    unsafe { libc::access(name.as_ptr(), libc::X_OK) == 0 }
}
