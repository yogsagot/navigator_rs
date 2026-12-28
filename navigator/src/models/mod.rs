//! Navigator's models: tables in the one database, declared in markup.
//!
//! A library the way [`navml::models`] is one: every directory is a component
//! whose root extends [`navkit::database::Model`].  [`file_record`] is the
//! hand-written trait the per-file histories share.

pub mod bookmark;
pub mod edit_record;
pub mod file_record;
pub mod marker;
pub mod view_record;
