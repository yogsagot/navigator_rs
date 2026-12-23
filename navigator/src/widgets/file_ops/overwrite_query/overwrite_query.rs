//! What the *Confirm* query says, and what each of its buttons answers.
//!
//! The answer is an [`OverwriteAnswer`], or a cancel for Cancel, which stops
//! the whole copy as DN's `cmCancel` did.  *Rename* asks for the new name in
//! a second box before it answers -- DN's `InputBox`, `Rename file` / `~N~ew
//! name` -- and a rename abandoned there puts this query back rather than
//! skipping the file.  Cancel needs no handler: `Dialog`'s `on_custom_event`
//! dismisses for any button nobody claimed.

use navkit::application::Waker;
use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::{Geometry, find_mut};
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::control::escape_caption;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::input_line::InputLine;
use navml::widgets::dialog::static_text::StaticText;

use crate::filecopy::{Action, Overwrite, OverwriteAnswer};
use crate::viewer::group_digits;
use crate::widgets::file_ops::mkdir_dialog::MkdirDialog;
use crate::widgets::manager::panel::panel::local_time;

#[allow(dead_code)]
mod overwrite_query_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/overwrite_query/overwrite_query_nml.rs"
    ));
}

pub use overwrite_query_nml::{OverwriteQueryEvents, OverwriteQueryMarkup};

/// `MakeDate` as the query showed it: `DD-MM-YY (hh:mm)`, in the user's
/// timezone.
pub fn stamp(mtime: f64) -> String {
    let Some(local) = local_time(mtime.floor() as i64) else {
        return String::new();
    };
    format!(
        "{:02}-{:02}-{:02} ({:02}:{:02})",
        local.tm_mday,
        local.tm_mon + 1,
        local.tm_year.rem_euclid(100),
        local.tm_hour,
        local.tm_min
    )
}

/// `File NAME` and `dlFCOver`: the sizes right-aligned to one width.
pub fn describe(question: &Overwrite, width: usize) -> String {
    let name = question
        .dest
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let chars: Vec<char> = name.chars().collect();
    let name = if chars.len() > width {
        format!("{}...", chars[..width - 3].iter().collect::<String>())
    } else {
        name
    };
    let sizes = [
        group_digits(question.source_size as i64),
        group_digits(question.dest_size as i64),
    ];
    let wide = sizes.iter().map(String::len).max().unwrap_or(0);
    [
        format!("File {}", escape_caption(&name)),
        "already exists in destination directory".to_string(),
        String::new(),
        format!(
            "  Source:  {}  {:>wide$} bytes",
            stamp(question.source_mtime),
            sizes[0]
        ),
        format!(
            "Existing:  {}  {:>wide$} bytes",
            stamp(question.dest_mtime),
            sizes[1]
        ),
    ]
    .join("\n")
}

/// *Confirm*: overwrite, append, rename, skip, or stop.
pub struct OverwriteQuery {
    pub markup: OverwriteQueryMarkup,
    /// The name of the file in the way, which *Rename* opens on.
    name: String,
}

impl std::ops::Deref for OverwriteQuery {
    type Target = OverwriteQueryMarkup;

    fn deref(&self) -> &OverwriteQueryMarkup {
        &self.markup
    }
}

impl OverwriteQuery {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, OverwriteQuery::build)
    }

    /// The query about `question`.
    pub fn insert_for(tree: &mut Tree, frame: Frame, question: &Overwrite) -> WidgetId {
        let id = OverwriteQuery::insert(tree, frame);
        let query = tree
            .get_mut::<OverwriteQuery>(id)
            .expect("an OverwriteQuery");
        query.name = question
            .dest
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let details = query.details;
        tree.get::<StaticText>(details)
            .expect("a StaticText")
            .text
            .set(describe(question, 40));
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> OverwriteQuery {
        let base = Dialog::build(tree, id, geometry);
        let markup = OverwriteQueryMarkup::build(tree, id, base);
        // Dialog's bottom row and message are not in this layout.
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        OverwriteQuery {
            markup,
            name: String::new(),
        }
    }

    /// This dialog's own buttons, in their row.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn buttons_row(&self) -> [WidgetId; 5] {
        [
            self.overwrite,
            self.append,
            self.rename,
            self.skip,
            self.abandon,
        ]
    }

    /// Close with `action`, *for all* as the check box says.
    fn answer(&mut self, id: WidgetId, tree: &mut Tree, action: Action, name: String) {
        let all = tree
            .find::<CheckBoxes>(self.for_all)
            .is_some_and(|boxes| boxes.value.get() & 1 != 0);
        let answer = OverwriteAnswer { action, all, name };
        self.markup.base.close(id, tree, Answer::of(answer));
    }
}

/// DN's `InputBox('Rename file', '~N~ew name')`, opened on the old name;
/// a name given answers the query `query` with a rename to it.
async fn ask_name(waker: Waker, query: WidgetId, old: String) {
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        let id = MkdirDialog::insert(tree, Frame::default());
        tree.find::<Dialog>(id)
            .expect("a Dialog")
            .modal()
            .title
            .set("Rename file".to_string());
        let entry = tree.get::<MkdirDialog>(id).expect("a MkdirDialog").entry;
        let field = tree.get::<Field>(entry).expect("a Field");
        field.value.set(old);
        field.label_text.set("~N~ew name".to_string());
        field.label_width.set(10);
        field.history_id.set(String::new());
        let line = field.entry;
        tree.find::<InputLine>(line)
            .expect("an InputLine")
            .select_all();
        id
    })
    .await
    else {
        return;
    };
    let Some(name) = answer
        .get::<String>()
        .filter(|name| !name.is_empty())
        .cloned()
    else {
        return;
    };
    waker.call(move |context| {
        let tree = &mut context.tree;
        let Some(mut taken) = tree.lift_widget(query) else {
            return;
        };
        if let Some(found) = find_mut::<OverwriteQuery>(&mut *taken) {
            found.answer(query, tree, Action::Rename, name);
        }
        tree.restore_widget(query, taken);
    });
}

impl OverwriteQueryEvents for OverwriteQuery {
    async fn on_overwrite_click(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        self.answer(id, tree, Action::Overwrite, String::new());
        true
    }

    async fn on_append_click(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        self.answer(id, tree, Action::Append, String::new());
        true
    }

    async fn on_skip_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.answer(id, tree, Action::Skip, String::new());
        true
    }

    /// Started, not awaited: the name box needs the loop this handler holds.
    async fn on_rename_click(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        if let Some(waker) = tree.waker() {
            let _ = tree.spawn(ask_name(waker, id, self.name.clone()));
        }
        true
    }
}

impl Widget for OverwriteQuery {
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
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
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
        OverwriteQueryMarkup::TYPE_NAMES.to_vec()
    }
}
