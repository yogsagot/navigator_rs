//! What `file_dialog.nml` does: DOS Navigator's `TFileDialog`.
//!
//! Python's `navml/widgets/dialog/file_dialog/file_dialog.py`.
//! `GetFileNameDialog` (`DNSTDDLG.PAS`) is the whole contract: a title, what
//! the name line is called, a history, and back comes a full path or
//! nothing.  [`Dialog::execute`] of a [`FileDialog::insert_with`] answers the
//! path as a `String`, or a cancel.
//!
//! **OK is `Valid(cmFileOpen)`.**  The name line is read as `GetFileName`
//! read it -- relative to the directory listed -- and then:
//!
//! * a wildcard lists that directory through it, and the dialog stays up;
//! * a directory is listed, and the dialog stays up;
//! * a name in a directory that exists closes the dialog with it;
//! * anything else is said (`erInvalidDrive`, `erInvalidFileName`).
//!
//! **The lists drive the rest** -- `cmFileFocused`, which DN broadcast and an
//! effect stands for here: whichever list holds the keyboard puts its entry
//! in the name line (a directory as itself, `/` and the wildcard) and in the
//! info pane.  The name line is left alone while it has the keyboard, as
//! `TFileInputLine` ignored the broadcast while selected.
//!
//! **Keys**: Left and Right move between the controls whenever the name line
//! does not have the keyboard, and Tab skips an empty *Files* list, as
//! `TFileDialog.HandleEvent` arranged.  Enter or a double click in a list is
//! OK.  What is recorded in the history is the full path, as `HistoryAdd`
//! recorded `FExpand(S)` -- not the line's text, which `Dialog`'s own
//! recording would keep, so OK here never runs it.
//!
//! `Modal` answers Alt+letter with an instance `KeyEvent` handler on the
//! dialog's node, which a method here could not get in front of, so Left and
//! Right are a handler set over it that calls [`Modal::shortcut_key`] itself,
//! as `AttrDialog`'s Up and Down are.
//!
//! Departures: no drives, no DOS name-and-extension completion from the
//! wildcard, and `*` rather than `*.*` for "everything", which on POSIX
//! would ask for a dot.  The directory listed first is the caller's, where
//! DN's was its current one.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};

use crate::background::Background;
use crate::component::Component;
use crate::history;
use crate::widgets::dialog::button::{Button, ClickEvent};
use crate::widgets::dialog::dialog::{Answer, Dialog};
use crate::widgets::dialog::field::Field;
use crate::widgets::dialog::file_list::file_list::{
    FileInfoPane, FileItem, FileList, ListCells, absolute, normalize, scan,
};
use crate::widgets::dialog::input_line::InputLine;
use crate::widgets::dialog::label::Label;
use crate::widgets::dialog::modal::Modal;
use crate::widgets::dialog::tree_view::ChosenEvent;

mod file_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/file_dialog/file_dialog_nml.rs"
    ));
}

pub use file_dialog_nml::{FileDialogEvents, FileDialogMarkup};

/// What lists everything: DN's `x_x`, `*.*`, less the dot.
pub const EVERYTHING: &str = "*";

pub const INVALID_DIRECTORY: &str = "Invalid drive or directory.";
pub const INVALID_FILE_NAME: &str = "Invalid file name.";

/// `IsWild`: whether `name` is a pattern rather than a name.
pub fn is_wild(name: &str) -> bool {
    name.contains(['*', '?', '['])
}

/// `~` or `~/...` as the home directory, as `Path.expanduser` reads them.
fn expand_user(text: &str) -> String {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => match std::env::var("HOME") {
            Ok(home) => format!("{}{rest}", home.trim_end_matches('/')),
            Err(_) => text.to_string(),
        },
        _ => text.to_string(),
    }
}

/// What a caller says about the dialog: Python's constructor keywords.
#[derive(Debug, Clone)]
pub struct FileDialogSetup {
    /// The title, or the markup's *Open file*.
    pub title: Option<String>,
    /// What the name line is called, its shortcut marked.
    pub label: String,
    /// The history the line drops down and the full path is recorded in;
    /// empty for none.
    pub history_id: String,
    /// The directory listed first, or the working directory.
    pub directory: Option<PathBuf>,
    /// What its files are listed through.
    pub wildcard: String,
    /// Whether dot-files are listed: DN's `ossShowHidden`.
    pub hidden: bool,
    /// The OK button's caption, or the markup's `O~K~`: `fdOpenButton`, the
    /// same `cmFileOpen` under *Open* rather than *OK*.
    pub ok_text: Option<String>,
}

