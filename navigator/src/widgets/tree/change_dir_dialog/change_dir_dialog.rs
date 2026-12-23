//! The handlers behind `change_dir_dialog.nml`: what the buttons do.
//!
//! `ChangeDir` returned the directory the tree was on when OK was pressed,
//! and the panel went there; the dialog's accept is that answer.  Enter in
//! the tree means OK, as a double click did.  Cancel needs no handler:
//! `Dialog`'s `on_custom_event` dismisses for any button nobody claimed.

use std::path::{Path, PathBuf};

use navkit::application::Waker;
use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::tree_view::{ChosenEvent, TreeView};

use crate::widgets::file_ops::mkdir_dialog::MkdirDialog;
use crate::widgets::manager::manager::manager::cannot_make_directory;
use crate::widgets::tree::directory_tree::directory_tree::{directory_root, path_of, show_path};

#[allow(dead_code)]
mod change_dir_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/tree/change_dir_dialog/change_dir_dialog_nml.rs"
    ));
}

pub use change_dir_dialog_nml::{ChangeDirDialogEvents, ChangeDirDialogMarkup};

/// *Choose Directory*: a tree of the filesystem, opened on a start directory.
pub struct ChangeDirDialog {
    pub markup: ChangeDirDialogMarkup,
    /// The panel's `show_hidden`: whether dot-directories are listed.
    hidden: bool,
}

impl std::ops::Deref for ChangeDirDialog {
    type Target = ChangeDirDialogMarkup;

    fn deref(&self) -> &ChangeDirDialogMarkup {
        &self.markup
    }
}

impl ChangeDirDialog {
    /// Opened on the working directory: Python's `ChangeDirDialog()`.  Every
    /// component offers one; nav itself opens the dialog with a start.
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        ChangeDirDialog::insert_at(tree, frame, &start, true)
    }

    /// Opened on `start`: Python's `ChangeDirDialog(start=.., hidden=..)`.
    /// `hidden` is the panel's `show_hidden`: whether dot-directories are
    /// listed.
    pub fn insert_at(tree: &mut Tree, frame: Frame, start: &Path, hidden: bool) -> WidgetId {
        let id = tree.insert_building(frame, ChangeDirDialog::build);
        let dialog = tree
            .get_mut::<ChangeDirDialog>(id)
            .expect("a ChangeDirDialog");
        dialog.hidden = hidden;
        let view = dialog.directory_tree;
        let tree_view = tree.get::<TreeView>(view).expect("a TreeView");
        tree_view.root.set(Some(directory_root(hidden)));
        show_path(tree_view.cells(), start);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> ChangeDirDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = ChangeDirDialogMarkup::build(tree, id, base);
        // Three quarters of the screen's width and four fifths of its
        // height, never closer than two columns and one row to its edges,
        // and never less than DOS Navigator's 49 by 17: Python's
        // `modal_width`/`modal_height` lines, which read the root's parent.
        let parent = geometry.parent;
        let size = move |own: fn(&Geometry) -> i32, floor: i32, margin: i32, share: (i32, i32)| {
            move || {
                parent.get().map_or(floor, |container| {
                    let whole = own(&container);
                    floor.max((whole - margin).min(whole * share.0 / share.1))
                })
            }
        };
        markup
            .base
            .modal_width
            .bind(size(|g| g.width.get(), 49, 4, (3, 4)));
        markup
            .base
            .modal_height
            .bind(size(|g| g.height.get(), 17, 2, (4, 5)));
        // Dialog's bottom row and message are not in this layout.
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let selected = tree
            .get::<TreeView>(markup.directory_tree)
            .expect("a TreeView")
            .selected_node;
        markup.base.set_accept(
            move || match selected.get().and_then(|node| path_of(&node)) {
                Some(path) => Answer::of(path),
                None => Answer::CANCEL,
            },
        );
        ChangeDirDialog {
            markup,
            hidden: true,
        }
    }

    /// This dialog's own buttons, which the tab order puts after the tree.
    #[cfg_attr(not(test), allow(dead_code))]
    ///
    /// No `focus_order` of its own: `Dialog` moves its hidden row last, and
    /// these are built after the tree, so they already follow it.
    pub fn buttons_row(&self) -> [WidgetId; 5] {
        [self.pick, self.drive, self.reread, self.mkdir, self.abandon]
    }

    /// The directory under the cursor, as OK answers it.
    pub fn accept(&self) -> Option<PathBuf> {
        self.markup.base.accept().get::<PathBuf>().cloned()
    }

    fn close_with_accept(&mut self, id: WidgetId, tree: &mut Tree) {
        let answer = self.markup.base.accept();
        self.markup.base.close(id, tree, answer);
    }
}

impl ChangeDirDialogEvents for ChangeDirDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.close_with_accept(id, tree);
        true
    }

    /// Enter in the tree is OK.
    async fn on_directory_tree_chosen(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ChosenEvent,
    ) -> bool {
        self.close_with_accept(id, tree);
        true
    }

    /// Read the tree again, keeping the cursor where it was: `Reread`.
    async fn on_reread_click(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        let here = self.accept();
        let view = self.directory_tree;
        let cells = tree.get::<TreeView>(view).expect("a TreeView").cells();
        cells.root.set(Some(directory_root(self.hidden)));
        if let Some(here) = here {
            show_path(cells, &here);
        }
        tree.focus(view);
        true
    }

    async fn on_mkdir_click(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        // Started, not awaited: the MkDir dialog needs the loop this
        // handler holds.
        if let (Some(waker), Some(base)) = (tree.waker(), self.accept()) {
            let _ = tree.spawn(make_directory(
                waker,
                self.directory_tree,
                base,
                self.hidden,
            ));
        }
        true
    }
}

/// Make a directory in `base`, the one under the cursor, and put the cursor
/// of the tree `view` on it.
///
/// As the tree's own `MkDirectory` did: the new directory is made where the
/// tree points, not where any panel is.
async fn make_directory(waker: Waker, view: WidgetId, base: PathBuf, hidden: bool) {
    let Ok(answer) =
        Dialog::execute(&waker, |tree| MkdirDialog::insert(tree, Frame::default())).await
    else {
        return;
    };
    let Some(name) = answer.get::<String>().filter(|name| !name.is_empty()) else {
        return;
    };
    let made = base.join(name);
    if let Err(error) = std::fs::create_dir(&made) {
        cannot_make_directory(&waker, &error).await;
        return;
    }
    waker.call(move |context| {
        let tree = &mut context.tree;
        let Some(tree_view) = tree.get::<TreeView>(view) else {
            return;
        };
        let cells = tree_view.cells();
        cells.root.set(Some(directory_root(hidden)));
        show_path(cells, &made);
        tree.focus(view);
    });
}

impl Widget for ChangeDirDialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        self.markup.base.focus_order(order)
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.unmounting(id, tree);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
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

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        ChangeDirDialogMarkup::TYPE_NAMES.to_vec()
    }
}
