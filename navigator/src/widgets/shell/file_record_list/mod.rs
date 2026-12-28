//! The files a history remembers, one per row.

#[allow(clippy::module_inception)]
pub mod file_record_list;

pub use file_record_list::{FileRecordList, HistoryKind, RecordRow};
