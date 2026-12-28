//! What OK means in *Confirmations*: the `[confirmations]` section's new values.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::settings::ConfirmsData;
use crate::settings::{self, Changes, Section, from_bits};
use navml::widgets::dialog::check_boxes::CheckBoxes;

#[allow(dead_code)]
mod confirmations_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/setup/confirmations_dialog/confirmations_dialog_nml.rs"
    ));
}

pub use confirmations_dialog_nml::ConfirmationsDialogMarkup;

/// Which operations ask first: DN's `Confirms` word, one box a bit.
pub struct ConfirmationsDialog {
    pub markup: ConfirmationsDialogMarkup,
}

impl ConfirmationsDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, ConfirmationsDialog::build)
    }

    /// Seeded from its section of [`settings::shared`]; OK answers the
    /// section's new values as [`Changes`].
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> ConfirmationsDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = ConfirmationsDialogMarkup::build(tree, id, base);
        let section = settings::shared().confirmations;
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        options.set(section.to_bits(ConfirmsData::OPTIONS));
        markup.base.set_accept(move || {
            let values = from_bits(ConfirmsData::OPTIONS, options.get());
            Answer::of(vec![("confirmations", values)] as Changes)
        });
        ConfirmationsDialog { markup }
    }
}

crate::widgets::setup::setup_dialog!(ConfirmationsDialog, ConfirmationsDialogMarkup);
