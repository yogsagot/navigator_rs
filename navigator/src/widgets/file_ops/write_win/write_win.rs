//! What the reading and writing box's one button means.
//!
//! The box ticks itself, as *Search Progress* does: it reads the job on a
//! repeat it registers when it is mounted, where Python's watcher copies the
//! job into it every tick.

use std::any::Any;
use std::cell::RefCell;

use navkit::commands::Command;
use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::timers::Repeat;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::commands::{Cancel, Default};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::job::FileJob;
use crate::progress::PROGRESS_TICK;

#[allow(dead_code)]
mod write_win_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/write_win/write_win_nml.rs"
    ));
}

pub use write_win_nml::WriteWinMarkup;

/// *Reading file* or *Writing file*: a spinner, a gauge, and *Cancel*.
pub struct WriteWin {
    pub markup: WriteWinMarkup,
    /// The read or write the box shows, if one was given.
    job: Option<FileJob>,
    /// The repeat reading it, while the box is up.
    repeat: RefCell<Option<Repeat>>,
}

impl std::ops::Deref for WriteWin {
    type Target = WriteWinMarkup;

    fn deref(&self) -> &WriteWinMarkup {
        &self.markup
    }
}

impl WriteWin {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, WriteWin::build)
    }

    /// The box saying `notice` about `job`, as it stands now and kept up to
    /// date: Python's `progress_box`.
    pub fn insert_for(tree: &mut Tree, frame: Frame, notice: &str, job: FileJob) -> WidgetId {
        let id = WriteWin::insert(tree, frame);
        let window = tree.get_mut::<WriteWin>(id).expect("a WriteWin");
        window.notice.set(notice.to_string());
        WriteWin::refresh(&window.markup, &job);
        window.job = Some(job);
        id
    }

    /// Copy `job` into the box: Python's `refresh_box`.
    fn refresh(markup: &WriteWinMarkup, job: &FileJob) {
        markup.total.set(job.total());
        markup.position.set(job.position());
        markup.cancellable.set(job.is_cancellable());
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> WriteWin {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = WriteWinMarkup::build(tree, id, base);
        let ok = markup.base.ok;
        let text = tree.get::<Button>(ok).expect("a Button").text;
        text.unbind();
        text.set("~C~ancel".to_string());
        let cancellable = markup.cancellable;
        tree.geometry(ok).visible.bind(move || cancellable.get());
        // *Cancel* answers what Esc does: nothing, which stops the work.
        markup.base.set_accept(|| Answer::CANCEL);
        WriteWin {
            markup,
            job: None,
            repeat: RefCell::new(None),
        }
    }
}

impl Widget for WriteWin {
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

    /// Work that cannot stop half way lets Esc and Enter do nothing: Python's
    /// `on_cancel` and `on_default` claiming them unanswered.
    fn enables(&self, _id: WidgetId, _tree: &Tree, command: &dyn Command) -> bool {
        let any = command as &dyn Any;
        if any.is::<Cancel>() || any.is::<Default>() {
            return self.cancellable.get_untracked();
        }
        true
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        if let Some(job) = self.job.clone() {
            let (total, position, cancellable) = (self.total, self.position, self.cancellable);
            let repeat = tree.call_every(PROGRESS_TICK, move |_tree| {
                total.set(job.total());
                position.set(job.position());
                cancellable.set(job.is_cancellable());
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
        WriteWinMarkup::TYPE_NAMES.to_vec()
    }
}
