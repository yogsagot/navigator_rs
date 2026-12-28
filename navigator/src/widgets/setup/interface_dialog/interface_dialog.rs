//! What OK means in *Interface Setup*: the `[interface]` section's new values.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::settings::InterfaceData;
use crate::settings::{self, Changes, Section, Value, from_bits};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::masked_field::MaskedField;

#[allow(dead_code)]
mod interface_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/setup/interface_dialog/interface_dialog_nml.rs"
    ));
}

pub use interface_dialog_nml::InterfaceDialogMarkup;

/// The screen's furniture: DN's `TInterfaceData.Options`, one box a bit.
pub struct InterfaceDialog {
    pub markup: InterfaceDialogMarkup,
}

impl InterfaceDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, InterfaceDialog::build)
    }

    /// Seeded from its section of [`settings::shared`]; OK answers the
    /// section's new values as [`Changes`].
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> InterfaceDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = InterfaceDialogMarkup::build(tree, id, base);
        let section = settings::shared().interface;
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        options.set(section.to_bits(InterfaceData::OPTIONS));
        let size = tree
            .get::<MaskedField>(markup.history_size)
            .expect("a MaskedField")
            .value;
        let current = section.history_size.get_untracked();
        size.set(format!("{current:03}"));
        markup.base.set_accept(move || {
            let mut values = from_bits(InterfaceData::OPTIONS, options.get());
            // A blank place counts as nought; a list kept to nothing keeps one.
            let typed = size.get().replace(' ', "0");
            let number = typed.parse::<i32>().map_or(current, |number| number.max(1));
            values.push(("history_size", Value::Int(number)));
            Answer::of(vec![("interface", values)] as Changes)
        });
        InterfaceDialog { markup }
    }
}

crate::widgets::setup::setup_dialog!(InterfaceDialog, InterfaceDialogMarkup);
