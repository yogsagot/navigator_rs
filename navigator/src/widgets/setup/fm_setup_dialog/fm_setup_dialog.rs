//! What OK means in *File Manager Setup*: the `[file_manager]` section's new values.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::settings::FMSetupData;
use crate::settings::{self, Changes, Section, Value, from_bits};
use crate::widgets::setup::choice_index;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::label::Label;
use navml::widgets::dialog::radio_buttons::RadioButtons;

#[allow(dead_code)]
mod fm_setup_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/setup/fm_setup_dialog/fm_setup_dialog_nml.rs"
    ));
}

pub use fm_setup_dialog_nml::FMSetupDialogMarkup;

/// DN's `TFMSetup`: Options, Show, Quick, TagChar and DIZ.
pub struct FMSetupDialog {
    pub markup: FMSetupDialogMarkup,
}

impl FMSetupDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FMSetupDialog::build)
    }

    /// Seeded from its section of [`settings::shared`]; OK answers the
    /// section's new values as [`Changes`].
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FMSetupDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = FMSetupDialogMarkup::build(tree, id, base);
        let section = settings::shared().file_manager;
        let behavior = tree
            .find::<CheckBoxes>(markup.behavior)
            .expect("CheckBoxes")
            .value;
        let display = tree
            .find::<CheckBoxes>(markup.display)
            .expect("CheckBoxes")
            .value;
        let quick = tree
            .find::<RadioButtons>(markup.quick_search)
            .expect("RadioButtons")
            .value;
        let tag_sign = tree.get::<Field>(markup.tag_sign).expect("a Field").value;
        let field = tree
            .get::<Field>(markup.description_files)
            .expect("a Field");
        let (descriptions, entry) = (field.value, field.entry);
        tree.get::<Label>(markup.description_caption)
            .expect("a Label")
            .link
            .set(Some(entry));
        behavior.set(section.to_bits(FMSetupData::BEHAVIOR));
        display.set(section.to_bits(FMSetupData::DISPLAY));
        let current = section.quick_search.get_untracked();
        quick.set(choice_index(FMSetupData::QUICK_SEARCH, &current));
        let old_sign = section.tag_sign.get_untracked();
        tag_sign.set(old_sign.clone());
        descriptions.set(section.description_files.get_untracked());
        markup.base.set_accept(move || {
            let mut values = from_bits(FMSetupData::BEHAVIOR, behavior.get());
            values.extend(from_bits(FMSetupData::DISPLAY, display.get()));
            let chosen = usize::try_from(quick.get()).unwrap_or(0);
            values.push((
                "quick_search",
                Value::Text(FMSetupData::QUICK_SEARCH[chosen].to_string()),
            ));
            // DN's line held one character; an empty one keeps the old sign.
            let sign: String = tag_sign.get().trim().chars().take(1).collect();
            let sign = if sign.is_empty() {
                old_sign.clone()
            } else {
                sign
            };
            values.push(("tag_sign", Value::Text(sign)));
            values.push((
                "description_files",
                Value::Text(descriptions.get().trim().to_string()),
            ));
            Answer::of(vec![("file_manager", values)] as Changes)
        });
        FMSetupDialog { markup }
    }
}

crate::widgets::setup::setup_dialog!(FMSetupDialog, FMSetupDialogMarkup);
