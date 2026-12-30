//! What OK means in *Panel Options*: one panel's order, boxes and file mask.
//!
//! Python overrides `accept()` and takes the panel as a constructor argument;
//! here `build` hands the dialog a closure ([`Dialog::set_accept`]),
//! [`PanelSetupDialog::insert_for`] seeds it from the panel, and every other
//! `Widget` method is the base's.  The mask's caption is linked to the line
//! here, since markup cannot reach a child's child.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::label::Label;
use navml::widgets::dialog::radio_buttons::RadioButtons;

use crate::settings::PanelDefaultsData;
use crate::widgets::manager::panel::Panel;
use crate::widgets::manager::panel::panel::Marked;

#[allow(dead_code)]
mod panel_setup_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/panel_setup_dialog/panel_setup_dialog_nml.rs"
    ));
}

pub use panel_setup_dialog_nml::PanelSetupDialogMarkup;

/// DN's `Setup`'s record: `Sort`, `Show` and `S`, for one panel.
pub struct PanelSetupDialog {
    pub markup: PanelSetupDialogMarkup,
}

impl std::ops::Deref for PanelSetupDialog {
    type Target = PanelSetupDialogMarkup;

    fn deref(&self) -> &PanelSetupDialogMarkup {
        &self.markup
    }
}

impl PanelSetupDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, PanelSetupDialog::build)
    }

    /// The dialog opened on `panel`'s own values.
    pub fn insert_for(tree: &mut Tree, frame: Frame, panel: WidgetId) -> WidgetId {
        let id = PanelSetupDialog::insert(tree, frame);
        let dialog = tree
            .get::<PanelSetupDialog>(id)
            .expect("a PanelSetupDialog");
        let (sort_by, display, mask) = (dialog.sort_by, dialog.display, dialog.mask);
        let panel = tree.get::<Panel>(panel).expect("a Panel");
        let sort = PanelDefaultsData::SORT_BY
            .iter()
            .position(|&mode| mode == panel.sort_mode.get_untracked())
            .unwrap_or(0);
        let bits = navkit::reactive::untracked(|| {
            PanelDefaultsData::DISPLAY
                .iter()
                .enumerate()
                .filter(|&(_, name)| panel.shows(name))
                .fold(0, |bits, (index, _)| bits | 1 << index)
        });
        let file_mask = panel.file_mask.get_untracked();
        tree.find::<RadioButtons>(sort_by)
            .expect("RadioButtons")
            .value
            .set(sort as i64);
        tree.find::<CheckBoxes>(display)
            .expect("CheckBoxes")
            .value
            .set(bits);
        tree.get::<Field>(mask)
            .expect("a Field")
            .value
            .set(file_mask);
        id
    }

    /// `(sort, display, mask)` from the dialog's three values, as
    /// [`Panel::set_options`] takes them.
    pub fn answer(sort: i64, display: i64, mask: String) -> (String, Marked, String) {
        let sort = usize::try_from(sort)
            .ok()
            .and_then(|index| PanelDefaultsData::SORT_BY.get(index))
            .unwrap_or(&PanelDefaultsData::SORT_BY[0]);
        let shown = PanelDefaultsData::DISPLAY
            .iter()
            .enumerate()
            .filter(|&(index, _)| display & (1 << index) != 0)
            .map(|(_, name)| name.to_string())
            .collect();
        (sort.to_string(), shown, mask)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> PanelSetupDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = PanelSetupDialogMarkup::build(tree, id, base);
        let field = tree.get::<Field>(markup.mask).expect("a Field");
        let (mask, entry) = (field.value, field.entry);
        tree.get::<Label>(markup.mask_caption)
            .expect("a Label")
            .link
            .set(Some(entry));
        let sort = tree
            .find::<RadioButtons>(markup.sort_by)
            .expect("RadioButtons")
            .value;
        let display = tree
            .find::<CheckBoxes>(markup.display)
            .expect("CheckBoxes")
            .value;
        markup.base.set_accept(move || {
            Answer::of(PanelSetupDialog::answer(
                sort.get(),
                display.get(),
                mask.get(),
            ))
        });
        PanelSetupDialog { markup }
    }
}

impl Widget for PanelSetupDialog {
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
        PanelSetupDialogMarkup::TYPE_NAMES.to_vec()
    }
}
