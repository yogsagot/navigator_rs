//! The `MaskedField` component: a caption and a line of digits in fixed places.

/// Markup alone: the generated half is the whole module.
#[allow(clippy::module_inception)]
pub mod masked_field {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/masked_field/masked_field_nml.rs"
    ));
}

pub use masked_field::{MaskedField, MaskedFieldMarkup};
