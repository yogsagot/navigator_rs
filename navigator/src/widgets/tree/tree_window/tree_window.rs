//! The handlers behind `tree_window.nml`.
//!
//! What the window says for itself is little: where it opens, and that
//! Ctrl+R re-reads its tree.  **Enter is not handled here.**  The tree emits
//! `ChosenEvent`, this window's generated stub declines it, and it walks on
//! up to the screen, which is the one thing that knows where the file manager
//! is.

use std::path::{Path, PathBuf};

use navkit::commands::Binding;
use navkit::events::{CustomEvent, DoubleClickEvent, EventType, MouseClickEvent};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::window::Window;

use crate::commands::Rescan;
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
        TreeWindow { markup }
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

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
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
