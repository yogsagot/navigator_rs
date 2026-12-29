//! The handlers behind `edit_window.nml`: saving, and closing with a
//! question.
//!
//! The keys that *edit* are `FileEditor`'s own and reach it first along the
//! focus path; what is here is what concerns the file as a whole.
//!
//! **Closing asks about a changed text**, as `TFileEditor.Valid` did on
//! `cmClose`: *File %s was modified. Save?* with Yes, No and Cancel.  The
//! question is the window's close question
//! ([`Window::set_close_question`]), which the window's close runs as a task
//! -- a handler that waited on the dialog would hold the loop the dialog's
//! keys arrive on -- so Esc, Alt+F3, the close icon, Window > Close all and
//! Alt+X all ask it the same way.

use std::io;
use std::path::{Path, PathBuf};

use navkit::application::Waker;
use navkit::commands::{Binding, Command};
use navkit::database::Value;
use navkit::events::{CustomEvent, DoubleClickEvent, EventType, MouseClickEvent};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::scroll_bar::ScrollEvent;
use navml::widgets::window::Window;

use crate::editor::document::{decode, encode_into};
use crate::editor::save::write_file;
use crate::file_history::{place_window, recorded, window_values};
use crate::filecopy::expand_user;
use crate::models::edit_record::EditRecord;
use crate::models::file_record::FileRecord;
use crate::widgets::editor::commands::{ReadBlock, SaveText, WriteBlock};
use crate::widgets::editor::edit_file_dialog::EditFileDialog;
use crate::widgets::editor::file_editor::FileEditor;
use crate::widgets::manager::panel::panel::error_text;

#[allow(dead_code)]
mod edit_window_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/editor/edit_window/edit_window_nml.rs"
    ));
}

pub use edit_window_nml::{EditWindowEvents, EditWindowMarkup};

/// A file was written: the panels showing its directory re-read it.
///
/// DN's `FileChanged`, which broadcast `cmRereadDir` for the directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSaved {
    pub path: PathBuf,
}

impl CustomEvent for FileSaved {}

/// A file in an editor window: F4, and File > Edit.
pub struct EditWindow {
    pub markup: EditWindowMarkup,
}

impl std::ops::Deref for EditWindow {
    type Target = EditWindowMarkup;

    fn deref(&self) -> &EditWindowMarkup {
        &self.markup
    }
}

impl EditWindow {
    /// An empty, unnamed text.  Every component offers one; Navigator opens
    /// the window on a file with [`EditWindow::insert_for`].
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, EditWindow::build)
    }

    /// `path` in an editor window.
    ///
    /// An error if `path` cannot be read, and no window -- Python's
    /// constructor raising `OSError` -- so the caller can say so before a
    /// window that shows nothing is opened.  With `new`, a file that does not
    /// exist yet is an empty text that saving creates.
    pub fn insert_for(
        tree: &mut Tree,
        frame: Frame,
        path: &Path,
        new: bool,
    ) -> io::Result<WidgetId> {
        let id = tree.insert_building(frame, EditWindow::build);
        let window = tree.get::<EditWindow>(id).expect("an EditWindow");
        let (editor, title) = (window.editor, window.base.title);
        if let Err(error) = EditWindow::editor_of(tree, editor).open(path, new) {
            tree.discard(id);
            return Err(error);
        }
        // `dlEditTitle`: `Edit - ` and the whole name.
        title.set(format!("Edit - {}", path.display()));
        Ok(id)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> EditWindow {
        let base = Window::build(tree, id, geometry);
        let mut markup = EditWindowMarkup::build(tree, id, base);
        let editor = markup.editor;
        let (path, modified) = {
            let on = EditWindow::editor_of(tree, editor);
            (on.path, on.modified)
        };
        // Window > List's line: the title, which already says `Edit - `.
        markup.base.set_list_name(move |_, _| {
            let path = path.get_untracked().unwrap_or_default();
            format!("Edit - {}", path.display())
        });
        markup.base.set_close_question(
            move |_| modified.get_untracked(),
            move |waker| Box::pin(ask_to_close(waker, editor)),
        );
        // The keyboard is handed in when the desktop activates the window,
        // not from `mounted`: that runs inside `Desktop::open`'s `add`, before
        // the desktop has saved which panel the window below had, so closing
        // this one would hand the keyboard to the left panel.
        markup.base.set_take_keyboard(move |tree, _| {
            tree.focus(editor);
        });
        EditWindow { markup }
    }

    // -- the File Edit History ------------------------------------------------

    /// `StoreEditInfo`: this file's record, as the editor is now.
    ///
    /// `&self`, so it can run while the window is out of the tree, as it is
    /// while it unmounts.
    pub fn remember_history(&self, tree: &Tree) {
        let Some(editor) = tree.get::<FileEditor>(self.editor) else {
            return;
        };
        let Some(path) = editor.path.get_untracked() else {
            return;
        };
        if !crate::settings::shared()
            .interface
            .track_editing
            .get_untracked()
        {
            return;
        }
        let number = |value: usize| Value::from(i64::try_from(value).unwrap_or(i64::MAX));
        let mut values = window_values(&self.markup.base).values();
        values.extend([
            ("line", number(editor.line.get_untracked())),
            ("col", number(editor.col.get_untracked())),
            ("top", number(editor.top.get_untracked())),
            ("left", number(editor.left.get_untracked())),
            ("overwrite", editor.overwrite.get_untracked().into()),
            (
                "vertical_blocks",
                editor.vertical_blocks.get_untracked().into(),
            ),
        ]);
        recorded(EditRecord::store(&path, &values));
    }

    /// `EditFile`: put window `id` and its editor back as the record says.
    ///
    /// Called once the window is on its desktop.  A file with no record gets
    /// one now.  The rectangle, scroll and cursor come back only under *Store
    /// editor position*.  A cursor past the end of a text that has since got
    /// shorter lands on its last line, which `ScrollTo` and `Pos` clamped too.
    pub fn recall_history(tree: &mut Tree, id: WidgetId) {
        let Some(window) = tree.get::<EditWindow>(id) else {
            return;
        };
        let editor = EditWindow::editor_of(tree, window.editor).clone();
        let Some(path) = editor.path.get_untracked() else {
            return;
        };
        if !crate::settings::shared()
            .interface
            .track_editing
            .get_untracked()
        {
            return;
        }
        let Some(record) = recorded(EditRecord::find(&path)) else {
            window.remember_history(tree);
            return;
        };
        editor.overwrite.set(record.overwrite);
        editor.vertical_blocks.set(record.vertical_blocks);
        // *Store editor position*: without it the cursor starts at the top, in
        // the window it was given.
        if !crate::settings::shared()
            .interface
            .store_editor_position
            .get_untracked()
        {
            return;
        }
        place_window(tree, id, &record.placement());
        let last = editor.line_count.get_untracked().saturating_sub(1);
        editor
            .top
            .set((record.top.max(0) as u64).min(last as u64) as usize);
        editor.left.set(record.left.max(0) as usize);
        editor.go_column(record.line, record.col);
    }

    fn editor_of(tree: &Tree, editor: WidgetId) -> &FileEditor {
        tree.get::<FileEditor>(editor).expect("a FileEditor")
    }
}

