//! The layer windows live on: their z-order, and which one is active.

#[allow(clippy::module_inception)]
pub mod desktop;

pub use desktop::{Desktop, EmptiedEvent, WINDOW_KEYS, WindowKey};
