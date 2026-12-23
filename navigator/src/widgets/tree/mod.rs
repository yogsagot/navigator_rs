//! The directory tree: `DirectoryTree`, which a panel can become (Ctrl+T), the
//! *Choose Directory* dialog (Alt+T) and the *Directory Tree* window.
//!
//! A **group**, not a component: every member is its own component directory
//! in here, and this file re-exports none of them.  Reach a member through its
//! own directory:
//!
//! ```text
//! use crate::widgets::tree::directory_tree::DirectoryTree;
//! ```

pub mod change_dir_dialog;
pub mod directory_tree;
pub mod tree_window;
