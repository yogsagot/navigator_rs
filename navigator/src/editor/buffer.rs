//! Edits, and taking them back: `TFileEditor`'s text and `UndoInfo`.
//!
//! Every change goes through [`EditBuffer::insert`] or
//! [`EditBuffer::delete`], and each records what it did in the open *group*.
//! Undo takes back a whole group and puts the cursor where the group began.
//! **Typing merges**: a run of characters inserted one after another, or
//! deleted by one Backspace or Del after another, is one group, as DN's
//! `udInsChar`/`udDelChar` records merged -- so one undo takes back a word
//! typed, not a letter.
//!
//! **Modified is a save point, not a counter.**  DN counted edits
//! (`UndoTimes`) and cleared `Modified` when undo brought the count back to
//! zero; here [`EditBuffer::mark_saved`] remembers which group was on top,
//! and the text is modified whenever another one is.  An undo past the save
//! point followed by a new edit makes the saved state unreachable, and says
//! so.
//!
//! There is no redo, as there was none in DN.

use crate::editor::document::{Code, Document, EditKind, Pos, Text, split_text};

/// Told of every primitive change; see [`EditBuffer::listeners`].
pub type Listener = Box<dyn Fn(EditKind, Pos, Pos)>;

/// Which kind of edit runs together into one group: Python's `merge`
/// string, `"type"`, `"back"` or `"del"`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Merge {
    Type,
    Back,
    Delete,
}

/// One primitive edit: text inserted at a place, or taken out from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Insert(Pos, Text),
    Delete(Pos, Text),
}

/// Changes undone together, and where the cursor was before them: a line
/// and a column.
#[derive(Clone, Debug)]
pub struct Group {
    /// Told apart by this, where Python compares groups by identity.
    serial: u64,
    pub before: (usize, usize),
    pub merge: Option<Merge>,
    pub changes: Vec<Change>,
}

/// Which state of the text was saved last -- or, from
/// [`EditBuffer::save_point`], which one a save that started is writing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SavePoint {
    /// With no group on the stack: the text as loaded, or emptied by undo.
    Empty,
    /// With this group on top.
    Group(u64),
    /// No longer reachable by undoing: Python's `_LOST`.
    Lost,
}

/// A document, the edits made to it, and whether it has changed since saved.
pub struct EditBuffer {
    pub document: Document,
    pub undo_stack: Vec<Group>,
    /// The open group, which is always the top of the stack.
    open: Option<u64>,
    saved: SavePoint,
    next_serial: u64,
    /// Called after every primitive change, undo's included, with its kind
    /// and where it began and ended -- a delete's end being where the text
    /// it took out had ended.  What holds places in the text (a block)
    /// follows the edits through it.
    pub listeners: Vec<Listener>,
}

impl std::fmt::Debug for EditBuffer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EditBuffer")
            .field("document", &self.document)
            .field("undo_stack", &self.undo_stack)
            .field("listeners", &self.listeners.len())
            .finish_non_exhaustive()
    }
}

impl Default for EditBuffer {
    fn default() -> EditBuffer {
        EditBuffer::new(Document::default())
    }
}

impl EditBuffer {
    pub fn new(document: Document) -> EditBuffer {
        EditBuffer {
            document,
            undo_stack: Vec::new(),
            open: None,
            saved: SavePoint::Empty,
            next_serial: 0,
            listeners: Vec::new(),
        }
    }

    fn top_serial(&self) -> Option<u64> {
        self.undo_stack.last().map(|group| group.serial)
    }

    fn push_group(&mut self, before: (usize, usize), merge: Option<Merge>) {
        let serial = self.next_serial;
        self.next_serial += 1;
        self.undo_stack.push(Group {
            serial,
            before,
            merge,
            changes: Vec::new(),
        });
        self.open = Some(serial);
    }

    // -- grouping ------------------------------------------------------------

    /// Start a group, or go on with the open one if `merge` says so.
    ///
    /// `merge` names a kind of edit that runs together, and the open group
    /// continues only while the same kind follows it and the save point is
    /// not the open group.
    pub fn begin(&mut self, cursor: (usize, usize), merge: Option<Merge>) {
        if let (Some(merge), Some(top)) = (merge, self.undo_stack.last())
            && self.open == Some(top.serial)
            && top.merge == Some(merge)
            && self.saved != SavePoint::Group(top.serial)
        {
            return;
        }
        self.push_group(cursor, merge);
    }

