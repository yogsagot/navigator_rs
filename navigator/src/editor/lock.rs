//! Keeping other programs off a file being edited: `TFileEditor.LockFile`.
//!
//! With *Lock edited files* (`ebfLck`) DN kept the edited file open,
//! read-only in DOS's compatibility mode (`Locker`, opened with `$3D00`),
//! from the moment it was read until the editor let it go, and under `SHARE`
//! no other program could then open it to write.  A program of its own could:
//! sharing modes were between programs, so two of DN's editors on one file
//! both saved.
//!
//! POSIX has no locks a writer is held to, so this is the advisory one,
//! `flock`: an exclusive lock held on an open descriptor.  It keeps off what
//! asks for a lock -- another Navigator, `flock(1)`, a program that checks --
//! and nothing else; `vi` writes regardless.  What it is in this program is
//! shared: one descriptor per file, counted ([`HELD`]), so a second window on
//! a file this Navigator holds shares the lock rather than being refused it,
//! as DN's own editors were not refused.  The table is the process's, as
//! Python's module dict is, not the thread's: a save asks it from the
//! writing thread.
//!
//! [`refuse_if_locked`] is the other half, `CantWrite` on a file another
//! program holds: every write the editor makes asks it first, whatever this
//! editor's own *Lock edited files* says, as `SHARE` refused DN's write to a
//! file another program had open whether DN locked its own files or not.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// What [`take`] gives and [`release`] is given: the file's device and inode.
pub type LockKey = (u64, u64);

/// The locks this program holds: key -> (the descriptor, its holders).
static HELD: Mutex<Option<HashMap<LockKey, (File, usize)>>> = Mutex::new(None);

fn held() -> MutexGuard<'static, Option<HashMap<LockKey, (File, usize)>>> {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Opened read-only and non-blocking, so a FIFO is not waited on; a symbolic
/// link is followed, so what is locked is the file it names, as a save
/// writes that.
fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

fn key_of(file: &File) -> io::Result<LockKey> {
    let info = file.metadata()?;
    Ok((info.dev(), info.ino()))
}

/// `flock(file, operation | LOCK_NB)`: whether it was granted.
fn flock(file: &File, operation: libc::c_int) -> io::Result<()> {
    // SAFETY: the descriptor is open for as long as `file` lives.
    if unsafe { libc::flock(file.as_raw_fd(), operation | libc::LOCK_NB) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Lock `path`'s file; the key [`release`] is given, or `None`.
///
/// `None` when the file cannot be opened (not there yet, not readable) or
/// another program holds it, which DN's `Locker` failing to open let pass in
/// silence too.
pub fn take(path: &Path) -> Option<LockKey> {
    let file = open(path).ok()?;
    let key = key_of(&file).ok()?;
    let mut held = held();
    let table = held.get_or_insert_with(HashMap::new);
    if let Some((_, holders)) = table.get_mut(&key) {
        *holders += 1;
        return Some(key);
    }
    flock(&file, libc::LOCK_EX).ok()?;
    table.insert(key, (file, 1));
    Some(key)
}

/// Let go of what [`take`] gave `key` for; the last holder unlocks.
pub fn release(key: Option<LockKey>) {
    let Some(key) = key else {
        return;
    };
    let mut held = held();
    let Some(table) = held.as_mut() else {
        return;
    };
    let Some((_, holders)) = table.get_mut(&key) else {
        return;
    };
    *holders -= 1;
    if *holders == 0 {
        // Closing the descriptor drops its lock.
        table.remove(&key);
    }
}

/// Whether another program holds `path`'s file locked.
pub fn locked_elsewhere(path: &Path) -> bool {
    let Ok(file) = open(path) else {
        return false;
    };
    let Ok(key) = key_of(&file) else {
        return false;
    };
    if held()
        .as_ref()
        .is_some_and(|table| table.contains_key(&key))
    {
        return false;
    }
    // Shared: refused only while somebody holds it exclusively.
    matches!(flock(&file, libc::LOCK_SH), Err(error) if error.kind() == io::ErrorKind::WouldBlock)
}

/// An error if another program holds `path` locked: `CantWrite`.
pub fn refuse_if_locked(path: &Path) -> io::Result<()> {
    if locked_elsewhere(path) {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "locked by another program",
        ));
    }
    Ok(())
}
