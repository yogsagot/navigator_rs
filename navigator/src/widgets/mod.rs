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
//! Python's lazy re-exports have no counterpart: a `pub use` costs nothing at
//! run time.

pub mod about_dialog;
pub mod change_dir_dialog;
pub mod clock;
pub mod command_line;
pub mod completion_list;
pub mod console;
pub mod copy_dialog;
pub mod copy_progress;
pub mod delete_dialog;
pub mod delete_progress;
pub mod directory_tree;
pub mod edit_window;
pub mod erase_query;
pub mod file_editor;
pub mod file_viewer;
pub mod file_window;
pub mod goto_dialog;
pub mod keybar;
pub mod link_dialog;
pub mod main_menu;
pub mod manager;
pub mod mkdir_dialog;
pub mod overwrite_query;
pub mod panel;
pub mod quick_viewer;
pub mod search_progress;
pub mod select_dialog;
pub mod shell;
pub mod tree_window;
pub mod viewer_find_dialog;

pub use manager::Manager;
#[cfg_attr(not(test), allow(unused_imports))]
pub use panel::Panel;
#[cfg_attr(not(test), allow(unused_imports))]
pub use shell::Shell;

/// The number of characters in `text`: the panels lay out by character, not
/// by cell width, as the original did.
pub fn char_count(text: &str) -> i32 {
    text.chars().count() as i32
}
