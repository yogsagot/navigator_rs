//! What the progress box computes, and what its one button means.
//!
//! Python's watcher registers the repeat that brings the gauge up to date and
//! cancels it when the search ends.  A repeat holds the tree's handles, which
//! cannot cross to the task that watches the search, so here the box ticks
//! itself: it reads the job's position on a repeat it registers when it is
//! mounted and cancels when it is taken down.

use std::cell::RefCell;

use navkit::timers::Repeat;
use navml::widgets::dialog::button::Button;

use crate::viewer::SearchJob;
use crate::widgets::file_window::file_window::PROGRESS_TICK;

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::dialog::{Answer, Dialog};

#[allow(dead_code)]
mod search_progress_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/search_progress/search_progress_nml.rs"
    ));
}

pub use search_progress_nml::SearchProgressMarkup;

/// `StrGrd`'s width: thirty columns of gauge.
pub const GAUGE: i64 = 30;

/// *Search Progress*: a gauge, a percentage, and *Stop*.
pub struct SearchProgress {
    pub markup: SearchProgressMarkup,
    /// The search whose position the gauge shows, if one was given.
    job: Option<SearchJob>,
    /// The repeat reading it, while the box is up.
    repeat: RefCell<Option<Repeat>>,
}

impl std::ops::Deref for SearchProgress {
    type Target = SearchProgressMarkup;

    fn deref(&self) -> &SearchProgressMarkup {
        &self.markup
    }
}

impl SearchProgress {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, SearchProgress::build)
    }

    /// The box for a search through `total` bytes, kept up to date with
    /// `job`'s position.
    pub fn insert_for(tree: &mut Tree, frame: Frame, total: i64, job: SearchJob) -> WidgetId {
        let id = SearchProgress::insert(tree, frame);
        let progress = tree
            .get_mut::<SearchProgress>(id)
            .expect("a SearchProgress");
        progress.total.set(total);
        progress.position.set(job.position());
        progress.job = Some(job);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> SearchProgress {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = SearchProgressMarkup::build(tree, id, base);
        // DN's `dlStop`: the dialog's own button, renamed.  Unbound first,
        // because `Dialog` binds the OK caption to its `buttons` (*Yes* for
        // yes-no-cancel) and a value cannot be assigned over a binding --
        // Python's `7de74e08e`, taken early: at `b8188b33b` its Search
        // Progress raised.
        let text = tree.get::<Button>(markup.base.ok).expect("a Button").text;
        text.unbind();
        text.set("~S~top".to_string());
        // *Stop* answers what Esc does: nothing, which is a stopped search.
        markup.base.set_accept(|| Answer::CANCEL);
        SearchProgress {
            markup,
            job: None,
            repeat: RefCell::new(None),
        }
    }
}

/// DN's `Percent(L, I)`.
pub fn percent(position: i64, total: i64) -> i64 {
    if total <= 0 {
        return 100;
    }
    (position * 100 / total).clamp(0, 100)
}

/// `StrGrd(L, I, 30)`: `█` for the part done, `▒` for the rest.
pub fn gauge_text(position: i64, total: i64) -> String {
    let done = if total <= 0 {
        GAUGE
    } else {
        (position * GAUGE / total).clamp(0, GAUGE)
    };
    "█".repeat(done as usize) + &"▒".repeat((GAUGE - done) as usize)
}

impl Widget for SearchProgress {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        self.markup.base.focus_order(order)
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        if let Some(job) = self.job.clone() {
            let position = self.position;
            let repeat = tree.call_every(PROGRESS_TICK, move |_tree| {
                position.set(job.position());
                Box::pin(async {})
            });
            *self.repeat.borrow_mut() = Some(repeat);
        }
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        if let Some(repeat) = self.repeat.borrow_mut().take() {
            repeat.cancel();
        }
        self.markup.base.unmounting(id, tree);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_mouse_click(id, tree, event)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_double_click(id, tree, event)
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        SearchProgressMarkup::TYPE_NAMES.to_vec()
    }
}
