//! The file listing panel, and the entries it lists.
//!
//! Everything here is about *files*.  Everything about *a list* -- the
//! cursor, the scroll, the two invariants that keep them honest, the framed
//! container, the row painting and the keys that move through it -- is
//! navml's [`ListViewer`]'s, which was extracted from this file because this
//! file was the only place in the repository that had it.
//!
//! What is left is the four things a file manager adds to a list: where it
//! is (`path`), how it reads a directory (the rescan), what it does when you
//! press Enter on one (`enter`), and how a row of it looks -- the icon
//! gutter, the name, and the size column the original draws on the right.
//! The last is a [`ListPainter`], which is how a Rust list built on
//! `ListViewer` says what Python's overriding methods say.

use std::cell::RefCell;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::events::{CustomEvent, EventType, KeyEvent, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_NERD;
use navkit::reactive::{Computed, Reactive};
use navkit::style::Style;
use navkit::stylesheet::{StyleProperty, Value};
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::list_viewer::{Item, ListKey, ListPainter, ListViewer};

use crate::commands::{InsertName, InsertPath};
use crate::icons;
use crate::widgets::char_count;

/// Enter on an executable: run it.
///
/// Raised by the panel, which knows the file and not the shell, and taken by
/// whoever runs commands -- `Shell`, in Navigator.  DOS Navigator ran an
/// `.EXE`, `.COM` or `.BAT` the same way, through `cmExecString`; here
/// "executable" is what the file system says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecuteFile {
    pub path: PathBuf,
}

impl CustomEvent for ExecuteFile {}

/// What a re-read of the same directory puts back: the directory, the entry
/// under the cursor, the cursor and the scroll.
type Kept = (PathBuf, String, i32, i32);

/// One line in a panel: a name, whether it is a directory, and its size.
#[derive(Debug, Clone, PartialEq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

impl DirEntry {
    /// ".." first, then directories, then files -- as in the original.
    pub fn sort_key(&self) -> (bool, bool, String) {
        (self.name != "..", !self.is_dir, self.name.to_lowercase())
    }

    pub fn display_size(&self) -> String {
        if self.name == ".." {
            return " UP--DIR".to_string();
        }
        if self.is_dir {
            return "     DIR".to_string();
        }
        let mut size = self.size as f64;
        for unit in ["", "K", "M", "G", "T"] {
            if size < 1024.0 || unit == "T" {
                return if unit.is_empty() {
                    format!("{:>8}", self.size)
                } else {
                    format!("{size:>7.0}{unit}")
                };
            }
            size /= 1024.0;
        }
        format!("{:>8}", self.size)
    }
}

/// The text of an I/O error without Rust's " (os error N)" suffix.
pub(crate) fn error_text(error: &std::io::Error) -> String {
    let text = error.to_string();
    match text.find(" (os error") {
        Some(end) => text[..end].to_string(),
        None => text,
    }
}

/// Whether `path` lists a ".." to climb out by: Python's `path.parent !=
/// path`.  False at "/", and also for a bare ".", whose parent pathlib gives
/// as "." itself -- where Rust's `Path::parent` says "" and would offer a
/// ".." that `Panel::enter` turns into the real parent.  "a" keeps its "..",
/// as pathlib gives it the parent ".".
fn has_parent(path: &Path) -> bool {
    path.parent().is_some()
        && !path
            .components()
            .all(|component| component == std::path::Component::CurDir)
}

/// Read `path` as a panel lists it: ".." first, then directories, then
/// files; an error replaces the listing but keeps "..".
fn read_directory(path: &Path) -> (Vec<DirEntry>, Option<String>) {
    let mut entries = Vec::new();
    let mut error = None;
    if has_parent(path) {
        entries.push(DirEntry {
            name: "..".to_string(),
            is_dir: true,
            size: 0,
        });
    }
    match std::fs::read_dir(path) {
        Ok(scan) => {
            for item in scan.flatten() {
                // Follow symbolic links, as os.scandir's is_dir() and stat()
                // do.
                let (is_dir, size) = match std::fs::metadata(item.path()) {
                    Ok(metadata) if metadata.is_dir() => (true, 0),
                    Ok(metadata) => (false, metadata.len()),
                    Err(_) => (false, 0),
                };
                entries.push(DirEntry {
                    name: item.file_name().to_string_lossy().into_owned(),
                    is_dir,
                    size,
                });
            }
        }
        Err(problem) => error = Some(error_text(&problem)),
    }
    entries.sort_by_key(DirEntry::sort_key);
    (entries, error)
}

