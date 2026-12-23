//! A framed list with a cursor, a title and a footer.

#[allow(clippy::module_inception)]
pub mod list_viewer;

pub use list_viewer::{
    Item, ListItem, ListKey, ListPainter, ListViewer, ListViewerMarkup, WHEEL_ROWS, follow_rows,
};