/// F2, and *Yes* when closing: write the file, or say why not.  True when
/// written.  A failure is said, and the text stays changed.
pub async fn save(waker: Waker, editor: WidgetId) -> bool {
    let written = waker
        .ask(move |context| {
            let tree = &mut context.tree;
            let on = tree.get::<FileEditor>(editor)?;
            let path = on.path.get_untracked().unwrap_or_default();
            let result = on.save().map_err(|error| error_text(&error));
            if result.is_ok() {
                // From the window, as Python's `self.emit` is.
                let window = tree.parent(editor).unwrap_or(editor);
                tree.emit_soon(window, FileSaved { path: path.clone() });
            }
            Some((path, result))
        })
        .await
        .flatten();
    let Some((path, result)) = written else {
        return false;
    };
    let Err(reason) = result else {
        return true;
    };
    let _ = Dialog::execute(&waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set("Error".to_string());
        dialog
            .prompt
            .set(format!("Cannot write {}: {reason}", path.display()));
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
    false
}

// -- ^K R and ^K W -------------------------------------------------------------

/// Ask for a file's name, as Shift+F4 does; relative to the edited file's
/// directory, or the working directory for an unnamed text.
///
/// Shift+F4's dialog with its own title and history, where DN had its file
/// dialog (still to come).
async fn block_file(waker: &Waker, editor: WidgetId, title: &'static str) -> Option<PathBuf> {
    let here = waker
        .ask(move |context| {
            let path = context.tree.get::<FileEditor>(editor)?.path.get_untracked();
            Some(path.and_then(|path| path.parent().map(Path::to_path_buf)))
        })
        .await
        .flatten()?;
    let answer = Dialog::execute(waker, move |tree| {
        let id = EditFileDialog::insert(tree, Frame::default());
        tree.find::<Dialog>(id)
            .expect("a Dialog")
            .modal()
            .title
            .set(title.to_string());
        let entry = tree
            .get::<EditFileDialog>(id)
            .expect("an EditFileDialog")
            .entry;
        tree.get::<Field>(entry)
            .expect("a Field")
            .history_id
            .set("blockfile".to_string());
        id
    })
    .await
    .ok()?;
    let name = answer.get::<String>().filter(|name| !name.is_empty())?;
    let here = match here {
        Some(here) => here,
        None => std::env::current_dir().unwrap_or_default(),
    };
    Some(here.join(expand_user(name)))
}

/// An error box saying `message`.
async fn say(waker: &Waker, message: String) {
    let _ = Dialog::execute(waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set("Error".to_string());
        dialog.prompt.set(message);
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
}

/// ^K W: the block to a file, asking before one is replaced.
///
/// The block is read before the name is asked for, as Python's is.
pub async fn write_block(waker: Waker, editor: WidgetId) {
    let Some(data) = waker
        .ask(move |context| {
            let text = context.tree.get::<FileEditor>(editor)?.block_file_text();
            let mut data = Vec::new();
            encode_into(&text, &mut data);
            Some(data)
        })
        .await
        .flatten()
    else {
        return;
    };
    let Some(path) = block_file(&waker, editor, "Write block to file").await else {
        return;
    };
    if path.is_dir() {
        say(&waker, format!("{} is a directory", path.display())).await;
        return;
    }
    if path.exists() {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Ok(answer) = Dialog::execute(&waker, move |tree| {
            let id = Dialog::insert(tree, Frame::default());
            let dialog = tree.get::<Dialog>(id).expect("a Dialog");
            dialog.modal().title.set("Warning".to_string());
            dialog
                .prompt
                .set(format!("File {name} already exists. Overwrite?"));
            dialog.buttons.set("yes-no".to_string());
            id
        })
        .await
        else {
            return;
        };
        if answer.get::<bool>() != Some(&true) {
            return;
        }
    }
    if let Err(error) = write_file(&path, &data) {
        let reason = error_text(&error);
        say(&waker, format!("Cannot write {}: {reason}", path.display())).await;
        return;
    }
    waker.call(move |context| {
        let tree = &mut context.tree;
        // From the window, as Python's `self.emit` is.
        if tree.contains(editor) {
            let window = tree.parent(editor).unwrap_or(editor);
            tree.emit_soon(window, FileSaved { path });
        }
    });
}

/// ^K R: a file's text at the cursor, which the editor marks.
pub async fn read_block(waker: Waker, editor: WidgetId) {
    let Some(path) = block_file(&waker, editor, "Read block from file").await else {
        return;
    };
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(error) => {
            let reason = error_text(&error);
            say(&waker, format!("Cannot read {}: {reason}", path.display())).await;
            return;
        }
    };
    waker.call(move |context| {
        if let Some(on) = context.tree.get::<FileEditor>(editor) {
            on.read_block(&decode(&data));
        }
    });
}

/// `dlQueryModified`: save, lose, or stay open.  True when the window may
/// close.
async fn ask_to_close(waker: Waker, editor: WidgetId) -> bool {
    let name = waker
        .ask(move |context| {
            let path = context.tree.get::<FileEditor>(editor)?.path.get_untracked();
            Some(path.and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            }))
        })
        .await
        .flatten()
        .flatten()
        .unwrap_or_else(|| "Untitled".to_string());
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set("Warning".to_string());
        dialog
            .prompt
            .set(format!("File {name} was modified. Save?"));
        dialog.buttons.set("yes-no-cancel".to_string());
        id
    })
    .await
    else {
        return false;
    };
    match answer.get::<bool>() {
        None => false,
        Some(true) => save(waker, editor).await,
        Some(false) => true,
    }
}

