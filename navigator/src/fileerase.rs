//! Deleting files: DOS Navigator's `ERASER.PAS`.
//!
//! The model half of F8 and Del, with no widget in it.  [`run`] is the
//! worker the file manager starts on a thread, and an [`EraseJob`] is what
//! it shares with the loop -- [`crate::job::Job`]'s *Stop*, pause and one
//! question at a time, and the progress fields the *Erase* box reads.
//!
//! What is DN's and what is not:
//!
//! * **An empty directory goes unasked**, as `DeleteDirectory` let one go.
//! * **A non-empty one asks** `Directory X is not empty. Do you wish to delete
//!   it?` -- No, Yes, All, Cancel -- unless the request is *recursive*, which
//!   is the Delete dialog's own check box and a departure: it answers All
//!   before anything is asked.
//! * **A file the user cannot write asks** `File X is write-protected. OK
//!   to delete it?` (`cfEraseReadonly`) -- Yes, No, All.  Linux has no
//!   read-only attribute, so *cannot write* is the reading of it, which is
//!   also what makes `rm` ask about a *write-protected* file, and its word
//!   replaces DN's *marked as Read-Only*.  DN asked it only of the files it
//!   was given; this asks it inside a directory too,
//!   since a tree is where such a file hides.
//! * **All is one flag**, as DN's `DeleteAllFiles` was: once given to either
//!   question, neither is asked again.
//! * **A symbolic link is never followed.**  A link to a directory is
//!   unlinked, and what it points at is left alone.
//! * **A failure asks whether to skip**, where DN showed an OK box for a file
//!   and gave up the whole run for a directory.  A directory something was
//!   kept in is left where it is, without a second complaint about its
//!   `rmdir`.

use std::ffi::CString;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::filecopy::error_message;
use crate::job::{Asker, Job, Stopped};

/// What the *Erase* box's first line says, DN's `dlErasingFile` and
/// `dlErasingDir`.
pub const ERASING_FILE: &str = "Erasing the file";
pub const ERASING_DIRECTORY: &str = "Erasing the directory";

/// What the Delete dialog was accepted with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraseRequest {
    pub sources: Vec<PathBuf>,
    /// *Recursive delete*: a non-empty directory goes without being asked
    /// about.
    pub recursive: bool,
}

/// Something the eraser asks of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EraseQuestion {
    /// `dlEraseDirNotEmpty`: `path` has something in it.  No, Yes, All or
    /// Cancel.
    NotEmpty { path: PathBuf },
    /// `dlEraseRO`: the user cannot write `path`.  Yes, No, All or Cancel.
    ReadOnly { path: PathBuf },
    /// Something went wrong with `path`.  Yes skips it, anything else
    /// stops.  Python reuses `filecopy.Failure`.
    Failure { path: PathBuf, message: String },
}

/// What the user answered: Python's `"no"`, `"yes"`, `"all"`, or `None` for
/// Cancel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EraseReply {
    /// Cancel, Esc, or nothing at all: the delete stops.
    Stop,
    No,
    Yes,
    All,
}

#[derive(Default)]
struct Progress {
    total: AtomicU64,
    done: AtomicU64,
    action: Mutex<&'static str>,
    path: Mutex<String>,
    measuring: AtomicBool,
}

/// A running erase, as the thread doing it and the loop watching it see it:
/// a [`Job`], which it `Deref`s to, and the erase's own progress.  Clones
/// share it.
#[derive(Clone)]
pub struct EraseJob {
    job: Job<EraseQuestion, EraseReply>,
    progress: Arc<Progress>,
}

impl Default for EraseJob {
    fn default() -> EraseJob {
        EraseJob::new()
    }
}

impl std::ops::Deref for EraseJob {
    type Target = Job<EraseQuestion, EraseReply>;

    fn deref(&self) -> &Job<EraseQuestion, EraseReply> {
        &self.job
    }
}

