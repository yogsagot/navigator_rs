//! File attributes: the model half of Alt+E, with no widget in it.
//!
//! DOS Navigator's `cmSetFAttr` edited the four DOS bits -- Archive, Hidden,
//! Read-Only, System -- and a date and time, and none of the four means
//! anything on Linux.  This is that command's Linux reading, and a
//! departure: the twelve mode bits, the owner and the group (Midnight
//! Commander's *Advanced chown*), and the modification time, which is DN's
//! own.
//!
//! What is DN's and what is not:
//!
//! * **One dialog for every tagged file**, as `dlgFilesAttr` was.  DN gave
//!   each bit a *Set* and a *Clear* box and left a bit ticked in neither
//!   alone; here that is one box with a third state, `[?]`, for a bit the
//!   files disagree on -- [`survey`] finds them, and an [`AttrRequest`]
//!   carries only the bits the user actually moved.
//! * **The owner and group are left alone unless named**, and the time
//!   unless changed.  A `None` in the request is *leave it*.
//! * **The owner goes first**, then the mode: `chown` clears set-user-ID and
//!   set-group-ID, and the mode written after it puts back what was asked
//!   for.
//! * **A tagged symbolic link is followed**, as the panel shows its target's
//!   mode.  Under a directory being recursed into, a link is **never**
//!   followed and never changed -- what it points at may be anywhere.
//! * **Recursion picks what it touches**: the files, the directories, or
//!   both, under every tagged directory.  The tagged entries themselves are
//!   always changed.  A directory is changed after its contents, unless it
//!   cannot be read into now -- then before, because the change is
//!   presumably what lets it be.
//! * **A failure asks whether to skip**, as Copy's and erase's do.
//!
//! The passwd and group databases, `mktime` and `utimensat` are libc's, as
//! Python's `pwd`, `grp` and `time` are thin over them.  The access time is
//! left alone with `UTIME_OMIT`, where Python writes back the float it read.

use std::ffi::{CStr, CString};
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use navml::datetime::{Date, TimeOfDay, format};

use crate::filecopy::error_message;
use crate::job::{Asker, Job, Stopped};

/// The mode bits the dialog's grid shows, in its order: owner, group and
/// others, each read/write/execute, then set-user-ID, set-group-ID, sticky.
/// Item *i* of the grid is `BITS[i]`.
pub const BITS: [u32; 12] = [
    0o400, 0o200, 0o100, 0o040, 0o020, 0o010, 0o004, 0o002, 0o001, 0o4000, 0o2000, 0o1000,
];

/// Every bit the dialog can change.
pub const MODE_MASK: u32 = 0o7777;

const SET_USER_ID: u32 = 0o4000;
const SET_GROUP_ID: u32 = 0o2000;
const STICKY: u32 = 0o1000;

/// What recursion touches under a tagged directory: Python's `"none"`,
/// `"files"`, `"dirs"`, `"all"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Recurse {
    #[default]
    None,
    Files,
    Directories,
    All,
}

/// The four, in the *Recurse* radio buttons' order: Python's `RECURSE`.
pub const RECURSE: [Recurse; 4] = [
    Recurse::None,
    Recurse::Files,
    Recurse::Directories,
    Recurse::All,
];

/// The *Attributes* box's first line while it works.
pub const CHANGING: &str = "Changing attributes of";

/// DN's `Date (D-M-Y)` and `Time (H:M:S)`, with a four-digit year.
pub const DATE_FORMAT: &str = "%d-%m-%Y";
pub const TIME_FORMAT: &str = "%H:%M:%S";

// -- bits -----------------------------------------------------------------------

/// `mode`'s bits as the grid's item mask.
pub fn to_items(mode: u32) -> i64 {
    BITS.iter()
        .enumerate()
        .filter(|(_, bit)| mode & **bit != 0)
        .map(|(index, _)| 1_i64 << index)
        .sum()
}

/// The grid's item `mask` as mode bits.
pub fn from_items(mask: i64) -> u32 {
    BITS.iter()
        .enumerate()
        .filter(|(index, _)| mask & (1 << index) != 0)
        .map(|(_, bit)| *bit)
        .sum()
}

