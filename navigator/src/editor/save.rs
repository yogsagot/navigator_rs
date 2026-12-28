//! Writing a text back: `TFileEditor.SaveFile` and `WriteBlock`.
//!
//! **A new file replaces the old one in a single rename**, so a crash or a
//! full disk half way through leaves the old text rather than half of the new
//! one -- DN wrote in place, which cost nothing on a floppy and costs a file
//! here.  The new file is made beside the old one, given its mode, flushed and
//! renamed over it.
//!
//! Two cases cannot be renamed over, and are written in place as DN wrote
//! every file: **a file with other hard links**, which a rename would split
//! from its siblings, and **a directory Navigator may not create in**, where
//! there is nowhere to make the new file.  A symbolic link is followed, so the
//! file it points at is what changes and the link stays a link.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The file a write to `path` changes: a symlink's target, however deep.
pub fn resolve(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Whether the calling process may write in `directory`: `os.access(W_OK)`.
fn may_write(directory: &Path) -> bool {
    let Ok(name) = CString::new(directory.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `name` is a valid NUL-terminated string for the call.
    unsafe { libc::access(name.as_ptr(), libc::W_OK) == 0 }
}

/// The process's umask, which can only be read by setting it.
fn umask() -> u32 {
    // SAFETY: umask has no failure mode; the old mask is put straight back.
    unsafe {
        let mask = libc::umask(0);
        libc::umask(mask);
        mask as u32
    }
}

/// A file in `directory` named `.<name>.<random>`, made new for writing:
/// Python's `tempfile.mkstemp(prefix=f".{name}.")`.
pub(crate) fn temporary_in(directory: &Path, name: &str) -> io::Result<(File, PathBuf)> {
    let mut seed = [0u8; 8];
    for attempt in 0..100u64 {
        if let Ok(mut random) = File::open("/dev/urandom") {
            use std::io::Read;
            let _ = random.read_exact(&mut seed);
        }
        let number = u64::from_le_bytes(seed) ^ attempt;
        let path = directory.join(format!(".{name}.{number:016x}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no temporary name left",
    ))
}

/// Put `data` in `path`, as safely as the file allows.
pub fn write_file(path: &Path, data: &[u8]) -> io::Result<()> {
    let target = resolve(path);
    let info = match fs::metadata(&target) {
        Ok(info) => Some(info),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let directory = match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    if let Some(info) = &info
        && (info.nlink() > 1 || !may_write(&directory))
    {
        return write_in_place(&target, data);
    }
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (mut file, temporary) = temporary_in(&directory, &name)?;
    let written = (|| {
        file.write_all(data)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        match &info {
            Some(info) => {
                fs::set_permissions(&temporary, fs::Permissions::from_mode(info.mode() & 0o7777))?;
                // Somebody else's file in a directory of ours: ours now.
                let _ = std::os::unix::fs::chown(&temporary, Some(info.uid()), Some(info.gid()));
            }
            None => {
                fs::set_permissions(&temporary, fs::Permissions::from_mode(0o666 & !umask()))?;
            }
        }
        fs::rename(&temporary, &target)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write_in_place(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    file.write_all(data)?;
    file.set_len(data.len() as u64)?;
    file.flush()?;
    file.sync_all()
}
