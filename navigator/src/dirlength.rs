//! How many bytes a directory holds: DN's `CountDirLen` (DISKINFO.PAS).
//!
//! The sizes of every file beneath it, however deep, which is what Alt+G puts
//! in a directory's size column (`cmCountLen`).  It touches nothing but the
//! file system, so it runs on a thread, and a job stopped meanwhile -- Esc in
//! its box, as DN's loop looked for Esc every few ticks -- ends it with None.
//!
//! Three departures, each because DOS had no such thing to count:
//!
//! - **Dot-files count.**  DN passed over every name starting with `.`, which
//!   on DOS was only `.` and `..`; `read_dir` gives neither, and a `.git` is
//!   as much of the directory's size as anything else in it.
//! - **A symbolic link counts as itself**, never as what it points at: a link
//!   to a directory is not walked into, so a link pointing back up cannot
//!   loop, and a file outside is not counted for being linked to.
//! - **A directory that cannot be read counts as nothing** and the rest goes
//!   on, where DN's `FindFirst` failing there ended that branch the same way.

use std::fs;
use std::path::{Path, PathBuf};

use crate::job::FileJob;

/// The bytes in the files under `path`; None if `job` was stopped.
///
/// `job`, if given, has its `position` kept at the bytes counted so far, for
/// its box.
pub fn count_dir_length(path: &Path, job: Option<&FileJob>) -> Option<u64> {
    let mut total: u64 = 0;
    let mut pending: Vec<PathBuf> = vec![path.to_path_buf()];
    while let Some(directory) = pending.pop() {
        if job.is_some_and(|job| job.is_stopped()) {
            return None;
        }
        let Ok(scan) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in scan.flatten() {
            // `file_type` and `metadata` of a directory entry follow no link.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if let Ok(info) = entry.metadata() {
                total += info.len();
            }
        }
        if let Some(job) = job {
            job.set_position(total as i64);
        }
    }
    Some(total)
}

/// What a test puts in the count's way, on its own thread -- read on the
/// loop's when the count starts, so the worker gets it.
pub mod hooks {
    use std::cell::RefCell;
    use std::path::Path;
    use std::sync::Arc;

    /// Run on the worker before each directory Alt+G counts.
    pub type BeforeCount = Arc<dyn Fn(&Path) + Send + Sync>;

    thread_local! {
        pub static BEFORE_COUNT: RefCell<Option<BeforeCount>> = const { RefCell::new(None) };
    }

    /// The hook a count started now runs.
    pub fn before_count() -> Option<BeforeCount> {
        BEFORE_COUNT.with(|hook| hook.borrow().clone())
    }
}