/// `0644`, with `?` for a digit any `mixed` bit falls in.
pub fn octal(mode: u32, mixed: u32) -> String {
    [9, 6, 3, 0]
        .iter()
        .map(|shift| {
            if (mixed >> shift) & 0o7 != 0 {
                '?'
            } else {
                char::from_digit((mode >> shift) & 0o7, 8).unwrap_or('0')
            }
        })
        .collect()
}

/// `rwxr-sr-t`, as `ls -l` spells it, with `?` for a `mixed` bit.
pub fn symbolic(mode: u32, mixed: u32) -> String {
    let triplets = [
        (0o400, 0o200, 0o100, SET_USER_ID, 's'),
        (0o040, 0o020, 0o010, SET_GROUP_ID, 's'),
        (0o004, 0o002, 0o001, STICKY, 't'),
    ];
    let mut chars = String::new();
    for (read, write, execute, special, letter) in triplets {
        let plain = |bit: u32, set: char| {
            if mixed & bit != 0 {
                '?'
            } else if mode & bit != 0 {
                set
            } else {
                '-'
            }
        };
        chars.push(plain(read, 'r'));
        chars.push(plain(write, 'w'));
        chars.push(if mixed & (execute | special) != 0 {
            '?'
        } else if mode & special != 0 {
            if mode & execute != 0 {
                letter
            } else {
                letter.to_ascii_uppercase()
            }
        } else if mode & execute != 0 {
            'x'
        } else {
            '-'
        });
    }
    chars
}

/// One to four octal digits as mode bits; an error otherwise.
#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_octal(text: &str) -> Result<u32, String> {
    let text = text.trim();
    if !(1..=4).contains(&text.chars().count()) || !text.chars().all(|c| ('0'..='7').contains(&c)) {
        return Err(format!("{text:?} is not an octal mode"));
    }
    u32::from_str_radix(text, 8).map_err(|error| error.to_string())
}

// -- what the files are now -------------------------------------------------------

/// What a selection has in common, which is what the dialog opens on.
#[derive(Debug, Clone, Default)]
pub struct Survey {
    /// The bits set on every file.
    pub mode: u32,
    /// The bits set on some files and not on others.
    pub mixed: u32,
    /// The owner and group every file has, or `None` where they differ.
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    /// The modification time every file has, to the second, or `None`.
    pub mtime: Option<i64>,
    pub files: usize,
    pub dirs: usize,
    /// A lone entry's own metadata, for the info line.
    pub single: Option<Metadata>,
    /// A lone link's target, as `readlink` gives it.
    pub link_target: Option<String>,
}

/// What every one of `paths` has, and what they disagree on.
///
/// A link is read through, as the panel reads it; one pointing nowhere is
/// read as itself.  An entry that cannot be read at all counts for nothing.
pub fn survey(paths: &[PathBuf]) -> Survey {
    let mut result = Survey::default();
    let mut first = true;
    let (mut uids, mut gids, mut mtimes) = (Vec::new(), Vec::new(), Vec::new());
    let (mut on, mut off) = (0, 0);
    for path in paths {
        let Ok(metadata) = fs::metadata(path).or_else(|_| fs::symlink_metadata(path)) else {
            continue;
        };
        let mode = metadata.mode() & MODE_MASK;
        on |= mode;
        off |= !mode & MODE_MASK;
        for (list, value) in [
            (&mut uids, i64::from(metadata.uid())),
            (&mut gids, i64::from(metadata.gid())),
            (&mut mtimes, metadata.mtime()),
        ] {
            if !list.contains(&value) {
                list.push(value);
            }
        }
        if metadata.is_dir() {
            result.dirs += 1;
        } else {
            result.files += 1;
        }
        if first {
            result.single = Some(metadata);
            first = false;
        } else {
            result.single = None;
        }
    }
    result.mixed = on & off;
    result.mode = on & !result.mixed;
    let lone = |list: &[i64]| (list.len() == 1).then(|| list[0]);
    result.uid = lone(&uids).map(|uid| uid as u32);
    result.gid = lone(&gids).map(|gid| gid as u32);
    result.mtime = lone(&mtimes);
    if result.single.is_some()
        && paths.len() == 1
        && fs::symlink_metadata(&paths[0]).is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        result.link_target = fs::read_link(&paths[0])
            .ok()
            .map(|target| target.to_string_lossy().into_owned());
    }
    result
}

