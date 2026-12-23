//! What the delete's progress box writes, and what its one button means.
//!
//! Python's watcher copies the job into the box on a repeat; a repeat holds
//! the tree's handles, which do not cross to the task that watches the
//! delete, so the box reads the job itself, on a repeat it registers when it
//! is mounted -- as `CopyProgress` and `SearchProgress` do.
//!
//! File Attributes' recursion shows the same box retitled *Attributes*:
//! what the box reads is a [`JobProgress`], which both jobs are, where
//! Python's watcher copies whichever job's four fields across.

use std::cell::RefCell;
use std::rc::Rc;

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::timers::Repeat;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::fileattr::AttrJob;
use crate::fileerase::EraseJob;
use crate::viewer::group_digits;
use crate::widgets::viewer::file_window::file_window::PROGRESS_TICK;

#[allow(dead_code)]
mod delete_progress_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/delete_progress/delete_progress_nml.rs"
    ));
}

pub use delete_progress_nml::DeleteProgressMarkup;

/// `N of M (P%)`, the line under the gauge; `percent` is the bar's own.
///
/// Nothing while the entries are still being counted.
pub fn count(done: i64, total: i64, percent: i64) -> String {
    if total == 0 {
        return String::new();
    }
    format!(
        "{} of {} ({percent}%)",
        group_digits(done),
        group_digits(total)
    )
}

/// What the box reads off a running job: its first line, the entry in hand,
/// and the gauge's count.
pub trait JobProgress {
    fn action(&self) -> &'static str;
    fn path(&self) -> String;
    fn done(&self) -> u64;
    fn total(&self) -> u64;
}

impl JobProgress for EraseJob {
    fn action(&self) -> &'static str {
        EraseJob::action(self)
    }

    fn path(&self) -> String {
        EraseJob::path(self)
    }

    fn done(&self) -> u64 {
        EraseJob::done(self)
    }

    fn total(&self) -> u64 {
        EraseJob::total(self)
    }
}

impl JobProgress for AttrJob {
    fn action(&self) -> &'static str {
        AttrJob::action(self)
    }

    fn path(&self) -> String {
        AttrJob::path(self)
    }

    fn done(&self) -> u64 {
        AttrJob::done(self)
    }

    fn total(&self) -> u64 {
        AttrJob::total(self)
    }
}

/// *Erase*: what is going, a gauge, and *Cancel*.
pub struct DeleteProgress {
    pub markup: DeleteProgressMarkup,
    /// The job the box shows, if one was given.
    job: Option<Rc<dyn JobProgress>>,
    /// The repeat reading it, while the box is up.
    repeat: RefCell<Option<Repeat>>,
}

impl std::ops::Deref for DeleteProgress {
    type Target = DeleteProgressMarkup;

    fn deref(&self) -> &DeleteProgressMarkup {
        &self.markup
    }
}

impl DeleteProgress {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, DeleteProgress::build)
    }

    /// The box for `job`, a delete's or a change of attributes', kept up to
    /// date with it.
    pub fn insert_for(tree: &mut Tree, frame: Frame, job: impl JobProgress + 'static) -> WidgetId {
        let id = DeleteProgress::insert(tree, frame);
        let progress = tree
            .get_mut::<DeleteProgress>(id)
            .expect("a DeleteProgress");
        DeleteProgress::show(&progress.markup, &job);
        progress.job = Some(Rc::new(job));
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> DeleteProgress {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = DeleteProgressMarkup::build(tree, id, base);
        // *Cancel* where DN's `dlStop` said *Stop*: a departure in word only.
        let text = tree.get::<Button>(markup.base.ok).expect("a Button").text;
        text.unbind();
        text.set("~C~ancel".to_string());
        // *Cancel* answers what Esc does.
        markup.base.set_accept(|| Answer::CANCEL);
        DeleteProgress {
            markup,
            job: None,
            repeat: RefCell::new(None),
        }
    }

    fn show(markup: &DeleteProgressMarkup, job: &dyn JobProgress) {
        markup.action.set(job.action().to_string());
        markup.path.set(job.path());
        markup.done.set(job.done() as i64);
        markup.total.set(job.total() as i64);
    }
}

impl Widget for DeleteProgress {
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
                self.markup.action,
                self.markup.path,
                self.markup.done,
                self.markup.total,
            );
            let repeat = tree.call_every(PROGRESS_TICK, move |_tree| {
                let (action, path, done, total) = cells;
                action.set(job.action().to_string());
                path.set(job.path());
                done.set(job.done() as i64);
                total.set(job.total() as i64);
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
        DeleteProgressMarkup::TYPE_NAMES.to_vec()
    }
}
