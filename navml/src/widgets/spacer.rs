//! A blank, stylable gap -- a component written in Rust alone.
//!
//! There is no `spacer.nml` and no `spacer_nml.rs`.  That is the point of it:
//! an ordinary [`navkit::Widget`] already *is* a component, with no trait of
//! navml's and no registration.

use navkit::screen::Surface;
use navkit::{Frame, Tree, Widget, WidgetId};

/// Fills its area with its resolved background and nothing else.
pub struct Spacer;

impl Spacer {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert(Spacer, frame)
    }
}

impl Widget for Spacer {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
    }
}
