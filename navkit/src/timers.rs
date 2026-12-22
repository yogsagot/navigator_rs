//! A callback run every so often, delivered through the event queue.
//!
//! **The one clock navkit offers** ([`Repeats::call_every`], reached as
//! [`crate::widget::Tree::call_every`]), because the loop is the only one
//! event handling can reach.  A tick is not run where the timer fires: the
//! timer **queues** it, and the loop runs the callback inside a batch like any
//! handler -- its effects are flushed and one frame is painted after it, and a
//! panic in it stops the application the way a handler's does.
//!
//! The registry is the tree's, as [`crate::tasks::Tasks`] is, because a widget
//! reaches only the tree; Python keeps it on its `Application`.  It is a
//! shared handle, so a widget's effect can hold it without the tree.  Python's
//! refusal of a synchronous callback is the callback's type: it returns a
//! future.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use tokio::task::AbortHandle;
use tokio::time::{Instant, MissedTickBehavior};

use crate::application::Waker;
use crate::widget::Tree;

/// What one tick of a callback awaits.
pub type TickFuture<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// The callback a [`Repeat`] runs: given the tree, as a handler is.
type Callback = Rc<dyn for<'a> Fn(&'a mut Tree) -> TickFuture<'a>>;

/// A callback [`Repeats::call_every`] runs every period.
///
/// Returned rather than hidden so its owner can [`Repeat::cancel`] it -- a
/// widget from [`crate::widget::Widget::unmounting`], which is the hook that
/// exists for exactly this.  A clone is the same repeat.
#[derive(Clone)]
pub struct Repeat(Rc<State>);

struct State {
    key: u64,
    period: Duration,
    callback: Callback,
    cancelled: Cell<bool>,
    /// The task counting the periods, while one is armed.
    armed: RefCell<Option<AbortHandle>>,
}

impl fmt::Debug for Repeat {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Repeat")
            .field("period", &self.0.period)
            .field("cancelled", &self.0.cancelled.get())
            .finish()
    }
}

impl Repeat {
    /// The time between ticks.
    pub fn period(&self) -> Duration {
        self.0.period
    }

    /// True once [`Repeat::cancel`] has run, or the application stopped.
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.get()
    }

    /// Stop ticking.  Idempotent, and a tick already queued is dropped: the
    /// loop asks again before running it.  The registry forgets it on its
    /// next look.
    pub fn cancel(&self) {
        self.0.cancelled.set(true);
        self.disarm();
    }

    /// Queue one tick now, as the timer does when a period elapses: what a
    /// test needs to cancel a repeat whose tick is already in the queue.
    #[cfg(feature = "testing")]
    pub fn fire(&self, waker: &Waker) {
        waker.tick(self.0.key);
    }

    fn disarm(&self) {
        if let Some(task) = self.0.armed.borrow_mut().take() {
            task.abort();
        }
    }

    /// Start counting from now: the first tick is one period away.
    ///
    /// Scheduled against the start rather than the moment each tick ran, so
    /// a slow batch does not push every later tick back; a loop that fell
    /// more than a period behind **skips** the slots it missed instead of
    /// queueing a burst of them -- a clock that was stalled has nothing to
    /// catch up on.  `MissedTickBehavior::Skip` is exactly Python's rule.
    fn arm(&self, waker: Waker) {
        let (key, period) = (self.0.key, self.0.period);
        let task = tokio::task::spawn_local(async move {
            let mut interval = tokio::time::interval_at(Instant::now() + period, period);
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                waker.tick(key);
            }
        });
        *self.0.armed.borrow_mut() = Some(task.abort_handle());
    }
}

/// Everything [`Repeats::call_every`] is running, armed or waiting for the
/// loop to start.  A shared handle: clones are the same registry.
#[derive(Clone, Default)]
pub struct Repeats(Rc<RefCell<Registry>>);

#[derive(Default)]
struct Registry {
    next_key: u64,
    held: BTreeMap<u64, Repeat>,
    /// The way back to the loop; `Some` exactly while the application runs.
    waker: Option<Waker>,
}

impl Repeats {
    /// Await `callback` every `period`, inside a batch, until cancelled.
    ///
    /// May be called before the application runs -- a tree is built long
    /// before there is a loop -- in which case the count starts when the
    /// loop does.  Stopping the application cancels every one.
    ///
    /// The callback must return a future, for the reason every `on_*` must:
    /// it is awaited where a handler would be.
    ///
    /// ```compile_fail
    /// # use std::time::Duration;
    /// let mut tree = navkit::widget::Tree::new();
    /// tree.call_every(Duration::from_secs(1), |_tree| ());
    /// ```
    ///
    /// # Panics
    ///
    /// On a zero `period`, as Python raises `ValueError`.
    pub fn call_every<F>(&self, period: Duration, callback: F) -> Repeat
    where
        F: for<'a> Fn(&'a mut Tree) -> TickFuture<'a> + 'static,
    {
        assert!(
            !period.is_zero(),
            "call_every needs a positive interval, not {period:?}"
        );
        let mut registry = self.0.borrow_mut();
        registry.forget_cancelled();
        let key = registry.next_key;
        registry.next_key += 1;
        let repeat = Repeat(Rc::new(State {
            key,
            period,
            callback: Rc::new(callback),
            cancelled: Cell::new(false),
            armed: RefCell::new(None),
        }));
        if let Some(waker) = registry.waker.clone() {
            repeat.arm(waker);
        }
        registry.held.insert(key, repeat.clone());
        repeat
    }

    /// Whether the application is running, so a repeat registered now
    /// starts counting at once: Python's `app.is_running`, for code that
    /// holds this handle and no tree -- an effect.
    pub fn is_running(&self) -> bool {
        self.0.borrow().waker.is_some()
    }

    /// How many repeats are running or waiting to.
    pub fn len(&self) -> usize {
        let mut registry = self.0.borrow_mut();
        registry.forget_cancelled();
        registry.held.len()
    }

    /// Whether nothing is running or waiting to.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Arm every repeat registered so far, and arm new ones as they come.
    /// Called inside the application's `LocalSet`, where the counting tasks
    /// run.
    pub(crate) fn start(&self, waker: Waker) {
        let mut registry = self.0.borrow_mut();
        registry.forget_cancelled();
        registry.waker = Some(waker.clone());
        for repeat in registry.held.values() {
            repeat.arm(waker.clone());
        }
    }

    /// Cancel every one: the application is stopping.
    pub(crate) fn stop(&self) {
        let mut registry = self.0.borrow_mut();
        registry.waker = None;
        for (_, repeat) in std::mem::take(&mut registry.held) {
            repeat.cancel();
        }
    }

    /// The callback of the repeat `key`, unless it was cancelled since its
    /// tick was queued.
    pub(crate) fn callback(&self, key: u64) -> Option<Callback> {
        let registry = self.0.borrow();
        let repeat = registry.held.get(&key)?;
        (!repeat.is_cancelled()).then(|| repeat.0.callback.clone())
    }
}

impl Registry {
    fn forget_cancelled(&mut self) {
        self.held.retain(|_, repeat| !repeat.is_cancelled());
    }
}
