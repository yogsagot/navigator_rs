//! A model built from markup and given a hand-written half, end to end.
//!
//! The last test of Python's `test_nml_model.py`, which builds a model into a
//! throwaway package and imports it.  Here the build script generates
//! `tests/markup/note.nml` with the other fixtures, and this file is its
//! hand-written half; navml-build's `test_nml_model.rs` has the rest.

use std::time::{Duration, UNIX_EPOCH};

use navkit::database::{DatabaseError, Model};

mod note {
    include!(concat!(env!("OUT_DIR"), "/tests/note_nml.rs"));
}

use note::Note;

impl Note {
    fn titled(title: &str) -> Result<Note, DatabaseError> {
        Note::upsert(&[("title", title.into())])
    }
}

#[test]
fn a_built_model_with_a_hand_written_half_works_end_to_end() {
    let first = Note::titled("a").unwrap();
    assert_eq!(first.id, Note::titled("a").unwrap().id);
    assert_eq!(Note::count(&[]).unwrap(), 1);
    assert_eq!((first.rank, first.at), (1.5, None));
    let at = UNIX_EPOCH + Duration::from_secs(60);
    let mut second = Note {
        title: "b".to_string(),
        at: Some(at),
        ..Note::default()
    }
    .create()
    .unwrap();
    second.rank = 2.0;
    second.save().unwrap();
    assert_eq!(
        Note::get(&[("title", "b".into())]).unwrap(),
        Some(second.clone())
    );
    assert_eq!(<Note as Model>::TABLE, "note");
    assert_eq!(Note::INDEXES.len(), 1);
}
