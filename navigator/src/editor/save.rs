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
//!
//! **Written on a thread, and stoppable** (the edit window's `write`): the
//! text comes as chunks, a job sees each one go and may stop the write between
//! two -- the new file is then removed and the old one was never touched.  A
//! write in place cannot be stopped half way without leaving half a file, so
//! it says so ([`FileJob::set_cancellable`]) and runs to its end.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::job::{FileError, FileJob};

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
    match write_chunks(path, std::iter::once(data.to_vec()), None) {
        Ok(()) => Ok(()),
        Err(FileError::Io(error)) => Err(error),
        // Nothing stops a write without a job.
        Err(_) => Err(io::Error::other("not written")),
    }
}

/// Put the `chunks` in `path`, as [`write_file`] does.  A `job` that is
/// stopped between chunks ends it as [`FileError::Stopped`], with the old file
/// as it was -- unless the write is in place, which finishes.
pub fn write_chunks(
    path: &Path,
    chunks: impl IntoIterator<Item = Vec<u8>>,
    job: Option<&FileJob>,
) -> Result<(), FileError> {
    // A test's hold before the first byte, on this thread: after the
    // in-place decision, as Python's held generator is first read there.
    let mut before = hooks::BEFORE_FIRST_CHUNK.with(|slot| slot.borrow_mut().take());
    let mut chunks = chunks.into_iter();
    let chunks = std::iter::from_fn(move || {
        if let (Some(before), Some(job)) = (before.take(), job) {
            before(job);
        }
        chunks.next()
    });
    let target = resolve(path);
    let info = match fs::metadata(&target) {
        Ok(info) => Some(info),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let directory = match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    if let Some(info) = &info
        && (info.nlink() > 1 || !may_write(&directory))
    {
        if let Some(job) = job {
            job.set_cancellable(false);
        }
        return Ok(write_in_place(&target, chunks)?);
    }
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (mut file, temporary) = temporary_in(&directory, &name)?;
    let written = (|| {
        for chunk in chunks {
            if job.is_some_and(|job| job.is_stopped()) {
                return Err(FileError::Stopped);
            }
            file.write_all(&chunk)?;
        }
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
        Ok(fs::rename(&temporary, &target)?)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write_in_place(path: &Path, chunks: impl IntoIterator<Item = Vec<u8>>) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut length = 0;
    for chunk in chunks {
        file.write_all(&chunk)?;
        length += chunk.len() as u64;
    }
    file.set_len(length)?;
    file.flush()?;
    file.sync_all()
}

/// What a test puts in a write's way, on the thread that writes.
pub mod hooks {
    use std::cell::RefCell;

    use crate::widgets::editor::loading::hooks::BeforeWrite;

    thread_local! {
        /// Run once, before [`super::write_chunks`] writes its first chunk,
        /// and taken by it: set on the worker by
        /// `loading::write_in_background`.
        pub static BEFORE_FIRST_CHUNK: RefCell<Option<BeforeWrite>> = const { RefCell::new(None) };
    }
}