impl EraseJob {
    pub fn new() -> EraseJob {
        EraseJob::around(Job::new())
    }

    /// A job whose questions `asker` answers on the worker's own thread.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_asker(asker: Asker<EraseQuestion, EraseReply>) -> EraseJob {
        EraseJob::around(Job::with_asker(asker))
    }

    fn around(job: Job<EraseQuestion, EraseReply>) -> EraseJob {
        let progress = Progress {
            measuring: AtomicBool::new(true),
            ..Progress::default()
        };
        EraseJob {
            job,
            progress: Arc::new(progress),
        }
    }

    /// Entries under every source, the sources included, once measured.
    pub fn total(&self) -> u64 {
        self.progress.total.load(Ordering::Relaxed)
    }

    /// Entries dealt with -- removed, or passed over by a skip or a No.
    pub fn done(&self) -> u64 {
        self.progress.done.load(Ordering::Relaxed)
    }

    /// [`ERASING_FILE`] or [`ERASING_DIRECTORY`], or nothing yet.
    pub fn action(&self) -> &'static str {
        *self.progress.action.lock().unwrap()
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

    /// Set what the box shows: a stand-in worker in a test sets it too.
    pub fn set_action(&self, action: &'static str, path: &Path) {
        *self.progress.action.lock().unwrap() = action;
        *self.progress.path.lock().unwrap() = path.display().to_string();
    }

    pub fn set_total(&self, total: u64) {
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

/// The worker the file manager runs: [`run`], unless a test put another in
/// its place on this thread.  Taken on the loop's thread before the worker
/// starts -- Python's tests monkeypatch `fileerase.run`.
pub fn runner() -> fn(&EraseRequest, &EraseJob) -> Vec<PathBuf> {
    #[cfg(test)]
    if let Some(run) = hooks::RUN.with(|slot| slot.get()) {
        return run;
    }
    run
}

/// Delete what `request` says; answer the sources that are gone.
///
/// A source skipped, answered No, or with anything left inside it is not in
/// the answer -- the file manager untags only what went.
pub fn run(request: &EraseRequest, job: &EraseJob) -> Vec<PathBuf> {
    let mut eraser = Eraser {
        request,
        job,
        all: false,
    };
    let mut done = Vec::new();
    let _ = eraser.run_into(&mut done);
    done
}

/// `access(W_OK)`: Python's `os.access(path, os.W_OK)`.
pub(crate) fn writable(path: &Path) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `access` reads the NUL-terminated string, which we own.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

fn unlink(path: &Path) -> io::Result<()> {
    let result = fs::remove_file(path);
    #[cfg(test)]
    hooks::AFTER_UNLINK.with(|slot| {
        if let Some(after) = slot.borrow().as_ref() {
            after();
        }
    });
    result
}

struct Eraser<'a> {
    request: &'a EraseRequest,
    job: &'a EraseJob,
    /// DN's `DeleteAllFiles`: set by an All, and then nothing is asked.
    all: bool,
}

