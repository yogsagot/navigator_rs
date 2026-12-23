//! Copying and moving files: DOS Navigator's `FILECOPY.PAS`.
//!
//! The model half of F5 and F6, with no widget in it.  [`run`] is the worker
//! the file manager starts on a thread; everything it needs to tell the user
//! or ask of them goes through a [`CopyJob`], which is the only thing the
//! thread and the loop share -- atomics the worker writes and the loop
//! reads, a flag for *Stop*, and one question at a time handed across with a
//! channel for its answer.  Nothing reactive crosses, which is the loop's
//! alone (`viewer::SearchJob` is the same shape, smaller).
//!
//! What is DN's and what is not:
//!
//! * **The five copy modes are DN's** (`cpmOverwrite` ... `cpmRefresh`), in
//!   its order, so a mode is the radio button's index.  *Ask* puts DN's
//!   *Confirm* query, whose Overwrite, Append and Skip can be made to stand
//!   for every file after it, and whose Rename never can.
//! * **The option bits keep DN's positions**, so *Remove source* is still
//!   `$08`; the two DOS-isms beside it are Linux's own options instead --
//!   *Preserve attributes* where *Verify disk writes* was, *Follow symlinks*
//!   where *Copy descriptions* was.
//! * **A move renames first**, as DN's `DoRename` did on one drive, and falls
//!   back to copying and deleting when the kernel says `EXDEV`.
//! * **The target is read as DN read it**: an existing directory, or a name
//!   ending in `/`, is where the files go; a name with `*` or `?` in it is a
//!   mask each name is renamed by (DN's `MkName`); anything else is the new
//!   name of a single file, or a directory to create for several.  `TEMP:`,
//!   `LINK:`, archives and DOS devices are not ported.
//!
//! *Preserve attributes* keeps the mode, the times and, as root, the owner.
//! Python's `shutil.copystat` copies extended attributes as well; std has no
//! call for them, so they are not copied here.

use std::collections::HashSet;
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use crate::widgets::panel::panel::error_text;

/// The copy modes, which are the dialog's radio buttons in order.
pub const OVERWRITE: i64 = 0;
pub const APPEND: i64 = 1;
pub const ASK: i64 = 2;
pub const SKIP: i64 = 3;
pub const REFRESH: i64 = 4;

/// The option bits, which are the dialog's check boxes in order.
pub const CHECK_FREE: i64 = 0x01;
pub const PRESERVE: i64 = 0x02;
pub const FOLLOW_LINKS: i64 = 0x04;
pub const MOVE: i64 = 0x08;

/// How much is read and written at a time.
pub const CHUNK: usize = 1 << 20;

/// How long the worker waits on an unanswered question before looking at
/// `stopped` again -- so a Navigator that quits with a question up does not
/// leave a thread waiting for an answer that will never come.
pub const POLL: Duration = Duration::from_millis(100);

/// What the Copy dialog answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRequest {
    pub sources: Vec<PathBuf>,
    pub target: String,
    pub mode: i64,
    pub options: i64,
}

impl CopyRequest {
    /// A request with DN's mode, *Ask*, and *Preserve attributes* ticked.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(sources: Vec<PathBuf>, target: impl Into<String>) -> CopyRequest {
        CopyRequest {
            sources,
            target: target.into(),
            mode: ASK,
            options: PRESERVE,
        }
    }

    pub fn is_move(&self) -> bool {
        self.options & MOVE != 0
    }
}

// -- the questions ------------------------------------------------------------

/// DN's `dlgOverwriteQuery`: `dest` is there already.
///
/// Answered with a [`Reply::Choice`], or [`Reply::Stop`] for Cancel.
#[derive(Debug, Clone, PartialEq)]
pub struct Overwrite {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub source_size: u64,
    pub source_mtime: f64,
    pub dest_size: u64,
    pub dest_mtime: f64,
}

/// What the *Confirm* query's buttons do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Overwrite,
    Append,
    Rename,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverwriteAnswer {
    pub action: Action,
    /// *Accept choice for all files*; ignored for a rename, as DN ignored it.
    pub all: bool,
    /// The new name, for a rename.
    pub name: String,
}

/// Something the worker asks of the user.
#[derive(Debug, Clone, PartialEq)]
pub enum Question {
    Overwrite(Overwrite),
    /// `erNotDiskSpace1`: *Copy other files?*  Yes skips this one, no stops.
    NoRoom {
        dest: PathBuf,
        size: u64,
        free: u64,
    },
    /// Something went wrong with `path`.  Yes skips it, no stops.
    Failure {
        path: PathBuf,
        message: String,
    },
    /// `dlQueryCreateDir`: the target directory does not exist.  Yes makes it.
    CreateDirectory {
        path: PathBuf,
    },
}