impl EditWindowEvents for EditWindow {
    /// The vertical bar was worked: its value is the cursor's line.
    async fn on_vbar_scroll(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        event: &ScrollEvent,
    ) -> bool {
        let editor = EditWindow::editor_of(tree, self.editor);
        editor.seal();
        editor.go_column(i64::from(event.value), editor.col.get_untracked() as i64);
        true
    }

    async fn on_hbar_scroll(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        event: &ScrollEvent,
    ) -> bool {
        let editor = EditWindow::editor_of(tree, self.editor);
        editor.seal();
        editor.go_column(editor.line.get_untracked() as i64, i64::from(event.value));
        true
    }
}

impl Widget for EditWindow {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.markup.base.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
    }

    /// `TFileEditor.Valid(cmClose)`: the record is written once closing has
    /// been agreed to, which is when the window comes off its desktop.
    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.remember_history(tree);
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
        EditWindowMarkup::keys()
    }

    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<FileSaved>()]
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<SaveText>(),
            EventType::of::<ReadBlock>(),
            EventType::of::<WriteBlock>(),
        ]
    }

    /// ^K W waits for a block.
    fn enables(&self, id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        if (command as &dyn std::any::Any).is::<WriteBlock>() {
            return tree
                .get::<FileEditor>(self.editor)
                .is_some_and(FileEditor::has_block);
        }
        self.markup.base.enables(id, tree, command)
    }

    /// F2: `cmSaveText`, started as a task since a failure shows a dialog;
    /// ^K R and ^K W likewise.
    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.is::<SaveText>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(save(waker, self.editor));
            }
            return handled(true);
        }
        // ^K R and ^K W: tasks, since they ask for a file's name.
        if event.is::<ReadBlock>() || event.is::<WriteBlock>() {
            if let Some(waker) = tree.waker() {
                let editor = self.editor;
                let _ = if event.is::<ReadBlock>() {
                    tree.spawn(read_block(waker, editor))
                } else {
                    tree.spawn(write_block(waker, editor))
                };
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
        EditWindowMarkup::TYPE_NAMES.to_vec()
    }
}
