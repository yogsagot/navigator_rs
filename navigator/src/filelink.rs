//! Symbolic links: Shift+F5's model, beside `filecopy`'s F5 and F6.
//!
//! A departure -- DOS Navigator had no links to make -- so there is no
//! original to follow, and the command borrows everything it can from Copy:
//! the target line is read by [`filecopy::resolve_target`], so an existing
//! directory, a name ending in `/`, a `MkName` mask and a single new name all
//! mean what they mean to F5.  A link is made in one system call, so there is
//! no worker thread, no job and no progress box; [`make_link`] fails and the
//! file manager asks.
//!
//! [`filecopy::resolve_target`]: crate::filecopy::resolve_target

use std::io;
use std::path::{Component, Path, PathBuf};

/// What the Create symlink dialog answered.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkRequest {
    pub sources: Vec<PathBuf>,
    pub target: String,
    /// Point each link at its source relative to the link's own directory,
    /// so a tree moved whole keeps working; absolute otherwise.
    pub relative: bool,
}

/// Python's `os.path.abspath`: `path` against the working directory, with
/// `.`, `..` and repeated separators folded away by their spelling alone --
/// no link is followed, as none is in Python's.
pub fn absolute(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for component in joined.components() {
        match component {
            Component::Normal(part) => parts.push(part),
            // `/..` is `/`, as POSIX says.
            Component::ParentDir => {
                parts.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    let mut out = PathBuf::from("/");
    out.extend(parts);
    out
}

/// Python's `os.path.relpath(path, start)`: the steps from `start` to
/// `path`, both made [`absolute`] first; `.` when they are the same.
pub fn relative_path(path: &Path, start: &Path) -> PathBuf {
    let (path, start) = (absolute(path), absolute(start));
    let path_parts: Vec<Component> = path.components().collect();
    let start_parts: Vec<Component> = start.components().collect();
    let common = path_parts
        .iter()
        .zip(&start_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = PathBuf::new();
    for _ in common..start_parts.len() {
        out.push("..");
    }
    out.extend(&path_parts[common..]);
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// What the link at `dest` holds: `source`, absolute or relative to
/// `dest`'s directory.
pub fn link_path(source: &Path, dest: &Path, relative: bool) -> PathBuf {
    let source = absolute(source);
    if relative {
        let directory = absolute(dest);
        let directory = directory.parent().unwrap_or(Path::new("/"));
        return relative_path(&source, directory);
    }
    source
}

/// Make `dest` a symbolic link to `source`.
///
/// An existing `dest` is refused, a dangling link included --
/// `symlink` would refuse it too, but only after the check this makes
/// explicit.
pub fn make_link(source: &Path, dest: &Path, relative: bool) -> io::Result<()> {
    if dest.symlink_metadata().is_ok() {
        return Err(io::Error::from_raw_os_error(libc::EEXIST));
    }
    std::os::unix::fs::symlink(link_path(source, dest, relative), dest)
}
