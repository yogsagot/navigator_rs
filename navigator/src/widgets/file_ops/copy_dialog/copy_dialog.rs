//! The handlers behind `copy_dialog.nml`: what it opens on, and what OK
//! means.
//!
//! Everything here is `FILECOPY.PAS`'s `CopyDialog`, the part that ran
//! before the resource was shown and after it closed.  The prompt is built
//! from what was selected; the line opens on the passive panel's directory;
//! the copy mode and options are what they were the last time the dialog was
//! accepted in this session -- DN's `ccCopyMode`/`ccCopyOpt`, which were
//! typed constants and so lasted until Navigator quit, and not a moment
//! longer.  *Remove source* is F6's and never remembered: the key says
//! whether it is ticked.  Cancel needs no handler: `Dialog`'s
//! `on_custom_event` dismisses for any button nobody claimed.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use navkit::application::Waker;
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
use navml::widgets::dialog::radio_buttons::RadioButtons;

use crate::filecopy::{ASK, CopyRequest, MOVE, PRESERVE, expand_user};
use crate::widgets::file_ops::commands::ChooseTarget;
use crate::widgets::manager::panel::DirEntry;
use crate::widgets::tree::change_dir_dialog::change_dir_dialog::ChangeDirDialog;

#[allow(dead_code)]
mod copy_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/copy_dialog/copy_dialog_nml.rs"
    ));
}

pub use copy_dialog_nml::{CopyDialogEvents, CopyDialogMarkup};

thread_local! {
    /// `ccCopyMode` and `ccCopyOpt`: what the last accepted dialog said.  DN
    /// began at *Ask* and nothing ticked; *Preserve attributes* begins ticked
    /// here, because a copy that loses its time stamps surprises on Linux.
    /// The thread's, as `history::shared` is: the application runs on one,
    /// and each test has its own, which is Python's fixture resetting it.
    static SESSION: Cell<(i64, i64)> = const { Cell::new((ASK, PRESERVE)) };
}

/// `Copy file NAME to`, `Copy Directory NAME to`, `Copy 3 files to`.
///
/// DN's `dlFCCopyTo` with the object put in after its first word, and
/// `dlFCMoveOr` in front for F6.  The object is marked so that it is drawn
/// highlighted, as DN's `#0` trick drew it, and a `~` in a name is doubled
/// so that it shows as itself.  DN's double space before *to* after a count
/// was an accident of the spacing, and is not kept.
pub fn prompt_for(entries: &[DirEntry], is_move: bool) -> String {
    let what = match entries {
        [entry] => {
            let kind = if entry.is_dir { "Directory" } else { "file" };
            format!("{kind} ~{}~", escape_caption(&entry.name))
        }
        _ => format!("~{} files~", entries.len()),
    };
    if is_move {
        format!("~R~ename or move {what} to")
    } else {
        format!("~C~opy {what} to")
    }
}

/// `path` with one `/` after it, as Python's `str(path).rstrip("/") + "/"`.
pub fn with_slash(path: &Path) -> String {
    format!("{}/", path.display().to_string().trim_end_matches('/'))
}

/// What the line opens on: `CopyDialog`'s `S4`.
///
/// The other panel's directory when it is somewhere else, with a single
/// file's name after it; F6 on one entry with nowhere else to go opens on
/// the bare name, which renames it in place.  Nothing at all otherwise, as
/// DN left it.
pub fn target_for(
    entries: &[DirEntry],
    here: &Path,
    other: Option<&Path>,
    is_move: bool,
) -> String {
    if let Some(other) = other.filter(|other| *other != here) {
        let mut text = with_slash(other);
        if let [entry] = entries
            && !entry.is_dir
        {
            text.push_str(&entry.name);
        }
        return text;
    }
    match entries {
        [entry] if is_move => entry.name.clone(),
        _ => String::new(),
    }
}

/// *Copy* (F5) or *Rename/move* (F6): where the files go, and how.
pub struct CopyDialog {
    pub markup: CopyDialogMarkup,
    /// The directory the entries are in.
    here: PathBuf,
    /// The panel's `show_hidden`, which the Tree button's directory tree
    /// follows as Alt+T's does.
    hidden: bool,
}

impl std::ops::Deref for CopyDialog {
    type Target = CopyDialogMarkup;

    fn deref(&self) -> &CopyDialogMarkup {
        &self.markup
    }
}

