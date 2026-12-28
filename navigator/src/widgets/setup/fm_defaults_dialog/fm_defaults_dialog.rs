//! What OK means in *Panel Defaults*: the `[panel_defaults]` section's new values.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::settings::PanelDefaultsData;
use crate::settings::{self, Changes, Section, Value, from_bits};
use crate::widgets::setup::choice_index;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::radio_buttons::RadioButtons;

#[allow(dead_code)]
mod fm_defaults_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/setup/fm_defaults_dialog/fm_defaults_dialog_nml.rs"
    ));
}

pub use fm_defaults_dialog_nml::FMDefaultsDialogMarkup;

/// DN's `TPanelDefaultsData`: Sort, Show and LeftPanel.
pub struct FMDefaultsDialog {
    pub markup: FMDefaultsDialogMarkup,
}

impl FMDefaultsDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FMDefaultsDialog::build)
    }

    /// Seeded from its section of [`settings::shared`]; OK answers the
    /// section's new values as [`Changes`].
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FMDefaultsDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = FMDefaultsDialogMarkup::build(tree, id, base);
        let section = settings::shared().panel_defaults;
        let sort_by = tree
            .find::<RadioButtons>(markup.sort_by)
            .expect("RadioButtons")
            .value;
        let display = tree
            .find::<CheckBoxes>(markup.display)
            .expect("CheckBoxes")
            .value;
        let left_panel = tree
            .find::<RadioButtons>(markup.left_panel)
            .expect("RadioButtons")
            .value;
        let current = section.sort_by.get_untracked();
        sort_by.set(choice_index(PanelDefaultsData::SORT_BY, &current));
        display.set(section.to_bits(PanelDefaultsData::DISPLAY));
        let current = section.left_panel.get_untracked();
        left_panel.set(choice_index(PanelDefaultsData::LEFT_PANEL, &current));
        markup.base.set_accept(move || {
            let word = |words: &[&str], index: i64| {
                Value::Text(words[usize::try_from(index).unwrap_or(0)].to_string())
            };
            let mut values = vec![("sort_by", word(PanelDefaultsData::SORT_BY, sort_by.get()))];
            values.extend(from_bits(PanelDefaultsData::DISPLAY, display.get()));
            values.push((
                "left_panel",
                word(PanelDefaultsData::LEFT_PANEL, left_panel.get()),
            ));
            Answer::of(vec![("panel_defaults", values)] as Changes)
        });
        FMDefaultsDialog { markup }
    }
}

crate::widgets::setup::setup_dialog!(FMDefaultsDialog, FMDefaultsDialogMarkup);