impl fmt::Display for DirEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name)
    }
}

/// One side of the desktop: a directory, listed.
///
/// The model is the one [`ListViewer`] defines -- assign `path` and the
/// listing, the cursor and the scroll all follow -- with one effect of its
/// own in front of the two it inherits: re-read the directory.  The ordering
/// matters and is guaranteed: effects flush in the order they were made, so
/// a rescan runs, then the cursor is clamped onto the new listing, then the
/// scroll follows it.
pub struct Panel {
    pub base: ListViewer,
    pub path: Reactive<PathBuf>,
    /// Bumped to re-read a directory whose path has not changed.
    pub reload_token: Reactive<u64>,
    /// Columns the title keeps clear at each end of the top edge, so that a
    /// long path is not clipped under a window icon painted there -- the
    /// file manager's close and zoom icons sit on its panels' frames.  Kept
    /// at both ends because the title is centred.
    pub title_margin: Reactive<i32>,
    /// How much of a listing line is left once the size column is taken.
    pub name_width: Computed<i32>,
    /// Set by [`Panel::enter`] for the rescan that is about to happen, so
    /// the cursor can land on the directory we just climbed out of.
    pub return_to: Rc<RefCell<Option<String>>>,
    /// Set by [`Panel::reload`]: for a re-read of *that* directory to put
    /// back.  Ignored if the panel has gone somewhere else meanwhile.
    keep: Rc<RefCell<Option<Kept>>>,
}

impl std::ops::Deref for Panel {
    type Target = ListViewer;

    fn deref(&self) -> &ListViewer {
        &self.base
    }
}

impl Panel {
    /// Whether a listing shows a Nerd Font glyph beside each name.  `auto`
    /// means "whenever the terminal can draw one" and `none` refuses even
    /// then, which is what a sheet aiming at strict DOS fidelity sets.  The
    /// application's to declare rather than the kit's: navkit draws box
    /// frames and knows nothing about icons.
    pub const ICONS: StyleProperty = StyleProperty::keyword("icons", "auto", &["auto", "none"]);

