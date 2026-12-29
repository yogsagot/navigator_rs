//! A file dialog's lists: DOS Navigator's `TFileList` and `TDirectoryList`.
//!
//! Python's `navml/widgets/dialog/file_list/file_list.py`.  `DNSTDDLG.PAS`
//! kept the two apart, each a `TSortedListBox` of `TSearchRec`: the files
//! matching the wildcard in one, and the directories in the other, `..`
//! first.  Here they are one widget told which half it is, and [`scan`]
//! reads a directory for both.  navml lists a directory itself because it
//! may not import the file manager that also does.
//!
//! **Typing searches**, as `TSortedListBox.HandleEvent` did: each character
//! lengthens a prefix, the first entry it begins (in either case) takes the
//! cursor, a character nothing begins is ignored, and Backspace shortens it.
//! Moving the cursor any other way starts afresh.  The terminal cursor
//! stands after what has been typed, which was the whole of DN's display of
//! it.
//!
//! Departures: no drives (`[-C-]`) in the directory list, there being none,
//! and a directory's name ends in `/`.  A directory whose name starts with a
//! dot is listed only with hidden files shown -- on DOS the only such names
//! were `.` and `..`, which DN left out by that test.
//!
//! Rust only, as `WindowList` is: an embedder of `ListViewer`, which it
//! `Deref`s to, so markup may set the list's own properties on it.

use std::cell::Cell;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use navkit::events::{CustomEvent, EventType, KeyEvent, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};

use crate::datetime;
use crate::fnmatch::fnmatch_case;
use crate::widgets::dialog::list_viewer::{
    Item, ListKey, ListPainter, ListViewer, ListViewerMarkup,
};
use crate::widgets::dialog::tree_view::{ChosenEvent, TreeNode};

/// `TSearchRec`: what the lists hold and the info pane shows.
#[derive(Debug, Clone, PartialEq)]
pub struct FileItem {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Seconds since the epoch, or 0 when unknown.
    pub mtime: f64,
}

impl FileItem {
    pub fn new(name: &str, is_dir: bool, size: u64, mtime: f64) -> FileItem {
        FileItem {
            name: name.to_string(),
            is_dir,
            size,
            mtime,
        }
    }
}

impl fmt::Display for FileItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name)
    }
}

/// `..` first, then by name in either case, then exactly.
fn sort_key(item: &FileItem) -> (bool, String, String) {
    (
        item.name != "..",
        item.name.to_lowercase(),
        item.name.clone(),
    )
}

fn mtime_of(metadata: &std::fs::Metadata) -> f64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |since| since.as_secs_f64())
}

/// `directory` made absolute without following a link, as
/// `os.path.abspath` does: the working directory before a relative one,
/// `.` and `..` read away by name.
pub fn absolute(directory: &Path) -> PathBuf {
    let joined = if directory.is_absolute() {
        directory.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(directory)
    };
    normalize(&joined)
}

/// `os.path.normpath` of an absolute path: `.` dropped, `..` taking the
/// name before it (and nothing above the root).
pub fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if out.parent().is_some() {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The files in `directory` matching `wildcard`, and its directories.
///
/// `TFileList.ReadDirectory` and `TDirectoryList.ReadDirectory`: files by
/// name, then `..` (unless `directory` is the root) and the directories by
/// name.  A dot-file is left out unless `hidden`, as DN left out what
/// `ossShowHidden` hid.  A link is listed as what it points to; one that
/// points nowhere is not listed.  A directory that will not open lists
/// nothing but its `..`.
pub fn scan(directory: &Path, wildcard: &str, hidden: bool) -> (Vec<FileItem>, Vec<FileItem>) {
    let directory = absolute(directory);
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let Ok(metadata) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if metadata.is_dir() {
            dirs.push(FileItem::new(&name, true, 0, mtime_of(&metadata)));
        } else if fnmatch_case(&name, wildcard) {
            files.push(FileItem::new(
                &name,
                false,
                metadata.len(),
                mtime_of(&metadata),
            ));
        }
    }
    if let Some(parent) = directory.parent() {
        let mtime = std::fs::metadata(parent).map_or(0.0, |metadata| mtime_of(&metadata));
        dirs.push(FileItem::new("..", true, 0, mtime));
    }
    files.sort_by_key(sort_key);
    dirs.sort_by_key(sort_key);
    (files, dirs)
}

