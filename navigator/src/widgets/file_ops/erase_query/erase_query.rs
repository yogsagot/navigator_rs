//! What the delete's *Confirm* box says, and what each of its buttons
//! answers.
//!
//! The answer is an [`EraseReply`] -- No, Yes or All -- or a cancel for
//! Cancel and Esc, which stops the whole delete as DN's `Abort` did.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::control::escape_caption;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::static_text::StaticText;

use crate::fileerase::{EraseQuestion, EraseReply};
use crate::widgets::file_ops::delete_dialog::delete_dialog::{NAME_WIDTH, cut};

#[allow(dead_code)]
mod erase_query_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/erase_query/erase_query_nml.rs"
    ));
}

pub use erase_query_nml::{EraseQueryEvents, EraseQueryMarkup};

/// Each button's width, and the columns between two.
pub const BUTTON: i32 = 11;
pub const GAP: i32 = 2;

/// `dlEraseDirNotEmpty` or `dlEraseRO`, after the name.  Empty for a
/// failure, which this box never asks.
pub fn describe(question: &EraseQuestion) -> String {
    let name_of = |path: &std::path::Path| {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        escape_caption(&cut(&name, NAME_WIDTH))
    };
    match question {
        EraseQuestion::ReadOnly { path } => format!(
            "File {}\nis marked as Read-Only.\nOK to delete it?",
            name_of(path)
        ),
        EraseQuestion::NotEmpty { path } => format!(
            "Directory {}\nis not empty.\nDo you wish to delete it?",
            name_of(path)
        ),
        EraseQuestion::Failure { .. } => String::new(),
    }
}

/// The column of the `index`-th button of a `kind` box `width` wide, whose
/// row is centred.
pub fn slot(kind: &str, width: i32, index: i32) -> i32 {
    let count = if kind == "not-empty" { 4 } else { 3 };
    let wide = count * BUTTON + (count - 1) * GAP;
    ((width - wide) / 2).max(0) + index * (BUTTON + GAP)
}

/// *Confirm*: No, Yes, All or Cancel for a directory; Yes, No, All for a
/// file.
pub struct EraseQuery {
    pub markup: EraseQueryMarkup,
}

impl std::ops::Deref for EraseQuery {
    type Target = EraseQueryMarkup;

    fn deref(&self) -> &EraseQueryMarkup {
        &self.markup
    }
}

impl EraseQuery {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, EraseQuery::build)
    }

    /// The query about `question`: *read-only* for a [`EraseQuestion::ReadOnly`],
    /// *not empty* otherwise.
    pub fn insert_for(tree: &mut Tree, frame: Frame, question: &EraseQuestion) -> WidgetId {
        let id = EraseQuery::insert(tree, frame);
        let query = tree.get::<EraseQuery>(id).expect("an EraseQuery");
        if matches!(question, EraseQuestion::ReadOnly { .. }) {
            query.kind.set("read-only".to_string());
        }
        let details = query.details;
        tree.get::<StaticText>(details)
            .expect("a StaticText")
            .text
            .set(describe(question));
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> EraseQuery {
        let base = Dialog::build(tree, id, geometry);
        let markup = EraseQueryMarkup::build(tree, id, base);
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        EraseQuery { markup }
    }

    /// This box's buttons, in the kind's order.
    pub fn buttons_row(&self) -> Vec<WidgetId> {
        if self.kind.get() == "not-empty" {
            vec![self.refuse, self.agree, self.every, self.abandon]
        } else {
            vec![self.agree, self.refuse, self.every]
        }
    }

    fn answer(&mut self, id: WidgetId, tree: &mut Tree, reply: EraseReply) {
        self.markup.base.close(id, tree, Answer::of(reply));
    }
}

impl EraseQueryEvents for EraseQuery {
    async fn on_refuse_click(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        self.answer(id, tree, EraseReply::No);
        true
    }

    async fn on_agree_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.answer(id, tree, EraseReply::Yes);
        true
    }

    async fn on_every_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.answer(id, tree, EraseReply::All);
        true
    }
}

impl Widget for EraseQuery {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    /// The buttons in the kind's order: Python overrides `buttons_row`,
    /// which its `Dialog` orders the focus by.
    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        let row = self.buttons_row();
        let order = self.markup.base.focus_order(order);
        let mut out: Vec<WidgetId> = order
            .iter()
            .copied()
            .filter(|id| !row.contains(id))
            .collect();
        out.extend(row.into_iter().filter(|id| order.contains(id)));
        out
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
        EraseQueryMarkup::TYPE_NAMES.to_vec()
    }
}
