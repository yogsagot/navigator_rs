//! What the File View History and File Edit History have in common.
//!
//! DOS Navigator kept the two as `TViewHistoryCol` and `TEditHistoryCol`
//! (`HISTRIES.PAS`): one record per file, newest first, the name's first
//! character a flag -- `'+'` pinned, `' '` not -- and at most
//! `MaxEditHistorySize` (20) of them, the oldest unpinned going first
//! (`FreeLastUnmarked`).  How many is Interface's *History size* here, 50 by
//! default.  This is that collection as a table: `path` is the
//! name without its flag, `pinned` the flag, and `seq` the order, larger
//! first.
//!
//! Python's `FileRecord` is a `Model` subclass the two models extend.  A
//! Rust model's base is the `Model` trait itself, which its generated half
//! implements, so this is a trait over it instead: each model's hand-written
//! half says where its three shared columns are, and gets the rest.  The
//! window rectangle every record carries is declared in both documents,
//! because a model's fields are its own document's.
//!
//! **A file is its absolute path, case and all.**  DN upper-cased the name,
//! which on a POSIX file system would make two files one.

use std::path::Path;

use navkit::database::{DatabaseError, Model, Value, shared};

use crate::file_history::Placement;

/// How many unpinned entries a history keeps: Interface's *History size*,
/// and one at the least, since a list kept to nothing would forget what was
/// just put in it.
pub fn history_limit(size: i32) -> usize {
    usize::try_from(size.max(1)).unwrap_or(1)
}

/// The name a file is recorded under: absolute, and nothing else changed.
pub fn key_of(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// A per-file history record: a path, a pin, an order, and the rest.
pub trait FileRecord: Model {
    fn path(&self) -> &str;
    fn pinned(&self) -> bool;
    fn set_pinned(&mut self, pinned: bool);
    fn seq(&self) -> i64;
    fn set_seq(&mut self, seq: i64);
    /// The window the record was left in.
    fn placement(&self) -> Placement;

    /// Every record, newest first: the order the dialog lists them in.
    fn ordered() -> Result<Vec<Self>, DatabaseError> {
        Self::query().order("-seq").all()
    }

    fn find(path: &Path) -> Result<Option<Self>, DatabaseError> {
        Self::get(&[("path", key_of(path).into())])
    }

    /// Put `path`'s record at the front with `values`, keeping its pin.
    ///
    /// `StoreViewInfo`/`StoreEditInfo`: the old record goes, the new one is
    /// inserted first carrying the old one's flag, and past the limit the
    /// last unpinned records are freed.
    fn store(path: &Path, values: &[(&str, Value)]) -> Result<(), DatabaseError> {
        let size = crate::settings::shared().interface.history_size;
        let limit = history_limit(size.get_untracked()) as i64;
        shared().transaction(|| {
            let newest = Self::query().order("-seq").first()?;
            let seq = newest.map_or(1, |record| record.seq() + 1);
            let mut all = vec![("path", Value::from(key_of(path))), ("seq", seq.into())];
            all.extend(values.iter().cloned());
            Self::upsert(&all)?;
            Self::filter("pinned", false)
                .order("-seq")
                .offset(limit)
                .delete()?;
            Ok(())
        })
    }

    /// `TTHistList.SelectItem`: Space flips the `'+'`.
    fn toggle_pin(path: &str) -> Result<(), DatabaseError> {
        if let Some(mut record) = Self::get(&[("path", path.into())])? {
            let pinned = record.pinned();
            record.set_pinned(!pinned);
            record.save()?;
        }
        Ok(())
    }

    /// *Delete record*, which a pinned record refuses.  Whether it went.
    fn forget(path: &str) -> Result<bool, DatabaseError> {
        Ok(Self::delete_where(&[("path", path.into()), ("pinned", false.into())])? > 0)
    }

    /// Shift+Up/Down: two records trade places in the list.
    fn swap(first: &str, second: &str) -> Result<(), DatabaseError> {
        let (Some(mut a), Some(mut b)) = (
            Self::get(&[("path", first.into())])?,
            Self::get(&[("path", second.into())])?,
        ) else {
            return Ok(());
        };
        shared().transaction(|| {
            let (first_seq, second_seq) = (a.seq(), b.seq());
            a.set_seq(second_seq);
            b.set_seq(first_seq);
            a.save()?;
            b.save()
        })
    }
}