// -- owners -----------------------------------------------------------------------

/// Held while the passwd or group database is walked.  The walk's position
/// and its record are the process's own, so two threads walking at once read
/// each other's half-written names -- Python's GIL keeps `getpwall` whole.
static DATABASE_WALK: Mutex<()> = Mutex::new(());

/// Every user name the passwd database knows, sorted.
pub fn users() -> Vec<String> {
    let mut names = Vec::new();
    let _walking = DATABASE_WALK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // SAFETY: the `*pwent` walk is the process's, and the lock keeps every
    // other walk out; each record's name is copied before the next call.
    unsafe {
        libc::setpwent();
        loop {
            let entry = libc::getpwent();
            if entry.is_null() {
                break;
            }
            names.push(
                CStr::from_ptr((*entry).pw_name)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        libc::endpwent();
    }
    sorted_unique(names)
}

/// Every group name the group database knows, sorted.
pub fn groups() -> Vec<String> {
    let mut names = Vec::new();
    let _walking = DATABASE_WALK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // SAFETY: as for `users`, over the `*grent` walk.
    unsafe {
        libc::setgrent();
        loop {
            let entry = libc::getgrent();
            if entry.is_null() {
                break;
            }
            names.push(
                CStr::from_ptr((*entry).gr_name)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        libc::endgrent();
    }
    sorted_unique(names)
}

fn sorted_unique(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names.dedup();
    names
}

/// Whether a file may be given to another user: root's alone on Linux.
pub fn can_chown_user() -> bool {
    // SAFETY: `geteuid` cannot fail.
    unsafe { libc::geteuid() == 0 }
}

/// The groups a file may be given to: all of them for root, else the
/// user's own.
pub fn assignable_groups() -> Vec<String> {
    #[cfg(test)]
    if let Some(groups) = hooks::ASSIGNABLE_GROUPS.with(|slot| slot.borrow().clone()) {
        return groups;
    }
    if can_chown_user() {
        return groups();
    }
    // SAFETY: `getegid` cannot fail; `getgroups` writes at most the count it
    // is given into the buffer of that size.
    let gids = unsafe {
        let count = libc::getgroups(0, std::ptr::null_mut());
        let mut gids = vec![0; count.max(0) as usize];
        let count = libc::getgroups(count, gids.as_mut_ptr());
        gids.truncate(count.max(0) as usize);
        gids.push(libc::getegid());
        gids
    };
    sorted_unique(gids.into_iter().map(group_name).collect())
}

/// A buffer big enough for one passwd or group record.
fn record_buffer() -> Vec<libc::c_char> {
    vec![0; 16_384]
}

/// `uid`'s name, or the number when it has none.
pub fn user_name(uid: u32) -> String {
    let mut buffer = record_buffer();
    // SAFETY: `getpwuid_r` writes into `entry` and `buffer`, both ours and
    // of the sizes given; the name is copied before either goes.
    unsafe {
        let mut entry: libc::passwd = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        libc::getpwuid_r(
            uid,
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        if found.is_null() {
            return uid.to_string();
        }
        CStr::from_ptr(entry.pw_name).to_string_lossy().into_owned()
    }
}

/// `gid`'s name, or the number when it has none.
pub fn group_name(gid: u32) -> String {
    let mut buffer = record_buffer();
    // SAFETY: as for `user_name`.
    unsafe {
        let mut entry: libc::group = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        libc::getgrgid_r(
            gid,
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        if found.is_null() {
            return gid.to_string();
        }
        CStr::from_ptr(entry.gr_name).to_string_lossy().into_owned()
    }
}

fn user_id(name: &str) -> Option<u32> {
    let name = CString::new(name).ok()?;
    let mut buffer = record_buffer();
    // SAFETY: as for `user_name`, the name a NUL-terminated string we own.
    unsafe {
        let mut entry: libc::passwd = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        libc::getpwnam_r(
            name.as_ptr(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        (!found.is_null()).then_some(entry.pw_uid)
    }
}

fn group_id(name: &str) -> Option<u32> {
    let name = CString::new(name).ok()?;
    let mut buffer = record_buffer();
    // SAFETY: as for `user_id`.
    unsafe {
        let mut entry: libc::group = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        libc::getgrnam_r(
            name.as_ptr(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        (!found.is_null()).then_some(entry.gr_gid)
    }
}

/// A user named or numbered; `None` for blank, an error for nobody.
pub fn parse_user(text: &str) -> Result<Option<u32>, String> {
    parse_id(text, user_id, "user")
}

/// A group named or numbered; `None` for blank, an error for none.
pub fn parse_group(text: &str) -> Result<Option<u32>, String> {
    parse_id(text, group_id, "group")
}

fn parse_id(
    text: &str,
    lookup: fn(&str) -> Option<u32>,
    kind: &str,
) -> Result<Option<u32>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if let Some(id) = lookup(text) {
        return Ok(Some(id));
    }
    if text.chars().all(|c| c.is_ascii_digit())
        && let Ok(id) = text.parse()
    {
        return Ok(Some(id));
    }
    Err(format!("There is no {kind} {text}"))
}

// -- the time ---------------------------------------------------------------------

/// `time.localtime(stamp)`.
fn local_time(stamp: i64) -> libc::tm {
    // SAFETY: `localtime_r` writes the zeroed `tm` it is given and nothing
    // else.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(stamp as libc::time_t), &mut tm);
        tm
    }
}

/// `strftime(format, localtime(stamp))` for the directives a date or a time
/// uses.
fn local_text(format_text: &str, stamp: i64) -> String {
    let tm = local_time(stamp);
    let date = Date {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
    };
    let time = TimeOfDay {
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
    };
    format(format_text, date, time)
}

/// The day of `mtime`, local, in [`DATE_FORMAT`]; nothing for `None`.
pub fn date_text(mtime: Option<i64>) -> String {
    mtime.map_or_else(String::new, |stamp| local_text(DATE_FORMAT, stamp))
}

/// The time of day of `mtime`, local, in [`TIME_FORMAT`].
pub fn time_text(mtime: Option<i64>) -> String {
    mtime.map_or_else(String::new, |stamp| local_text(TIME_FORMAT, stamp))
}

/// `time.mktime`: the stamp a local broken-down time names, normalised as
/// C's is, or `None` where Python raises `OverflowError`.
pub(crate) fn make_time(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
) -> Option<i64> {
    // SAFETY: `mktime` reads and normalises the `tm` it is given.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = i32::try_from(year - 1900).ok()?;
        tm.tm_mon = i32::try_from(month - 1).ok()?;
        tm.tm_mday = i32::try_from(day).ok()?;
        tm.tm_hour = i32::try_from(hour).ok()?;
        tm.tm_min = i32::try_from(minute).ok()?;
        tm.tm_sec = i32::try_from(second).ok()?;
        tm.tm_isdst = -1;
        // Python's own test for a failure: -1 with the weekday untouched.
        tm.tm_wday = -1;
        let stamp = libc::mktime(&mut tm);
        (stamp != -1 || tm.tm_wday != -1).then_some(stamp as i64)
    }
}

/// The modification time `date` and `clock` name, or `None` to leave it.
///
/// Both blank is *leave it*.  One blank takes that half from `base`, the
/// time every file has now -- and with none to take it from, the whole is
/// needed.  A time that comes to `base` again is *leave it* too, so that
/// opening the dialog and pressing OK does not round a nanosecond stamp to
/// the second.  An error for anything unreadable.
pub fn parse_mtime(date: &str, clock: &str, base: Option<i64>) -> Result<Option<i64>, String> {
    let (date, clock) = (date.trim(), clock.trim());
    if date.is_empty() && clock.is_empty() {
        return Ok(None);
    }
    let when = match base {
        Some(base) => local_time(base),
        None if date.is_empty() || clock.is_empty() => {
            return Err("Give both a date and a time".to_string());
        }
        // SAFETY: an all-zero `tm` is a valid value, and is never read here.
        None => unsafe { std::mem::zeroed() },
    };
    let (day, month, mut year) = if date.is_empty() {
        (
            i64::from(when.tm_mday),
            i64::from(when.tm_mon) + 1,
            i64::from(when.tm_year) + 1900,
        )
    } else {
        let parts = numbers(date, '-', "date", 3)?;
        (parts[0], parts[1], parts[2])
    };
    if !date.is_empty() && year < 100 {
        year += if year < 70 { 2000 } else { 1900 };
    }
    let (hour, minute, second) = if clock.is_empty() {
        (
            i64::from(when.tm_hour),
            i64::from(when.tm_min),
            i64::from(when.tm_sec),
        )
    } else {
        let parts = numbers(clock, ':', "time", 2)?;
        (parts[0], parts[1], parts.get(2).copied().unwrap_or(0))
    };
    let shown = if date.is_empty() { clock } else { date };
    let stamp = make_time(year, month, day, hour, minute, second)
        .ok_or_else(|| format!("{shown} is not a valid date"))?;
    let check = local_time(stamp);
    if (i64::from(check.tm_mday), i64::from(check.tm_mon) + 1) != (day, month)
        || !((0..24).contains(&hour) && (0..60).contains(&minute) && (0..62).contains(&second))
    {
        return Err(format!("{date} {clock}").trim().to_string() + " is not a valid date");
    }
    if base == Some(stamp) {
        return Ok(None);
    }
    Ok(Some(stamp))
}

fn numbers(text: &str, separator: char, what: &str, minimum: usize) -> Result<Vec<i64>, String> {
    let parts: Vec<&str> = text.split(separator).collect();
    let invalid = || format!("{text} is not a valid {what}");
    if !(minimum..=3).contains(&parts.len()) {
        return Err(invalid());
    }
    parts
        .iter()
        .map(|part| {
            let part = part.trim();
            if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
                return Err(invalid());
            }
            part.parse().map_err(|_| invalid())
        })
        .collect()
}

// -- the request and the work -------------------------------------------------------

/// What the File Attributes dialog was accepted with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AttrRequest {
    pub sources: Vec<PathBuf>,
    /// Mode bits to turn on, and to turn off; a bit in neither is left alone.
    pub set_bits: u32,
    pub clear_bits: u32,
    /// The new owner and group, or `None` to leave them.
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    /// The new modification time, or `None` to leave it.
    pub mtime: Option<i64>,
    /// What to change under a tagged directory.
    pub recurse: Recurse,
}

impl AttrRequest {
    /// A request over `sources` that changes nothing yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(sources: Vec<PathBuf>) -> AttrRequest {
        AttrRequest {
            sources,
            ..AttrRequest::default()
        }
    }

    pub fn changes_nothing(&self) -> bool {
        self.set_bits == 0
            && self.clear_bits == 0
            && self.uid.is_none()
            && self.gid.is_none()
            && self.mtime.is_none()
    }
}

/// Something went wrong with `path`: the one question the worker asks.
/// True skips it, false stops.  Python reuses `filecopy.Failure`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Default)]
struct Progress {
    total: AtomicU64,
    done: AtomicU64,
    path: Mutex<String>,
    measuring: AtomicBool,
}

/// A running change of attributes, as the thread and the loop see it: a
/// [`Job`], which it `Deref`s to, and the change's own progress.  Clones
/// share it.
#[derive(Clone)]
pub struct AttrJob {
    job: Job<Failure, bool>,
    progress: Arc<Progress>,
}

impl Default for AttrJob {
    fn default() -> AttrJob {
        AttrJob::new()
    }
}

impl std::ops::Deref for AttrJob {
    type Target = Job<Failure, bool>;

    fn deref(&self) -> &Job<Failure, bool> {
        &self.job
    }
}

impl AttrJob {
    pub fn new() -> AttrJob {
        AttrJob::around(Job::new())
    }

    /// A job whose questions `asker` answers on the worker's own thread.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_asker(asker: Asker<Failure, bool>) -> AttrJob {
        AttrJob::around(Job::with_asker(asker))
    }

    fn around(job: Job<Failure, bool>) -> AttrJob {
        AttrJob {
            job,
            progress: Arc::new(Progress {
                measuring: AtomicBool::new(true),
                ..Progress::default()
            }),
        }
    }

    /// Entries the gauge counts, once measured.
    pub fn total(&self) -> u64 {
        self.progress.total.load(Ordering::Relaxed)
    }

    /// Entries dealt with.
    pub fn done(&self) -> u64 {
        self.progress.done.load(Ordering::Relaxed)
    }

    /// What the box's first line says: always [`CHANGING`].
    pub fn action(&self) -> &'static str {
        CHANGING
    }

    /// The entry in hand.
    pub fn path(&self) -> String {
        self.progress.path.lock().unwrap().clone()
    }

    /// True while the sources are being counted.  Python's field, which
    /// nothing reads yet.
    #[allow(dead_code)]
    pub fn is_measuring(&self) -> bool {
        self.progress.measuring.load(Ordering::Relaxed)
    }

    fn set_path(&self, path: &Path) {
        *self.progress.path.lock().unwrap() = path.display().to_string();
    }

    fn set_total(&self, total: u64) {
        self.progress.total.store(total, Ordering::Relaxed);
        self.progress.measuring.store(false, Ordering::Relaxed);
    }

    fn set_done(&self, done: u64) {
        self.progress.done.store(done, Ordering::Relaxed);
    }

    fn add_done(&self) {
        self.progress.done.fetch_add(1, Ordering::Relaxed);
    }
}

fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

/// `chown`, or `lchown` when not following: `None` leaves that id alone.
fn change_owner(path: &Path, uid: Option<u32>, gid: Option<u32>, follow: bool) -> io::Result<()> {
    #[cfg(test)]
    if hooks::record("chown") {
        return Ok(());
    }
    if follow {
        std::os::unix::fs::chown(path, uid, gid)
    } else {
        std::os::unix::fs::lchown(path, uid, gid)
    }
}

/// `chmod`, which always follows a link, as Python's `os.chmod` does.
fn change_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(test)]
    if hooks::record("chmod") {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// The modification time, the access time left as it is.
fn change_mtime(path: &Path, mtime: i64, follow: bool) -> io::Result<()> {
    let path = c_path(path)?;
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: mtime as libc::time_t,
            tv_nsec: 0,
        },
    ];
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    // SAFETY: the path is a NUL-terminated string and `times` two timespecs,
    // both ours.
    let result = unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), times.as_ptr(), flags) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Change `path` as `request` says.  The error as the calls give it.
