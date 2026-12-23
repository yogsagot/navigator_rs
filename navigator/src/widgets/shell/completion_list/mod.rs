//! The list Tab drops over the command line when a word could become several.

#[allow(clippy::module_inception)]
pub mod completion_list;

pub use completion_list::{CompletionChosen, CompletionList, CompletionTyped};
