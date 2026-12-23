//! The internal viewer (F3): `FileViewer` inside `FileWindow`, the quick view
//! (Ctrl+Q), and the viewer's *Goto*, *Find* and search progress dialogs.
//!
//! A **group**, not a component: every member is its own component directory
//! in here, and this file re-exports none of them.  Reach a member through its
//! own directory:
//!
//! ```text
//! use crate::widgets::viewer::file_window::FileWindow;
//! ```

pub mod file_viewer;
pub mod file_window;
pub mod goto_dialog;
pub mod quick_viewer;
pub mod search_progress;
pub mod viewer_find_dialog;
