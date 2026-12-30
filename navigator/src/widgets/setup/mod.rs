//! The setup dialogs under Options: one per section of `navigator.ini`.
//!
//! System Setup, Startup, Interface, Confirmations and Editor/Viewer from
//! Options > Configuration, and Setup and New Manager defaults from Options >
//! File Manager -- DOS Navigator's `dlgSystemSetup`, `dlgStartupSetup`,
//! `dlgInterfaceSetup`, `dlgConfirmations`, `dlgEditorDefaults`, `dlgFMSetup`
//! and `dlgFMDefaults`.  Each is seeded from its [`crate::settings`] section
//! and answers its new values as [`crate::settings::Changes`]; `Shell`
//! assigns and saves them.
//!
//! A **group**, not a component: this file re-exports none of its members.
//! It holds what the seven share -- the index of a word in a radio cluster's
//! choices.  Each one's `Widget` delegation to its `Dialog` (Python inherits
//! it) is [`crate::widgets::dialog_widget!`].

pub mod confirmations_dialog;
pub mod drive_info_dialog;
pub mod editor_defaults_dialog;
pub mod fm_defaults_dialog;
pub mod fm_setup_dialog;
pub mod interface_dialog;
pub mod startup_dialog;
pub mod system_setup_dialog;

/// Where `word` stands among `words`, for a `RadioButtons` value.  A word the
/// file was not allowed to hold is the first one, where Python's `index`
/// would raise.
pub(crate) fn choice_index(words: &[&str], word: &str) -> i64 {
    words
        .iter()
        .position(|candidate| *candidate == word)
        .map_or(0, |index| index as i64)
}
