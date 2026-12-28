//! What OK means in *System Setup*: the `[system]` section's new values.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::settings::SystemData;
use crate::settings::{self, Changes, Section, Value, from_bits};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::label::Label;

#[allow(dead_code)]
mod system_setup_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/setup/system_setup_dialog/system_setup_dialog_nml.rs"
    ));
}

pub use system_setup_dialog_nml::SystemSetupDialogMarkup;

/// DN's `TSystemData`: its *Options* word and its temporary directory.
pub struct SystemSetupDialog {
    pub markup: SystemSetupDialogMarkup,
}

impl SystemSetupDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, SystemSetupDialog::build)
    }

    /// Seeded from its section of [`settings::shared`]; OK answers the
    /// section's new values as [`Changes`].
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> SystemSetupDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = SystemSetupDialogMarkup::build(tree, id, base);
        let section = settings::shared().system;
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        options.set(section.to_bits(SystemData::OPTIONS));
        let field = tree.get::<Field>(markup.temp_dir).expect("a Field");
        let (temp_dir, entry) = (field.value, field.entry);
        temp_dir.set(section.temp_dir.get_untracked());
        tree.get::<Label>(markup.temp_caption)
            .expect("a Label")
            .link
            .set(Some(entry));
        markup.base.set_accept(move || {
            let mut values = from_bits(SystemData::OPTIONS, options.get());
            values.push(("temp_dir", Value::Text(temp_dir.get().trim().to_string())));
            Answer::of(vec![("system", values)] as Changes)
        });
        SystemSetupDialog { markup }
    }
}

crate::widgets::setup::setup_dialog!(SystemSetupDialog, SystemSetupDialogMarkup);
