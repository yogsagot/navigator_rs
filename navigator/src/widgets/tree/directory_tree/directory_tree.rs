//! The directory tree a panel can become: DOS Navigator's `THTreeView`.
//!
//! What Manager > Directory tree (Ctrl+T) puts in place of the passive panel.
//! It is [`TreeView`] over the filesystem, rooted at `/`, with the two rows
//! `TTreeInfoView` kept under it: the path of the directory under the cursor,
//! and how many files it holds in how many bytes -- `12 files with 34,567
//! bytes`, as `MakeDown` wrote it.
//!
//! **It reads lazily**, where DOS Navigator read the drive's whole tree on
//! opening: a branch is read when it is opened, and whether an unopened one
//! has anything in it is asked of the rows being painted.  `THTreeView` was
//! the collapsible kind already -- `Parital` on -- so the `[+]` and `[-]` it
//! draws are the original's, not a concession.  **It opens on the active
//! panel's directory**, every branch above it open, and follows the panel
//! from then on; what the panel does in return is `Manager`'s to say.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use navkit::events::{CustomEvent, DoubleClickEvent, KeyEvent, MouseClickEvent};
use navkit::reactive::Computed;
use navkit::timers::Repeats;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId};
use navml::background::Background;
use navml::widgets::dialog::tree_view::{TreeCells, TreeNode, TreeView};

use crate::widgets::char_count;

/// What a directory node carries: its path, and whether dot-directories are
/// listed below it -- the panel's `show_hidden`, handed down to every node
/// its loader makes (Python's `node.data` and `node.show_hidden`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directory {
    pub path: PathBuf,
    pub hidden: bool,
}

/// The directory a tree node stands for, if it is one of these.
pub fn directory_of(node: &TreeNode) -> Option<Directory> {
    node.data::<Directory>()
}

/// The path a tree node stands for, if it is a directory node.
pub fn path_of(node: &TreeNode) -> Option<PathBuf> {
    directory_of(node).map(|directory| directory.path)
}

/// Whether a directory called `name` is listed: a dot-directory only if
/// `hidden`.
fn listed(name: &str, hidden: bool) -> bool {
    hidden || !name.starts_with('.')
}

/// A directory's subdirectories, in the panel's order: by name, case folded.
fn subdirectories(node: &TreeNode) -> io::Result<Vec<TreeNode>> {
    let Some(Directory { path, hidden }) = directory_of(node) else {
        return Ok(Vec::new());
    };
    let mut found: Vec<String> = Vec::new();
    for item in fs::read_dir(&path)? {
        let Ok(item) = item else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        if !listed(&name, hidden) {
            continue;
        }
        if fs::metadata(item.path()).is_ok_and(|meta| meta.is_dir()) {
            found.push(name);
        }
    }
    found.sort_by_key(|name| name.to_lowercase());
    Ok(found
        .into_iter()
        .map(|name| directory_node(&path.join(&name), Some(&name), hidden))
        .collect())
}

/// Whether a directory holds any directory: reads only as far as the first.
fn has_subdirectory(node: &TreeNode) -> io::Result<bool> {
    let Some(Directory { path, hidden }) = directory_of(node) else {
        return Ok(false);
    };
    holds_directory(&path, hidden)
}