impl Default for FileDialogSetup {
    fn default() -> FileDialogSetup {
        FileDialogSetup {
            title: None,
            label: "~N~ame".to_string(),
            history_id: String::new(),
            directory: None,
            wildcard: EVERYTHING.to_string(),
            hidden: false,
            ok_text: None,
        }
    }
}

/// What a test puts in a read's way: Python's monkeypatched `scan`.  Read on
/// the loop's thread when the read starts, run on the reader's before it.
pub mod hooks {
    use std::cell::RefCell;
    use std::path::Path;
    use std::sync::Arc;

    pub type BeforeScan = Arc<dyn Fn(&Path) + Send + Sync>;

    thread_local! {
        pub static BEFORE_SCAN: RefCell<Option<BeforeScan>> = const { RefCell::new(None) };
    }
}

/// Where a file dialog reads the directories it is taken to.
static READER: Background = Background::new("navml-files", 2);

/// `TFileDialog`: a file's name, typed or picked from the directory it is
/// in.
pub struct FileDialog {
    pub markup: FileDialogMarkup,
    /// The history the full path is recorded in.
    pub history_id: String,
    /// Whether dot-files are listed.
    pub hidden: bool,
    /// The directory listed.
    pub directory: PathBuf,
    /// The wildcard its files are listed through; a cell, since the effect
    /// that fills the name line reads it.
    pub wildcard: Reactive<String>,
    /// The two lists' cells, which a listing writes: the list that asked
    /// may be out of the tree.
    files_cells: ListCells,
    dirs_cells: ListCells,
    /// Counts the reads asked for, so one overtaken by another is dropped.
    reading: Rc<Cell<u64>>,
}

impl std::ops::Deref for FileDialog {
    type Target = FileDialogMarkup;

    fn deref(&self) -> &FileDialogMarkup {
        &self.markup
    }
}

