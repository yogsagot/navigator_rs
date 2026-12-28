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
//! choices, and [`setup_dialog!`], each one's `Widget` delegation to its
//! `Dialog` (Python inherits it).

pub mod confirmations_dialog;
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

/// A setup dialog's `Deref` to its markup half and its `Widget`
/// implementation, every method handed to the `Dialog` it embeds.
macro_rules! setup_dialog {
    ($dialog:ident, $markup:ident) => {
        impl ::std::ops::Deref for $dialog {
            type Target = $markup;

            fn deref(&self) -> &$markup {
                &self.markup
            }
        }

        impl ::navkit::Widget for $dialog {
            fn layout(
                &mut self,
                _id: ::navkit::WidgetId,
                _tree: &mut ::navkit::Tree,
                width: i32,
                height: i32,
            ) {
                ::navml::component::Component::layout(&self.markup, width, height);
            }

            fn base(&self) -> Option<&dyn ::navkit::Widget> {
                Some(&self.markup.base)
            }

            fn base_mut(&mut self) -> Option<&mut dyn ::navkit::Widget> {
                Some(&mut self.markup.base)
            }

            fn focus_order(&self, order: Vec<::navkit::WidgetId>) -> Vec<::navkit::WidgetId> {
                self.markup.base.focus_order(order)
            }

            fn mounted(&mut self, id: ::navkit::WidgetId, tree: &mut ::navkit::Tree) {
                self.markup.base.mounted(id, tree);
            }

            fn unmounting(&mut self, id: ::navkit::WidgetId, tree: &mut ::navkit::Tree) {
                self.markup.base.unmounting(id, tree);
            }

            fn on_key<'a>(
                &'a mut self,
                id: ::navkit::WidgetId,
                tree: &'a mut ::navkit::Tree,
                event: &'a ::navkit::events::KeyEvent,
            ) -> ::navkit::Handled<'a> {
                self.markup.base.on_key(id, tree, event)
            }

            fn on_mouse_click<'a>(
                &'a mut self,
                id: ::navkit::WidgetId,
                tree: &'a mut ::navkit::Tree,
                event: &'a ::navkit::events::MouseClickEvent,
            ) -> ::navkit::Handled<'a> {
                self.markup.base.on_mouse_click(id, tree, event)
            }

            fn on_double_click<'a>(
                &'a mut self,
                id: ::navkit::WidgetId,
                tree: &'a mut ::navkit::Tree,
                event: &'a ::navkit::DoubleClickEvent,
            ) -> ::navkit::Handled<'a> {
                self.markup.base.on_double_click(id, tree, event)
            }

            fn on_custom_event<'a>(
                &'a mut self,
                id: ::navkit::WidgetId,
                tree: &'a mut ::navkit::Tree,
                event: &'a dyn ::navkit::events::CustomEvent,
            ) -> ::navkit::Handled<'a> {
                self.markup.base.on_custom_event(id, tree, event)
            }

            fn render(&self, frame: &::navkit::Frame, surface: &mut dyn ::navkit::screen::Surface) {
                self.markup.base.render(frame, surface);
            }

            fn type_names(&self) -> Vec<&'static str> {
                $markup::TYPE_NAMES.to_vec()
            }
        }
    };
}
pub(crate) use setup_dialog;
