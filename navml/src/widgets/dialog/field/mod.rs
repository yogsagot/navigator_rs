//! The `Field` component.

/// Markup alone: the generated half is the whole module.
#[allow(clippy::module_inception)]
pub mod field {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/field/field_nml.rs"
    ));
}

pub use field::{Field, FieldMarkup};