/// Whether `path` holds a directory that is listed: what a thread runs for
/// [`has_subdirectory`].
fn holds_directory(path: &Path, hidden: bool) -> io::Result<bool> {
    for item in fs::read_dir(path)? {
        let Ok(item) = item else { continue };
        if !listed(&item.file_name().to_string_lossy(), hidden) {
            continue;
        }
        if fs::metadata(item.path()).is_ok_and(|meta| meta.is_dir()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A node for `path`, whose children are read when it is opened.
///
/// `hidden` says whether dot-directories are listed below it, and is handed
/// down to every node its loader makes -- the panel's `show_hidden`.
pub fn directory_node(path: &Path, name: Option<&str>, hidden: bool) -> TreeNode {
    let name = name.map_or_else(|| path.display().to_string(), str::to_string);
    TreeNode::lazy(
        &name,
        Rc::new(subdirectories),
        Some(Rc::new(has_subdirectory)),
    )
    .with_data(Directory {
        path: path.to_path_buf(),
        hidden,
    })
}

/// The filesystem from `/`, its first level open and nothing yet read below.
pub fn directory_root(hidden: bool) -> TreeNode {
    let root = directory_node(Path::new("/"), Some("/"), hidden);
    root.set_expanded(true);
    root
}

/// Put the cursor of the tree whose cells are `cells` on `path`, opening
/// every branch on the way down.
///
/// **A dot-directory on the way is grafted in** when the tree hides them: a
/// panel inside `~/.config` with its dot-files hidden still has a tree that
/// can show where it is.  The graft is that one directory, not its
/// dot-siblings, and it stays until the branch is read again.
///
/// The rows are read first, untracked: a root just assigned has not been
/// flattened yet, and the effect that would do it runs only after the call.
pub fn show_path(cells: TreeCells, path: &Path) {
    navkit::reactive::untracked(|| cells.flatten());
    let Some(mut node) = cells.root.get_untracked() else {
        return;
    };
    let mut names = parts(&resolved(path));
    if names.first().is_some_and(|first| first == node.name()) {
        names.remove(0);
    }
    for name in names {
        let children = node.children();
        let child = match children.iter().find(|child| child.name() == name) {
            Some(child) => child.clone(),
            None => {
                let Some(Directory { path, hidden }) = directory_of(&node) else {
                    break;
                };
                let target = path.join(&name);
                if listed(&name, hidden) || !target.is_dir() {
                    break;
                }
                let child = directory_node(&target, Some(&name), hidden);
                let mut grafted = children;
                grafted.push(child.clone());
                grafted.sort_by_key(|child| child.name().to_lowercase());
                node.set_children(grafted);
                cells.refresh();
                child
            }
        };
        node = child;
    }
    cells.select(&node);
}

/// Where the file counts under the tree are taken: a directory of a hundred
/// thousand files, or one on a dead mount, is counted without the screen
/// waiting for it.
static COUNTS: Background = Background::new("nav-count", 2);

/// What a test puts in a thread's way, on its own thread: Python's
/// monkeypatched `count_files` and `_has_subdirectory`.  Read on the loop's
/// thread when the work starts, and run on the worker's before it.
pub mod hooks {
    use std::cell::RefCell;
    use std::path::Path;
    use std::sync::Arc;

    pub type Before = Arc<dyn Fn(&Path) + Send + Sync>;

    thread_local! {
        pub static BEFORE_COUNT: RefCell<Option<Before>> = const { RefCell::new(None) };
        pub static BEFORE_PROBE: RefCell<Option<Before>> = const { RefCell::new(None) };
    }
}

/// How many files `path` holds directly, and their bytes together.
///
/// What `TDirRec` carried as `NumFiles` and `Size`: files only, and only this
/// directory's own -- not its subdirectories'.
pub fn count_files(path: &Path) -> (u64, u64) {
    let (mut files, mut size) = (0, 0);
    let Ok(scan) = fs::read_dir(path) else {
        return (0, 0);
    };
    for item in scan.flatten() {
        let Ok(meta) = fs::metadata(item.path()) else {
            continue;
        };
        if !meta.is_dir() {
            files += 1;
            size += meta.len();
        }
    }
    (files, size)
}

/// Digits grouped by threes with commas: Python's `{:,}`.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `MakeDown`: `3 files with 1,024 bytes`, `1 file with 1 byte`.
pub fn files_line(files: u64, size: u64) -> String {
    let head = if files == 1 {
        "1 file with ".to_string()
    } else {
        format!("{files} files with ")
    };
    let tail = if size == 1 {
        "1 byte".to_string()
    } else {
        format!("{} bytes", grouped(size))
    };
    head + &tail
}

/// `path` resolved as Python's `Path.resolve()` does: through every link
/// that exists, and as given past the first part that does not.
fn resolved(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The names from `/` down to `path`, as `Path.parts` lists them.
fn parts(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|part| match part {
            Component::RootDir => Some("/".to_string()),
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// The filesystem as a tree, with the directory under the cursor described.
pub struct DirectoryTree {
    pub view: TreeView,
    /// The path of the node under the cursor.
    pub selected_path: Computed<Option<PathBuf>>,
    /// Whether dot-directories are listed, and what re-reads the tree when
    /// that changes: see [`HiddenSwitch`].
    switch: HiddenSwitch,
    /// The tree's repeats, which collect the counts, kept from `mounted`.
    repeats: RefCell<Option<Repeats>>,
}

/// A directory tree's `show_hidden`, as a handle an effect can hold: the
/// manager's tree follows the active panel's setting from an effect, which
/// has no tree to borrow the widget from.  Every field is shared with the
/// widget it came from.
#[derive(Clone)]
pub struct HiddenSwitch {
    cells: TreeCells,
    selected_path: Computed<Option<PathBuf>>,
    /// Whether dot-directories are listed -- the panel's `show_hidden`,
    /// which whoever puts the tree up hands it through
    /// [`DirectoryTree::set_show_hidden`].
    shown: Rc<Cell<bool>>,
    /// `count_files` per path, cleared by a re-read: counting runs when the
    /// cursor stops on a directory, not on every repaint -- and on a thread,
    /// the line left blank until the count is in.
    counts: Rc<RefCell<HashMap<PathBuf, (u64, u64)>>>,
    /// The paths being counted on a thread now.
    counting: Rc<RefCell<HashSet<PathBuf>>>,
    /// Bumped by every re-read: a count started before one is stale when it
    /// lands, even if the path is being counted again by then.
    count_generation: Rc<Cell<u64>>,
}

impl HiddenSwitch {
    /// Whether dot-directories are listed.
    pub fn get(&self) -> bool {
        self.shown.get()
    }

    /// List dot-directories or not, re-reading the tree if that changes it.
    pub fn set(&self, shown: bool) {
        if shown != self.shown.get() {
            self.shown.set(shown);
            self.reload();
        }
    }

    /// Read the tree again: `Reread`, keeping the cursor where it was.
    pub fn reload(&self) {
        let here = self.selected_path.get_untracked();
        self.counts.borrow_mut().clear();
        self.counting.borrow_mut().clear();
        self.count_generation.set(self.count_generation.get() + 1);
        self.cells.root.set(Some(directory_root(self.shown.get())));
        if let Some(here) = here {
            show_path(self.cells, &here);
        }
    }
}

impl std::ops::Deref for DirectoryTree {
    type Target = TreeView;

    fn deref(&self) -> &TreeView {
        &self.view
    }
}

impl DirectoryTree {
    /// Rows kept under the tree for the path and the file count.
    pub const INFO_ROWS: i32 = 2;

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, DirectoryTree::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> DirectoryTree {
        let mut view = TreeView::build(tree, id, geometry);
        view.root.set(Some(directory_root(true)));
        // Whether a branch has anything in it is asked on a thread: one
        // stuck automount under `/` would otherwise stop the whole tree
        // painting.
        view.offload = Some(Rc::new(|node: &TreeNode| {
            let Directory { path, hidden } = directory_of(node)?;
            let before = hooks::BEFORE_PROBE.with(|hook| hook.borrow().clone());
            Some(Box::new(move || {
                if let Some(before) = before {
                    before(&path);
                }
                holds_directory(&path, hidden)
            })
                as Box<dyn FnOnce() -> io::Result<bool> + Send>)
        }));
        // The listing rows, less the two the info band takes.
        let (header, inset) = (view.list.header, view.list.inset);
        view.list.rows.bind(move || {
            (geometry.height.get() - 2 * inset.get() - header.get() - DirectoryTree::INFO_ROWS)
                .max(0)
        });
        let selected_node = view.selected_node;
        let selected_path =
            Computed::new(move || selected_node.get().and_then(|node| path_of(&node)))
                .named("DirectoryTree.selected_path");
        let switch = HiddenSwitch {
            cells: view.cells(),
            selected_path,
            shown: Rc::new(Cell::new(true)),
            counts: Rc::new(RefCell::new(HashMap::new())),
            counting: Rc::default(),
            count_generation: Rc::default(),
        };
        DirectoryTree {
            view,
            selected_path,
            switch,
            repeats: RefCell::new(None),
        }
    }

    /// Put the cursor on `path`, opening every branch on the way down.
    pub fn show(&self, path: &Path) {
        show_path(self.view.cells(), path);
    }

    /// Whether `path` is the one under the cursor, as Python compares
    /// `selected_path` with `Path(path).resolve()`.
    pub fn shows(selected: Option<PathBuf>, path: &Path) -> bool {
        selected == Some(resolved(path))
    }

    /// Read the tree again: `Reread`, keeping the cursor where it was.
    pub fn reload(&self) {
        self.switch.reload();
    }

    /// Whether dot-directories are listed.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show_hidden(&self) -> bool {
        self.switch.get()
    }

    /// List dot-directories or not, re-reading the tree if that changes it.
    pub fn set_show_hidden(&self, shown: bool) {
        self.switch.set(shown);
    }

    /// Have `path`'s files counted, on a thread while the application runs:
    /// the count lands in the switch's `counts`, and the tree is painted
    /// again then.
    fn count(&self, path: &Path) {
        let switch = &self.switch;
        if switch.counts.borrow().contains_key(path) || switch.counting.borrow().contains(path) {
            return;
        }
        let Some(repeats) = self.repeats.borrow().clone() else {
            // Not mounted: counted on the spot, as before any loop runs.
            switch
                .counts
                .borrow_mut()
                .insert(path.to_path_buf(), count_files(path));
            return;
        };
        switch.counting.borrow_mut().insert(path.to_path_buf());
        let before = hooks::BEFORE_COUNT.with(|hook| hook.borrow().clone());
        let (counts, counting) = (switch.counts.clone(), switch.counting.clone());
        let (generation, started) = (
            switch.count_generation.clone(),
            switch.count_generation.get(),
        );
        let (work, done) = (path.to_path_buf(), path.to_path_buf());
        COUNTS.run(
            &repeats,
            move || {
                if let Some(before) = before {
                    before(&work);
                }
                count_files(&work)
            },
            move |count| {
                // Unless a re-read came meanwhile: its own count, if one is
                // running, is the one to keep.
                if generation.get() == started {
                    counting.borrow_mut().remove(&done);
                    counts.borrow_mut().insert(done, count);
                }
            },
        );
    }

    /// What `path` was counted to, if it has been.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn count_of(&self, path: &Path) -> Option<(u64, u64)> {
        self.switch.counts.borrow().get(path).copied()
    }

    /// The switch, for an effect to hold.
    pub fn hidden_switch(&self) -> HiddenSwitch {
        self.switch.clone()
    }
}

impl Widget for DirectoryTree {
    /// The two rows `TTreeInfoView` paints under the tree.
    fn parts(&self) -> &'static [&'static str] {
        &["info"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.view)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.view)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["DirectoryTree"];
        names.extend(self.view.type_names());
        names
    }

    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.view.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        *self.repeats.borrow_mut() = Some(tree.repeats());
        self.view.mounted(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.view.render(frame, surface);
        let Some(path) = self.selected_path.get() else {
            return;
        };
        let inset = self.view.list.inset.get();
        if frame.height < 2 * inset + DirectoryTree::INFO_ROWS {
            return;
        }
        self.count(&path);
        let counted = self.switch.counts.borrow().get(&path).copied();
        let style = self
            .view
            .list
            .control()
            .geometry
            .part_style("info", &[], &[]);
        let inner = self.view.list.inner_width.get();
        let top = frame.height - inset - DirectoryTree::INFO_ROWS;
        let mut text = path.display().to_string();
        let length = char_count(&text);
        if length > inner - 1 {
            text = if inner > 4 {
                let keep = (inner - 4) as usize;
                let tail: String = text.chars().skip(length as usize - keep).collect();
                format!("...{tail}")
            } else {
                text.chars().take(inner.max(0) as usize).collect()
            };
        }
        // `TTreeInfoView.Draw` starts its text one column in: `B[1]`.
        let count = counted.map_or_else(String::new, |(files, size)| files_line(files, size));
        for (offset, line) in [text, count].iter().enumerate() {
            let y = top + offset as i32;
            surface.fill(inset, y, inner, 1, ' ', style);
            surface.draw_text(inset + 1, y, line, style, Some((inner - 1).max(0)));
        }
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.view.cursor_position()
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.view.on_key(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.view.on_mouse_click(id, tree, event)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.view.on_double_click(id, tree, event)
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.view.on_custom_event(id, tree, event)
    }
}
