//! What *Replace this occurence?* answers: [`ReplaceChoice`], or a cancel.
//!
//! DN placed the box above or below the line found so as not to hide it; a
//! navml dialog is centred.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::dialog::{Answer, Dialog};

#[allow(dead_code)]
mod replace_query_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/editor/replace_query/replace_query_nml.rs"
    ));
}

pub use replace_query_nml::{ReplaceQueryEvents, ReplaceQueryMarkup};

/// What the question answered: this one, this and every one after it
/// unasked, or not this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceChoice {
    Yes,
    All,
    No,
}

/// `MessageBoxRect(dlQueryReplace, mfYesButton + mfAllButton + mfNoButton +
/// mfCancelButton)`.
pub struct ReplaceQuery {
    pub markup: ReplaceQueryMarkup,
}

impl std::ops::Deref for ReplaceQuery {
    type Target = ReplaceQueryMarkup;

    fn deref(&self) -> &ReplaceQueryMarkup {
        &self.markup
    }
}

impl ReplaceQuery {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, ReplaceQuery::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> ReplaceQuery {
        let base = Dialog::build(tree, id, geometry);
        let markup = ReplaceQueryMarkup::build(tree, id, base);
        tree.geometry(markup.base.row).visible.set(false);
        ReplaceQuery { markup }
    }
}

impl ReplaceQueryEvents for ReplaceQuery {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.markup
            .base
            .close(id, tree, Answer::of(ReplaceChoice::Yes));
        true
    }

    async fn on_every_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.markup
            .base
            .close(id, tree, Answer::of(ReplaceChoice::All));
        true
    }

    async fn on_skip_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.markup
            .base
            .close(id, tree, Answer::of(ReplaceChoice::No));
        true
    }
}

impl Widget for ReplaceQuery {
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
        ReplaceQueryMarkup::TYPE_NAMES.to_vec()
    }
}