impl FileDialog {
    /// Listing the working directory through `*`: Python's `FileDialog()`.
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        FileDialog::insert_with(tree, frame, FileDialogSetup::default())
    }

    /// The dialog `setup` describes.
    pub fn insert_with(tree: &mut Tree, frame: Frame, setup: FileDialogSetup) -> WidgetId {
        let id = tree.insert_building(frame, FileDialog::build);
        let directory = absolute(
            &setup
                .directory
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default()),
        );
        let dialog = tree.get_mut::<FileDialog>(id).expect("a FileDialog");
        dialog.history_id = setup.history_id.clone();
        dialog.hidden = setup.hidden;
        dialog.directory = directory;
        dialog.wildcard.set(setup.wildcard.clone());
        let (caption, target, pick) = (dialog.caption, dialog.target, dialog.pick);
        if let Some(title) = setup.title {
            dialog.markup.base.modal().title.set(title);
        }
        if let Some(ok_text) = setup.ok_text {
            tree.get::<Button>(pick)
                .expect("a Button")
                .text
                .set(ok_text);
        }
        tree.get::<Label>(caption)
            .expect("a Label")
            .text
            .set(setup.label);
        let field = tree.get::<Field>(target).expect("a Field");
        field.history_id.set(setup.history_id);
        // `FileName^.Data^ := WildCard`, selected as a focused line's text
        // is, so a name typed replaces it.
        field.value.set(setup.wildcard);
        let line = field.entry;
        tree.find::<InputLine>(line)
            .expect("an InputLine")
            .select_all();
        let dialog = tree.get::<FileDialog>(id).expect("a FileDialog");
        dialog.read_now(tree);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FileDialog {
        let base = Dialog::build(tree, id, geometry);
        let markup = FileDialogMarkup::build(tree, id, base);
        // Dialog's bottom row and message are not in this layout.
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let entry = tree.get::<Field>(markup.target).expect("a Field").entry;
        tree.get::<Label>(markup.caption)
            .expect("a Label")
            .link
            .set(Some(entry));
        let files_cells = tree
            .get::<FileList>(markup.files)
            .expect("a FileList")
            .cells();
        let dirs_cells = tree
            .get::<FileList>(markup.dirs)
            .expect("a FileList")
            .cells();
        FileDialog::arrow_keys(tree, id, entry);
        FileDialog {
            markup,
            history_id: String::new(),
            hidden: false,
            directory: PathBuf::new(),
            wildcard: Reactive::new(EVERYTHING.to_string()).named("FileDialog.wildcard"),
            files_cells,
            dirs_cells,
            reading: Rc::default(),
        }
    }

    /// Left and Right move between the controls, but not out of the name
    /// line `entry`; any other key is `Modal`'s Alt+letter walk.
    fn arrow_keys(tree: &mut Tree, id: WidgetId, entry: WidgetId) {
        let line = tree.geometry(entry);
        tree.set_handler::<KeyEvent, _>(id, move |tree, event| {
            Box::pin(async move {
                if !line.is_focused() && event.matches(&["left", "right"]) {
                    tree.focus_next(event.key == "left");
                    return true;
                }
                Modal::shortcut_key(tree, id, event).await
            })
        });
    }

    // -- the lists ----------------------------------------------------------

    /// `ReadDirectory`: both lists again, and the path in the info pane.
    ///
    /// Read on a thread while the application runs, so a directory on a dead
    /// mount does not stop the screen; `then` runs once the lists are filled,
    /// unless another read was asked for meanwhile.  The first read, from
    /// [`FileDialog::insert_with`], is of a directory a panel has just
    /// listed, and is done on the spot, as Python's constructor's is.
    pub fn read_directory(
        &self,
        tree: &mut Tree,
        then: impl FnOnce(&mut Tree, &ListCells) + 'static,
    ) {
        self.reading.set(self.reading.get() + 1);
        let (reading, current) = (self.reading.clone(), self.reading.get());
        let (directory, wildcard, hidden) = (
            self.directory.clone(),
            self.wildcard.get_untracked(),
            self.hidden,
        );
        let (files, dirs) = (self.files_cells, self.dirs_cells);
        let path = tree
            .get::<FileInfoPane>(self.info)
            .expect("a FileInfoPane")
            .path;
        let shown = directory.join(&wildcard).display().to_string();
        let before = hooks::BEFORE_SCAN.with(|hook| hook.borrow().clone());
        READER.run_in(
            tree,
            move || {
                if let Some(before) = before {
                    before(&directory);
                }
                scan(&directory, &wildcard, hidden)
            },
            move |tree, (found_files, found_dirs)| {
                if reading.get() != current {
                    return;
                }
                files.show(found_files);
                dirs.show(found_dirs);
                path.set(shown);
                then(tree, &files);
            },
        );
    }

    /// [`FileDialog::read_directory`] on the spot, with nothing after.
    fn read_now(&self, tree: &Tree) {
        let wildcard = self.wildcard.get_untracked();
        let (files, dirs) = scan(&self.directory, &wildcard, self.hidden);
        self.files_cells.show(files);
        self.dirs_cells.show(dirs);
        tree.get::<FileInfoPane>(self.info)
            .expect("a FileInfoPane")
            .path
            .set(self.directory.join(&wildcard).display().to_string());
    }

    /// What the *Files* list holds now.
    pub fn listed_files(&self) -> Vec<FileItem> {
        self.files_cells.file_items()
    }

    /// This dialog's own buttons.
    pub fn buttons_row(&self) -> [WidgetId; 3] {
        [self.pick, self.abandon, self.helper]
    }

    // -- OK -----------------------------------------------------------------

    /// `GetFileName`: the name line as a full path, relative to the
    /// directory listed.
    pub fn file_name(&self, tree: &Tree) -> PathBuf {
        let text = self.line_text(tree);
        normalize(&self.directory.join(expand_user(&text)))
    }

    /// The name line, trimmed.
    fn line_text(&self, tree: &Tree) -> String {
        tree.get::<Field>(self.target)
            .expect("a Field")
            .value
            .get_untracked()
            .trim()
            .to_string()
    }

    /// `Valid(cmFileOpen)`: a file closes the dialog; a directory or a
    /// wildcard is listed instead, and the dialog stays up.
    pub fn valid(&mut self, tree: &mut Tree) -> bool {
        let path = self.file_name(tree);
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !self.line_text(tree).is_empty() && is_wild(&name) {
            if !parent.is_dir() {
                self.say(tree, INVALID_DIRECTORY);
                return false;
            }
            self.change_to(tree, parent, name);
            return false;
        }
        if path.is_dir() {
            let wildcard = self.wildcard.get_untracked();
            self.change_to(tree, path, wildcard);
            return false;
        }
        if parent.is_dir() {
            return true;
        }
        self.say(tree, INVALID_FILE_NAME);
        false
    }

    /// List `directory` through `wildcard`; the keyboard to the files, or
    /// kept on the directories if it was there or there are no files.
    pub fn change_to(&mut self, tree: &mut Tree, directory: PathBuf, wildcard: String) {
        let in_dirs = tree.geometry(self.dirs).is_focused();
        self.directory = directory;
        self.wildcard.set(wildcard);
        let (dirs, info, files_list) = (self.dirs_cells, self.info, self.files);
        // In the call that fills the lists: the keyboard moves with what is
        // shown, never from an effect after it.
        self.read_directory(tree, move |tree, files| {
            let no_files = files.items.with(Vec::is_empty);
            if in_dirs || no_files {
                if let Some(first) = dirs.file_items().into_iter().next()
                    && let Some(pane) = tree.get::<FileInfoPane>(info)
                {
                    pane.item.set(Some(first));
                }
            } else {
                tree.focus(files_list);
            }
        });
    }

    /// `ErrMsg`, and the name line to be typed again.
    fn say(&self, tree: &mut Tree, message: &'static str) {
        let entry = tree.get::<Field>(self.target).expect("a Field").entry;
        tree.focus(entry);
        if let Some(waker) = tree.waker() {
            let _ = tree.spawn(async move {
                let _ = Dialog::execute(&waker, move |tree| {
                    let id = Dialog::insert(tree, Frame::default());
                    let dialog = tree.get::<Dialog>(id).expect("a Dialog");
                    dialog.modal().title.set("Error".to_string());
                    dialog.prompt.set(message.to_string());
                    dialog.buttons.set("ok".to_string());
                    id
                })
                .await;
            });
        }
    }

    /// `HistoryAdd(HistoryID, FExpand(S))`: the full path, not what was
    /// typed.
    pub fn record_history(&self, tree: &Tree) {
        if !self.history_id.is_empty() {
            let path = self.file_name(tree).display().to_string();
            history::shared().borrow().add(&self.history_id, &path);
        }
    }

    /// What OK answers: the full path.
    pub fn accept(&self, tree: &Tree) -> String {
        self.file_name(tree).display().to_string()
    }

    /// OK, Enter, or a choice in a list.
    fn pick(&mut self, id: WidgetId, tree: &mut Tree) {
        if !self.valid(tree) {
            return;
        }
        self.record_history(tree);
        let answer = self.accept(tree);
        self.markup.base.close(id, tree, Answer::of(answer));
    }
}