impl Eraser<'_> {
    // -- asking ---------------------------------------------------------------

    fn ask(&self, question: EraseQuestion) -> Result<EraseReply, Stopped> {
        if self.job.is_stopped() {
            return Err(Stopped);
        }
        match self.job.ask(question)? {
            EraseReply::Stop => Err(Stopped),
            answer => Ok(answer),
        }
    }

    /// Say what went wrong with `path`: false, as a skipped entry is, or
    /// stop.
    fn fail(&self, path: &Path, message: String) -> Result<bool, Stopped> {
        match self.ask(EraseQuestion::Failure {
            path: path.to_path_buf(),
            message,
        })? {
            EraseReply::Yes => Ok(false),
            _ => Err(Stopped),
        }
    }

    /// Ask `question` unless All was given; true to go ahead.
    fn may(&mut self, question: EraseQuestion) -> Result<bool, Stopped> {
        if self.all {
            return Ok(true);
        }
        Ok(match self.ask(question)? {
            EraseReply::All => {
                self.all = true;
                true
            }
            answer => answer == EraseReply::Yes,
        })
    }

    fn checkpoint(&self) -> Result<(), Stopped> {
        self.job.wait_while_paused();
        if self.job.is_stopped() {
            return Err(Stopped);
        }
        Ok(())
    }

    // -- the whole ------------------------------------------------------------

    fn run_into(&mut self, done: &mut Vec<PathBuf>) -> Result<(), Stopped> {
        let mut counts = Vec::new();
        for source in &self.request.sources {
            counts.push(self.measure(source)?);
        }
        self.job.set_total(counts.iter().sum());
        for (source, count) in self.request.sources.iter().zip(counts) {
            let before = self.job.done();
            let gone = self.source(source);
            // Whatever was skipped inside it, the gauge has passed it.
            self.job.set_done(before + count);
            if gone? {
                done.push(source.clone());
            }
        }
        Ok(())
    }

    /// Entries at and under `path`, never through a link.
    fn measure(&self, path: &Path) -> Result<u64, Stopped> {
        self.checkpoint()?;
        let is_dir = fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir());
        if !is_dir {
            return Ok(1);
        }
        let Ok(children) = fs::read_dir(path) else {
            return Ok(1);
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

    fn source(&mut self, path: &Path) -> Result<bool, Stopped> {
        self.checkpoint()?;
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return self.fail(path, error_message(path, &error)),
        };
        if !metadata.is_dir() {
            return self.file(path, &metadata);
        }
        let empty = match fs::read_dir(path) {
            Ok(mut entries) => entries.next().is_none(),
            Err(error) => return self.fail(path, error_message(path, &error)),
        };
        if !empty
            && !self.request.recursive
            && !self.may(EraseQuestion::NotEmpty {
                path: path.to_path_buf(),
            })?
        {
            return Ok(false);
        }
        self.tree(path)
    }

    // -- the parts ------------------------------------------------------------

    fn file(&mut self, path: &Path, metadata: &Metadata) -> Result<bool, Stopped> {
        self.job.set_action(ERASING_FILE, path);
        if !metadata.is_symlink()
            && !writable(path)
            && !self.may(EraseQuestion::ReadOnly {
                path: path.to_path_buf(),
            })?
        {
            return Ok(false);
        }
        match unlink(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return self.fail(path, error_message(path, &error)),
        }
        self.job.add_done();
        Ok(true)
    }

    /// `path`'s contents, depth first, and then `path`; true if it is gone.
    fn tree(&mut self, path: &Path) -> Result<bool, Stopped> {
        let children: Vec<PathBuf> = match fs::read_dir(path) {
            Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
            Err(error) => return self.fail(path, error_message(path, &error)),
        };
        let mut whole = true;
        for child in children {
            self.checkpoint()?;
            let metadata = match fs::symlink_metadata(&child) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    whole = self.fail(&child, error_message(&child, &error))? && whole;
                    continue;
                }
            };
            whole = if metadata.is_dir() {
                self.tree(&child)?
            } else {
                self.file(&child, &metadata)?
            } && whole;
        }
        if !whole {
            return Ok(false);
        }
        self.job.set_action(ERASING_DIRECTORY, path);
        match fs::remove_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return self.fail(path, error_message(path, &error)),
        }
        self.job.add_done();
        Ok(true)
    }
}

/// Python's tests monkeypatch `os.unlink` and `fileerase.run`; these are the
/// same seams.  `AFTER_UNLINK` is read by a worker on the test's own thread;
/// `RUN` by the loop, which runs there too, before it starts the worker.
#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::{Cell, RefCell};
    use std::path::PathBuf;

    use super::{EraseJob, EraseRequest};

    type Run = fn(&EraseRequest, &EraseJob) -> Vec<PathBuf>;

    thread_local! {
        pub static AFTER_UNLINK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
        pub static RUN: Cell<Option<Run>> = const { Cell::new(None) };
    }
}
