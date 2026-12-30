//! Where Navigator puts its own temporary files: DN's `SwpDir`.
//!
//! The System setup's *Temporary directory* (`system.temp_dir`), or `$TMPDIR`
//! -- `std::env::temp_dir()` -- when it is empty, read each time it is asked,
//! so a change applies to the next file made.  The setting is the thread's
//! ([`crate::settings::shared`]), so [`temp_root`] is asked on the loop's
//! thread and its answer handed to whatever runs elsewhere.

use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

/// The directory temporary files go in: the setting's, else the system's.
pub fn temp_root() -> PathBuf {
    let chosen = crate::settings::shared().system.temp_dir.get_untracked();
    let chosen = chosen.trim();
    if chosen.is_empty() {
        std::env::temp_dir()
    } else {
        PathBuf::from(crate::filecopy::expand_user(chosen))
    }
}

/// `navigator-<uid>` in [`temp_root`], made if need be, readable by this
/// user alone; see [`private_dir_in`].
#[cfg_attr(not(test), allow(dead_code))]
pub fn private_dir() -> io::Result<PathBuf> {
    private_dir_in(&temp_root())
}

/// `navigator-<uid>` in `root`, made if need be, readable by this user alone.
///
/// For files kept under fixed names -- the user menu's script and lists --
/// which the shell then runs: one in a directory somebody else made, or
/// could write to, is refused rather than run.
pub fn private_dir_in(root: &Path) -> io::Result<PathBuf> {
    // SAFETY: `getuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let directory = root.join(format!("navigator-{uid}"));
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
    {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let info = std::fs::symlink_metadata(&directory)?;
    if !info.is_dir() || info.uid() != uid || info.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "not a directory of this user's alone",
        ));
    }
    Ok(directory)
}
