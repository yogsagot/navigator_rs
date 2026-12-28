//! The library's models: tables in the one database, declared in markup.
//!
//! A library, the way [`crate::widgets`] is one: every directory in here is
//! a component whose root extends [`navkit::database::Model`] -- a markup
//! half declaring the table, a hand-written half adding what it does.

pub mod history_entry;
