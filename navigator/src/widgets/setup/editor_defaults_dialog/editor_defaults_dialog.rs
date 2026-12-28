//! What OK means in *Editor/Viewer Defaults*: two sections' new values.

use navkit::widget::Geometry;
use navkit::{Frame, Tree, WidgetId};
use navml::widgets::dialog::dialog::{Answer, Dialog};

use crate::settings::{self, Changes, Section, Value, from_bits};
use crate::settings::{EditorDefaultsData, ViewerDefaultsData};
use crate::widgets::setup::choice_index;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::masked_field::MaskedField;
use navml::widgets::dialog::radio_buttons::RadioButtons;

#[allow(dead_code)]
mod editor_defaults_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/setup/editor_defaults_dialog/editor_defaults_dialog_nml.rs"
    ));
}

pub use editor_defaults_dialog_nml::EditorDefaultsDialogMarkup;

/// DN's `TEditorDefaultsData`: the editor's word and numbers, and the
/// viewer's word.
///
/// One dialog over two sections, as DN's was over one record: OK answers
/// `[editor]` and `[viewer]`.
pub struct EditorDefaultsDialog {
    pub markup: EditorDefaultsDialogMarkup,
}

impl EditorDefaultsDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, EditorDefaultsDialog::build)
    }

    /// Seeded from its section of [`settings::shared`]; OK answers the
    /// section's new values as [`Changes`].
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> EditorDefaultsDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = EditorDefaultsDialogMarkup::build(tree, id, base);
        let settings = settings::shared();
        let (editor_section, viewer_section) = (settings.editor, settings.viewer);
        let editor = tree
            .find::<CheckBoxes>(markup.editor)
            .expect("CheckBoxes")
            .value;
        let viewer = tree
            .find::<CheckBoxes>(markup.viewer)
            .expect("CheckBoxes")
            .value;
        editor.set(editor_section.to_bits(EditorDefaultsData::OPTIONS));
        viewer.set(viewer_section.to_bits(ViewerDefaultsData::OPTIONS));
        let ids = [
            markup.left_margin,
            markup.right_margin,
            markup.paragraph,
            markup.tab_size,
        ];
        let numbers: Vec<_> = EditorDefaultsData::NUMBERS
            .iter()
            .zip(ids)
            .map(|(&name, id)| {
                let value = tree.get::<MaskedField>(id).expect("a MaskedField").value;
                let current = editor_section.get(name).expect("a number");
                if let Value::Int(number) = current {
                    value.set(format!("{number:03}"));
                }
                (name, value, current)
            })
            .collect();
        let divisor = tree
            .find::<RadioButtons>(markup.line_divisor)
            .expect("RadioButtons")
            .value;
        let current = editor_section.line_divisor.get_untracked();
        divisor.set(choice_index(EditorDefaultsData::LINE_DIVISORS, &current));
        markup.base.set_accept(move || {
            let mut editor_values = from_bits(EditorDefaultsData::OPTIONS, editor.get());
            for (name, value, current) in &numbers {
                // A blank place counts as nought.
                let typed = value.get().replace(' ', "0");
                let number = typed.parse().map_or(current.clone(), Value::Int);
                // A tab of nought columns would never stop.
                let number = match (*name, number) {
                    ("tab_size", Value::Int(size)) => Value::Int(size.max(1)),
                    (_, number) => number,
                };
                editor_values.push((name, number));
            }
            let chosen = usize::try_from(divisor.get()).unwrap_or(0);
            editor_values.push((
                "line_divisor",
                Value::Text(EditorDefaultsData::LINE_DIVISORS[chosen].to_string()),
            ));
            let viewer_values = from_bits(ViewerDefaultsData::OPTIONS, viewer.get());
            Answer::of(vec![("editor", editor_values), ("viewer", viewer_values)] as Changes)
        });
        EditorDefaultsDialog { markup }
    }
}

crate::widgets::setup::setup_dialog!(EditorDefaultsDialog, EditorDefaultsDialogMarkup);