impl CopyDialog {
    /// Nothing selected, in the working directory.  Every component offers
    /// one; nav opens the dialog with [`CopyDialog::insert_for`].
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        CopyDialog::insert_for(tree, frame, &[], &here, None, true, false)
    }

    /// `entries` are the panel's selection in `here`; `other` is the passive
    /// panel's directory.  `hidden` is the panel's `show_hidden`; `is_move`
    /// says F6.
    pub fn insert_for(
        tree: &mut Tree,
        frame: Frame,
        entries: &[DirEntry],
        here: &Path,
        other: Option<&Path>,
        hidden: bool,
        is_move: bool,
    ) -> WidgetId {
        let id = tree.insert_building(frame, CopyDialog::build);
        let dialog = tree.get_mut::<CopyDialog>(id).expect("a CopyDialog");
        dialog.here = here.to_path_buf();
        dialog.hidden = hidden;
        dialog.is_move.set(is_move);
        let (prompt, target, mode, options) = (
            dialog.prompt_caption,
            dialog.target,
            dialog.mode,
            dialog.options,
        );
        tree.get::<Label>(prompt)
            .expect("a Label")
            .text
            .set(prompt_for(entries, is_move));
        // `cmPushName`: every panel somewhere else puts its directory in the
        // history, so the Down arrow offers it.
        if let Some(other) = other.filter(|other| *other != here) {
            history::shared()
                .borrow_mut()
                .add("copy", &with_slash(other));
        }
        let field = tree.get::<Field>(target).expect("a Field");
        let (value, entry) = (field.value, field.entry);
        value.set(target_for(entries, here, other, is_move));
        tree.find::<InputLine>(entry)
            .expect("an InputLine")
            .select_all();
        let (session_mode, session_options) = SESSION.get();
        let radios = tree.find::<RadioButtons>(mode).expect("RadioButtons");
        radios.value.set(session_mode);
        radios.sel.set(session_mode as i32);
        let remembered = session_options & !MOVE;
        let options = tree.find::<CheckBoxes>(options).expect("CheckBoxes");
        options.value.set(if is_move {
            remembered | MOVE
        } else {
            remembered
        });
        let options = options.value;
        let mode = radios.value;
        let sources: Vec<PathBuf> = entries.iter().map(|entry| here.join(&entry.name)).collect();
        let dialog = tree.get_mut::<CopyDialog>(id).expect("a CopyDialog");
        // The request, or a cancel for an empty line -- what Cancel says.
        dialog.markup.base.set_accept(move || {
            let target = value.get().trim().to_string();
            if target.is_empty() {
                return Answer::CANCEL;
            }
            let (mode, options) = (mode.get(), options.get());
            SESSION.set((mode, options));
            Answer::of(CopyRequest {
                sources: sources.clone(),
                target,
                mode,
                options,
                flush: crate::settings::shared()
                    .system
                    .flush_buffers
                    .get_untracked(),
            })
        });
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> CopyDialog {
        let base = Dialog::build(tree, id, geometry);
        let markup = CopyDialogMarkup::build(tree, id, base);
        // Dialog's bottom row and message are not in this layout.
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let entry = tree.get::<Field>(markup.target).expect("a Field").entry;
        tree.get::<Label>(markup.prompt_caption)
            .expect("a Label")
            .link
            .set(Some(entry));
        CopyDialog {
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
    pub fn accept(&self) -> Option<CopyRequest> {
        self.markup.base.accept().get::<CopyRequest>().cloned()
    }

    /// `ExecTree`: *Choose Directory*, started rather than awaited -- the
    /// dialog needs the loop this handler holds.
    fn choose_target(&self, tree: &mut Tree) {
        choose_target_line(tree, self.target, &self.here, self.hidden);
    }
}

/// `ExecTree`: *Choose Directory*, and the `Field` `target`'s line becomes
/// where it points.  Started, not awaited.
///
/// The tree opens on the directory the line names, if there is one, and on
/// `here` otherwise.  Shared with Create symlink, whose line means the same.
pub fn choose_target_line(tree: &mut Tree, target: WidgetId, here: &Path, hidden: bool) {
    let Some(waker) = tree.waker() else {
        return;
    };
    let Some(field) = tree.get::<Field>(target) else {
        return;
    };
    let typed = field.value.get();
    let typed = typed.trim();
    let typed = PathBuf::from(expand_user(if typed.is_empty() { "." } else { typed }));
    let mut start = if typed.is_absolute() {
        typed
    } else {
        here.join(typed)
    };
    while !start.is_dir() {
        match start.parent() {
            Some(parent) if parent != start => start = parent.to_path_buf(),
            _ => break,
        }
    }
    let _ = tree.spawn(choose_target(waker, target, start, hidden));
}

/// Ask *Choose Directory*, and put where it points on the line of the
/// `Field` `target`, selected; the keyboard goes back to the line either way.
async fn choose_target(waker: Waker, target: WidgetId, start: PathBuf, hidden: bool) {
    let answer = Dialog::execute(&waker, move |tree| {
        ChangeDirDialog::insert_at(tree, Frame::default(), &start, hidden)
    })
    .await;
    let chosen = answer
        .ok()
        .and_then(|answer| answer.get::<PathBuf>().cloned());
    waker.call(move |context| {
        let tree = &mut context.tree;
        let Some(field) = tree.get::<Field>(target) else {
            return;
        };
        let (value, entry) = (field.value, field.entry);
        if let Some(chosen) = chosen {
            value.set(with_slash(&chosen));
            tree.find::<InputLine>(entry)
                .expect("an InputLine")
                .select_all();
        }
        tree.focus(entry);
    });
}

impl CopyDialogEvents for CopyDialog {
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

impl Widget for CopyDialog {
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
        CopyDialogMarkup::keys()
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
        CopyDialogMarkup::TYPE_NAMES.to_vec()
    }
}
