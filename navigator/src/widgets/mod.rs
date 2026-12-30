//! The file manager's own widgets.
//!
//! Python's `navigator/widgets` package: the screens `nav` paints, one
//! directory each, moved out of the entry point -- a component is a
//! directory here as in navml (see `navml::widgets`), and `panel/` re-exports
//! `DirEntry` beside `Panel`.  Python's reason is that a widget a
//! document names has to be importable by its own name, and `__main__` is
//! not; Rust's is the same in its own terms -- a `use` line in `shell.nml`
//! names a module path, which a build script can follow to the source.
//!
//! The screens come in **groups**, by the rule navml sets for its own
//! library (see `navml::widgets`): `shell/` (the root and what stands around
//! the windows), `manager/` (the file manager and its panels), `file_ops/`
//! (copy, move, link, mkdir and erase), `tree/`, `viewer/`, `editor/` and
//! `setup/` (the Options dialogs), each a directory of components whose `mod.rs` re-exports none of them.
//! `about_dialog/` belongs to none and stays at the top.
//!
//! Python's lazy re-exports have no counterpart: a `pub use` costs nothing at
//! run time.

pub mod about_dialog;
pub mod editor;
pub mod file_ops;
pub mod manager;
pub mod setup;
pub mod shell;
pub mod tree;
pub mod viewer;

pub use manager::manager::Manager;
#[cfg_attr(not(test), allow(unused_imports))]
pub use manager::panel::Panel;
#[cfg_attr(not(test), allow(unused_imports))]
pub use shell::shell::Shell;

/// The number of characters in `text`: the panels lay out by character, not
/// by cell width, as the original did.
pub fn char_count(text: &str) -> i32 {
    text.chars().count() as i32
}

/// A markup+Rust dialog's `Deref` to its markup half and its `Widget`
/// implementation, every method handed to the `Dialog` it embeds -- what
/// Python's subclass inherits.  For a dialog that overrides nothing of
/// `Widget`: the setup dialogs, and the file manager's Alt+F7 and Alt+L ones.
macro_rules! dialog_widget {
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
pub(crate) use dialog_widget;
