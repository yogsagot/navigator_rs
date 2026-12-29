//! Small reads off the loop: a thread does the I/O, the loop takes the answer.
//!
//! For what a widget needs to know to paint -- whether a tree node has
//! children, how many files a directory holds, what a file says -- and that a
//! dead network mount can take for ever to answer.  The widget asks, paints
//! what it already knows, and is painted again once the answer is in.  A
//! [`Background`] is one pool of threads; a widget that may wait on many slow
//! things at once keeps its own, so that they cannot use up another's.
//!
//! **With no application running**, as in a test driving a widget by hand,
//! the work is done on the spot and answered at once: there is no loop to
//! hand an answer back to, and nobody to keep painting meanwhile.  Python's
//! `Outcome` holds a value or the exception the work raised; here the work's
//! own return type says that, a `Result` where it can fail.  Python's
//! `WakeEvent` after the answer is the tree marked dirty.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use navkit::Tree;
use navkit::timers::{Repeat, Repeats};

/// How often an answer is looked for while work is out.
pub const POLL: Duration = Duration::from_millis(10);

/// Cancel the repeat in `slot`, once.
fn end(slot: &RefCell<Option<Repeat>>) {
    if let Some(repeat) = slot.borrow_mut().take() {
        repeat.cancel();
    }
}

type Work = Box<dyn FnOnce() + Send>;

/// A pool of threads for one kind of slow read.  Made `const` so a pool can
/// be a `static`, as Python's are module globals; its threads start with the
/// first read.
pub struct Background {
    name: &'static str,
    workers: usize,
    queue: OnceLock<Mutex<Sender<Work>>>,
}

impl Background {
    pub const fn new(name: &'static str, workers: usize) -> Background {
        Background {
            name,
            workers,
            queue: OnceLock::new(),
        }
    }

    /// `work()` on a thread, then `done(answer)` on the loop; the tree is
    /// marked for a repaint once `done` has run, so whatever it changed is
    /// painted -- reactive or not.
    ///
    /// Python's pool hands the answer back with `call_soon_threadsafe`.  A
    /// widget that asks while it paints, or from an effect, holds no tree,
    /// and the cells it would write cannot cross threads, so the answer is
    /// collected on the loop's own thread: a repeat on `repeats` (the
    /// tree's, [`Tree::repeats`]) looks for it every [`POLL`] and ends
    /// itself once it is in.  With no application running the work is done
    /// on the spot and `done` called before this returns.
    pub fn run<T: Send + 'static>(
        &'static self,
        repeats: &Repeats,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        if !repeats.is_running() {
            done(work());
            return;
        }
        self.run_then(repeats, work, move |_tree, answer| done(answer));
    }

    /// [`Background::run`] for a caller holding the tree, whose `done` needs
    /// it too: Python's `done` reaching `self.application`.
    pub fn run_in<T: Send + 'static>(
        &'static self,
        tree: &mut Tree,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Tree, T) + 'static,
    ) {
        let repeats = tree.repeats();
        if !repeats.is_running() {
            done(tree, work());
            return;
        }
        self.run_then(&repeats, work, done);
    }

    fn run_then<T: Send + 'static>(
        &'static self,
        repeats: &Repeats,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Tree, T) + 'static,
    ) {
        let (sender, receiver) = channel::<T>();
        self.spawn(move || {
            let _ = sender.send(work());
        });
        let done = RefCell::new(Some(done));
        let slot: Rc<RefCell<Option<Repeat>>> = Rc::default();
        let own = slot.clone();
        let repeat = repeats.call_every(POLL, move |tree| {
            let answer = match receiver.try_recv() {
                Ok(answer) => Some(answer),
                Err(TryRecvError::Empty) => None,
                // The worker panicked: nothing will come.
                Err(TryRecvError::Disconnected) => {
                    end(&own);
                    None
                }
            };
            if let Some(answer) = answer {
                end(&own);
                if let Some(done) = done.borrow_mut().take() {
                    done(tree, answer);
                }
                tree.invalidate();
            }
            Box::pin(async {})
        });
        *slot.borrow_mut() = Some(repeat);
    }

    /// `work` on one of the pool's threads, answering nothing: for a caller
    /// that collects the answer its own way.
    pub fn spawn(&'static self, work: impl FnOnce() + Send + 'static) {
        self.submit(Box::new(work));
    }

    fn submit(&'static self, work: Work) {
        let queue = self.queue.get_or_init(|| {
            let (sender, receiver) = channel::<Work>();
            let receiver = Arc::new(Mutex::new(receiver));
            for index in 0..self.workers.max(1) {
                let receiver = receiver.clone();
                std::thread::Builder::new()
                    .name(format!("{}-{index}", self.name))
                    .spawn(move || serve(&receiver))
                    .expect("a background thread");
            }
            Mutex::new(sender)
        });
        let _ = queue.lock().unwrap().send(work);
    }
}

/// A worker's life: the next piece of work, for as long as there is a queue.
fn serve(receiver: &Mutex<Receiver<Work>>) {
    loop {
        let next = receiver.lock().unwrap().recv();
        match next {
            Ok(work) => work(),
            Err(_) => return,
        }
    }
}