/// The cells [`FileList::show`] writes, as a `Copy` handle: the dialog
/// lists a directory again while the list that asked is out of the tree,
/// as it is while its own Enter runs.
#[derive(Clone, Copy)]
pub struct ListCells {
    pub items: Reactive<Vec<Item>>,
    pub cursor: Reactive<i32>,
    pub search: Reactive<String>,
}

impl ListCells {
    /// List `items` from the top, a search starting afresh.
    pub fn show(&self, items: Vec<FileItem>) {
        self.items.set(items.into_iter().map(Item::new).collect());
        self.cursor.set(0);
        self.search.set(String::new());
    }

    /// What is listed.
    pub fn file_items(&self) -> Vec<FileItem> {
        self.items.with(|items| {
            items
                .iter()
                .filter_map(|item| item.get::<FileItem>().cloned())
                .collect()
        })
    }
}

/// One of a file dialog's lists: its files, or its directories.
pub struct FileList {
    pub list: ListViewer,
    /// What has been typed to search the list.
    pub search: Reactive<String>,
    /// Where the cursor was when the search last moved it; any other
    /// position means the cursor was moved some other way.
    searched_at: Cell<i32>,
}

impl std::ops::Deref for FileList {
    type Target = ListViewer;

    fn deref(&self) -> &ListViewer {
        &self.list
    }
}

impl FileList {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FileList::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FileList {
        FileList {
            list: ListViewer::build(tree, id, geometry),
            search: Reactive::new(String::new()).named("FileList.search"),
            searched_at: Cell::new(-1),
        }
    }

    /// The cells [`FileList::show`] writes.
    pub fn cells(&self) -> ListCells {
        ListCells {
            items: self.list.items,
            cursor: self.list.cursor,
            search: self.search,
        }
    }

    /// List `items` from the top, a search starting afresh.
    pub fn show(&self, items: Vec<FileItem>) {
        self.cells().show(items);
    }

    /// What is listed.
    pub fn file_items(&self) -> Vec<FileItem> {
        self.cells().file_items()
    }

    /// The entry under the cursor.
    pub fn selected_item(&self) -> Option<FileItem> {
        self.list
            .selected
            .get_untracked()
            .and_then(|item| item.get::<FileItem>().cloned())
    }

    /// What has been typed, unless the cursor has since moved another way.
    fn current_search(&self) -> String {
        if self.list.cursor.get_untracked() == self.searched_at.get() {
            self.search.get_untracked()
        } else {
            String::new()
        }
    }

    /// Move to the first entry `text` begins; false, the cursor unmoved, if
    /// none.
    pub fn search_for(&self, text: &str) -> bool {
        let wanted = text.to_lowercase();
        let found = self.list.items.with(|items| {
            items.iter().position(|item| {
                item.get::<FileItem>()
                    .is_some_and(|file| shown_name(file).to_lowercase().starts_with(&wanted))
            })
        });
        let Some(index) = found else {
            return false;
        };
        let index = index as i32;
        self.list.cursor.set(index);
        self.searched_at.set(index);
        self.search.set(text.to_string());
        true
    }

    /// The typed search's share of a key; None for a key it leaves alone.
    fn search_key(&self, event: &KeyEvent) -> Option<bool> {
        let typed = self.current_search();
        if event.matches(&["backspace"]) {
            if typed.is_empty() {
                return Some(false);
            }
            let mut shorter = typed;
            shorter.pop();
            self.search.set(shorter);
            self.searched_at.set(self.list.cursor.get_untracked());
            return Some(true);
        }
        let char = event
            .char
            .filter(|_| event.is_printable() && !event.ctrl && !event.alt)?;
        let mut longer = typed.clone();
        longer.push(char);
        if !self.search_for(&longer) {
            // Nothing begins so: the character is ignored, the search kept.
            self.search.set(typed);
            self.searched_at.set(self.list.cursor.get_untracked());
        }
        Some(true)
    }

    /// Enter or a double click: DN's `cmOK`, which the dialog takes, as the
    /// tree's [`ChosenEvent`] with the entry as its node's data.
    async fn choose(&mut self, id: WidgetId, tree: &mut Tree) -> bool {
        let Some(item) = self.selected_item() else {
            return false;
        };
        let node = TreeNode::new(&item.name, Vec::new()).with_data(item);
        self.emit(id, tree, ChosenEvent { node }).await;
        true
    }
}

