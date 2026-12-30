//! What OK means in *Advanced search*: its lines as typed, and the kinds as
//! bits ([`Limits`]).
//!
//! Python overrides `accept()` and the two buttons' handlers; here OK's and
//! *Clear all*'s are the generated events' methods, reading the cells `build`
//! kept, and the dialog's own row is hidden.

use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;

#[allow(dead_code)]
mod advanced_search_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/advanced_search_dialog/advanced_search_dialog_nml.rs"
    ));
}

pub use advanced_search_dialog_nml::{AdvancedSearchDialogEvents, AdvancedSearchDialogMarkup};

/// *Advanced search*'s four lines as typed, and its kinds as the cluster's
/// bits: Python's dict of `after`, `before`, `greater`, `less` and `kinds`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    pub after: String,
    pub before: String,
    pub greater: String,
    pub less: String,
    pub kinds: i64,
}

/// DN's `AdvanceSearchData`: dates, sizes and kinds a match keeps within.
pub struct AdvancedSearchDialog {
    pub markup: AdvancedSearchDialogMarkup,
    /// The four lines' values, in [`Limits`]' order.
    line_values: [Reactive<String>; 4],
    kind_bits: Reactive<i64>,
}

impl AdvancedSearchDialog {
    /// The dialog opened on `limits`.
    pub fn insert_with(tree: &mut Tree, frame: Frame, limits: Limits) -> WidgetId {
        let id = tree.insert_building(frame, AdvancedSearchDialog::build);
        let dialog = tree
            .get::<AdvancedSearchDialog>(id)
            .expect("an AdvancedSearchDialog");
        let [after, before, greater, less] = dialog.line_values;
        after.set(limits.after);
        before.set(limits.before);
        greater.set(limits.greater);
        less.set(limits.less);
        dialog.kind_bits.set(limits.kinds);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> AdvancedSearchDialog {
        let base = Dialog::build(tree, id, geometry);
        let markup = AdvancedSearchDialogMarkup::build(tree, id, base);
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let value = |field: WidgetId| tree.get::<Field>(field).expect("a Field").value;
        let lines = [
            value(markup.after),
            value(markup.before),
            value(markup.greater),
            value(markup.less),
        ];
        let kinds = tree
            .find::<CheckBoxes>(markup.kinds)
            .expect("CheckBoxes")
            .value;
        AdvancedSearchDialog {
            markup,
            line_values: lines,
            kind_bits: kinds,
        }
    }

    /// What OK answers: the lines stripped, and the kinds.
    pub fn accept(&self) -> Limits {
        let [after, before, greater, less] = self
            .line_values
            .map(|line| line.get_untracked().trim().to_string());
        Limits {
            after,
            before,
            greater,
            less,
            kinds: self.kind_bits.get_untracked(),
        }
    }
}

impl AdvancedSearchDialogEvents for AdvancedSearchDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        Dialog::record_history(id, tree);
        let limits = self.accept();
        self.markup.base.close(id, tree, Answer::of(limits));
        true
    }

    /// *Clear all*: every line emptied, every kind unticked.
    async fn on_clear_click(
        &mut self,
        _id: WidgetId,
        _tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        for line in self.line_values {
            line.set(String::new());
        }
        self.kind_bits.set(0);
        true
    }
}

crate::widgets::dialog_widget!(AdvancedSearchDialog, AdvancedSearchDialogMarkup);
