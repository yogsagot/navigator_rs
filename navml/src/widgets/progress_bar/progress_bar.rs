//! A bar that fills as work gets done -- a component written in Rust alone.
//!
//! DOS Navigator's gauge, which `StrGrd` built as a *string* and
//! `TWhileView` wrote as a line of text: `█` for the part done, `▒` for the
//! rest, in the dialog's static-text colour.  Here it is a widget, because a
//! string has a length and a widget has a width: the bar is as long as
//! whatever placed it says, and a box made wider takes its gauge with it.
//!
//! Rust alone for the reason `CheckBoxes` is: everything it has is a value
//! and everything it shows is painted, so a document would hold nothing but
//! a head.  The model is Textual's `ProgressBar` -- `value` out of `total`
//! -- and the look is DOS Navigator's; the percentage and any count are for
//! whoever places the bar to write beside it, as `TWhileView`'s were.

use navkit::glyphs::{DEFAULT_GAUGE, GAUGE_NAMES, gauge};
use navkit::reactive::{Computed, Reactive};
use navkit::screen::Surface;
use navkit::stylesheet::{StyleProperty, Value};
use navkit::widget::Geometry;
use navkit::{Frame, Tree, Widget, WidgetId};

/// Which characters the bar is drawn from.  The scroll bar declares a
/// `chars` too, with the same two names, so the one registration serves both.
pub const CHARS: StyleProperty = StyleProperty::keyword("chars", DEFAULT_GAUGE, &GAUGE_NAMES);

/// `value` out of `total`, as a bar as wide as the widget.
pub struct ProgressBar {
    pub geometry: Geometry,
    /// How far the work has got, and how far it goes.  A total of 0 or less
    /// is work with nothing in it, which is done -- `Percent(0, 0)` was 100.
    pub value: Reactive<i64>,
    pub total: Reactive<i64>,
    /// How much is done, from 0 to 1.
    pub fraction: Computed<f64>,
    /// DN's `Percent`: whole percent, rounded down, so 100 means finished.
    pub percent: Computed<i64>,
}

impl ProgressBar {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, ProgressBar::build)
    }

    pub fn build(_tree: &mut Tree, _id: WidgetId, geometry: Geometry) -> ProgressBar {
        let value = Reactive::new(0i64).named("ProgressBar.value");
        let total = Reactive::new(0i64).named("ProgressBar.total");
        let fraction = Computed::new(move || {
            let total = total.get();
            if total <= 0 {
                return 1.0;
            }
            (value.get() as f64 / total as f64).clamp(0.0, 1.0)
        })
        .named("ProgressBar.fraction");
        let percent = Computed::new(move || {
            let total = total.get();
            if total <= 0 {
                return 100;
            }
            (value.get().saturating_mul(100) / total).clamp(0, 100)
        })
        .named("ProgressBar.percent");
        ProgressBar {
            geometry,
            value,
            total,
            fraction,
            percent,
        }
    }
}

impl Widget for ProgressBar {
    /// The part done, so a sheet may colour it apart from the rest.  DOS
    /// Navigator drew both halves in one colour; the characters told them
    /// apart.
    fn parts(&self) -> &'static [&'static str] {
        &["done"]
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 1 || frame.height < 1 {
            return;
        }
        let geometry = self.geometry;
        let chars = match geometry.property(&CHARS) {
            Value::Keyword(chars) => chars,
            _ => DEFAULT_GAUGE.to_string(),
        };
        let [done_char, rest_char] = gauge(&chars, geometry.glyphs());
        let (value, total) = (self.value.get(), self.total.get());
        let width = i64::from(frame.width);
        let filled = if total <= 0 {
            width
        } else {
            (value.saturating_mul(width) / total).clamp(0, width)
        } as i32;
        let done = geometry.part_style("done", &[], &[]);
        for y in 0..frame.height {
            surface.fill(0, y, filled, 1, done_char, done);
            surface.fill(filled, y, frame.width - filled, 1, rest_char, frame.style);
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["ProgressBar"]
    }
}