    /// Close the open group; the next edit starts another.
    pub fn end(&mut self) {
        let Some(open) = self.open else {
            return;
        };
        let Some(top) = self.undo_stack.last() else {
            self.open = None;
            return;
        };
        debug_assert_eq!(top.serial, open);
        if top.changes.is_empty() {
            self.undo_stack.pop();
            self.open = None;
        } else if top.merge.is_none() {
            self.open = None;
        }
    }

    /// No later edit may merge into what is open: a cursor move does this.
    pub fn seal(&mut self) {
        self.end();
        self.open = None;
    }

    // -- the two edits -------------------------------------------------------

    pub fn insert(&mut self, at: Pos, text: &[Code]) -> Pos {
        if text.is_empty() {
            return at;
        }
        let end = self.document.insert(at, text);
        self.record(Change::Insert(at, text.to_vec()));
        self.tell(EditKind::Insert, at, end);
        end
    }

    pub fn delete(&mut self, start: Pos, end: Pos) -> Text {
        if start == end {
            return Vec::new();
        }
        let (start, end) = if end < start {
            (end, start)
        } else {
            (start, end)
        };
        let text = self.document.delete(start, end);
        self.record(Change::Delete(start, text.clone()));
        self.tell(EditKind::Delete, start, end);
        text
    }

    fn tell(&self, kind: EditKind, start: Pos, end: Pos) {
        for listener in &self.listeners {
            listener(kind, start, end);
        }
    }

    fn record(&mut self, change: Change) {
        if self.open.is_none() {
            let line = match &change {
                Change::Insert(at, _) | Change::Delete(at, _) => at.line,
            };
            self.push_group((line, 0), None);
        }
        if let Some(top) = self.undo_stack.last_mut() {
            top.changes.push(change);
        }
    }

    // -- taking it back ------------------------------------------------------

    pub fn can_undo(&self) -> bool {
        self.undo_stack
            .iter()
            .any(|group| !group.changes.is_empty())
    }

    /// Take back the last group; return the cursor it began at, or None.
    pub fn undo(&mut self) -> Option<(usize, usize)> {
        self.seal();
        while self
            .undo_stack
            .last()
            .is_some_and(|group| group.changes.is_empty())
        {
            self.undo_stack.pop();
        }
        let group = self.undo_stack.pop()?;
        for change in group.changes.iter().rev() {
            match change {
                Change::Insert(at, text) => {
                    let end = end_of(*at, text);
                    self.document.delete(*at, end);
                    self.tell(EditKind::Delete, *at, end);
                }
                Change::Delete(at, text) => {
                    let end = self.document.insert(*at, text);
                    self.tell(EditKind::Insert, *at, end);
                }
            }
        }
        if self.saved == SavePoint::Group(group.serial) {
            self.saved = SavePoint::Lost;
        }
        Some(group.before)
    }

    // -- saving --------------------------------------------------------------

    pub fn modified(&self) -> bool {
        let top = match self.top_serial() {
            Some(serial) => SavePoint::Group(serial),
            None => SavePoint::Empty,
        };
        top != self.saved
    }

    /// The text as it is now, which the save is writing.
    pub fn mark_saved(&mut self) {
        let point = self.save_point();
        self.saved = point;
    }

    /// What [`EditBuffer::mark_saved_at`] is to be told once a save started
    /// now lands: the text as it is now.  A save runs on a thread, and what
    /// is typed meanwhile was not written.
    pub fn save_point(&mut self) -> SavePoint {
        self.seal();
        match self.top_serial() {
            Some(serial) => SavePoint::Group(serial),
            None => SavePoint::Empty,
        }
    }

    /// The text as it was at `point` is what is on disk.  A point undone while
    /// its save ran is no state the text can come back to by editing forward,
    /// so nothing then counts as saved.
    pub fn mark_saved_at(&mut self, point: SavePoint) {
        self.saved = match point {
            SavePoint::Group(serial)
                if !self.undo_stack.iter().any(|group| group.serial == serial) =>
            {
                SavePoint::Lost
            }
            point => point,
        };
    }
}

/// Where `text` inserted at `start` ends.
fn end_of(start: Pos, text: &[Code]) -> Pos {
    let (lines, _) = split_text(text);
    let last = lines.len() - 1;
    if last == 0 {
        return Pos::new(start.line, start.index + lines[0].len());
    }
    Pos::new(start.line + last, lines[last].len())
}