/// What the user answered: Python's `None`/`False`, `True`, or an
/// [`OverwriteAnswer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Cancel, No, or nothing at all: the copy stops.
    Stop,
    Yes,
    Choice(OverwriteAnswer),
}

/// The user stopped the copy, by *Stop* or by answering Cancel.
#[derive(Debug)]
struct Stopped;

// -- the shared state ---------------------------------------------------------

/// Answers questions in the worker's own thread: for tests, and for anything
/// that has no loop to hand the question to.
pub type Asker = Box<dyn FnMut(&Question) -> Reply + Send>;

/// A question waiting for the loop, and where its answer goes.  Dropped
/// unanswered, it answers [`Reply::Stop`].
pub struct PendingQuestion {
    pub question: Question,
    reply: Sender<Reply>,
}

impl PendingQuestion {
    pub fn answer(self, reply: Reply) {
        let _ = self.reply.send(reply);
    }
}

struct Inner {
    total_bytes: AtomicU64,
    done_bytes: AtomicU64,
    file_bytes: AtomicU64,
    file_done: AtomicU64,
    source: Mutex<String>,
    dest: Mutex<String>,
    measuring: AtomicBool,
    stop: AtomicBool,
    /// False while the copy is held -- *Abort operation?* is up, and DN's
    /// copy loop was the one asking it, so nothing was copied meanwhile.
    going: Mutex<bool>,
    going_changed: Condvar,
    pending: Mutex<Option<PendingQuestion>>,
    asker: Option<Mutex<Asker>>,
}

/// A running copy, as the thread doing it and the loop watching it see it.
/// Clones share it.
#[derive(Clone)]
pub struct CopyJob {
    inner: Arc<Inner>,
}

impl Default for CopyJob {
    fn default() -> CopyJob {
        CopyJob::new()
    }
}

impl CopyJob {
    pub fn new() -> CopyJob {
        CopyJob::make(None)
    }

    /// A job whose questions `asker` answers on the worker's own thread.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_asker(asker: Asker) -> CopyJob {
        CopyJob::make(Some(Mutex::new(asker)))
    }

    fn make(asker: Option<Mutex<Asker>>) -> CopyJob {
        CopyJob {
            inner: Arc::new(Inner {
                total_bytes: AtomicU64::new(0),
                done_bytes: AtomicU64::new(0),
                file_bytes: AtomicU64::new(0),
                file_done: AtomicU64::new(0),
                source: Mutex::new(String::new()),
                dest: Mutex::new(String::new()),
                measuring: AtomicBool::new(true),
                stop: AtomicBool::new(false),
                going: Mutex::new(true),
                going_changed: Condvar::new(),
                pending: Mutex::new(None),
                asker,
            }),
        }
    }

    /// Bytes in everything to be copied, once [`run`] has measured.
    pub fn total_bytes(&self) -> u64 {
        self.inner.total_bytes.load(Ordering::Relaxed)
    }

    pub fn done_bytes(&self) -> u64 {
        self.inner.done_bytes.load(Ordering::Relaxed)
    }

    /// The file in hand, and how far into it.
    pub fn file_bytes(&self) -> u64 {
        self.inner.file_bytes.load(Ordering::Relaxed)
    }

    pub fn file_done(&self) -> u64 {
        self.inner.file_done.load(Ordering::Relaxed)
    }

    pub fn source(&self) -> String {
        self.inner.source.lock().unwrap().clone()
    }

    pub fn dest(&self) -> String {
        self.inner.dest.lock().unwrap().clone()
    }

    /// True while the sources are being measured.  Python's field, which
    /// nothing reads yet.
    #[allow(dead_code)]
    pub fn is_measuring(&self) -> bool {
        self.inner.measuring.load(Ordering::Relaxed)
    }

    pub fn stop(&self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        self.resume();
    }

    pub fn pause(&self) {
        *self.inner.going.lock().unwrap() = false;
    }

    pub fn resume(&self) {
        *self.inner.going.lock().unwrap() = true;
        self.inner.going_changed.notify_all();
    }

    /// Hold the worker while the job is paused (worker side).
    pub fn wait_while_paused(&self) {
        let mut going = self.inner.going.lock().unwrap();
        while !*going {
            going = self.inner.going_changed.wait(going).unwrap();
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.inner.stop.load(Ordering::Relaxed)
    }

    /// Whether a question is waiting for the loop.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_question(&self) -> bool {
        self.inner.pending.lock().unwrap().is_some()
    }

    /// The question waiting for an answer, handed over once (loop side).
    pub fn take_question(&self) -> Option<PendingQuestion> {
        self.inner.pending.lock().unwrap().take()
    }

    /// Put `question` to the user and wait for the answer (worker side).
    ///
    /// Stopped if the job is stopped while it waits.
    fn ask(&self, question: Question) -> Result<Reply, Stopped> {
        if let Some(asker) = &self.inner.asker {
            return Ok((asker.lock().unwrap())(&question));
        }
        let (sender, receiver) = mpsc::channel();
        *self.inner.pending.lock().unwrap() = Some(PendingQuestion {
            question,
            reply: sender,
        });
        loop {
            match receiver.recv_timeout(POLL) {
                Ok(reply) => return Ok(reply),
                // Taken and dropped unanswered: nobody will answer.
                Err(RecvTimeoutError::Disconnected) => return Err(Stopped),
                Err(RecvTimeoutError::Timeout) => {
                    if self.is_stopped() {
                        *self.inner.pending.lock().unwrap() = None;
                        return Err(Stopped);
                    }
                }
            }
        }
    }

    fn set_file(&self, source: &Path, dest: &Path, bytes: u64) {
        *self.inner.source.lock().unwrap() = source.display().to_string();
        *self.inner.dest.lock().unwrap() = dest.display().to_string();
        self.inner.file_bytes.store(bytes, Ordering::Relaxed);
        self.inner.file_done.store(0, Ordering::Relaxed);
    }

    fn set_dest(&self, dest: &Path) {
        *self.inner.dest.lock().unwrap() = dest.display().to_string();
    }

    fn add_done(&self, bytes: u64) {
        self.inner.done_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    fn add_file_done(&self, bytes: u64) {
        self.inner.file_done.fetch_add(bytes, Ordering::Relaxed);
    }
}

