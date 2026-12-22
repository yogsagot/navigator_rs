//! An invisible widget that raises a `TimerEvent` every interval.

#[allow(clippy::module_inception)]
pub mod timer;

pub use timer::{Timer, TimerEvent};
