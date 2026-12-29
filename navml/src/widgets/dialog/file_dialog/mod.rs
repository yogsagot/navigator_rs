//! DOS Navigator's file dialog: `TFileDialog`, as `GetFileNameDialog` built
//! it.

#[allow(clippy::module_inception)]
pub mod file_dialog;

pub use file_dialog::{
    EVERYTHING, FileDialog, FileDialogMarkup, FileDialogSetup, INVALID_DIRECTORY,
    INVALID_FILE_NAME, is_wild,
};
