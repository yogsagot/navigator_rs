//! The `MainMenu` component: DOS Navigator's menu bar.

/// Markup alone: the generated half is the whole module.
///
/// `dead_code` is allowed because the generated half declares every
/// submenu's id for whoever reaches the menu by it, which in a binary may be
/// nobody.
#[allow(clippy::module_inception, dead_code)]
pub mod main_menu {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/shell/main_menu/main_menu_nml.rs"
    ));
}

/// `MainMenuMarkup` is published as every component's is, for whoever reaches
/// the menu's ids by type; nothing in the binary does yet.
#[allow(unused_imports)]
pub use main_menu::{MainMenu, MainMenuMarkup};
