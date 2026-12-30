//! The search box's one piece of Rust beyond Python's: it reads the job.
//!
//! Python's watcher copies the job into the box on each tick; a repeat
//! holds the tree's handles, which do not cross to the task that watches the
//! search, so the box reads the job itself, on a repeat it registers when it
//! is mounted -- as `DeleteProgress` does.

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

use crate::filefind::FindJob;
use crate::progress::PROGRESS_TICK;

#[allow(dead_code)]
mod find_progress_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/find_progress/find_progress_nml.rs"
    ));
}

pub use find_progress_nml::FindProgressMarkup;

/// `path`, its start cut to `...` if a box `modal_width` wide is too narrow
/// (DN's `Cut`); escaped, since the row draws a caption.
pub fn fit(path: &str, modal_width: i32) -> String {
    let room = (modal_width - 4).max(4) as usize;
    let chars: Vec<char> = path.chars().collect();
    let text = if chars.len() <= room {
        path.to_string()
    } else {
        format!(
            "...{}",
            chars[chars.len() - (room - 3)..].iter().collect::<String>()
        )
    };
    escape_caption(&text)
}

/// The count's row: `dlFilesFound`.
pub fn found_text(count: i64) -> String {
    if count != 0 {
        format!("{count} files found")
    } else {
        "No files found".to_string()
    }
}

/// Where Alt+F7 is looking, and what it has found so far.
pub struct FindProgress {
    pub markup: FindProgressMarkup,
    /// The search the box shows, if one was given.
    job: Option<FindJob>,
    /// The repeat reading it, while the box is up.
    repeat: RefCell<Option<Repeat>>,
}

impl std::ops::Deref for FindProgress {
    type Target = FindProgressMarkup;

    fn deref(&self) -> &FindProgressMarkup {
        &self.markup
    }
}

impl FindProgress {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FindProgress::build)
    }

    /// The box for `job`, kept up to date with it.
    pub fn insert_for(tree: &mut Tree, frame: Frame, job: FindJob) -> WidgetId {
        let id = FindProgress::insert(tree, frame);
        let progress = tree.get_mut::<FindProgress>(id).expect("a FindProgress");
        progress.markup.directory.set(job.directory());
        progress.markup.count.set(job.found_count() as i64);
        progress.job = Some(job);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FindProgress {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = FindProgressMarkup::build(tree, id, base);
        let text = tree.get::<Button>(markup.base.ok).expect("a Button").text;
        text.unbind();
        text.set("Cancel".to_string());
        // *Cancel* answers what Esc does.
        markup.base.set_accept(|| Answer::CANCEL);
        FindProgress {
            markup,
            job: None,
            repeat: RefCell::new(None),
        }
    }
}

impl Widget for FindProgress {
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
            let (directory, count) = (self.markup.directory, self.markup.count);
            let repeat = tree.call_every(PROGRESS_TICK, move |_tree| {
                directory.set(job.directory());
                count.set(job.found_count() as i64);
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
        FindProgressMarkup::TYPE_NAMES.to_vec()
    }
}
