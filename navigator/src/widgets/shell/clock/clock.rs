//! The painting behind `clock.nml`.

use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};
use navml::component::Component;

/// The markup half, generated from `clock.nml` into `OUT_DIR`.
#[allow(dead_code)]
mod clock_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/shell/clock/clock_nml.rs"
    ));
}

pub use clock_nml::ClockMarkup;

/// The local wall clock, as hour and minute.
///
/// The user's time, so local: the one place nav reads a timezone, at the edge
/// where it is shown.  std has no local time, hence libc's `localtime_r`.
pub fn wall_clock() -> (u32, u32) {
    // SAFETY: `time` with a null pointer only returns the time, and
    // `localtime_r` writes into the `tm` it is given, which is ours.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut local: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut local).is_null() {
            return (0, 0);
        }
        (local.tm_hour as u32, local.tm_min as u32)
    }
}

/// `HH:MM` in 24-hour time, with the colon shown while `blink` is set.
pub struct Clock {
    pub markup: ClockMarkup,
    /// Where the time comes from: [`wall_clock`], unless a test pins it --
    /// Python replaces its module's `now` function instead.
    pub now: fn() -> (u32, u32),
}

impl std::ops::Deref for Clock {
    type Target = ClockMarkup;

    fn deref(&self) -> &ClockMarkup {
        &self.markup
    }
}

impl Clock {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, |tree, id, geometry: Geometry| Clock {
            markup: ClockMarkup::build(tree, id, geometry),
            now: wall_clock,
        })
    }

    /// What the clock shows this second.
    pub fn text(&self) -> String {
        let (hour, minute) = (self.now)();
        let separator = if self.blink.get() { ':' } else { ' ' };
        format!("{hour:02}{separator}{minute:02}")
    }
}

impl Widget for Clock {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
        surface.draw_text(0, 0, &self.text(), frame.style, None);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ClockMarkup::TYPE_NAMES.to_vec()
    }
}