// -- the target ---------------------------------------------------------------

pub fn has_wildcards(text: &str) -> bool {
    text.contains('*') || text.contains('?')
}

/// `"a.tar.gz"` -> `("a.tar", Some("gz"))`; a dot-file's leading dot is not one.
fn split_ext(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], Some(&name[dot + 1..])),
        _ => (name, None),
    }
}

fn apply_part(source: &str, pattern: &str) -> String {
    let source: Vec<char> = source.chars().collect();
    let mut out = String::new();
    for (index, char) in pattern.chars().enumerate() {
        match char {
            '*' => {
                out.extend(source.iter().skip(index));
                break;
            }
            '?' => out.extend(source.get(index)),
            _ => out.push(char),
        }
    }
    out
}

/// DN's `MkName`: `name` renamed by `mask`, part by part.
///
/// `*` takes the rest of the source's part from where it stands, `?` the
/// source's character in its place, and anything else is itself; the name
/// and the extension are masked separately, as DOS did.  A mask with no dot
/// masks the whole name, which `*` alone therefore keeps.
pub fn apply_mask(name: &str, mask: &str) -> String {
    let (mask_stem, mask_ext) = split_ext(mask);
    let Some(mask_ext) = mask_ext else {
        return apply_part(name, mask);
    };
    let (stem, ext) = split_ext(name);
    let new_stem = apply_part(stem, mask_stem);
    let new_ext = apply_part(ext.unwrap_or(""), mask_ext);
    if new_ext.is_empty() {
        new_stem
    } else {
        format!("{new_stem}.{new_ext}")
    }
}

/// Where each source goes: into `directory`, named as
/// [`Destination::name_for`] says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub directory: PathBuf,
    /// The new name of a single source, or empty to keep each source's own.
    pub name: String,
    /// A rename mask, or empty.
    pub mask: String,
    /// True when `directory` does not exist yet and has to be made.
    pub create: bool,
}

impl Destination {
    fn into(directory: PathBuf) -> Destination {
        let create = !directory.is_dir();
        Destination {
            directory,
            name: String::new(),
            mask: String::new(),
            create,
        }
    }

    pub fn name_for(&self, source: &Path) -> String {
        let own = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !self.name.is_empty() {
            return self.name.clone();
        }
        if !self.mask.is_empty() {
            let masked = apply_mask(&own, &self.mask);
            return if masked.is_empty() { own } else { masked };
        }
        own
    }

