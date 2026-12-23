//! A bar that fills as work gets done: DOS Navigator's `StrGrd` gauge.

#[allow(clippy::module_inception)]
pub mod progress_bar;

pub use progress_bar::{CHARS, ProgressBar};
