//! Reading and writing a file for the editor without stopping the loop.
//!
//! DN's `ReadBlock` and `SaveFile`, each behind `WriteMsg`.
//!
//! The file is read and split into lines on a thread
//! ([`read_document`]), so the screen keeps painting and the keyboard keeps
//! answering however large it is.  One that is still being read after
//! [`SLOW_PROGRESS_DELAY`] puts up *Reading file*, whose *Cancel* -- and Esc
//! -- stops the read where it is.  One too large for the memory there is is
//! refused with DN's own message before it is read, or as soon as its lines
//! say it will not fit.
//!
//! Writing goes the same way under *Writing file* ([`write_in_background`]).

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use navkit::{Frame, Waker};

use crate::editor::document::{Document, READ_CHUNK, read_document};
use crate::job::{FileError, FileJob};
use crate::memory::{edit_budget, out_of_memory};
use crate::progress::{SLOW_PROGRESS_DELAY, run_with_progress};
use crate::widgets::file_ops::write_win::WriteWin;

/// How long before the box comes up: [`SLOW_PROGRESS_DELAY`], unless a test
/// says otherwise.
pub fn slow_delay() -> Duration {
    hooks::DELAY
        .with(|delay| delay.get())
        .unwrap_or(SLOW_PROGRESS_DELAY)
}

/// Run `read(job, budget)` on a thread under `message` (*Reading file*).
///
/// Answers what it answers, or None if it was cancelled or would not fit --
/// which is said here, as `OutOfMemory` was.  An `io::Error` is the
/// caller's.
pub async fn read_in_background<T: Send + 'static>(
    waker: &Waker,
    read: impl FnOnce(&FileJob, Option<u64>) -> Result<T, FileError> + Send + 'static,
    message: &'static str,
) -> io::Result<Option<T>> {
    let job = FileJob::new();
    let budget = edit_budget();
    let before = hooks::BEFORE_READ.with(|hook| hook.borrow().clone());
    let (work_job, box_job) = (job.clone(), job.clone());
    let answer = run_with_progress(
        waker,
        move || {
            if let Some(before) = before {
                before(&work_job)?;
            }
            read(&work_job, budget)
        },
        || job.stop(),
        move |tree| WriteWin::insert_for(tree, Frame::default(), message, box_job),
        slow_delay(),
    )
    .await;
    match answer {
        Ok(value) => Ok(Some(value)),
        Err(FileError::Io(error)) => Err(error),
        Err(FileError::Stopped) => Ok(None),
        Err(FileError::NotEnoughMemory) => {
            out_of_memory(waker).await;
            Ok(None)
        }
    }
}

/// The text of `path`, read on a thread; None if cancelled or too large.
///
/// With `new`, a file that does not exist is an empty text.  An
/// `io::Error` for a file that cannot be read.
pub async fn load_document(waker: &Waker, path: &Path, new: bool) -> io::Result<Option<Document>> {
    let owned: PathBuf = path.to_path_buf();
    let read = read_in_background(
        waker,
        move |job, budget| read_document(&owned, Some(job), READ_CHUNK, budget),
        "Reading file",
    )
    .await;
    match read {
        Err(error) if new && error.kind() == io::ErrorKind::NotFound => {
            Ok(Some(Document::default()))
        }
        read => read,
    }
}

/// Run `write(job)` on a thread under *Writing file*.
///
/// True once written; false if it was cancelled, with the file as it was.
/// An `io::Error` is the caller's.  `total` is what the job's position counts
/// up to.
pub async fn write_in_background(
    waker: &Waker,
    write: impl FnOnce(&FileJob) -> Result<(), FileError> + Send + 'static,
    total: i64,
) -> io::Result<bool> {
    let job = FileJob::new();
    job.set_total(total);
    let before = hooks::BEFORE_WRITE.with(|hook| hook.borrow().clone());
    let (work_job, box_job) = (job.clone(), job.clone());
    let answer = run_with_progress(
        waker,
        move || {
            crate::editor::save::hooks::BEFORE_FIRST_CHUNK.with(|slot| *slot.borrow_mut() = before);
            write(&work_job)
        },
        || job.stop(),
        move |tree| WriteWin::insert_for(tree, Frame::default(), "Writing file", box_job),
        slow_delay(),
    )
    .await;
    match answer {
        Ok(()) => Ok(true),
        Err(FileError::Io(error)) => Err(error),
        Err(_) => Ok(false),
    }
}

/// What a test puts in the work's way, on its own thread -- read on the
/// loop's when the work starts, so the worker gets it: Python's
/// monkeypatched `SLOW_PROGRESS_DELAY`, `read_document` and `write_file`.
pub mod hooks {
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use std::time::Duration;

    use crate::job::{FileError, FileJob};

    /// Run on the worker before a read; an `Err` ends it so.
    pub type BeforeRead = Arc<dyn Fn(&FileJob) -> Result<(), FileError> + Send + Sync>;
    /// Run on the worker before a write's first chunk, once the write has
    /// decided whether it goes in place.
    pub type BeforeWrite = Arc<dyn Fn(&FileJob) + Send + Sync>;

    thread_local! {
        pub static DELAY: Cell<Option<Duration>> = const { Cell::new(None) };
        pub static BEFORE_READ: RefCell<Option<BeforeRead>> = const { RefCell::new(None) };
        pub static BEFORE_WRITE: RefCell<Option<BeforeWrite>> = const { RefCell::new(None) };
    }
}
