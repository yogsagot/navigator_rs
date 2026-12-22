//! An invisible widget that emits [`TimerEvent`] every [`Timer::interval`].
//!
//! The library's first component with nothing to show.  It paints nothing and
//! places nothing, so it is Rust alone: a markup half would say only what the
//! struct says.  What a document does with one is put it in a tree and handle
//! what it raises:
//!
//! ```text
//! Timer:
//!     interval: 1000
//!     on_timer: root.blink = !root.blink
//! ```
//!
//! **The clock is navkit's**, [`Tree::call_every`], because the event loop is
//! the only one event handling can reach.  A tick is delivered through the
//! event queue, so a handler runs inside a batch like any other and whatever
//! it changes is painted in the frame after it.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use navkit::events::{CustomEvent, EventType};
use navkit::reactive::Reactive;
use navkit::timers::{Repeat, Repeats};
use navkit::{Frame, Tree, Widget, WidgetId};

/// One interval elapsed.  Reaches `on_timer`, and carries nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimerEvent;

impl CustomEvent for TimerEvent {}

/// Emits a [`TimerEvent`] every [`Timer::interval`] milliseconds.
///
/// **Only while mounted.**  The count starts when the timer joins a live tree
/// -- or, for a tree mounted before the application runs, when it does -- and
/// stops when it leaves one; putting it back starts a fresh count.
pub struct Timer {
    /// Milliseconds between events.  Zero or less stops the timer; changing
    /// it starts the count again from the change.
    pub interval: Reactive<i32>,
    /// The running [`Repeat`], or None.  Shared with the effect that arms it.
    repeat: Rc<RefCell<Option<Repeat>>>,
}

impl Default for Timer {
    fn default() -> Timer {
        Timer {
            interval: Reactive::new(1000),
            repeat: Rc::new(RefCell::new(None)),
        }
    }
}

impl Timer {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert(Timer::default(), frame)
    }

    /// Whether a count is running: mounted, with a positive interval.
    pub fn is_ticking(&self) -> bool {
        self.repeat.borrow().is_some()
    }

    fn stop(repeat: &RefCell<Option<Repeat>>) {
        if let Some(repeat) = repeat.borrow_mut().take() {
            repeat.cancel();
        }
    }

    fn arm(id: WidgetId, repeats: &Repeats, interval: i32, slot: &RefCell<Option<Repeat>>) {
        Timer::stop(slot);
        if interval > 0 {
            let period = Duration::from_millis(interval as u64);
            let repeat = repeats.call_every(period, move |tree| {
                Box::pin(async move {
                    tree.emit(id, TimerEvent).await;
                })
            });
            *slot.borrow_mut() = Some(repeat);
        }
    }
}

impl Widget for Timer {
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        // An effect, and registered here rather than at construction, so
        // that a change of interval re-arms and unmounting disposes it.
        let (repeats, interval, slot) = (tree.repeats(), self.interval, self.repeat.clone());
        tree.effect(id, move || Timer::arm(id, &repeats, interval.get(), &slot));
    }

    fn unmounting(&mut self, _id: WidgetId, _tree: &mut Tree) {
        Timer::stop(&self.repeat);
    }

    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<TimerEvent>()]
    }
}
