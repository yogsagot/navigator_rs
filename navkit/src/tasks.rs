//! Work that outlives the handler that started it.
//!
//! **A handler cannot wait for input, and [`Tasks::spawn`] is the way out.**
//! The event loop awaits each event's dispatch and only then paints, so a
//! handler that awaits something a later keystroke will resolve is holding the
//! one consumer of the event queue: the keystroke is read, queued, and never
//! dispatched, and no frame is produced in the meantime.  A dialog awaited from
//! inside `on_key` therefore never appears and never answers.  Spawning the
//! work instead lets the handler return, the batch finish and the frame paint,
//! and the waiting happens in a task that is not in anybody's way.
//!
//! The tasks run on the loop's own thread -- a `tokio` `LocalSet` the
//! application runs inside -- so they need not be `Send`, and may hold the
//! thread-local reactive handles a widget hands them: setting one from a task
//! nudges the loop like any other change from outside a dispatch.  What a task
//! cannot hold is the tree, which belongs to whichever handler is running; a
//! task that needs it asks the loop with [`crate::Waker::call`].
//!
//! The tree owns the set, because a widget reaches only the tree: Python's
//! `Widget.spawn` goes through its application, and here a widget calls
//! [`crate::Tree::spawn`] and the application calls the same.

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use tokio::task::{AbortHandle, JoinHandle};

use crate::application::Waker;

/// Why [`Tasks::spawn`] refused: there is no event loop to start work beside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnError;

impl fmt::Display for SpawnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "the application is not running, so there is no event loop to start work beside",
        )
    }
}

impl std::error::Error for SpawnError {}

/// A panic carried out of a task, for the loop to raise.
type Failure = Box<dyn Any + Send>;

/// The work [`Tasks::spawn`] started and has not seen finish.
#[derive(Default)]
pub struct Tasks {
    /// The way back to the loop; `Some` exactly while the application runs.
    waker: Option<Waker>,
    /// Held, so that everything can be cancelled on the way out.
    held: Vec<AbortHandle>,
    /// The first task that panicked, until the loop takes it.
    failure: Rc<RefCell<Option<Failure>>>,
}

impl Tasks {
    /// Run `work` beside the event loop, so that it may wait for input.
    ///
    /// The task is **held** as well as handed back: it is cancelled when the
    /// application stops, so a dialog left open at exit is dropped -- and
    /// whatever guard it holds runs -- instead of leaking.  A panic in it
    /// fails the way a handler's does: the loop stops and the panic carries
    /// on once the terminal is restored, rather than vanishing into a
    /// [`JoinHandle`] nobody awaits.  Such a task never resolves; the
    /// application is on its way out and cancels it.
    pub fn spawn<F>(&mut self, work: F) -> Result<JoinHandle<F::Output>, SpawnError>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        let Some(waker) = self.waker.clone() else {
            return Err(SpawnError);
        };
        let failure = self.failure.clone();
        let handle = tokio::task::spawn_local(async move {
            match CatchUnwind(Box::pin(work)).await {
                Ok(output) => output,
                Err(panic) => {
                    failure.borrow_mut().get_or_insert(panic);
                    waker.wake();
                    std::future::pending().await
                }
            }
        });
        self.forget_finished();
        self.held.push(handle.abort_handle());
        Ok(handle)
    }

    /// How many spawned tasks have not finished.
    pub fn len(&mut self) -> usize {
        self.forget_finished();
        self.held.len()
    }

    /// Whether every spawned task has finished.
    pub fn is_empty(&mut self) -> bool {
        self.len() == 0
    }

    fn forget_finished(&mut self) {
        self.held.retain(|task| !task.is_finished());
    }

    /// The way a task reaches the tree while the application runs: a task
    /// cannot hold the tree, so it asks the loop to run a closure with it
    /// ([`Waker::call`]).  `None` while nothing runs.
    pub fn waker(&self) -> Option<Waker> {
        self.waker.clone()
    }

    /// Accept work from now on, reaching the loop through `waker` -- which
    /// also wakes it when a task fails.
    pub(crate) fn start(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    /// Refuse new work and cancel what is pending.  The tasks are dropped
    /// with the `LocalSet` they run in, which the application drops next.
    pub(crate) fn stop(&mut self) {
        self.waker = None;
        for task in self.held.drain(..) {
            task.abort();
        }
    }

    /// The panic a task raised, once.
    pub(crate) fn take_failure(&self) -> Option<Failure> {
        self.failure.borrow_mut().take()
    }
}

/// A future that turns a panic while polling `F` into an `Err`.
pub(crate) struct CatchUnwind<F>(pub(crate) Pin<Box<F>>);

impl<F: Future> Future for CatchUnwind<F> {
    type Output = std::thread::Result<F::Output>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let inner = self.0.as_mut();
        match catch_unwind(AssertUnwindSafe(|| inner.poll(context))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Err(panic) => Poll::Ready(Err(panic)),
        }
    }
}
