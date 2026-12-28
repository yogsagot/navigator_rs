//! What an input line remembers: Turbo Vision's `HistList`, as DOS Navigator
//! changed it.
//!
//! A store of string lists, one per *history id* -- `"mkdir"`, `"find"` --
//! which a [`History`](crate::widgets::dialog::history::History) button names
//! and every input line sharing that id shares.  The rules are
//! `HISTLIST.PAS`'s:
//!
//! * **Newest first**: an entry is inserted at the front.
//! * **No duplicates**: adding a string already there moves it to the front.
//! * **Twenty to a list** (`MaxHistorySize`), the oldest going first -- except
//!   **pinned** entries, which are never evicted.  That is DOS Navigator's
//!   addition: every string carried a trailing flag byte, `' '` or `'+'`, and
//!   a string added again keeps the flag it had.
//! * **An empty string is never recorded.**
//!
//! A module rather than a component, because a store paints nothing; it sits
//! beside [`crate::commands`] as the library's other support.  There is one
//! shared store, [`shared`], as there was one `HistoryBlock`, and a widget may
//! be handed another.
//!
//! **The lists are kept in the database** -- the `history` table of
//! [`HistoryEntry`], in [`navkit::database::shared`] -- and each change is
//! written as it is made.  That departs from DOS Navigator, which wrote
//! `DN.HIS` once, on exit (`SaveHistories`, `DNUTIL.PAS`), so a crash lost the
//! session's history; here nothing is lost and two Navigators share one set of
//! lists.  Until a database file is opened it is `:memory:`, which is what a
//! test gets.  A store is no more than its limit, so every store shares the
//! lists, as Python's do.
//!
//! **The shared store is the thread's**, where Python's `HISTORY` is the
//! process's: a store is handed out as an `Rc`, like every reactive handle,
//! and the application runs on one thread; the database is the thread's for
//! the same reason.  So each test, on a thread of its own, starts with empty
//! lists, which is what Python's conftest opens a fresh `:memory:` for.
//!
//! Python's store lets an `sqlite3.Error` propagate out of the handler that
//! touched it; a Rust method that cannot answer panics with it, which the
//! loop turns into the same stop.

use std::cell::RefCell;
use std::rc::Rc;

use navkit::database::{DatabaseError, Model};

use crate::models::history_entry::HistoryEntry;

/// How many unpinned entries a list keeps: `HistList.MaxHistorySize`.
pub const MAX_ENTRIES: usize = 20;

/// Every history list, by id.
#[derive(Debug, Clone)]
pub struct HistoryStore {
    /// How many unpinned entries each list keeps.
    pub limit: usize,
}

impl Default for HistoryStore {
    fn default() -> HistoryStore {
        HistoryStore::new(MAX_ENTRIES)
    }
}

/// The answer, or the panic Python's exception stands for.
fn answered<T>(result: Result<T, DatabaseError>) -> T {
    result.unwrap_or_else(|error| panic!("the history table: {error}"))
}

impl HistoryStore {
    /// A store keeping `limit` unpinned entries a list.
    pub fn new(limit: usize) -> HistoryStore {
        HistoryStore { limit }
    }

    /// The list for `history_id`, newest first.
    pub fn entries(&self, history_id: &str) -> Vec<String> {
        answered(HistoryEntry::texts(history_id))
    }

    /// Remember `text` at the front of its list, as `HistoryAdd` does.
    pub fn add(&self, history_id: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        answered(HistoryEntry::remember(history_id, text, self.limit));
    }

    /// Pin `text` against eviction, or release it.  Unknown text is ignored.
    pub fn pin(&self, history_id: &str, text: &str, pinned: bool) {
        answered(
            HistoryEntry::filter("list_id", history_id)
                .filter("text", text)
                .update(&[("pinned", pinned.into())]),
        );
    }

    pub fn is_pinned(&self, history_id: &str, text: &str) -> bool {
        answered(
            HistoryEntry::filter("list_id", history_id)
                .filter("text", text)
                .filter("pinned", true)
                .exists(),
        )
    }

    /// Forget `text`: `DeleteHistoryStr`.
    pub fn remove(&self, history_id: &str, text: &str) {
        answered(HistoryEntry::delete_where(&[
            ("list_id", history_id.into()),
            ("text", text.into()),
        ]));
    }

    /// Forget one list, or every list: `ClearHistory`.
    pub fn clear(&self, history_id: Option<&str>) {
        answered(match history_id {
            None => HistoryEntry::query().delete(),
            Some(history_id) => HistoryEntry::delete_where(&[("list_id", history_id.into())]),
        });
    }
}

/// A store, shared by every button handed it.
pub type SharedStore = Rc<RefCell<HistoryStore>>;

thread_local! {
    static HISTORY: SharedStore = Rc::new(RefCell::new(HistoryStore::default()));
}

/// The store every history button uses unless handed another: Python's
/// `HISTORY`.
pub fn shared() -> SharedStore {
    HISTORY.with(Rc::clone)
}
