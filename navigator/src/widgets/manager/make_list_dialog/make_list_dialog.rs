//! What OK means in *Make List File*: where, what each line says, and the
//! boxes.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;

use crate::makelist::DEFAULT_NAME;

#[allow(dead_code)]
mod make_list_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/make_list_dialog/make_list_dialog_nml.rs"
    ));
}

pub use make_list_dialog_nml::MakeListDialogMarkup;

/// What OK answers: the file name, the action and the boxes' bits.
pub type MakeList = (String, String, i64);

/// DN's `TMakeListRec`: `FileName`, `Action` and `Options`.
///
/// Opened on the last list file made and the last command run, as DN's
/// `HistoryStr(hsMakeList, 0)` and `HistoryStr(hsExecDOSCmd, 0)` filled it,
/// and on the boxes as they were last left.  OK answers a [`MakeList`], or a
/// cancel with no file name.
pub struct MakeListDialog {
    pub markup: MakeListDialogMarkup,
}

impl MakeListDialog {
    /// The dialog with its boxes at `options`.
    pub fn insert_with(tree: &mut Tree, frame: Frame, options: i64) -> WidgetId {
        let id = tree.insert_building(frame, MakeListDialog::build);
        let dialog = tree.get::<MakeListDialog>(id).expect("a MakeListDialog");
        tree.find::<CheckBoxes>(dialog.markup.options)
            .expect("CheckBoxes")
            .value
            .set(options);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> MakeListDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = MakeListDialogMarkup::build(tree, id, base);
        let (names, commands) = {
            let history = navml::history::shared();
            let history = history.borrow();
            (history.entries("make_list"), history.entries("command"))
        };
        let name = tree.get::<Field>(markup.file_name).expect("a Field").value;
        let action = tree.get::<Field>(markup.action).expect("a Field").value;
        name.set(
            names
                .first()
                .cloned()
                .unwrap_or_else(|| DEFAULT_NAME.to_string()),
        );
        action.set(commands.first().cloned().unwrap_or_default());
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        markup.base.set_accept(move || {
            let file = name.get_untracked().trim().to_string();
            if file.is_empty() {
                return Answer::CANCEL;
            }
            let answer: MakeList = (file, action.get_untracked(), options.get_untracked());
            Answer::of(answer)
        });
        MakeListDialog { markup }
    }
}

crate::widgets::dialog_widget!(MakeListDialog, MakeListDialogMarkup);