impl FileDialogEvents for FileDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.pick(id, tree);
        true
    }

    /// Enter or a double click on a file: OK.
    async fn on_files_chosen(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ChosenEvent,
    ) -> bool {
        self.pick(id, tree);
        true
    }

    /// Enter or a double click on a directory: OK, which lists it.
    async fn on_dirs_chosen(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ChosenEvent,
    ) -> bool {
        self.pick(id, tree);
        true
    }
}

impl Widget for FileDialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    /// Dialog's, less an empty *Files* list, which `Select` refused.
    ///
    /// No reordering of its own: `Dialog` moves its hidden row last, and
    /// this dialog's buttons are built after the lists, so they already
    /// follow them.
    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        let files = self.files;
        let no_files = self.files_cells.items.with(Vec::is_empty);
        self.markup
            .base
            .focus_order(order)
            .into_iter()
            .filter(|&widget| !(no_files && widget == files))
            .collect()
    }

    /// Dialog's, then `cmFileFocused`: whichever list holds the keyboard
    /// puts its entry in the name line and the info pane.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        let lists = [self.files, self.dirs].map(|list| {
            let selected = tree.get::<FileList>(list).expect("a FileList").selected;
            (tree.geometry(list), selected)
        });
        let item = tree
            .get::<FileInfoPane>(self.info)
            .expect("a FileInfoPane")
            .item;
        let value = tree.get::<Field>(self.target).expect("a Field").value;
        let wildcard = self.wildcard;
        tree.effect(id, move || {
            for (geometry, selected) in lists {
                if !geometry.is_focused() {
                    continue;
                }
                let chosen = selected
                    .get()
                    .and_then(|row| row.get::<FileItem>().cloned());
                if let Some(chosen) = chosen {
                    value.set(if chosen.is_dir {
                        format!("{}/{}", chosen.name, wildcard.get_untracked())
                    } else {
                        chosen.name.clone()
                    });
                    item.set(Some(chosen));
                }
                return;
            }
        })
        .named("FileDialog.follow_lists");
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
        FileDialogMarkup::TYPE_NAMES.to_vec()
    }
}
