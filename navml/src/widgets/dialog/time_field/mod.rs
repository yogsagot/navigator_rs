//! The `TimeField` component: a caption, a time line and its clock face button.

/// Markup alone: the generated half is the whole module.
#[allow(clippy::module_inception)]
pub mod time_field {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/time_field/time_field_nml.rs"
    ));
}

pub use time_field::{TimeField, TimeFieldMarkup};