pub fn apply_one(path: &Path, request: &AttrRequest, follow: bool) -> io::Result<()> {
    let metadata = if follow {
        fs::metadata(path)?
    } else {
        fs::symlink_metadata(path)?
    };
    let uid = request.uid.filter(|&uid| uid != metadata.uid());
    let gid = request.gid.filter(|&gid| gid != metadata.gid());
    let mut chowned = false;
    if uid.is_some() || gid.is_some() {
        change_owner(path, uid, gid, follow)?;
        chowned = true;
    }
    let old = metadata.mode() & MODE_MASK;
    let new = (old & !request.clear_bits) | request.set_bits;
    if new != old || (chowned && old & (SET_USER_ID | SET_GROUP_ID) != 0) {
        change_mode(path, new)?;
    }
    if let Some(mtime) = request.mtime {
        change_mtime(path, mtime, follow)?;
    }
    Ok(())
}

/// `access(R_OK | X_OK)`: whether a directory can be read into now.
fn can_enter(path: &Path) -> bool {
    let Ok(path) = c_path(path) else {
        return false;
    };
    // SAFETY: `access` reads the NUL-terminated string, which we own.
    unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::X_OK) == 0 }
}

/// Change what `request` says; answer the sources changed without a
/// failure.
pub fn run(request: &AttrRequest, job: &AttrJob) -> Vec<PathBuf> {
    let changer = Changer { request, job };
    let mut done = Vec::new();
    let _ = changer.run_into(&mut done);
    done
}

