//! What OK means in *Information Panel Setup*: the `[drive_info]` section's new values.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::settings::DriveInfoData;
use crate::settings::{self, Changes, Section, from_bits};
use navml::widgets::dialog::check_boxes::CheckBoxes;

#[allow(dead_code)]
mod drive_info_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/setup/drive_info_dialog/drive_info_dialog_nml.rs"
    ));
}

pub use drive_info_dialog_nml::DriveInfoDialogMarkup;

/// What Ctrl+L's panel shows: DN's `DriveInfoData` word, one box a bit.
pub struct DriveInfoDialog {
    pub markup: DriveInfoDialogMarkup,
}

impl DriveInfoDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, DriveInfoDialog::build)
    }

    /// Seeded from its section of [`settings::shared`]; OK answers the
    /// section's new values as [`Changes`].
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> DriveInfoDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = DriveInfoDialogMarkup::build(tree, id, base);
        let section = settings::shared().drive_info;
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        options.set(section.to_bits(DriveInfoData::OPTIONS));
        markup.base.set_accept(move || {
            let values = from_bits(DriveInfoData::OPTIONS, options.get());
            Answer::of(vec![("drive_info", values)] as Changes)
        });
        DriveInfoDialog { markup }
    }
}

crate::widgets::dialog_widget!(DriveInfoDialog, DriveInfoDialogMarkup);
