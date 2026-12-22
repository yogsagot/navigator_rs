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

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use navkit::events::{CustomEvent, DoubleClickEvent, KeyEvent, MouseClickEvent};
use navkit::reactive::Computed;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId};
use navml::widgets::dialog::tree_view::{TreeCells, TreeNode, TreeView};

use crate::widgets::char_count;

/// A directory's subdirectories, in the panel's order: by name, case folded.
fn subdirectories(node: &TreeNode) -> io::Result<Vec<TreeNode>> {
    let path: PathBuf = node.data().unwrap_or_default();
    let mut found: Vec<String> = Vec::new();
    for item in fs::read_dir(&path)? {
        let Ok(item) = item else { continue };
        if fs::metadata(item.path()).is_ok_and(|meta| meta.is_dir()) {
            found.push(item.file_name().to_string_lossy().into_owned());
        }
    }
    found.sort_by_key(|name| name.to_lowercase());
    Ok(found
        .into_iter()
        .map(|name| directory_node(&path.join(&name), Some(&name)))
        .collect())
}

/// Whether a directory holds any directory: reads only as far as the first.
fn has_subdirectory(node: &TreeNode) -> io::Result<bool> {
    let path: PathBuf = node.data().unwrap_or_default();
    for item in fs::read_dir(&path)? {
        let Ok(item) = item else { continue };
        if fs::metadata(item.path()).is_ok_and(|meta| meta.is_dir()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A node for `path`, whose children are read when it is opened.
pub fn directory_node(path: &Path, name: Option<&str>) -> TreeNode {
    let name = name.map_or_else(|| path.display().to_string(), str::to_string);
    TreeNode::lazy(
        &name,
        Rc::new(subdirectories),
        Some(Rc::new(has_subdirectory)),
    )
    .with_data(path.to_path_buf())
}

/// How many files `path` holds directly, and their bytes together.
///
/// What `TDirRec` carried as `NumFiles` and `Size`: files only, and only this
/// directory's own -- not its subdirectories'.
/// The filesystem from `/`, its first level open and nothing yet read below.
pub fn directory_root() -> TreeNode {
    let root = directory_node(Path::new("/"), Some("/"));
    root.set_expanded(true);
    root
}

/// Put the cursor of the tree whose cells are `cells` on `path`, opening
/// every branch on the way down.
///
/// The rows are read first, untracked: a root just assigned has not been
/// flattened yet, and the effect that would do it runs only after the call.
pub fn show_path(cells: TreeCells, path: &Path) {
    navkit::reactive::untracked(|| cells.flatten());
    cells.locate(&parts(&resolved(path)));
}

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
    /// `count_files` per path, cleared by [`DirectoryTree::reload`]: counting
    /// runs when the cursor stops on a directory, not on every repaint.
    counts: RefCell<HashMap<PathBuf, (u64, u64)>>,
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
        let view = TreeView::build(tree, id, geometry);
        view.root.set(Some(directory_root()));
        // The listing rows, less the two the info band takes.
        let (header, inset) = (view.list.header, view.list.inset);
        view.list.rows.bind(move || {
            (geometry.height.get() - 2 * inset.get() - header.get() - DirectoryTree::INFO_ROWS)
                .max(0)
        });
        let selected_node = view.selected_node;
        let selected_path =
            Computed::new(move || selected_node.get().and_then(|node| node.data::<PathBuf>()))
                .named("DirectoryTree.selected_path");
        DirectoryTree {
            view,
            selected_path,
            counts: RefCell::new(HashMap::new()),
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
        let here = self.selected_path.get_untracked();
        self.counts.borrow_mut().clear();
        self.view.root.set(Some(directory_root()));
        if let Some(here) = here {
            self.show(&here);
        }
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
        let (files, size) = *self
            .counts
            .borrow_mut()
            .entry(path.clone())
            .or_insert_with(|| count_files(&path));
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
        for (offset, line) in [text, files_line(files, size)].iter().enumerate() {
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
