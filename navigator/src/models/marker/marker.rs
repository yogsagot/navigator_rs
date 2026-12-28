//! The hand-written half of `marker.nml`: nothing beyond the generated model.

mod marker_nml {
    include!(concat!(env!("OUT_DIR"), "/models/marker/marker_nml.rs"));
}

pub use marker_nml::Marker;
