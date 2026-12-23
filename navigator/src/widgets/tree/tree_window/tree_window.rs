//! The handlers behind `tree_window.nml`.
//!
//! What the window says for itself is little: where it opens, that Ctrl+R
//! re-reads its tree, and that the tree's quick search shows on its bottom
//! frame -- the tree has no frame of its own to put it on.  **Enter is not
//! handled here.**  The tree emits
//! `ChosenEvent`, this window's generated stub declines it, and it walks on
//! up to the screen, which is the one thing that knows where the file manager
//! is.

use std::path::{Path, PathBuf};

use navkit::commands::Binding;
use navkit::events::{CustomEvent, DoubleClickEvent, EventType, MouseClickEvent};
use navkit::reactive::{Computed, Reactive};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::tree_view::TreeView;
use navml::widgets::window::Window;

use crate::widgets::manager::commands::Rescan;
use crate::widgets::tree::directory_tree::DirectoryTree;

#[allow(dead_code)]
mod tree_window_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/tree/tree_window/tree_window_nml.rs"
    ));
}

pub use tree_window_nml::{TreeWindowEvents, TreeWindowMarkup};

/// A directory tree in a window of its own, opened on a start directory.
pub struct TreeWindow {
    pub markup: TreeWindowMarkup,
    /// The tree's [`TreeView::search`] and [`TreeView::search_path`], read
    /// to show the search on this window's frame -- painting has no tree to
    /// ask.
    search: Reactive<Option<String>>,
    search_path: Computed<String>,
}

impl std::ops::Deref for TreeWindow {
    type Target = TreeWindowMarkup;

    fn deref(&self) -> &TreeWindowMarkup {
        &self.markup
    }
}

impl TreeWindow {
    /// Opened on the working directory: Python's `TreeWindow()`.  Every
    /// component offers one; the shell opens the window with a start.
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        TreeWindow::insert_at(tree, frame, &start, true)
    }

    /// Opened on `start`: Python's `TreeWindow(start=.., hidden=..)`.
    /// `hidden` is the panel's `show_hidden`: whether dot-directories are
    /// listed.
    pub fn insert_at(tree: &mut Tree, frame: Frame, start: &Path, hidden: bool) -> WidgetId {
        let id = tree.insert_building(frame, TreeWindow::build);
        let view = tree
            .get::<TreeWindow>(id)
            .expect("a TreeWindow")
            .directory_tree;
        let directory = tree.get::<DirectoryTree>(view).expect("a DirectoryTree");
        directory.set_show_hidden(hidden);
        directory.show(start);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> TreeWindow {
        let base = Window::build(tree, id, geometry);
        let mut markup = TreeWindowMarkup::build(tree, id, base);
        let view = markup.directory_tree;
        // The keyboard is handed in when the desktop activates the window,
        // not from `mounted`: that runs inside `Desktop::open`'s `add`, before
        // the desktop has saved which panel the window below had, so closing
        // this one would hand the keyboard to the left panel.
        markup.base.set_take_keyboard(move |tree, _| {
            tree.focus(view);
        });
        // The search shows on this window's frame, and its caret with it.
        let directory = tree
            .get_mut::<DirectoryTree>(view)
            .expect("a DirectoryTree");
        directory.view.caret_on_name = false;
        let (search, search_path) = (directory.search, directory.search_path);
        TreeWindow {
            markup,
            search,
            search_path,
        }
    }

    /// Where the tree's search label sits on the bottom frame, and its text.
    ///
    /// Centred as the Ctrl+T tree's footer is, and kept clear of the resize
    /// grip in the corner.  None while there is no search, or no frame.
    fn search_label(&self) -> Option<(i32, String)> {
        self.search.get()?;
        let (width, height) = (self.geometry.width.get(), self.geometry.height.get());
        if !self.markup.base.framed || height < 2 {
            return None;
        }
        let label: String = format!("{}{} ", TreeView::SEARCH_LABEL, self.search_path.get())
            .chars()
            .take((width - 4).max(0) as usize)
            .collect();
        let length = label.chars().count() as i32;
        Some(((width - length).div_euclid(2).max(1), label))
    }
}

impl TreeWindowEvents for TreeWindow {}

impl Widget for TreeWindow {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.markup.base.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.unmounting(id, tree);
    }

    /// The frame, and over its bottom edge what the tree's search has typed,
    /// in the title's colours.
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
        if let Some((x, label)) = self.search_label() {
            let style = self.geometry.part_style("title", &[], &[]);
            surface.draw_text(x, frame.height - 1, &label, style, None);
        }
    }

    /// While the tree searches, the caret after what it has typed, on the
    /// frame.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        let (x, label) = self.search_label()?;
        let (width, height) = (self.geometry.width.get(), self.geometry.height.get());
        // Before the label's closing blank, as the panel's caret is.
        let length = label.chars().count() as i32;
        Some(((x + length - 1).min(width - 3), height - 1))
    }

    fn render_after(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render_after(frame, surface);
    }

    fn intercept_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.intercept_mouse_click(id, tree, event)
    }

    fn intercept_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.intercept_double_click(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_mouse_click(id, tree, event)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_double_click(id, tree, event)
    }

    /// Window's: the keyboard move mode Ctrl+F5 starts.
    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
    }

    fn keys(&self) -> Vec<(&'static str, Binding)> {
        TreeWindowMarkup::keys()
    }

    fn handles(&self) -> Vec<EventType> {
        vec![EventType::of::<Rescan>()]
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.downcast_ref::<Rescan>().is_some() {
            if let Some(view) = tree.get::<DirectoryTree>(self.directory_tree) {
                view.reload();
            }
            return handled(true);
        }
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn type_names(&self) -> Vec<&'static str> {
        TreeWindowMarkup::TYPE_NAMES.to_vec()
    }
}
