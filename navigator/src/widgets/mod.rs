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
