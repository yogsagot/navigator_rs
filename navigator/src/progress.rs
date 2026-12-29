//! Work on a thread, with a box that appears if it takes a while.
//!
//! The loop is the only thing that paints and reads keys, so anything that
//! may take longer than a frame -- reading a file, writing one, searching it
//! -- runs on a thread, and the loop watches.  DN's loops looked at the
//! keyboard between blocks and put up a box once a timer ran out
//! (`TWhileView`, `WriteMsg`); [`run_with_progress`] is that, for a worker
//! that shares only plain fields and a stop flag with the loop.
//!
//! The manager's `watch_job` is the larger version, for jobs that also ask
//! the user questions on the way and pause behind *Abort operation?*.
//!
//! Python's `refresh` callback, which copies the job into the box every
//! tick, has no counterpart: a box here reads its job itself, on a repeat it
//! registers when mounted, as *Search Progress* does -- a repeat holds the
//! tree's handles, which do not cross to the watching task.

use std::time::Duration;

use navkit::widget::find_mut;
use navkit::{Tree, Waker, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};
use tokio::sync::oneshot;

/// How long work runs before it shows its progress: DN's two timer ticks
/// (`NewTimer(Tmr, 2)`) at 18.2 Hz.
pub const PROGRESS_DELAY: Duration = Duration::from_micros(109_890);

/// How often a box is brought up to date.
pub const PROGRESS_TICK: Duration = Duration::from_millis(100);

/// How long reading or writing a file goes before *Reading file* comes up.
/// A departure: DN's `WriteMsg` was up before the first byte was read, which
/// on a floppy took long enough to read it; a box that flashes for every
/// small file read from a page cache is only noise.
pub const SLOW_PROGRESS_DELAY: Duration = Duration::from_secs(1);

/// Stops a job unless disarmed: whenever [`run_with_progress`] ends with the
/// work unfinished -- its task aborted because its window closed or
/// Navigator quit -- the thread must not read on to the end of a file
/// nobody waits for.
struct StopUnlessDone<S: Fn()> {
    stop: S,
    done: bool,
}

impl<S: Fn()> Drop for StopUnlessDone<S> {
    fn drop(&mut self) {
        if !self.done {
            (self.stop)();
        }
    }
}

/// Run `work` on a thread; if it is still going after `delay`, show the box
/// `make_box` builds -- a dialog whose any answer means *stop*: `stop` is
/// called and the worker's own way of ending is what this answers.
///
/// A worker that panics takes this task with it, as Python's exception
/// carries on out of `await`.
pub async fn run_with_progress<T: Send + 'static>(
    waker: &Waker,
    work: impl FnOnce() -> T + Send + 'static,
    stop: impl Fn(),
    make_box: impl FnOnce(&mut Tree) -> WidgetId + Send + 'static,
    delay: Duration,
) -> T {
    let mut guard = StopUnlessDone { stop, done: false };
    let (done, mut result) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    let finished =
        |answer: Result<T, oneshot::error::RecvError>| answer.expect("the worker thread panicked");
    if let Ok(answer) = tokio::time::timeout(delay, &mut result).await {
        guard.done = true;
        return finished(answer);
    }
    let (shown, showing) = oneshot::channel();
    let mut answer = std::pin::pin!(Dialog::execute(waker, move |tree| {
        let id = make_box(tree);
        let _ = shown.send(id);
        id
    }));
    let answer = tokio::select! {
        found = &mut result => {
            // The box may not be up yet -- the loop builds it when `answer`
            // is first polled -- so wait for its id while driving it.
            let close = async {
                if let Ok(id) = showing.await {
                    waker.call(move |context| close_box(&mut context.tree, id));
                }
            };
            let _ = tokio::join!(close, answer);
            found
        }
        _ = &mut answer => {
            (guard.stop)();
            result.await
        }
    };
    guard.done = true;
    finished(answer)
}

/// Take the progress box `id` down, answering nothing: Python's
/// `box.close(None)`.
pub(crate) fn close_box(tree: &mut Tree, id: WidgetId) {
    let Some(mut taken) = tree.lift_widget(id) else {
        return;
    };
    if let Some(dialog) = find_mut::<Dialog>(&mut *taken) {
        dialog.close(id, tree, Answer::CANCEL);
    }
    tree.restore_widget(id, taken);
}