    /// A panel on the current directory: what markup constructs, with
    /// nothing but the tree and a frame.  The desktop seeds the real path.
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        Panel::on(tree, PathBuf::from("."), frame)
    }

    /// A panel listing `path`.
    ///
    /// The path is *seeded* rather than bound, which is the rule a panel is
    /// the reason for: [`Panel::enter`] assigns `path` on every descent, and
    /// a bound cell would have its binding replaced by the first one.
    pub fn on(tree: &mut Tree, path: PathBuf, frame: Frame) -> WidgetId {
        tree.insert_building(frame, move |tree, id, geometry| {
            Panel::build(tree, id, geometry, path)
        })
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry, path: PathBuf) -> Panel {
        let base = ListViewer::build(tree, id, geometry);
        Panel {
            base,
            path: Reactive::new(path).named("Panel.path"),
            reload_token: Reactive::new(0_u64).named("Panel.reload_token"),
            title_margin: Reactive::new(0).named("Panel.title_margin"),
            name_width: Computed::new(move || (geometry.width.get() - 12).max(1))
                .named("Panel.name_width"),
            return_to: Rc::new(RefCell::new(None)),
            keep: Rc::new(RefCell::new(None)),
        }
    }

    // -- the listing --------------------------------------------------------

    /// Re-read the directory, whenever the path or the token changes.
    fn rescan(&self) -> impl Fn() + 'static {
        let (path, reload_token, note) = (self.path, self.reload_token, self.return_to.clone());
        let keep = self.keep.clone();
        let (items, error, cursor, scroll) = (self.items, self.error, self.cursor, self.scroll);
        move || {
            reload_token.get(); // read for the dependency; this is what Ctrl+R moves
            let (listing, problem) = path.with(|path| read_directory(path));
            let target = note.borrow_mut().take();
            let kept = keep.borrow_mut().take();
            if let Some((directory, name, at, scrolled)) = kept
                && target.is_none()
                && path.get_untracked() == directory
            {
                // A re-read of the same directory: the cursor stays on its
                // entry, or where the entry was if it went, and the view does
                // not jump.
                let found = listing.iter().position(|item| item.name == name);
                let last = (listing.len() as i32 - 1).max(0);
                let index = found.map_or(at.min(last), |found| found as i32);
                items.set(listing.into_iter().map(Item::new).collect());
                error.set(problem);
                cursor.set(index);
                scroll.set(scrolled);
                return;
            }
            let index = target
                .and_then(|target| listing.iter().position(|item| item.name == target))
                .unwrap_or(0);
            items.set(listing.into_iter().map(Item::new).collect());
            error.set(problem);
            cursor.set(index as i32);
            scroll.set(0);
        }
    }

    /// What the panel lists, as entries.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn entries(&self) -> Vec<DirEntry> {
        self.items
            .get()
            .iter()
            .filter_map(|item| item.get::<DirEntry>().cloned())
            .collect()
    }

    /// The entry under the cursor, if the listing has one.
    pub fn selected_entry(&self) -> Option<DirEntry> {
        self.selected.get()?.get::<DirEntry>().cloned()
    }

    /// Re-read the directory this panel shows, keeping the cursor on its
    /// entry.
    ///
    /// DOS Navigator's re-read after a command left the cursor where it was;
    /// this one used to send it back to the top, so the file just run, or
    /// just renamed by a command, was lost.
    pub fn reload(&self) {
        let entry = self
            .selected
            .get_untracked()
            .and_then(|item| item.get::<DirEntry>().cloned());
        if let Some(entry) = entry {
            *self.keep.borrow_mut() = Some((
                self.path.get_untracked(),
                entry.name,
                self.cursor.get_untracked(),
                self.scroll.get_untracked(),
            ));
        }
        self.reload_token.update(|token| token + 1);
    }

    /// Descend into the selected directory.
    pub fn enter(&self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        if !entry.is_dir {
            return;
        }
        let path = self.path.get();
        // The rescan is deferred, so the cursor we want afterwards has to be
        // left behind as a note rather than applied on the next line.
        *self.return_to.borrow_mut() = if entry.name == ".." {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        } else {
            None
        };
        let target = path.join(&entry.name);
        self.path
            .set(std::fs::canonicalize(&target).unwrap_or(target));
    }

    // -- painting -----------------------------------------------------------

    /// Whether to reserve the icon gutter.
    ///
    /// Both halves have to agree, the way a terminal's mouse support and the
    /// caller's wish for it do: the sheet says whether icons are wanted and
    /// the terminal says whether its font could draw one.
    pub fn show_icons(&self) -> bool {
        self.geometry.property(&Panel::ICONS) != Value::Keyword("none".to_string())
            && self.geometry.glyphs() >= GLYPHS_NERD
    }

    /// Columns held back at the left of a row for the icon.
    ///
    /// Two, not one.  A Nerd Font *Mono* build patches its icons to a single
    /// cell but the plain build does not, and the difference is invisible
    /// until a name starts one column late on somebody else's terminal.
    pub fn gutter(&self) -> i32 {
        if self.show_icons() { 2 } else { 0 }
    }

    /// The path across the top frame, clipped to fit.
    pub fn title_text(&self) -> String {
        let mut title = self.path.with(|path| path.to_string_lossy().into_owned());
        let room = (self.geometry.width.get() - 4 - 2 * self.title_margin.get()).max(4);
        if char_count(&title) > room {
            let keep = (room - 3).max(0) as usize;
            let skip = title.chars().count() - keep;
            title = format!("...{}", title.chars().skip(skip).collect::<String>());
        }
        format!(" {title} ")
    }

    /// The selected name, or an item count when there is nothing to name.
    pub fn footer_text(&self) -> String {
        let summary = match self.selected_entry() {
            Some(entry) => format!(" {} ", entry.name),
            None => format!(" {} items ", self.items.with(Vec::len)),
        };
        let room = (self.geometry.width.get() - 4).max(1);
        if char_count(&summary) > room {
            summary
                .chars()
                .take((room - 1) as usize)
                .collect::<String>()
                + " "
        } else {
            summary
        }
    }

    /// What Enter and a double click mean here: descend, or run.
    ///
    /// A directory is descended into.  A file the user may execute is run --
    /// [`ExecuteFile`], emitted up to whoever runs commands.  Anything else
    /// is left alone.
    async fn choose(&self, id: WidgetId, tree: &mut Tree, answer: ListKey) -> bool {
        match answer {
            ListKey::Declined => false,
            ListKey::Taken => true,
            ListKey::Choose => {
                if let Some(entry) = self.selected_entry()
                    && !entry.is_dir
                {
                    let path = self.path.get_untracked().join(&entry.name);
                    if path.is_file() && is_executable(&path) {
                        tree.emit_above(id, ExecuteFile { path }).await;
                    }
                    return true;
                }
                self.enter();
                true
            }
        }
    }
}

