//! The hand-written half of `bookmark.nml`: nothing beyond the generated
//! model; [`crate::bookmarks`] reads and writes the rows.

mod bookmark_nml {
    include!(concat!(env!("OUT_DIR"), "/models/bookmark/bookmark_nml.rs"));
}

pub use bookmark_nml::Bookmark;
