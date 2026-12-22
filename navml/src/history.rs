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
//! be handed another.  It saves to and loads from plain data, so whoever owns
//! a configuration file decides where it lives.
//!
//! **The shared store is the thread's**, where Python's `HISTORY` is the
//! process's: a store is handed out as an `Rc`, like every reactive handle,
//! and the application runs on one thread.  So each test, on a thread of its
//! own, starts with an empty one, which is what Python's conftest clears it
//! for.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// How many unpinned entries a list keeps: `HistList.MaxHistorySize`.
pub const MAX_ENTRIES: usize = 20;

/// One remembered string, and whether it is pinned against eviction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub text: String,
    pub pinned: bool,
}

impl Entry {
    pub fn new(text: &str, pinned: bool) -> Entry {
        Entry {
            text: text.to_string(),
            pinned,
        }
    }
}

/// A bare string is an unpinned entry, so a list written by hand need not
/// spell the flag out -- Python's `load_data` taking a `str`.
impl From<&str> for Entry {
    fn from(text: &str) -> Entry {
        Entry::new(text, false)
    }
}

/// Every list, as plain data: what [`HistoryStore::to_data`] writes.
pub type Data = BTreeMap<String, Vec<Entry>>;

/// Every history list, by id.
#[derive(Debug, Clone)]
pub struct HistoryStore {
    /// How many unpinned entries each list keeps.
    pub limit: usize,
    lists: BTreeMap<String, Vec<Entry>>,
}

impl Default for HistoryStore {
    fn default() -> HistoryStore {
        HistoryStore::new(MAX_ENTRIES)
    }
}

impl HistoryStore {
    /// An empty store keeping `limit` unpinned entries a list.
    pub fn new(limit: usize) -> HistoryStore {
        HistoryStore {
            limit,
            lists: BTreeMap::new(),
        }
    }

    /// The list for `history_id`, newest first.
    pub fn entries(&self, history_id: &str) -> Vec<String> {
        self.lists.get(history_id).map_or_else(Vec::new, |entries| {
            entries.iter().map(|entry| entry.text.clone()).collect()
        })
    }

    /// Remember `text` at the front of its list, as `HistoryAdd` does.
    pub fn add(&mut self, history_id: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        let entries = self.lists.entry(history_id.to_string()).or_default();
        let pinned = entries
            .iter()
            .any(|entry| entry.text == text && entry.pinned);
        entries.retain(|entry| entry.text != text);
        entries.insert(0, Entry::new(text, pinned));
        let mut unpinned = 0;
        entries.retain(|entry| {
            if entry.pinned {
                return true;
            }
            unpinned += 1;
            unpinned <= self.limit
        });
    }

    /// Pin `text` against eviction, or release it.  Unknown text is ignored.
    pub fn pin(&mut self, history_id: &str, text: &str, pinned: bool) {
        for entry in self.lists.get_mut(history_id).into_iter().flatten() {
            if entry.text == text {
                entry.pinned = pinned;
            }
        }
    }

    pub fn is_pinned(&self, history_id: &str, text: &str) -> bool {
        self.lists
            .get(history_id)
            .is_some_and(|entries| entries.iter().any(|e| e.pinned && e.text == text))
    }

    /// Forget `text`: `DeleteHistoryStr`.
    pub fn remove(&mut self, history_id: &str, text: &str) {
        if let Some(entries) = self.lists.get_mut(history_id) {
            entries.retain(|entry| entry.text != text);
        }
    }

    /// Forget one list, or every list: `ClearHistory`.
    pub fn clear(&mut self, history_id: Option<&str>) {
        match history_id {
            None => self.lists.clear(),
            Some(history_id) => {
                self.lists.remove(history_id);
            }
        }
    }

    // -- keeping it ---------------------------------------------------------

    /// Every list as plain data, for whoever writes the configuration.
    pub fn to_data(&self) -> Data {
        self.lists
            .iter()
            .filter(|(_, entries)| !entries.is_empty())
            .map(|(id, entries)| (id.clone(), entries.clone()))
            .collect()
    }

    /// Replace every list with `data`, as [`HistoryStore::to_data`] wrote it.
    pub fn load_data(&mut self, data: Data) {
        self.lists = data;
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
