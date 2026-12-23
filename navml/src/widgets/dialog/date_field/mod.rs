//! The `DateField` component: a caption, a date line and its calendar button.

/// Markup alone: the generated half is the whole module.
#[allow(clippy::module_inception)]
pub mod date_field {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/date_field/date_field_nml.rs"
    ));
}

pub use date_field::{DateField, DateFieldMarkup};
