//! The `ChoiceField` component: a caption, a line chosen into and its button.

/// Markup alone: the generated half is the whole module.
#[allow(clippy::module_inception)]
pub mod choice_field {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/choice_field/choice_field_nml.rs"
    ));
}

pub use choice_field::{ChoiceField, ChoiceFieldMarkup};
