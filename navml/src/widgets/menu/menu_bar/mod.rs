//! The `MenuBar` component, and `MenuSession`, the open menu it overlays.

#[allow(clippy::module_inception)]
pub mod menu_bar;
pub mod menu_session;

pub use menu_bar::{BarState, MenuBar};
pub use menu_session::{MenuSession, SHADOW, Session};
