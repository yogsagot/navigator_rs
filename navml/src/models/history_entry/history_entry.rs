//! DOS Navigator's `HistoryAdd` rules, as statements over the history table.

use navkit::database::{DatabaseError, Model, shared};

mod history_entry_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/models/history_entry/history_entry_nml.rs"
    ));
}

pub use history_entry_nml::HistoryEntry;

impl HistoryEntry {
    /// Put `text` at the front of `list_id`, keeping at most `limit`
    /// unpinned.
    ///
    /// One transaction: a repeat moves to the front and keeps its pin, and
    /// the oldest unpinned entries past `limit` go.
    pub fn remember(list_id: &str, text: &str, limit: usize) -> Result<(), DatabaseError> {
        shared().transaction(|| {
            let newest = HistoryEntry::filter("list_id", list_id)
                .order("-seq")
                .first()?;
            let seq = newest.map_or(1, |entry| entry.seq + 1);
            HistoryEntry::upsert(&[
                ("list_id", list_id.into()),
                ("text", text.into()),
                ("seq", seq.into()),
            ])?;
            HistoryEntry::filter("list_id", list_id)
                .filter("pinned", false)
                .order("-seq")
                .offset(limit as i64)
                .delete()?;
            Ok(())
        })
    }

    /// The list, newest first.
    pub fn texts(list_id: &str) -> Result<Vec<String>, DatabaseError> {
        HistoryEntry::filter("list_id", list_id)
            .order("-seq")
            .values("text")
    }
}
