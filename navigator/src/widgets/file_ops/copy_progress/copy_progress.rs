//! What the copy's progress box writes beside its gauges, and what its one
//! button means.
//!
//! The gauges are `file_bar` and `total_bar`, two `ProgressBar` widgets, so
//! they follow the box's width.  Python's watcher refreshes the box from the
//! job on a repeat it registers; a repeat holds the tree's handles, which do
//! not cross to the task that watches the copy, so the box reads the job
//! itself, on a repeat it registers when it is mounted -- as
//! `SearchProgress` does.

use std::cell::RefCell;

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::timers::Repeat;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::control::escape_caption;
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::filecopy::CopyJob;
use crate::viewer::group_digits;
use crate::widgets::viewer::file_window::file_window::PROGRESS_TICK;

#[allow(dead_code)]
mod copy_progress_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/copy_progress/copy_progress_nml.rs"
    ));
}

pub use copy_progress_nml::CopyProgressMarkup;

/// `label` and then `path`, the path cut from the left to fit `width`
/// cells.
///
/// From the left because the end of a path is what tells one file from the
/// next; the box widening to fit, as `TWhileView` did, would make it jump
/// about with every name.
pub fn fit_path(label: &str, path: &str, width: i32) -> String {
    let room = (width - label.chars().count() as i32).max(4) as usize;
    let chars: Vec<char> = path.chars().collect();
    let path = if chars.len() > room {
        format!(
            "...{}",
            chars[chars.len() - room + 3..].iter().collect::<String>()
        )
    } else {
        path.to_string()
    };
    escape_caption(&format!("{label}{path}"))
}

/// `label` and then `path`, cut to the row of a box `width` wide:
/// [`fit_path`].
pub fn fit(label: &str, path: &str, width: i32) -> String {
    fit_path(label, path, width - 4)
}

/// `N bytes (P%)`, the line under each gauge; `percent` is the bar's own.
pub fn count(done: i64, percent: i64) -> String {
    format!("{} bytes ({percent}%)", group_digits(done))
}

/// *Copy* or *Rename/move*: two gauges and *Stop*.
pub struct CopyProgress {
    pub markup: CopyProgressMarkup,
    /// The copy the box shows, if one was given.
    job: Option<CopyJob>,
    /// The repeat reading it, while the box is up.
    repeat: RefCell<Option<Repeat>>,
}

impl std::ops::Deref for CopyProgress {
    type Target = CopyProgressMarkup;

    fn deref(&self) -> &CopyProgressMarkup {
        &self.markup
    }
}

impl CopyProgress {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, CopyProgress::build)
    }

    /// The box for the copy `job`, kept up to date with it; `is_move` says
    /// F6.
    pub fn insert_for(tree: &mut Tree, frame: Frame, is_move: bool, job: CopyJob) -> WidgetId {
        let id = CopyProgress::insert(tree, frame);
        let progress = tree.get_mut::<CopyProgress>(id).expect("a CopyProgress");
        progress.is_move.set(is_move);
        progress.refresh(&job);
        progress.job = Some(job);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> CopyProgress {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = CopyProgressMarkup::build(tree, id, base);
        // DN's `dlStop`, as `SearchProgress` relabels it: unbound first,
        // since `Dialog` binds the OK caption to its `buttons`.
        let text = tree.get::<Button>(markup.base.ok).expect("a Button").text;
        text.unbind();
        text.set("~S~top".to_string());
        // *Stop* answers what Esc does.
        markup.base.set_accept(|| Answer::CANCEL);
        CopyProgress {
            markup,
            job: None,
            repeat: RefCell::new(None),
        }
    }

    /// Bring every line up to where `job` has got.
    fn refresh(&self, job: &CopyJob) {
        CopyProgress::show(&self.markup, job);
    }

    fn show(markup: &CopyProgressMarkup, job: &CopyJob) {
        markup.source.set(job.source());
        markup.dest.set(job.dest());
        markup.file_done.set(job.file_done() as i64);
        markup.file_bytes.set(job.file_bytes() as i64);
        markup.done.set(job.done_bytes() as i64);
        markup.total.set(job.total_bytes() as i64);
    }
}

impl Widget for CopyProgress {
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
            let cells = (
                self.markup.source,
                self.markup.dest,
                self.markup.file_done,
                self.markup.file_bytes,
                self.markup.done,
                self.markup.total,
            );
            let repeat = tree.call_every(PROGRESS_TICK, move |_tree| {
                let (source, dest, file_done, file_bytes, done, total) = cells;
                source.set(job.source());
                dest.set(job.dest());
                file_done.set(job.file_done() as i64);
                file_bytes.set(job.file_bytes() as i64);
                done.set(job.done_bytes() as i64);
                total.set(job.total_bytes() as i64);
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
        CopyProgressMarkup::TYPE_NAMES.to_vec()
    }
}
