//! The handlers behind `delete_dialog.nml`: what it asks, and what *Yes*
//! means.
//!
//! *Recursive delete* is remembered for the session, as Copy's mode and
//! options and Create symlink's *Relative link* are, and starts unticked.
//! *Yes* and *No* are `Dialog`'s OK and Cancel, so they need no handler.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::control::escape_caption;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::label::Label;

use crate::fileerase::EraseRequest;
use crate::widgets::manager::panel::DirEntry;

#[allow(dead_code)]
mod delete_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/delete_dialog/delete_dialog_nml.rs"
    ));
}

pub use delete_dialog_nml::DeleteDialogMarkup;

/// The check box's bit.
pub const RECURSIVE: i64 = 0x01;

/// DN's `Cut(S, 40)`: a longer name loses its middle.
pub const NAME_WIDTH: usize = 40;

thread_local! {
    /// The *Recursive delete* box as the last accepted dialog left it.  The
    /// thread's, as the Copy dialog's session is.
    static SESSION: Cell<bool> = const { Cell::new(false) };
}

/// `name`, its middle given up to `...` if it is wider than `width`
/// characters.
pub fn cut(name: &str, width: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= width {
        return name.to_string();
    }
    let head = (width - 3) / 2;
    let tail = width - 3 - head;
    format!(
        "{}...{}",
        chars[..head].iter().collect::<String>(),
        chars[chars.len() - tail..].iter().collect::<String>()
    )
}

/// `file ~NAME~?`, `directory ~NAME~?`, `these ~3 files~?`.
pub fn prompt_for(entries: &[DirEntry]) -> String {
    match entries {
        [entry] => {
            let kind = if entry.is_dir { "directory" } else { "file" };
            format!(
                "{kind} ~{}~?",
                escape_caption(&cut(&entry.name, NAME_WIDTH))
            )
        }
        _ => format!("these ~{} files~?", entries.len()),
    }
}

/// *Delete* (F8, Del): whether, and whether into non-empty directories.
pub struct DeleteDialog {
    pub markup: DeleteDialogMarkup,
}

impl std::ops::Deref for DeleteDialog {
    type Target = DeleteDialogMarkup;

    fn deref(&self) -> &DeleteDialogMarkup {
        &self.markup
    }
}

impl DeleteDialog {
    /// Nothing selected, in the working directory.  Every component offers
    /// one; nav opens the dialog with [`DeleteDialog::insert_for`].
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        DeleteDialog::insert_for(tree, frame, &[], &here)
    }

    /// `entries` are the panel's selection in `here`.
    pub fn insert_for(
        tree: &mut Tree,
        frame: Frame,
        entries: &[DirEntry],
        here: &Path,
    ) -> WidgetId {
        let id = tree.insert_building(frame, DeleteDialog::build);
        let dialog = tree.get::<DeleteDialog>(id).expect("a DeleteDialog");
        let (prompt, options) = (dialog.prompt_caption, dialog.options);
        tree.get::<Label>(prompt)
            .expect("a Label")
            .text
            .set(prompt_for(entries));
        let options = tree.find::<CheckBoxes>(options).expect("CheckBoxes").value;
        options.set(if SESSION.get() { RECURSIVE } else { 0 });
        let sources: Vec<PathBuf> = entries.iter().map(|entry| here.join(&entry.name)).collect();
        let dialog = tree.get_mut::<DeleteDialog>(id).expect("a DeleteDialog");
        dialog.markup.base.set_accept(move || {
            let recursive = options.get() & RECURSIVE != 0;
            SESSION.set(recursive);
            Answer::of(EraseRequest {
                sources: sources.clone(),
                recursive,
            })
        });
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> DeleteDialog {
        let base = Dialog::build(tree, id, geometry);
        let markup = DeleteDialogMarkup::build(tree, id, base);
        tree.geometry(markup.base.message).visible.set(false);
        // `mfYesNoConfirm`: Yes and No, where No is Cancel's answer.
        for (button, text) in [(markup.base.ok, "~Y~es"), (markup.base.cancel, "~N~o")] {
            let caption = tree.get::<Button>(button).expect("a Button").text;
            caption.unbind();
            caption.set(text.to_string());
        }
        DeleteDialog { markup }
    }

    /// The request *Yes* answers.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn accept(&self) -> Option<EraseRequest> {
        self.markup.base.accept().get::<EraseRequest>().cloned()
    }
}

impl Widget for DeleteDialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    /// *Yes* first, as the message box's focus was, and the box after the
    /// buttons.
    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        let mut order: Vec<WidgetId> = self
            .markup
            .base
            .focus_order(order)
            .into_iter()
            .filter(|&id| id != self.options)
            .collect();
        order.push(self.options);
        order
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
        DeleteDialogMarkup::TYPE_NAMES.to_vec()
    }
}
