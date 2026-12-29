//! What a worker thread and the loop watching it share: DN's `TWhileView`
//! contract.
//!
//! A file operation runs on a thread so the screen keeps painting, and a
//! [`Job`] is the only thing that thread and the loop share -- a flag for
//! *Stop*, a second one that holds the worker while *Abort operation?* is
//! up, and one question at a time handed across with a channel for its
//! answer.  Nothing reactive crosses, which is the loop's alone.
//!
//! Copying ([`crate::filecopy::CopyJob`]) and erasing
//! ([`crate::fileerase::EraseJob`]) embed one and add their own progress
//! fields, and `Deref` to it -- Python's subclasses of its `Job`.  A Rust
//! job is generic over what is asked (`Q`) and answered (`R`), where
//! Python's takes anything.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// How long the worker waits on an unanswered question before looking at
/// *Stop* again -- so a Navigator that quits with a question up does not
/// leave a thread waiting for an answer that will never come.
pub const POLL: Duration = Duration::from_millis(100);

/// The user stopped the operation, by *Stop* or by answering Cancel.
#[derive(Debug)]
pub struct Stopped;

/// Answers questions in the worker's own thread: for tests, and for
/// anything that has no loop to hand the question to.
pub type Asker<Q, R> = Box<dyn FnMut(&Q) -> R + Send>;

/// A question waiting for the loop, and where its answer goes.  Dropped
/// unanswered, the worker reads it as [`Stopped`].
pub struct PendingQuestion<Q, R> {
    pub question: Q,
    reply: Sender<R>,
}

impl<Q, R> PendingQuestion<Q, R> {
    pub fn answer(self, reply: R) {
        let _ = self.reply.send(reply);
    }
}

struct Control<Q, R> {
    stop: AtomicBool,
    /// False while the work is held -- *Abort operation?* is up, and DN's
    /// loops were the ones asking it, so nothing was done meanwhile.
    going: Mutex<bool>,
    going_changed: Condvar,
    pending: Mutex<Option<PendingQuestion<Q, R>>>,
    asker: Option<Mutex<Asker<Q, R>>>,
}

/// A running operation, as the thread doing it and the loop watching it see
/// it.  Clones share it.
pub struct Job<Q, R> {
    control: Arc<Control<Q, R>>,
}

impl<Q, R> Clone for Job<Q, R> {
    fn clone(&self) -> Job<Q, R> {
        Job {
            control: self.control.clone(),
        }
    }
}

impl<Q, R> Default for Job<Q, R> {
    fn default() -> Job<Q, R> {
        Job::make(None)
    }
}

impl<Q, R> Job<Q, R> {
    /// A job whose questions go to the loop.
    pub fn new() -> Job<Q, R> {
        Job::make(None)
    }

    /// A job whose questions `asker` answers on the worker's own thread.
    pub fn with_asker(asker: Asker<Q, R>) -> Job<Q, R> {
        Job::make(Some(Mutex::new(asker)))
    }

    fn make(asker: Option<Mutex<Asker<Q, R>>>) -> Job<Q, R> {
        Job {
            control: Arc::new(Control {
                stop: AtomicBool::new(false),
                going: Mutex::new(true),
                going_changed: Condvar::new(),
                pending: Mutex::new(None),
                asker,
            }),
        }
    }

    pub fn stop(&self) {
        self.control.stop.store(true, Ordering::Relaxed);
        self.resume();
    }

    pub fn pause(&self) {
        *self.control.going.lock().unwrap() = false;
    }

    pub fn resume(&self) {
        *self.control.going.lock().unwrap() = true;
        self.control.going_changed.notify_all();
    }

    /// Hold the worker while the job is paused (worker side).
    pub fn wait_while_paused(&self) {
        let mut going = self.control.going.lock().unwrap();
        while !*going {
            going = self.control.going_changed.wait(going).unwrap();
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.control.stop.load(Ordering::Relaxed)
    }

    /// Whether a question is waiting for the loop.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_question(&self) -> bool {
        self.control.pending.lock().unwrap().is_some()
    }

    /// The question waiting for an answer, handed over once (loop side).
    pub fn take_question(&self) -> Option<PendingQuestion<Q, R>> {
        self.control.pending.lock().unwrap().take()
    }

    /// Put `question` to the user and wait for the answer (worker side).
    ///
    /// Stopped if the job is stopped while it waits, or if the question is
    /// taken and dropped unanswered.
    pub fn ask(&self, question: Q) -> Result<R, Stopped> {
        if let Some(asker) = &self.control.asker {
            return Ok((asker.lock().unwrap())(&question));
        }
        let (sender, receiver) = mpsc::channel();
        *self.control.pending.lock().unwrap() = Some(PendingQuestion {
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
                        *self.control.pending.lock().unwrap() = None;
                        return Err(Stopped);
                    }
                }
            }
        }
    }
}

/// What stopped a file read or write short of its end: the system's error,
/// the user's *Cancel*, or a text the memory left would not hold.  Python
/// raises `OSError`, `Stopped` and `NotEnoughMemory`.
#[derive(Debug)]
pub enum FileError {
    Io(io::Error),
    Stopped,
    NotEnoughMemory,
}

impl From<io::Error> for FileError {
    fn from(error: io::Error) -> FileError {
        FileError::Io(error)
    }
}

impl From<Stopped> for FileError {
    fn from(_: Stopped) -> FileError {
        FileError::Stopped
    }
}

/// A file being read or written: how far it has got, out of how far it goes
/// (0 if not known), and whether stopping it half way is safe.  Asks nothing;
/// clones share it.  Python's `FileJob` in `widgets/editor/loading.py`.
#[derive(Clone)]
pub struct FileJob {
    job: Job<(), ()>,
    progress: Arc<FileProgress>,
}

struct FileProgress {
    position: AtomicI64,
    total: AtomicI64,
    cancellable: AtomicBool,
}

impl Default for FileJob {
    fn default() -> FileJob {
        FileJob::new()
    }
}

impl std::ops::Deref for FileJob {
    type Target = Job<(), ()>;

    fn deref(&self) -> &Job<(), ()> {
        &self.job
    }
}

impl FileJob {
    pub fn new() -> FileJob {
        FileJob {
            job: Job::new(),
            progress: Arc::new(FileProgress {
                position: AtomicI64::new(0),
                total: AtomicI64::new(0),
                cancellable: AtomicBool::new(true),
            }),
        }
    }

    pub fn position(&self) -> i64 {
        self.progress.position.load(Ordering::Relaxed)
    }

    pub fn set_position(&self, position: i64) {
        self.progress.position.store(position, Ordering::Relaxed);
    }

    pub fn total(&self) -> i64 {
        self.progress.total.load(Ordering::Relaxed)
    }

    pub fn set_total(&self, total: i64) {
        self.progress.total.store(total, Ordering::Relaxed);
    }

    pub fn is_cancellable(&self) -> bool {
        self.progress.cancellable.load(Ordering::Relaxed)
    }

    pub fn set_cancellable(&self, cancellable: bool) {
        self.progress
            .cancellable
            .store(cancellable, Ordering::Relaxed);
    }
}