impl ListPainter for Panel {
    fn title_text(&self, _list: &ListViewer) -> String {
        Panel::title_text(self)
    }

    fn footer_text(&self, _list: &ListViewer) -> String {
        Panel::footer_text(self)
    }

    fn row_style(&self, list: &ListViewer, index: usize, item: &Item) -> Style {
        let is_dir = item.get::<DirEntry>().is_some_and(|entry| entry.is_dir);
        let classes: &[&str] = if is_dir { &["directory"] } else { &[] };
        self.geometry
            .part_style("row", classes, &[("selected", list.row_selected(index))])
    }

    fn render_row(
        &self,
        list: &ListViewer,
        frame: &Frame,
        surface: &mut dyn Surface,
        y: i32,
        index: usize,
        item: &Item,
    ) {
        let Some(entry) = item.get::<DirEntry>() else {
            return;
        };
        let style = self.row_style(list, index, item);
        let gutter = self.gutter();
        // Still an explicit limit: the name stops where the size column
        // begins, which is nearer than the edge the surface would clip at.
        let name_width = (self.name_width.get() - gutter).max(1);
        if gutter > 0 {
            let icon = icons::icon_for(&entry.name, entry.is_dir).to_string();
            surface.draw_text(1, y, &icon, style, Some(gutter));
        }
        surface.draw_text(1 + gutter, y, &entry.name, style, Some(name_width));
        surface.draw_text(frame.width - 9, y, &entry.display_size(), style, Some(8));
    }
}

impl Widget for Panel {
    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    /// `ListViewer`'s, as Python's `Panel` inherits it: the size alone, so
    /// the scrollbar the list's markup placed keeps its own width.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.base.layout(id, tree, width, height);
    }

    /// The rescan before `ListViewer`'s two, because a rescan replaces the
    /// very list they are about to clamp a cursor onto.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        tree.effect(id, self.rescan()).named("Panel.rescan");
        self.base.declare_effects(id, tree);
    }

    /// Enter on an executable, going up to whoever runs commands.
    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ExecuteFile>()]
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            let answer = self.base.take_key(event);
            self.choose(id, tree, answer).await
        })
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        handled(self.base.take_press(id, tree, event))
    }

    /// Ctrl+double click is Ctrl+Enter, as in DOS Navigator; a plain one
    /// opens.
    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if event.ctrl && event.button == MouseButton::Left && self.row_at(event.y).is_some() {
                if event.shift {
                    tree.emit_above(id, InsertPath).await;
                } else {
                    tree.emit_above(id, InsertName).await;
                }
                return true;
            }
            let answer = self.base.take_double_click(event);
            self.choose(id, tree, answer).await
        })
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.base.paint(frame, surface, self);
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["Panel"];
        names.extend(self.base.type_names());
        names
    }
}

/// Whether the user may execute `path`: Python's `os.access(path, os.X_OK)`.
fn is_executable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `name` is a NUL-terminated string that outlives the call.
    unsafe { libc::access(name.as_ptr(), libc::X_OK) == 0 }
}