    pub fn path_for(&self, source: &Path) -> PathBuf {
        self.directory.join(self.name_for(source))
    }
}

/// `os.path.expanduser` for `~` and `~/...`.
pub fn expand_user(text: &str) -> String {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => match std::env::var("HOME") {
            Ok(home) => format!("{}{rest}", home.trim_end_matches('/')),
            Err(_) => text.to_string(),
        },
        _ => text.to_string(),
    }
}

/// Read the dialog's target line as DN's `CopyDialog` read it.
pub fn resolve_target(target: &str, sources: &[PathBuf], cwd: &Path) -> Destination {
    let text = expand_user(target.trim());
    let path = if Path::new(&text).is_absolute() {
        PathBuf::from(&text)
    } else {
        cwd.join(&text)
    };
    if text.ends_with('/') || path.is_dir() {
        return Destination::into(path);
    }
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if has_wildcards(&name) {
        return Destination {
            mask: name,
            ..Destination::into(parent)
        };
    }
    if sources.len() == 1 {
        return Destination {
            name,
            ..Destination::into(parent)
        };
    }
    Destination {
        create: true,
        ..Destination::into(path)
    }
}

// -- the work -----------------------------------------------------------------

/// Copy (or move) what `request` says; answer the sources done in full.
///
/// A source skipped, or one that failed in part, is not in the answer -- the
/// file manager untags only what went, as DN deselected a file as it copied.
pub fn run(request: &CopyRequest, job: &CopyJob, cwd: &Path) -> Vec<PathBuf> {
    Copier::new(request, job, cwd).run()
}

/// The umask, read once: it can only be read by setting it, and setting it
/// from the worker would race every other thread creating a file.  Read it
/// on the loop's thread first ([`Manager`]'s copy does), as Python reads it
/// at import.
///
/// [`Manager`]: crate::widgets::manager::Manager
pub fn umask() -> u32 {
    static UMASK: OnceLock<u32> = OnceLock::new();
    *UMASK.get_or_init(|| {
        // SAFETY: umask only swaps the process's mask; it is put back at once.
        let mask = unsafe { libc::umask(0) };
        unsafe { libc::umask(mask) };
        // `mode_t` is a `u16` on some systems the crate may be built for.
        #[allow(clippy::useless_conversion)]
        u32::from(mask)
    })
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

/// `error` as Python's `_message` words it: the file's name and the reason.
/// `name: reason`, as an error box shows an `io::Error` about `path`.
///
/// Python's `error_message(error)` reads the name off the `OSError`; a Rust
/// error does not carry its path, so the caller passes it.
pub fn error_message(path: &Path, error: &io::Error) -> String {
    let reason = error_text(error);
    match path.file_name() {
        Some(name) => format!("{}: {reason}", name.to_string_lossy()),
        None => reason,
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn mtime(metadata: &Metadata) -> (i64, i64) {
    (metadata.mtime(), metadata.mtime_nsec())
}

fn seconds((seconds, nanoseconds): (i64, i64)) -> f64 {
    seconds as f64 + nanoseconds as f64 / 1e9
}

/// `Path.resolve()`, which does not need the path to exist.
fn resolved(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| std::path::absolute(path).unwrap_or(path.into()))
}

fn lexists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn remove_quietly(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Set `path`'s access and modification times, following a link or not.
fn set_times(path: &Path, metadata: &Metadata, follow: bool) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    let times = [
        libc::timespec {
            tv_sec: metadata.atime() as libc::time_t,
            tv_nsec: metadata.atime_nsec() as _,
        },
        libc::timespec {
            tv_sec: metadata.mtime() as libc::time_t,
            tv_nsec: metadata.mtime_nsec() as _,
        },
    ];
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    // SAFETY: `name` is a NUL-terminated path and `times` holds two entries.
    unsafe { libc::utimensat(libc::AT_FDCWD, name.as_ptr(), times.as_ptr(), flags) };
}

fn free_space(directory: &Path) -> Option<u64> {
    #[cfg(test)]
    if let Some(free) = hooks::FREE_SPACE.with(|slot| slot.get()) {
        return Some(free);
    }
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(directory.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills the zeroed struct for a NUL-terminated path.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(name.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

/// `rename(2)`, which a test can make fail across devices.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if hooks::CROSS_DEVICE.with(|slot| slot.get()) {
        return Err(io::Error::from_raw_os_error(libc::EXDEV));
    }
    fs::rename(from, to)
}

fn chunk() -> usize {
    #[cfg(test)]
    if let Some(chunk) = hooks::CHUNK.with(|slot| slot.get()) {
        return chunk;
    }
    CHUNK
}

fn before_read() {
    #[cfg(test)]
    hooks::BEFORE_READ.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook();
        }
    });
}

