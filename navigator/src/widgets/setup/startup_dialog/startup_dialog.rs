//! What OK means in *Startup*: the `[startup]` section's new values.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::settings::StartupData;
use crate::settings::{self, Changes, Section, from_bits};
use navml::widgets::dialog::check_boxes::CheckBoxes;

#[allow(dead_code)]
mod startup_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/setup/startup_dialog/startup_dialog_nml.rs"
    ));
}

pub use startup_dialog_nml::StartupDialogMarkup;

/// DN's `TStartupData`: its Load, Unload and Slice words, a cluster each.
pub struct StartupDialog {
    pub markup: StartupDialogMarkup,
}

impl StartupDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, StartupDialog::build)
    }

    /// Seeded from its section of [`settings::shared`]; OK answers the
    /// section's new values as [`Changes`].
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> StartupDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = StartupDialogMarkup::build(tree, id, base);
        let section = settings::shared().startup;
        let value = |tree: &Tree, id| tree.find::<CheckBoxes>(id).expect("CheckBoxes").value;
        let startup = value(tree, markup.startup);
        let shutdown = value(tree, markup.shutdown);
        let timeslicing = value(tree, markup.timeslicing);
        startup.set(section.to_bits(StartupData::STARTUP));
        shutdown.set(section.to_bits(StartupData::SHUTDOWN));
        timeslicing.set(section.to_bits(StartupData::TIMESLICING));
        markup.base.set_accept(move || {
            let mut values = from_bits(StartupData::STARTUP, startup.get());
            values.extend(from_bits(StartupData::SHUTDOWN, shutdown.get()));
            values.extend(from_bits(StartupData::TIMESLICING, timeslicing.get()));
            Answer::of(vec![("startup", values)] as Changes)
        });
        StartupDialog { markup }
    }
}

crate::widgets::setup::setup_dialog!(StartupDialog, StartupDialogMarkup);
