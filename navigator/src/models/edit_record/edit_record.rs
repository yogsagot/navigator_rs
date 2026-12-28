//! The hand-written half of `edit_record.nml`: what a EditRecord shares
//! with the other per-file history, through [`FileRecord`].

use crate::file_history::Placement;
use crate::models::file_record::FileRecord;

mod edit_record_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/models/edit_record/edit_record_nml.rs"
    ));
}

pub use edit_record_nml::EditRecord;

impl FileRecord for EditRecord {
    fn path(&self) -> &str {
        &self.path
    }

    fn pinned(&self) -> bool {
        self.pinned
    }

    fn set_pinned(&mut self, pinned: bool) {
        self.pinned = pinned;
    }

    fn seq(&self) -> i64 {
        self.seq
    }

    fn set_seq(&mut self, seq: i64) {
        self.seq = seq;
    }

    fn placement(&self) -> Placement {
        Placement {
            zoomed: self.zoomed,
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            desk_width: self.desk_width,
            desk_height: self.desk_height,
        }
    }
}