struct Changer<'a> {
    request: &'a AttrRequest,
    job: &'a AttrJob,
}

impl Changer<'_> {
    fn checkpoint(&self) -> Result<(), Stopped> {
        self.job.wait_while_paused();
        if self.job.is_stopped() {
            return Err(Stopped);
        }
        Ok(())
    }

    /// Ask whether to skip `path`: false, or stop.
    fn fail(&self, path: &Path, error: &io::Error) -> Result<bool, Stopped> {
        if self.job.is_stopped() {
            return Err(Stopped);
        }
        let question = Failure {
            path: path.to_path_buf(),
            message: error_message(path, error),
        };
        if !self.job.ask(question)? {
            return Err(Stopped);
        }
        Ok(false)
    }

    fn wants(&self, is_dir: bool) -> bool {
        match self.request.recurse {
            Recurse::All => true,
            Recurse::Directories => is_dir,
            Recurse::Files => !is_dir,
            Recurse::None => false,
        }
    }

    fn run_into(&self, done: &mut Vec<PathBuf>) -> Result<(), Stopped> {
        let mut counts = Vec::new();
        for source in &self.request.sources {
            counts.push(self.measure(source)?);
        }
        self.job.set_total(counts.iter().sum());
        for (source, count) in self.request.sources.iter().zip(counts) {
            let before = self.job.done();
            let result = self.source(source);
            self.job.set_done(before + count);
            if result? {
                done.push(source.clone());
            }
        }
        Ok(())
    }

    /// Entries the gauge counts at and under `path`, never through a link.
    fn measure(&self, path: &Path) -> Result<u64, Stopped> {
        if self.request.recurse == Recurse::None {
            return Ok(1);
        }
        self.checkpoint()?;
        let is_dir = fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir());
        let children = match fs::read_dir(path) {
            Ok(children) if is_dir => children,
            _ => return Ok(1),
        };
        let mut count = 1;
        for child in children.flatten() {
            if child.file_type().is_ok_and(|kind| kind.is_dir()) {
                count += self.measure(&child.path())?;
            } else {
                count += 1;
            }
        }
        Ok(count)
    }

    fn change(&self, path: &Path, follow: bool) -> Result<bool, Stopped> {
        self.checkpoint()?;
        self.job.set_path(path);
        match apply_one(path, self.request, follow) {
            Ok(()) => Ok(true),
            Err(error) => self.fail(path, &error),
        }
    }

    /// A tagged entry: always changed, and recursed into if asked.
    fn source(&self, path: &Path) -> Result<bool, Stopped> {
        let is_dir = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata.is_dir(),
            Err(error) => return self.fail(path, &error),
        };
        if !is_dir || self.request.recurse == Recurse::None {
            let changed = self.change(path, true)?;
            self.job.add_done();
            return Ok(changed);
        }
        self.tree(path, true)
    }

    /// `path`'s contents, depth first, and `path`; true if nothing failed.
    fn tree(&self, path: &Path, always: bool) -> Result<bool, Stopped> {
        let mine = always || self.wants(true);
        let mut whole = true;
        let early = mine && !can_enter(path);
        if early {
            whole = self.change(path, false)?;
        }
        let children: Vec<fs::DirEntry> = match fs::read_dir(path) {
            Ok(children) => children.flatten().collect(),
            Err(error) => {
                whole = self.fail(path, &error)? && whole;
                Vec::new()
            }
        };
        for child in children {
            self.checkpoint()?;
            let child_path = child.path();
            let metadata = match fs::symlink_metadata(&child_path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    whole = self.fail(&child_path, &error)? && whole;
                    continue;
                }
            };
            if metadata.file_type().is_symlink() {
                self.job.add_done();
            } else if metadata.is_dir() {
                whole = self.tree(&child_path, false)? && whole;
            } else {
                if self.wants(false) {
                    whole = self.change(&child_path, false)? && whole;
                }
                self.job.add_done();
            }
        }
        if mine && !early {
            whole = self.change(path, false)? && whole;
        }
        self.job.add_done();
        Ok(whole)
    }
}

/// What tests put in place of the system: Python's monkeypatched
/// `assignable_groups`, `os.chown` and `os.chmod`.
#[cfg(test)]
pub mod hooks {
    use std::cell::RefCell;

    thread_local! {
        /// What `assignable_groups` answers instead, when set.
        pub static ASSIGNABLE_GROUPS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
        /// When set, `chown` and `chmod` are recorded here and not made.
        pub static CALLS: RefCell<Option<Vec<&'static str>>> = const { RefCell::new(None) };
    }

    /// Record `call` if calls are being recorded; whether it was.
    pub(super) fn record(call: &'static str) -> bool {
        CALLS.with(|slot| match slot.borrow_mut().as_mut() {
            Some(calls) => {
                calls.push(call);
                true
            }
            None => false,
        })
    }
}
