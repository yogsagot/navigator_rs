//! A cell that turns while work goes on -- a component written in Rust alone.
//!
//! For work whose end cannot be told, or not yet: a box that says *Reading
//! file* and shows nothing moving looks the same as one whose program has
//! hung.  DOS Navigator's `WriteMsg` did look like that, and on a 4.77 MHz
//! machine it was usually honest; the spinner is an addition, and a widget so
//! that whatever paints it does not have to keep a clock of its own.
//!
//! It runs as [`Timer`](crate::widgets::timer::Timer) does, on navkit's
//! [`Tree::call_every`], and only while mounted.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use navkit::glyphs::{DEFAULT_SPINNER, SPINNER_NAMES, spinner};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::stylesheet::{StyleProperty, Value};
use navkit::timers::{Repeat, Repeats};
use navkit::widget::Geometry;
use navkit::{Frame, Tree, Widget, WidgetId};

/// Which characters it turns through.  Not `chars`, which a gauge and a
/// scroll bar declare with sets of their own names.
pub const FRAMES: StyleProperty = StyleProperty::keyword("frames", DEFAULT_SPINNER, &SPINNER_NAMES);

/// One cell, a frame of [`FRAMES`] that moves on every [`Spinner::interval`]
/// milliseconds.
pub struct Spinner {
    pub geometry: Geometry,
    /// Which frame is showing, counting up for ever; the cell shows it modulo
    /// the set's length.
    pub frame: Reactive<u64>,
    /// Milliseconds between frames.  Zero or less stands it still.
    pub interval: Reactive<i32>,
    /// The running [`Repeat`], or None.  Shared with the effect that arms it.
    repeat: Rc<RefCell<Option<Repeat>>>,
}

impl Spinner {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Spinner::build)
    }

    pub fn build(_tree: &mut Tree, _id: WidgetId, geometry: Geometry) -> Spinner {
        Spinner {
            geometry,
            frame: Reactive::new(0u64).named("Spinner.frame"),
            interval: Reactive::new(100).named("Spinner.interval"),
            repeat: Rc::new(RefCell::new(None)),
        }
    }

    fn stop(repeat: &RefCell<Option<Repeat>>) {
        if let Some(repeat) = repeat.borrow_mut().take() {
            repeat.cancel();
        }
    }

    fn arm(repeats: &Repeats, frame: Reactive<u64>, interval: i32, slot: &RefCell<Option<Repeat>>) {
        Spinner::stop(slot);
        if interval > 0 {
            let period = Duration::from_millis(interval as u64);
            let repeat = repeats.call_every(period, move |_tree| {
                Box::pin(async move {
                    frame.update(|frame| frame + 1);
                })
            });
            *slot.borrow_mut() = Some(repeat);
        }
    }
}

impl Widget for Spinner {
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        let (repeats, frame, interval, slot) = (
            tree.repeats(),
            self.frame,
            self.interval,
            self.repeat.clone(),
        );
        tree.effect(id, move || {
            Spinner::arm(&repeats, frame, interval.get(), &slot)
        });
    }

    fn unmounting(&mut self, _id: WidgetId, _tree: &mut Tree) {
        Spinner::stop(&self.repeat);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 1 || frame.height < 1 {
            return;
        }
        let name = match self.geometry.property(&FRAMES) {
            Value::Keyword(name) => name,
            _ => DEFAULT_SPINNER.to_string(),
        };
        let cells: Vec<char> = spinner(&name, self.geometry.glyphs()).chars().collect();
        let shown = cells[(self.frame.get() % cells.len() as u64) as usize];
        surface.fill(0, 0, frame.width, frame.height, shown, frame.style);
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["Spinner"]
    }
}
