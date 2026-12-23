//! The handlers behind `link_dialog.nml`: what it opens on, and what OK
//! means.
//!
//! Seeded as the Copy dialog is -- the other panel's directory, a single
//! file's name after it, that directory in the history -- because a link is
//! most often wanted where a copy would have gone.  *Relative link* is
//! remembered for the session, as Copy's mode and options are.  Cancel needs
//! no handler: `Dialog`'s `on_custom_event` dismisses for any button nobody
//! claimed.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use navkit::commands::Binding;
use navkit::events::{CustomEvent, EventType, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::history;
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::control::escape_caption;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::input_line::InputLine;
use navml::widgets::dialog::label::Label;

use crate::filelink::LinkRequest;
use crate::widgets::file_ops::commands::ChooseTarget;
use crate::widgets::file_ops::copy_dialog::copy_dialog::{
    choose_target_line, target_for, with_slash,
};
use crate::widgets::manager::panel::DirEntry;

#[allow(dead_code)]
mod link_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/link_dialog/link_dialog_nml.rs"
    ));
}

pub use link_dialog_nml::{LinkDialogEvents, LinkDialogMarkup};

/// The check box's bit.
pub const RELATIVE: i64 = 0x01;

thread_local! {
    /// The *Relative link* box as the last accepted dialog left it.  The
    /// thread's, as the Copy dialog's session is.
    static SESSION: Cell<bool> = const { Cell::new(false) };
}

/// `Create symlink to file NAME in`, `… Directory NAME …`, `… 3 files …`.
pub fn prompt_for(entries: &[DirEntry]) -> String {
    let what = match entries {
        [entry] => {
            let kind = if entry.is_dir { "Directory" } else { "file" };
            format!("{kind} ~{}~", escape_caption(&entry.name))
        }
        _ => format!("~{} files~", entries.len()),
    };
    format!("Create ~s~ymlink to {what} in")
}

/// *Create symlink* (Shift+F5): where the links go, and what they hold.
pub struct LinkDialog {
    pub markup: LinkDialogMarkup,
    /// The directory the entries are in.
    here: PathBuf,
    /// The panel's `show_hidden`, for the Tree button's directory tree.
    hidden: bool,
}

impl std::ops::Deref for LinkDialog {
    type Target = LinkDialogMarkup;

    fn deref(&self) -> &LinkDialogMarkup {
        &self.markup
    }
}

impl LinkDialog {
    /// Nothing selected, in the working directory.  Every component offers
    /// one; nav opens the dialog with [`LinkDialog::insert_for`].
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        LinkDialog::insert_for(tree, frame, &[], &here, None, true)
    }

    /// `entries` are the panel's selection in `here`; `other` is the passive
    /// panel's directory; `hidden` is the panel's `show_hidden`.
    pub fn insert_for(
        tree: &mut Tree,
        frame: Frame,
        entries: &[DirEntry],
        here: &Path,
        other: Option<&Path>,
        hidden: bool,
    ) -> WidgetId {
        let id = tree.insert_building(frame, LinkDialog::build);
        let dialog = tree.get_mut::<LinkDialog>(id).expect("a LinkDialog");
        dialog.here = here.to_path_buf();
        dialog.hidden = hidden;
        let (prompt, target, options) = (dialog.prompt_caption, dialog.target, dialog.options);
        tree.get::<Label>(prompt)
            .expect("a Label")
            .text
            .set(prompt_for(entries));
        if let Some(other) = other.filter(|other| *other != here) {
            history::shared()
                .borrow_mut()
                .add("link", &with_slash(other));
        }
        let field = tree.get::<Field>(target).expect("a Field");
        let (value, entry) = (field.value, field.entry);
        value.set(target_for(entries, here, other, false));
        tree.find::<InputLine>(entry)
            .expect("an InputLine")
            .select_all();
        let options = tree.find::<CheckBoxes>(options).expect("CheckBoxes").value;
        options.set(if SESSION.get() { RELATIVE } else { 0 });
        let sources: Vec<PathBuf> = entries.iter().map(|entry| here.join(&entry.name)).collect();
        let dialog = tree.get_mut::<LinkDialog>(id).expect("a LinkDialog");
        // The request, or a cancel for an empty line -- what Cancel says.
        dialog.markup.base.set_accept(move || {
            let target = value.get().trim().to_string();
            if target.is_empty() {
                return Answer::CANCEL;
            }
            let relative = options.get() & RELATIVE != 0;
            SESSION.set(relative);
            Answer::of(LinkRequest {
                sources: sources.clone(),
                target,
                relative,
            })
        });
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> LinkDialog {
        let base = Dialog::build(tree, id, geometry);
        let markup = LinkDialogMarkup::build(tree, id, base);
        // Dialog's bottom row and message are not in this layout.
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let entry = tree.get::<Field>(markup.target).expect("a Field").entry;
        tree.get::<Label>(markup.prompt_caption)
            .expect("a Label")
            .link
            .set(Some(entry));
        LinkDialog {
            markup,
            here: PathBuf::new(),
            hidden: true,
        }
    }

    /// This dialog's own buttons, in their row.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn buttons_row(&self) -> [WidgetId; 4] {
        [self.pick, self.abandon, self.tree_button, self.help]
    }

    /// The request OK answers, or `None` for an empty line.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn accept(&self) -> Option<LinkRequest> {
        self.markup.base.accept().get::<LinkRequest>().cloned()
    }

    fn choose_target(&self, tree: &mut Tree) {
        choose_target_line(tree, self.target, &self.here, self.hidden);
    }
}

impl LinkDialogEvents for LinkDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        Dialog::record_history(id, tree);
        let answer = self.markup.base.accept();
        self.markup.base.close(id, tree, answer);
        true
    }

    async fn on_tree_button_click(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        self.choose_target(tree);
        true
    }
}

impl Widget for LinkDialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn keys(&self) -> Vec<(&'static str, Binding)> {
        LinkDialogMarkup::keys()
    }

    fn handles(&self) -> Vec<EventType> {
        vec![EventType::of::<ChooseTarget>()]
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
        if event.downcast_ref::<ChooseTarget>().is_some() {
            self.choose_target(tree);
            return navkit::handled(true);
        }
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        LinkDialogMarkup::TYPE_NAMES.to_vec()
    }
}