/// A row's name: a directory's ends in `/`.
fn shown_name(item: &FileItem) -> String {
    if item.is_dir {
        format!("{}/", item.name)
    } else {
        item.name.clone()
    }
}

impl ListPainter for FileList {
    fn row_text(&self, _list: &ListViewer, _index: usize, item: &Item) -> String {
        match item.get::<FileItem>() {
            Some(file) => format!(" {}", shown_name(file)),
            None => format!(" {item}"),
        }
    }
}

impl Widget for FileList {
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ChosenEvent>()]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.list)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.list)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["FileList"];
        names.extend(ListViewerMarkup::TYPE_NAMES);
        names
    }

    /// `ListViewer`'s: the size alone.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.list.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.list.mounted(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.list.paint(frame, surface, self);
    }

    /// `SetCursor`: after what has been typed, on the cursor's row.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        let list = &self.list;
        if !list.control().geometry.is_focused() || list.items.with(Vec::is_empty) {
            return None;
        }
        let (inset, header) = (list.inset.get(), list.header.get());
        let y = inset + header + list.cursor.get() - list.scroll.get();
        if !(0..list.rows.get()).contains(&(y - inset - header)) {
            return None;
        }
        let typed = self.current_search().chars().count() as i32;
        let width = list.control().geometry.width.get();
        Some(((inset + 1 + typed).min((width - 2).max(0)), y))
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if self.list.control().geometry.inert.get_untracked() {
                return false;
            }
            if let Some(taken) = self.search_key(event) {
                return taken;
            }
            match self.list.take_key(event) {
                ListKey::Declined => false,
                ListKey::Taken => true,
                ListKey::Choose => self.choose(id, tree).await,
            }
        })
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        navkit::handled(self.list.take_press(id, tree, event))
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match self.list.take_double_click(event) {
                ListKey::Choose => self.choose(id, tree).await,
                _ => false,
            }
        })
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.list.on_custom_event(id, tree, event)
    }
}

/// `TFileInfoPane`: the path being listed, and the entry last focused.
///
/// Two lines, as `TFileInfoPane.Draw` wrote them: the directory with its
/// wildcard, then `' %-12s %-10s  %s'` -- the name, the size or the word
/// *Directory*, and the date and time in DN's `MakeDate` form, a two-digit
/// year.  It keeps the last entry while the keyboard is elsewhere, as the
/// pane kept the last `cmFileFocused` record.
pub struct FileInfoPane {
    pub geometry: Geometry,
    /// The directory and wildcard, `FExpand`-ed.
    pub path: Reactive<String>,
    /// The entry last focused in either list, or None.
    pub item: Reactive<Option<FileItem>>,
}

impl FileInfoPane {
    /// How the date and time are written.
    pub const DATE_FORMAT: &'static str = "%d-%m-%y %H:%M";

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FileInfoPane::build)
    }

    pub fn build(_tree: &mut Tree, _id: WidgetId, geometry: Geometry) -> FileInfoPane {
        FileInfoPane {
            geometry,
            path: Reactive::new(String::new()).named("FileInfoPane.path"),
            item: Reactive::new(None).named("FileInfoPane.item"),
        }
    }

    /// The two lines, as painted.
    pub fn lines(&self) -> (String, String) {
        let path = format!(" {}", self.path.get());
        let Some(item) = self.item.get() else {
            return (path, String::new());
        };
        let size = if item.is_dir {
            "Directory".to_string()
        } else {
            item.size.to_string()
        };
        let when = if item.mtime != 0.0 {
            let (date, time) = datetime::local_time(item.mtime as i64);
            datetime::format(FileInfoPane::DATE_FORMAT, date, time)
        } else {
            String::new()
        };
        (path, format!(" {:<12} {:<10}  {when}", item.name, size))
    }
}

impl Widget for FileInfoPane {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let style = frame.style;
        surface.fill(0, 0, frame.width, frame.height, ' ', style);
        let (path, entry) = self.lines();
        for (y, text) in [path, entry]
            .iter()
            .enumerate()
            .take(frame.height.max(0) as usize)
        {
            surface.draw_text(0, y as i32, text, style, Some(frame.width));
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["FileInfoPane"]
    }
}
