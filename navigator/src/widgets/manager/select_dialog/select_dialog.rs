//! What OK means in *Select* and *Unselect*: a mask, and whether to invert it.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::history;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::input_line::InputLine;
use navml::widgets::dialog::label::Label;

#[allow(dead_code)]
mod select_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/select_dialog/select_dialog_nml.rs"
    ));
}

pub use select_dialog_nml::SelectDialogMarkup;

/// Gray `+` / `-`: which files to tag, or to untag.
pub struct SelectDialog {
    pub markup: SelectDialogMarkup,
}

impl std::ops::Deref for SelectDialog {
    type Target = SelectDialogMarkup;

    fn deref(&self) -> &SelectDialogMarkup {
        &self.markup
    }
}

impl SelectDialog {
    /// What the line holds with no history yet.  DN's `x_x` was `*.*`, which
    /// on DOS meant every file; on POSIX that is `*`.
    pub const DEFAULT_MASK: &str = "*";

    /// *Select*, *Except mask* clear.  Every component offers one.
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        SelectDialog::insert_with(tree, frame, true, false)
    }

    /// *Select* or *Unselect* (`select`), `invert` ticking *Except mask*
    /// before the dialog opens -- Shift held.
    pub fn insert_with(tree: &mut Tree, frame: Frame, select: bool, invert: bool) -> WidgetId {
        let id = tree.insert_building(frame, SelectDialog::build);
        let dialog = tree.get::<SelectDialog>(id).expect("a SelectDialog");
        dialog.select.set(select);
        tree.find::<CheckBoxes>(dialog.options)
            .expect("CheckBoxes")
            .value
            .set(i64::from(invert));
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> SelectDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = SelectDialogMarkup::build(tree, id, base);
        let field = tree.get::<Field>(markup.mask).expect("a Field");
        let (value, entry) = (field.value, field.entry);
        tree.get::<Label>(markup.mask_caption)
            .expect("a Label")
            .link
            .set(Some(entry));
        // DN opened on the newest mask in `hsSelectBox`, or its default --
        // selected, as `TInputLine.SetData` left it, so typing replaces it.
        let newest = history::shared()
            .borrow()
            .entries("select")
            .into_iter()
            .next();
        value.set(newest.unwrap_or_else(|| SelectDialog::DEFAULT_MASK.to_string()));
        tree.find::<InputLine>(entry)
            .expect("an InputLine")
            .select_all();
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        // `(mask, invert)`, or a cancel for an empty line -- what Cancel says.
        markup.base.set_accept(move || {
            let mask = value.get().trim().to_string();
            if mask.is_empty() {
                return Answer::CANCEL;
            }
            Answer::of((mask, options.get() & 1 != 0))
        });
        SelectDialog { markup }
    }
}

impl Widget for SelectDialog {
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
        SelectDialogMarkup::TYPE_NAMES.to_vec()
    }
}