struct Copier<'a> {
    request: &'a CopyRequest,
    job: &'a CopyJob,
    cwd: &'a Path,
    /// The copy mode, which a sticky answer to *Ask* replaces.
    mode: i64,
    follow: bool,
    preserve: bool,
    check_free: bool,
    is_move: bool,
    is_root: bool,
    /// The directories being copied, by identity: a loop through a followed
    /// link is refused rather than copied for ever.
    walking: HashSet<(u64, u64)>,
    /// Set by the first `EXDEV`: a move that has to copy stops trying to
    /// rename each directory under the one that could not be.
    cross_device: bool,
}

/// What to do about a destination that is there already.
enum Resolution {
    New,
    Overwrite,
    Append,
    Skip,
}

impl<'a> Copier<'a> {
    fn new(request: &'a CopyRequest, job: &'a CopyJob, cwd: &'a Path) -> Copier<'a> {
        Copier {
            request,
            job,
            cwd,
            mode: request.mode,
            follow: request.options & FOLLOW_LINKS != 0,
            preserve: request.options & PRESERVE != 0,
            check_free: request.options & CHECK_FREE != 0,
            is_move: request.is_move(),
            is_root: is_root(),
            walking: HashSet::new(),
            cross_device: false,
        }
    }

    // -- asking ---------------------------------------------------------------

    fn ask(&self, question: Question) -> Result<Reply, Stopped> {
        if self.job.is_stopped() {
            return Err(Stopped);
        }
        match self.job.ask(question)? {
            Reply::Stop => Err(Stopped),
            reply => Ok(reply),
        }
    }

    /// Say what went wrong with `path`; false, as a skipped source is, or stop.
    fn fail(&self, path: &Path, message: String) -> Result<bool, Stopped> {
        self.ask(Question::Failure {
            path: path.to_path_buf(),
            message,
        })?;
        Ok(false)
    }

    fn checkpoint(&self) -> Result<(), Stopped> {
        self.job.wait_while_paused();
        if self.job.is_stopped() {
            return Err(Stopped);
        }
        Ok(())
    }

    fn stat(&self, path: &Path) -> io::Result<Metadata> {
        if self.follow {
            fs::metadata(path)
        } else {
            fs::symlink_metadata(path)
        }
    }

    // -- the whole ------------------------------------------------------------

    fn run(&mut self) -> Vec<PathBuf> {
        let mut done = Vec::new();
        let _ = self.run_into(&mut done);
        self.job.inner.measuring.store(false, Ordering::Relaxed);
        done
    }

    fn run_into(&mut self, done: &mut Vec<PathBuf>) -> Result<(), Stopped> {
        let request = self.request;
        let destination = resolve_target(&request.target, &request.sources, self.cwd);
        if destination.create {
            self.ask(Question::CreateDirectory {
                path: destination.directory.clone(),
            })?;
            if let Err(error) = fs::create_dir_all(&destination.directory) {
                self.fail(
                    &destination.directory,
                    error_message(&destination.directory, &error),
                )?;
                return Ok(());
            }
        }
        let mut total = 0;
        for source in &request.sources {
            total += self.measure(source)?;
        }
        self.job.inner.total_bytes.store(total, Ordering::Relaxed);
        self.job.inner.measuring.store(false, Ordering::Relaxed);
        for source in &request.sources {
            self.checkpoint()?;
            if self.transfer(source, &destination.path_for(source))? {
                done.push(source.clone());
            }
        }
        Ok(())
    }

    /// Bytes in `path`, which the progress window's total gauge counts in.
    fn measure(&self, path: &Path) -> Result<u64, Stopped> {
        let mut total = 0;
        let mut seen = HashSet::new();
        let mut stack = vec![path.to_path_buf()];
        while let Some(current) = stack.pop() {
            self.checkpoint()?;
            let Ok(metadata) = self.stat(&current) else {
                continue;
            };
            if metadata.is_dir() {
                if !seen.insert((metadata.dev(), metadata.ino())) {
                    continue;
                }
                if let Ok(entries) = fs::read_dir(&current) {
                    stack.extend(entries.flatten().map(|entry| entry.path()));
                }
            } else if metadata.is_file() {
                total += metadata.len();
            }
        }
        Ok(total)
    }

    // -- one entry ------------------------------------------------------------

    fn transfer(&mut self, source: &Path, dest: &Path) -> Result<bool, Stopped> {
        self.checkpoint()?;
        let metadata = match self.stat(source) {
            Ok(metadata) => metadata,
            Err(error) => return self.fail(source, error_message(source, &error)),
        };
        let kind = metadata.file_type();
        if kind.is_dir() {
            return self.directory(source, dest, &metadata);
        }
        if kind.is_symlink() {
            return self.link(source, dest, &metadata);
        }
        if kind.is_file() {
            return self.file(source, dest, &metadata);
        }
        self.fail(
            source,
            format!("{} is not a regular file", file_name(source)),
        )
    }

    fn same(source: &Path, dest: &Path) -> bool {
        match (fs::metadata(source), fs::metadata(dest)) {
            (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
            _ => false,
        }
    }

    // -- directories ----------------------------------------------------------

    fn directory(
        &mut self,
        source: &Path,
        dest: &Path,
        metadata: &Metadata,
    ) -> Result<bool, Stopped> {
        let real_source = resolved(source);
        let real_dest = if dest.exists() {
            resolved(dest)
        } else {
            resolved(dest.parent().unwrap_or(Path::new("/"))).join(file_name(dest))
        };
        if real_dest == real_source || real_dest.starts_with(&real_source) {
            return self.fail(
                source,
                format!("Cannot copy directory {} into itself", file_name(source)),
            );
        }
        let key = (metadata.dev(), metadata.ino());
        if self.walking.contains(&key) {
            return self.fail(source, format!("{} loops back on itself", source.display()));
        }
        let dest_is_link = fs::symlink_metadata(dest).is_ok_and(|m| m.file_type().is_symlink());
        if dest_is_link || (dest.exists() && !dest.is_dir()) {
            return self.fail(
                dest,
                format!("Can not overwrite {} with a directory", file_name(dest)),
            );
        }
        if self.is_move && !self.cross_device && !dest.exists() {
            let size = self.measure(source)?;
            match rename(source, dest) {
                Ok(()) => {
                    self.job.add_done(size);
                    return Ok(true);
                }
                Err(error) if error.raw_os_error() != Some(libc::EXDEV) => {
                    return self.fail(source, error_message(source, &error));
                }
                // Every directory under this one is across the same line.
                Err(_) => self.cross_device = true,
            }
        }
        self.walking.insert(key);
        let answer = self.directory_contents(source, dest, metadata);
        self.walking.remove(&key);
        answer
    }

    fn directory_contents(
        &mut self,
        source: &Path,
        dest: &Path,
        metadata: &Metadata,
    ) -> Result<bool, Stopped> {
        let mode = metadata.mode();
        let mut made = false;
        if !dest.exists() {
            // Writable by us whatever the source says, so the copy can fill
            // it; the source's own mode comes after.
            let made_now = fs::DirBuilder::new()
                .mode((mode & 0o7777) | 0o700)
                .create(dest);
            if let Err(error) = made_now {
                return self.fail(dest, error_message(dest, &error));
            }
            made = true;
        }
        let mut children: Vec<_> = match fs::read_dir(source) {
            Ok(entries) => entries.flatten().map(|entry| entry.file_name()).collect(),
            Err(error) => return self.fail(source, error_message(source, &error)),
        };
        children.sort();
        let mut complete = true;
        for name in children {
            if !self.transfer(&source.join(&name), &dest.join(&name))? {
                complete = false;
            }
        }
        if self.preserve {
            self.attributes(dest, metadata);
        } else if made && mode & 0o700 != 0o700 {
            // The owner's bits added above, taken back off: a plain copy of a
            // directory has the source's mode less the umask, as cp's.
            let _ = fs::set_permissions(dest, fs::Permissions::from_mode(mode & 0o7777 & !umask()));
        }
        if self.is_move
            && complete
            && let Err(error) = fs::remove_dir(source)
        {
            return self.fail(source, error_message(source, &error));
        }
        Ok(complete)
    }

    // -- links ----------------------------------------------------------------

    /// A link recreated as a link, pointing where the original pointed.
    fn link(&mut self, source: &Path, dest: &Path, metadata: &Metadata) -> Result<bool, Stopped> {
        self.job.set_file(source, dest, 0);
        let mut dest = dest.to_path_buf();
        if lexists(&dest) {
            if Copier::same_link(source, &dest) {
                return self.fail(
                    source,
                    format!("{} can not be copied to itself", file_name(source)),
                );
            }
            let (action, to) = self.resolve_existing(source, &dest, metadata)?;
            dest = to;
            match action {
                Resolution::Skip => return Ok(false),
                Resolution::Append => {
                    return self.fail(
                        source,
                        format!("Can not append to {}: it is a link", file_name(&dest)),
                    );
                }
                Resolution::New | Resolution::Overwrite => {}
            }
        }
        if self.is_move {
            match rename(source, &dest) {
                Ok(()) => return Ok(true),
                Err(error) if error.raw_os_error() != Some(libc::EXDEV) => {
                    return self.fail(source, error_message(source, &error));
                }
                Err(_) => {}
            }
        }
        let made = fs::read_link(source).and_then(|target| {
            if lexists(&dest) {
                fs::remove_file(&dest)?;
            }
            std::os::unix::fs::symlink(target, &dest)
        });
        if let Err(error) = made {
            return self.fail(source, error_message(source, &error));
        }
        if self.preserve {
            set_times(&dest, metadata, false);
            if self.is_root {
                let _ =
                    std::os::unix::fs::lchown(&dest, Some(metadata.uid()), Some(metadata.gid()));
            }
        }
        if self.is_move
            && let Err(error) = fs::remove_file(source)
        {
            return self.fail(source, error_message(source, &error));
        }
        Ok(true)
    }

    fn same_link(source: &Path, dest: &Path) -> bool {
        match (fs::symlink_metadata(source), fs::symlink_metadata(dest)) {
            (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
            _ => false,
        }
    }

    // -- files ----------------------------------------------------------------

    /// What to do about `dest` being there: the action, and where to.
    ///
    /// Loops while *Ask* is answered with a rename to a name that is taken
    /// too.  A directory in the way is refused rather than asked about, as
    /// DN's `dlFCNotOverDir` was.
    fn resolve_existing(
        &mut self,
        source: &Path,
        dest: &Path,
        metadata: &Metadata,
    ) -> Result<(Resolution, PathBuf), Stopped> {
        let mut dest = dest.to_path_buf();
        loop {
            let existing = match fs::symlink_metadata(&dest) {
                Ok(existing) => existing,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok((Resolution::New, dest));
                }
                Err(error) => {
                    self.fail(&dest, error_message(&dest, &error))?;
                    return Ok((Resolution::Skip, dest));
                }
            };
            if existing.is_dir() {
                self.fail(
                    &dest,
                    format!("Can not overwrite directory {}", file_name(&dest)),
                )?;
                return Ok((Resolution::Skip, dest));
            }
            match self.mode {
                OVERWRITE => return Ok((Resolution::Overwrite, dest)),
                APPEND => return Ok((Resolution::Append, dest)),
                SKIP => return Ok((Resolution::Skip, dest)),
                REFRESH => {
                    let action = if mtime(&existing) >= mtime(metadata) {
                        Resolution::Skip
                    } else {
                        Resolution::Overwrite
                    };
                    return Ok((action, dest));
                }
                _ => {}
            }
            let question = Question::Overwrite(Overwrite {
                source: source.to_path_buf(),
                dest: dest.clone(),
                source_size: metadata.len(),
                source_mtime: seconds(mtime(metadata)),
                dest_size: existing.len(),
                dest_mtime: seconds(mtime(&existing)),
            });
            let Reply::Choice(answer) = self.ask(question)? else {
                return Err(Stopped);
            };
            if answer.action == Action::Rename {
                if !answer.name.is_empty() {
                    dest = dest.parent().unwrap_or(Path::new("")).join(&answer.name);
                }
                continue;
            }
            if answer.all {
                self.mode = match answer.action {
                    Action::Overwrite => OVERWRITE,
                    Action::Append => APPEND,
                    _ => SKIP,
                };
            }
            let action = match answer.action {
                Action::Overwrite => Resolution::Overwrite,
                Action::Append => Resolution::Append,
                _ => Resolution::Skip,
            };
            return Ok((action, dest));
        }
    }

    fn file(&mut self, source: &Path, dest: &Path, metadata: &Metadata) -> Result<bool, Stopped> {
        let job = self.job;
        let size = metadata.len();
        job.set_file(source, dest, size);
        if lexists(dest) && Copier::same(source, dest) {
            job.add_done(size);
            return self.fail(
                source,
                format!("{} can not be copied to itself", file_name(source)),
            );
        }
        let (action, dest) = self.resolve_existing(source, dest, metadata)?;
        job.set_dest(&dest);
        let append = match action {
            Resolution::Skip => {
                job.add_done(size);
                return Ok(false);
            }
            Resolution::Append => true,
            Resolution::New | Resolution::Overwrite => false,
        };
        if self.check_free {
            let parent = dest.parent().unwrap_or(Path::new("/"));
            if let Some(free) = free_space(parent).filter(|free| *free < size) {
                self.ask(Question::NoRoom {
                    dest: dest.clone(),
                    size,
                    free,
                })?;
                job.add_done(size);
                return Ok(false);
            }
        }
        if self.is_move && !append {
            match rename(source, &dest) {
                Ok(()) => {
                    job.add_done(size);
                    job.add_file_done(size);
                    return Ok(true);
                }
                Err(error) if error.raw_os_error() != Some(libc::EXDEV) => {
                    job.add_done(size);
                    return self.fail(source, error_message(source, &error));
                }
                Err(_) => {}
            }
        }
        if !self.copy_bytes(source, &dest, metadata, append)? {
            return Ok(false);
        }
        if self.preserve {
            self.attributes(&dest, metadata);
        }
        if self.is_move
            && let Err(error) = fs::remove_file(source)
        {
            return self.fail(source, error_message(source, &error));
        }
        Ok(true)
    }

    fn copy_bytes(
        &self,
        source: &Path,
        dest: &Path,
        metadata: &Metadata,
        append: bool,
    ) -> Result<bool, Stopped> {
        let job = self.job;
        let start_done = job.done_bytes();
        let mut created = false;
        let copied = (|| -> Result<Result<(), (PathBuf, io::Error)>, Stopped> {
            let mut reader = match fs::File::open(source) {
                Ok(reader) => reader,
                Err(error) => return Ok(Err((source.to_path_buf(), error))),
            };
            created = !lexists(dest) || !append;
            let mut options = OpenOptions::new();
            options
                .write(true)
                .create(true)
                .mode(metadata.mode() & 0o777);
            if append {
                options.append(true);
            } else {
                options.truncate(true);
            }
            let mut writer = match options.open(dest) {
                Ok(writer) => writer,
                Err(error) => return Ok(Err((dest.to_path_buf(), error))),
            };
            let mut buffer = vec![0; chunk()];
            loop {
                job.wait_while_paused();
                if job.is_stopped() {
                    return Err(Stopped);
                }
                before_read();
                let read = match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) => return Ok(Err((source.to_path_buf(), error))),
                };
                if let Err(error) = writer.write_all(&buffer[..read]) {
                    return Ok(Err((dest.to_path_buf(), error)));
                }
                job.add_file_done(read as u64);
                job.add_done(read as u64);
            }
            Ok(Ok(()))
        })();
        match copied {
            Ok(Ok(())) => Ok(true),
            Err(Stopped) => {
                // A half-written copy is worse than none, and nothing of a
                // file appended to can be told apart from what was there.
                if created {
                    remove_quietly(dest);
                }
                Err(Stopped)
            }
            Ok(Err((path, error))) => {
                if created {
                    remove_quietly(dest);
                }
                job.inner
                    .done_bytes
                    .store(start_done + metadata.len(), Ordering::Relaxed);
                self.fail(source, error_message(&path, &error))
            }
        }
    }

    /// *Preserve attributes*: mode, times and, as root, the owner.
    fn attributes(&self, dest: &Path, metadata: &Metadata) {
        let _ = fs::set_permissions(dest, fs::Permissions::from_mode(metadata.mode() & 0o7777));
        set_times(dest, metadata, self.follow);
        if self.is_root {
            let _ = std::os::unix::fs::chown(dest, Some(metadata.uid()), Some(metadata.gid()));
        }
    }
}

/// Python's tests monkeypatch `os.rename`, `_free_space`, `CHUNK` and
/// `open`; these are the same seams, for the copy run on the test's thread.
#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::{Cell, RefCell};

    thread_local! {
        pub static CROSS_DEVICE: Cell<bool> = const { Cell::new(false) };
        pub static FREE_SPACE: Cell<Option<u64>> = const { Cell::new(None) };
        pub static CHUNK: Cell<Option<usize>> = const { Cell::new(None) };
        pub static BEFORE_READ: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
    }
}
