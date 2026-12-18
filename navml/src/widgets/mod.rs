//! The widget library.
//!
//! Every module in here is a component, in one of the three shapes the crate
//! documentation describes.  The re-exports below are the ordinary way in --
//! `navml::widgets::Button` -- and they also mean the shape a component
//! happens to be written in never reaches the call site.

pub mod button;
pub mod dialog;
pub mod framed_button;
pub mod label;
pub mod spacer;

/// Markup alone: the generated half is the whole module.
pub mod field {
    include!(concat!(env!("OUT_DIR"), "/widgets/field_nml.rs"));
}

pub use button::Button;
pub use dialog::Dialog;
pub use field::Field;
pub use framed_button::FramedButton;
pub use label::Label;
pub use spacer::Spacer;
