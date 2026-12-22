//! Input history: the store, and a line without one.
//!
//! Python's `tests/test_history.py`, its first half.  The second half drives
//! the Make directory dialog, so it is nav's, in `navigator/src/tests.rs`.
//! Python's conftest clears the shared store around every test; here the
//! store is the thread's and every test has a thread of its own.

use navkit::testing::{awaited, key};
use navkit::{Frame, Tree};
use navml::history::{Data, Entry, HistoryStore};
use navml::widgets::InputLine;

// -- the store, as HISTLIST.PAS keeps it --------------------------------------

#[test]
fn newest_first_and_a_repeat_moves_to_the_front() {
    let mut store = HistoryStore::default();
    for text in ["a", "b", "c", "a"] {
        store.add("x", text);
    }
    assert_eq!(store.entries("x"), ["a", "c", "b"]);
}

#[test]
fn lists_are_kept_apart_by_id_and_empty_text_is_not_recorded() {
    let mut store = HistoryStore::default();
    store.add("x", "one");
    store.add("y", "two");
    store.add("x", "");
    assert_eq!(
        (store.entries("x"), store.entries("y"), store.entries("z")),
        (vec!["one".to_string()], vec!["two".to_string()], vec![])
    );
}

#[test]
fn the_oldest_unpinned_entry_goes_past_the_limit() {
    let mut store = HistoryStore::new(3);
    for text in ["a", "b", "c", "d"] {
        store.add("x", text);
    }
    assert_eq!(store.entries("x"), ["d", "c", "b"]);
}

#[test]
fn a_pinned_entry_is_never_evicted_and_keeps_its_pin_when_added_again() {
    let mut store = HistoryStore::new(2);
    store.add("x", "keep");
    store.pin("x", "keep", true);
    for text in ["a", "b", "c"] {
        store.add("x", text);
    }
    assert_eq!(store.entries("x"), ["c", "b", "keep"]);
    store.add("x", "keep");
    assert!(store.entries("x")[0] == "keep" && store.is_pinned("x", "keep"));
}

#[test]
fn remove_clear_and_a_round_trip_through_plain_data() {
    let mut store = HistoryStore::default();
    for text in ["a", "b", "c"] {
        store.add("x", text);
    }
    store.pin("x", "a", true);
    store.remove("x", "b");
    let mut copy = HistoryStore::default();
    copy.load_data(store.to_data());
    assert!(copy.entries("x") == ["c", "a"] && copy.is_pinned("x", "a"));
    copy.load_data(Data::from([(
        "y".to_string(),
        vec![Entry::from("plain"), Entry::new("flagged", true)],
    )]));
    assert!(copy.entries("y") == ["plain", "flagged"] && copy.is_pinned("y", "flagged"));
    copy.clear(None);
    assert!(copy.entries("y").is_empty());
}

// -- a line on its own ---------------------------------------------------------

#[test]
fn a_line_without_a_history_leaves_down_to_the_dialog() {
    let mut tree = Tree::new();
    let id = InputLine::insert(&mut tree, Frame::default());
    assert_eq!(tree.get::<InputLine>(id).unwrap().history, None);
    // Called as Python calls it: the line's own method, the line out of the
    // tree while it runs.
    let mut line = tree.lift_widget(id).unwrap();
    assert!(!awaited(line.on_key(id, &mut tree, &key("down"))));
}
