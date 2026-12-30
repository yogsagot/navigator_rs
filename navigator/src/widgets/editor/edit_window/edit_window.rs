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

use std::cell::Cell;
use std::fs::{OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use navkit::application::Waker;
use navkit::commands::{Binding, Command};
use navkit::database::Value;
use navkit::events::{CustomEvent, DoubleClickEvent, EventType, MouseClickEvent};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::file_dialog::{FileDialog, FileDialogSetup};
use navml::widgets::dialog::scroll_bar::ScrollEvent;
use navml::widgets::window::Window;

use crate::commands::PrintFile;
use crate::editor::document::{
    Code, Document, ENCODE_STEP, Pos, READ_CHUNK, encode_into, encode_lines, read_text,
};
use crate::editor::save::write_chunks;
use crate::editor::search::{SearchData, search_data};
use crate::file_history::{place_window, recorded, window_values};
use crate::fileerase::writable;
use crate::models::edit_record::EditRecord;
use crate::models::file_record::FileRecord;
use crate::printing::Spooler;
use crate::widgets::editor::commands::{
    AsciiTable, BlockRead, BlockWrite, ContSearch, GotoLineNumber, LoadText, PrintBlock, Replace,
    ReverseSearch, SaveAll, SaveText, SaveTextAs, SetMargins, StartSearch,
};
use crate::widgets::editor::file_editor::{FileEditor, InfoLine};
use crate::widgets::editor::find_dialog::{FindChoice, FindDialog};
use crate::widgets::editor::goto_line_dialog::GotoLineDialog;
use crate::widgets::editor::loading::{load_document, read_in_background, write_in_background};
use crate::widgets::editor::margins_dialog::MarginsDialog;
use crate::widgets::editor::margins_dialog::margins_dialog::Margins;
use crate::widgets::editor::replace_query::{ReplaceChoice, ReplaceQuery};
use crate::widgets::manager::panel::panel::error_text;
use crate::widgets::shell::ascii_chart::AsciiChart;
use crate::widgets::shell::char_table::char_table::glyph;
use crate::widgets::{Manager, Shell};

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
    /// SmartPad's window (`crate::smartpad`): its own title, no edit history,
    /// and saved without a question on the way out.  Shared with the close
    /// question, which must be `Send`.
    smartpad: Arc<AtomicBool>,
    /// `ReplaceAll`: whether the last Replace was *Change all*, which
    /// Shift+F7 keeps.  Shared with the search's task.
    replace_all: Rc<Cell<bool>>,
    /// One save at a time: a second F2, or *Yes* to *Save?* while one is
    /// still writing, waits for it and then writes what the text is then.
    /// An `Arc`, since the task that saves fetches it through `Waker::ask`.
    saving: Arc<tokio::sync::Mutex<()>>,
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
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn insert_for(
        tree: &mut Tree,
        frame: Frame,
        path: &Path,
        new: bool,
    ) -> io::Result<WidgetId> {
        EditWindow::insert_with(tree, frame, path, new, false)
    }

    /// [`EditWindow::insert_for`], SmartPad's window when `smartpad`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn insert_with(
        tree: &mut Tree,
        frame: Frame,
        path: &Path,
        new: bool,
        smartpad: bool,
    ) -> io::Result<WidgetId> {
        let id = tree.insert_building(frame, EditWindow::build);
        let window = tree.get::<EditWindow>(id).expect("an EditWindow");
        window.smartpad.store(smartpad, Ordering::Relaxed);
        let (editor, title) = (window.editor, window.base.title);
        if let Err(error) = EditWindow::editor_of(tree, editor).open(path, new) {
            tree.discard(id);
            return Err(error);
        }
        title.set(EditWindow::title_for(smartpad, path));
        Ok(id)
    }

    /// The window on `document`, already read from `path` on a thread
    /// (`widgets::editor::loading`): it reads nothing itself.
    pub fn insert_on(
        tree: &mut Tree,
        frame: Frame,
        path: &Path,
        document: Document,
        smartpad: bool,
    ) -> WidgetId {
        let id = tree.insert_building(frame, EditWindow::build);
        let window = tree.get::<EditWindow>(id).expect("an EditWindow");
        window.smartpad.store(smartpad, Ordering::Relaxed);
        let (editor, title) = (window.editor, window.base.title);
        EditWindow::editor_of(tree, editor).use_document(path, document);
        title.set(EditWindow::title_for(smartpad, path));
        id
    }

    /// `dlEditTitle` -- `Edit - ` and the whole name -- or SmartPad's own.
    pub fn title_for(smartpad: bool, path: &Path) -> String {
        let prefix = if smartpad {
            "SmartPad(TM) - "
        } else {
            "Edit - "
        };
        format!("{prefix}{}", path.display())
    }

    /// Whether this is SmartPad's window.
    pub fn is_smartpad(&self) -> bool {
        self.smartpad.load(Ordering::Relaxed)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> EditWindow {
        let base = Window::build(tree, id, geometry);
        let mut markup = EditWindowMarkup::build(tree, id, base);
        let editor = markup.editor;
        // The info line's clicks are the editor's (Python's `parent.editor`).
        if let Some(info) = tree.get_mut::<InfoLine>(markup.info) {
            info.file_editor = Some(editor);
        }
        let (path, modified) = {
            let on = EditWindow::editor_of(tree, editor);
            (on.path, on.modified)
        };
        let smartpad = Arc::new(AtomicBool::new(false));
        // Window > List's line: the title, which already says `Edit - `.
        let named = smartpad.clone();
        markup.base.set_list_name(move |_, _| {
            let path = path.get_untracked().unwrap_or_default();
            EditWindow::title_for(named.load(Ordering::Relaxed), &path)
        });
        let asking = smartpad.clone();
        markup.base.set_close_question(
            move |_| modified.get_untracked(),
            move |waker| Box::pin(ask_to_close(waker, editor, asking.load(Ordering::Relaxed))),
        );
        // The keyboard is handed in when the desktop activates the window,
        // not from `mounted`: that runs inside `Desktop::open`'s `add`, before
        // the desktop has saved which panel the window below had, so closing
        // this one would hand the keyboard to the left panel.
        markup.base.set_take_keyboard(move |tree, _| {
            tree.focus(editor);
        });
        EditWindow {
            markup,
            smartpad,
            replace_all: Rc::default(),
            saving: Arc::default(),
        }
    }

    // -- the File Edit History ------------------------------------------------

    /// `StoreEditInfo`: this file's record, as the editor is now -- never
    /// SmartPad's (`not SmartPad and ... StoreEditInfo`).
    ///
    /// `&self`, so it can run while the window is out of the tree, as it is
    /// while it unmounts.
    pub fn remember_history(&self, tree: &Tree) {
        if self.is_smartpad() {
            return;
        }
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
            ("marks", editor.markers_text().into()),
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
        // The markers are the text's, not the window's place: back whatever
        // *Store editor position* says, as `fMarks` came back.
        editor.restore_markers(&record.marks);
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
/// written.  A failure is said, and the text stays changed; *Cancel* on
/// *Writing file* leaves it changed too.
pub async fn save(waker: Waker, editor: WidgetId) -> bool {
    let Some((path, smartpad)) = waker
        .ask(move |context| {
            let tree = &context.tree;
            let path = tree.get::<FileEditor>(editor)?.path.get_untracked();
            let window = tree.parent(editor).unwrap_or(editor);
            let smartpad = tree
                .get::<EditWindow>(window)
                .is_some_and(EditWindow::is_smartpad);
            Some((path, smartpad))
        })
        .await
        .flatten()
    else {
        return false;
    };
    let written = match &path {
        Some(path) => write(&waker, editor, path.clone(), create_backup())
            .await
            .map_err(|error| error_text(&error)),
        None => Err("no file name".to_string()),
    };
    let path = path.unwrap_or_default();
    match written {
        Ok(true) => {
            if !smartpad {
                // `FileChanged`, which SmartPad's own file never set off --
                // from the window, as Python's `self.emit` is, if it is
                // still open.
                waker.call(move |context| emit_saved(&mut context.tree, editor, path));
            }
            true
        }
        Ok(false) => false,
        Err(reason) => {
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
    }
}

/// The Editor setup's *Create backup files*.
fn create_backup() -> bool {
    crate::settings::shared()
        .editor
        .create_backup
        .get_untracked()
}

/// `FileSaved` from the editor's window, if it is still open on the
/// desktop.
fn emit_saved(tree: &mut Tree, editor: WidgetId, path: PathBuf) {
    if !tree.contains(editor) {
        return;
    }
    let window = tree.parent(editor).unwrap_or(editor);
    if tree.parent(window).is_some() {
        tree.emit_soon(window, FileSaved { path });
    }
}

/// The text to `path`, on a thread: DN's `SaveFile` behind `WriteMsg`.
///
/// The text is taken as it is when the write starts; what is typed while it
/// runs is not in the file, and leaves the text changed.  *Writing file*
/// comes up if it takes a while, and *Cancel* there leaves the file as it
/// was.  True once written, false if cancelled.  `backup` keeps the old file
/// as `NAME.bak`: only F2 asks for one, as only `SaveFile` made one
/// (`CheckForOver`'s, behind Save as and ^K W, ran when the file did not
/// exist, and so never had one to make).
async fn write(waker: &Waker, editor: WidgetId, path: PathBuf, backup: bool) -> io::Result<bool> {
    let lock = waker
        .ask(move |context| {
            let tree = &context.tree;
            let window = tree.parent(editor)?;
            Some(tree.get::<EditWindow>(window)?.saving.clone())
        })
        .await
        .flatten();
    let _held = match &lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    let Some((lines, endings, point)) = waker
        .ask(move |context| Some(context.tree.get::<FileEditor>(editor)?.snapshot()))
        .await
        .flatten()
    else {
        return Ok(false);
    };
    let total = lines.len() as i64;
    let result = write_in_background(
        waker,
        move |job| {
            write_chunks(
                &path,
                encode_lines(&lines, &endings, Some(job), ENCODE_STEP),
                Some(job),
                backup,
            )
        },
        total,
    )
    .await;
    // `LockFile` again, written or not: a save renames a new file over the
    // one locked, and the lock goes with that.
    waker
        .ask(move |context| {
            if let Some(on) = context.tree.get::<FileEditor>(editor) {
                on.lock_file();
            }
        })
        .await;
    let written = result?;
    if written {
        waker
            .ask(move |context| {
                if let Some(on) = context.tree.get::<FileEditor>(editor) {
                    on.saved(point);
                }
            })
            .await;
    }
    Ok(written)
}

/// Put a file's mode back after a write that had to make it writable;
/// a failure is no failure of the write.
fn restore_mode(path: &Path, restore: Option<u32>) {
    if let Some(mode) = restore {
        let _ = std::fs::set_permissions(path, Permissions::from_mode(mode & 0o7777));
    }
}

// -- ^K R and ^K W -------------------------------------------------------------

/// The history DN's ^K R and ^K W shared, `hsEditPasteFrom`.
pub const BLOCK_FILE_HISTORY: &str = "edit_paste_from";

/// `GetFileNameDialog`: DN's file dialog, with OK (or `ok_text`) and Help;
/// the full path chosen, or none.
///
/// It lists the active panel's directory first, which was DN's current one;
/// without a file manager, the edited file's.  Dot-files are listed as the
/// System setup's *Show hidden files* says.
async fn ask_file(
    waker: &Waker,
    editor: WidgetId,
    title: &'static str,
    label: &'static str,
    history_id: &'static str,
    ok_text: Option<&'static str>,
) -> Option<PathBuf> {
    let answer = Dialog::execute(waker, move |tree| {
        let mut directory = tree
            .get::<FileEditor>(editor)
            .and_then(|on| on.path.get_untracked())
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let manager = tree
            .root()
            .and_then(|root| tree.get::<Shell>(root))
            .and_then(|shell| shell.active_manager(tree));
        if let Some(manager) = manager.and_then(|manager| tree.get::<Manager>(manager)) {
            directory = Some(manager.active_path());
        }
        let setup = FileDialogSetup {
            title: Some(title.to_string()),
            label: label.to_string(),
            history_id: history_id.to_string(),
            directory,
            hidden: crate::settings::shared().system.show_hidden.get_untracked(),
            ok_text: ok_text.map(str::to_string),
            ..FileDialogSetup::default()
        };
        FileDialog::insert_with(tree, Frame::default(), setup)
    })
    .await
    .ok()?;
    let name = answer.get::<String>().filter(|name| !name.is_empty())?;
    Some(PathBuf::from(name))
}

/// ^K R and ^K W's name, in the history they shared, `hsEditPasteFrom`.
async fn block_file(
    waker: &Waker,
    editor: WidgetId,
    title: &'static str,
    label: &'static str,
) -> Option<PathBuf> {
    ask_file(waker, editor, title, label, BLOCK_FILE_HISTORY, None).await
}

/// `CheckForOver`: whether `path` may be written, and how.
///
/// Nothing to ask for a file that is not there.  One that is, is *OK to
/// overwrite it?* -- with *Append* beside Yes where `append` allows it, else
/// Yes and Cancel -- and a read-only one *Modify it anyway?* as well, its
/// mode lifted for the write and handed back to be put back after.  Answers
/// `(append, mode)`, or None for Cancel.
async fn check_for_over(waker: &Waker, path: &Path, append: bool) -> Option<(bool, Option<u32>)> {
    if !path.exists() {
        return Some((false, None));
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let prompt = format!("File {name}\nalready exists.\nOK to overwrite it?");
    let (buttons, no) = if append {
        ("yes-no-cancel", "A~p~pend")
    } else {
        ("yes-no", "Cancel")
    };
    let replace = *ask(waker, "Warning", prompt, buttons, Some(no))
        .await
        .get::<bool>()?;
    if !replace && !append {
        return None;
    }
    let mut restore = None;
    if !writable(path) {
        let prompt = format!("File {name}\nis marked as Read-Only.\nModify it anyway?");
        if ask(waker, "Warning", prompt, "ok-cancel", None)
            .await
            .get::<bool>()
            != Some(&true)
        {
            return None;
        }
        let made_writable = std::fs::metadata(path).and_then(|metadata| {
            let mode = metadata.permissions().mode();
            std::fs::set_permissions(path, Permissions::from_mode(mode | 0o200))?;
            Ok(mode)
        });
        match made_writable {
            Ok(mode) => restore = Some(mode),
            Err(error) => {
                let reason = error_text(&error);
                say(waker, format!("Cannot write {}: {reason}", path.display())).await;
                return None;
            }
        }
    }
    Some((!replace, restore))
}

/// An error box saying `message`.
pub(crate) async fn say(waker: &Waker, message: String) {
    tell(waker, "Error", message).await;
}

/// A `title` box saying `message`, with OK.
async fn tell(waker: &Waker, title: &'static str, message: String) {
    let _ = Dialog::execute(waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set(title.to_string());
        dialog.prompt.set(message);
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
}

/// A `title` box asking `prompt` with `buttons`; `no`, if given, the No
/// button's caption.
pub(crate) async fn ask(
    waker: &Waker,
    title: &'static str,
    prompt: String,
    buttons: &'static str,
    no: Option<&'static str>,
) -> Answer {
    Dialog::execute(waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set(title.to_string());
        dialog.prompt.set(prompt);
        dialog.buttons.set(buttons.to_string());
        if let Some(no) = no {
            let button = dialog.no;
            tree.get::<Button>(button)
                .expect("a Button")
                .text
                .set(no.to_string());
        }
        id
    })
    .await
    .unwrap_or(Answer::CANCEL)
}

/// ^K W, `BlockWrite`: the block to a file.
///
/// An existing file is `CheckForOver`'s question -- *Yes* replaces it,
/// *Append* adds to its end, *Cancel* writes nothing -- and a read-only one
/// is asked about again before it is changed, its mode put back once
/// written, as `SetFileAttr` did.  The directory written to is re-read in
/// every panel showing it (`cmRereadDir`).  The block is read before the
/// name is asked for, as Python's is.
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
    let Some(path) = block_file(&waker, editor, "Copy block to", "File ~N~ame").await else {
        return;
    };
    let Some((append, restore)) = check_for_over(&waker, &path, true).await else {
        return;
    };
    let target = path.clone();
    let written = write_in_background(
        &waker,
        move |job| {
            if append {
                // One write: all of it, or none.
                job.set_cancellable(false);
                crate::editor::lock::refuse_if_locked(&target)?;
                OpenOptions::new()
                    .append(true)
                    .open(&target)
                    .and_then(|mut file| file.write_all(&data))?;
                Ok(())
            } else {
                write_chunks(&target, std::iter::once(data), Some(job), false)
            }
        },
        0,
    )
    .await;
    restore_mode(&path, restore);
    match written {
        Err(error) => {
            let reason = error_text(&error);
            say(&waker, format!("Cannot write {}: {reason}", path.display())).await;
        }
        Ok(false) => {}
        Ok(true) => waker.call(move |context| emit_saved(&mut context.tree, editor, path)),
    }
}

/// ^K R, `BlockRead`: a file's text at the cursor, which the editor marks.
pub async fn read_block(waker: Waker, editor: WidgetId) {
    let Some(path) = block_file(&waker, editor, "Paste from File", "~P~aste from").await else {
        return;
    };
    let source = path.clone();
    let text = match read_in_background(
        &waker,
        move |job, budget| read_text(&source, Some(job), READ_CHUNK, budget),
        "Reading file",
    )
    .await
    {
        Ok(Some(text)) => text,
        Ok(None) => return,
        Err(error) => {
            let reason = error_text(&error);
            say(&waker, format!("Cannot read {}: {reason}", path.display())).await;
            return;
        }
    };
    waker.call(move |context| {
        if let Some(on) = context.tree.get::<FileEditor>(editor) {
            on.read_block(&text);
        }
    });
}

// -- F7: find and replace -------------------------------------------------------

/// `StartSearch`: *Find* or *Replace*, then the search from where *Origin*
/// says.
///
/// *Entire scope* starts from the text's start, or its end searching
/// backward, and the cursor goes back where it was if nothing is found.
pub async fn start_search(
    waker: Waker,
    editor: WidgetId,
    replace: bool,
    replace_all: Rc<Cell<bool>>,
) {
    let Some(word) = waker
        .ask(move |context| Some(context.tree.get::<FileEditor>(editor)?.word_at_cursor()))
        .await
        .flatten()
    else {
        return;
    };
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        FindDialog::insert_with(tree, Frame::default(), &word, replace)
    })
    .await
    else {
        return;
    };
    let Some(&choice) = answer.get::<FindChoice>() else {
        return;
    };
    replace_all.set(replace && choice == FindChoice::All);
    let data = search_data();
    let at = if data.from_cursor {
        None
    } else if data.backward {
        waker
            .ask(move |context| Some(context.tree.get::<FileEditor>(editor)?.text_end()))
            .await
            .flatten()
    } else {
        Some(Pos::new(0, 0))
    };
    search(waker, editor, replace_all, false, at).await;
}

/// The steps of a search from `at` that ask nothing: each match found and
/// shown, and where a replacement made unasked ended, if one was.
///
/// Stops at the first match of a plain search, at a match to ask about (its
/// end None), after one replacement unless `every`, and when nothing more is
/// found.
fn steps_from(
    on: &FileEditor,
    mut at: Pos,
    data: &SearchData,
    backward: bool,
    prompt: bool,
    every: bool,
) -> Vec<((Pos, Pos), Option<Pos>)> {
    let mut steps = Vec::new();
    while let Some(found) = on.find(at, data, backward) {
        on.show_found(found, backward);
        let Some(new) = data.new.as_deref().filter(|_| !prompt) else {
            steps.push((found, None));
            break;
        };
        let end = on.replace_found(found, new);
        at = if backward { found.0 } else { end };
        on.go_to(at);
        steps.push((found, Some(end)));
        if !every {
            break;
        }
    }
    steps
}

/// `TFileEditor.Search`: from `at` (else the cursor), with the last search.
///
/// A plain search stops at the first match.  A replacement asks each time
/// while *Prompt on replace* is ticked -- *All* stops the asking -- and goes
/// on only for *Change all*.  Nothing found says so; replacements made
/// unasked are counted.  True when something was found.
pub async fn search(
    waker: Waker,
    editor: WidgetId,
    replace_all: Rc<Cell<bool>>,
    reverse: bool,
    at: Option<Pos>,
) -> bool {
    let data = search_data();
    let backward = data.backward != reverse;
    let asked = data.clone();
    let Some((here, start)) = waker
        .ask(move |context| {
            let on = context.tree.get::<FileEditor>(editor)?;
            if asked.text.is_empty() || (asked.selected && !on.has_block()) {
                return None;
            }
            let here = on.place();
            // `if SearchOnDisplay then Search`: with the last match still
            // lit, a search the other way starts from its far side, not into
            // it.
            let start = at.unwrap_or_else(|| match on.found_on_display() {
                Some((first, last)) => {
                    if backward {
                        first
                    } else {
                        last
                    }
                }
                None => here,
            });
            Some((here, start))
        })
        .await
        .flatten()
    else {
        return false;
    };
    let (mut every, mut prompt) = (replace_all.get(), data.prompt);
    let (mut at, mut found_any, mut made) = (start, false, 0);
    loop {
        // Every step that asks nothing runs in one call on the loop, as
        // Python's runs without a pause; out here only for a question.
        let stepping = data.clone();
        let Some(steps) = waker
            .ask(move |context| {
                let on = context.tree.get::<FileEditor>(editor)?;
                Some(steps_from(on, at, &stepping, backward, prompt, every))
            })
            .await
            .flatten()
        else {
            return found_any;
        };
        let Some(&(found, replaced)) = steps.last() else {
            break;
        };
        found_any = true;
        made += steps.iter().filter(|(_, end)| end.is_some()).count();
        if replaced.is_some() {
            // Replaced unasked: `steps_from` stopped because nothing more
            // was to be done.
            break;
        }
        let Some(new) = data.new.clone() else {
            return true;
        };
        let Ok(answer) =
            Dialog::execute(&waker, |tree| ReplaceQuery::insert(tree, Frame::default())).await
        else {
            return true;
        };
        let Some(&choice) = answer.get::<ReplaceChoice>() else {
            return true;
        };
        if choice == ReplaceChoice::No {
            at = if backward { found.0 } else { found.1 };
        } else {
            if choice == ReplaceChoice::All {
                (every, prompt) = (true, false);
            }
            let end = waker
                .ask(move |context| {
                    let on = context.tree.get::<FileEditor>(editor)?;
                    let end = on.replace_found(found, &new);
                    on.go_to(if backward { found.0 } else { end });
                    Some(end)
                })
                .await
                .flatten()
                .unwrap_or(found.1);
            at = if backward { found.0 } else { end };
            if !prompt {
                made += 1;
            }
        }
        if !every {
            break;
        }
    }
    if !found_any {
        waker.call(move |context| {
            if let Some(on) = context.tree.get::<FileEditor>(editor) {
                on.go_to(here);
            }
        });
        say(&waker, "Search string not found".to_string()).await;
        return false;
    }
    if made > 0 {
        tell(&waker, "Information", format!("{made} replaces made")).await;
    }
    true
}

// -- Alt+G -------------------------------------------------------------------

/// `GotoLine`: *Goto Line*, then the cursor to the line given, if one was.
pub async fn goto_line(waker: Waker, editor: WidgetId) {
    let answer = Dialog::execute(&waker, |tree| {
        GotoLineDialog::insert(tree, Frame::default())
    })
    .await;
    let Some(number) = answer.ok().and_then(|answer| answer.get::<u64>().copied()) else {
        return;
    };
    waker.call(move |context| {
        if let Some(found) = context.tree.get::<FileEditor>(editor) {
            found.go_to_line(number);
        }
    });
}

// -- Paragraph > Margins -----------------------------------------------------

/// `SetFormat`: *Format Margins* for this editor's margins and indent.
pub async fn set_margins(waker: Waker, editor: WidgetId) {
    let Some(Some(margins)) = waker
        .ask(move |context| {
            context
                .tree
                .get::<FileEditor>(editor)
                .map(|found| found.margins.get())
        })
        .await
    else {
        return;
    };
    let answer = Dialog::execute(&waker, move |tree| {
        MarginsDialog::insert_with(tree, Frame::default(), margins)
    })
    .await;
    let Some(margins) = answer
        .ok()
        .and_then(|answer| answer.get::<Margins>().copied())
    else {
        return;
    };
    waker.call(move |context| {
        if let Some(found) = context.tree.get::<FileEditor>(editor) {
            found.margins.set(margins);
        }
    });
}

// -- Ctrl+P: the character table ---------------------------------------------

/// `ASCIITable`, then `InputChar`: the character picked typed at the cursor.
///
/// Typed as the chart shows it -- the VGA's glyph, `│` for 179 and `☺` for
/// 1 -- the text being Unicode where DN's was bytes; 0, whose glyph is a
/// blank, is a NUL.
pub async fn ascii_table(waker: Waker, editor: WidgetId) {
    let answer = Dialog::execute(&waker, |tree| AsciiChart::insert(tree, Frame::default())).await;
    let Some(code) = answer.ok().and_then(|answer| answer.get::<u8>().copied()) else {
        return;
    };
    waker.call(move |context| {
        context.tree.focus(editor);
        if let Some(found) = context.tree.get::<FileEditor>(editor) {
            let typed = if code == 0 { '\0' } else { glyph(code) };
            found.type_text(&[Code::of(typed)]);
        }
    });
}

// -- ^K P / Shift+F8 and F8 ---------------------------------------------------

/// `Print(On)` (`EDITOR.PAS`), Shift+F8: the block, as `GetSelection` gave
/// it; or `Print(Off)`, F8: the whole text as it stands, saved or not --
/// what the editor holds, `FileLines`, not what is on disk.  A text ending in
/// a line break has no empty line after it to print.
pub async fn print(waker: Waker, editor: WidgetId, block: bool) {
    let Some(lines) = waker
        .ask(move |context| {
            let on = context.tree.get::<FileEditor>(editor)?;
            if block {
                return Some(on.block_lines());
            }
            let mut lines = on.text_lines();
            if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
                lines.pop();
            }
            Some(lines)
        })
        .await
        .flatten()
    else {
        return;
    };
    print_lines(&waker, lines).await;
}

/// `Print`: *Print N lines?* (`dlED_PrintQuery`), then `lines` to the
/// printer.
///
/// The spooler stands for DN's print manager ([`crate::printing`]); a line
/// ends in LF rather than DN's CR LF, which is what it expects.  A spooler
/// that refuses -- no printer, no default destination -- says why.
async fn print_lines(waker: &Waker, lines: Vec<crate::editor::document::Text>) {
    if lines.is_empty() {
        return;
    }
    let count = lines.len();
    let plural = if count != 1 { "s" } else { "" };
    let prompt = format!("Print {count} line{plural}?");
    if ask(waker, "Confirmation", prompt, "yes-no", None)
        .await
        .get::<bool>()
        != Some(&true)
    {
        return;
    }
    let mut data = Vec::new();
    for line in &lines {
        encode_into(line, &mut data);
        data.push(b'\n');
    }
    let spooler = Spooler::new();
    let problem = spooler
        .run_off_loop(move |spooler| spooler.spool(&data))
        .await
        .flatten();
    if let Some(problem) = problem {
        say(waker, format!("Cannot print: {problem}")).await;
    }
}

// -- Ctrl+F2 -------------------------------------------------------------------

/// `cmSaveAll`: `GlobalMessage(evCommand, cmSaveText)`, every editor saving.
///
/// `editors` are every editor window's on the desktop, the window the command
/// came from first and the rest front to back, each saving as F2 does and
/// saying why if it cannot -- the others go on.  A departure: only a text that
/// has changed is written, where DN's `SaveFile` rewrote every one, unchanged
/// or not, and moved each file's time for nothing.
pub async fn save_all(waker: Waker, editors: Vec<WidgetId>) {
    for editor in editors {
        let modified = waker
            .ask(move |context| {
                Some(
                    context
                        .tree
                        .get::<FileEditor>(editor)?
                        .modified
                        .get_untracked(),
                )
            })
            .await
            .flatten()
            .unwrap_or(false);
        if modified {
            save(waker.clone(), editor).await;
        }
    }
}

// -- F3 and Shift+F2 -----------------------------------------------------------

/// The file's name for the *was modified* question: `Untitled` without one.
async fn edited_name(waker: &Waker, editor: WidgetId) -> String {
    waker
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
        .unwrap_or_else(|| "Untitled".to_string())
}

/// `cmLoadText`: another file into this window, DN's `OpenFile`.
///
/// A changed text is offered a save first (`AskSave`: Cancel keeps
/// everything as it is).  Then *Open a File*, with *Open* for its OK, in the
/// `hsEditOpen` history.  The file being left has its record kept, and the
/// one opened comes back as it was last left.  A departure: a file that will
/// not open is said and the window keeps its text, where DN closed the
/// window.
pub async fn load_text(waker: Waker, editor: WidgetId) {
    let modified = waker
        .ask(move |context| {
            Some(
                context
                    .tree
                    .get::<FileEditor>(editor)?
                    .modified
                    .get_untracked(),
            )
        })
        .await
        .flatten()
        .unwrap_or(false);
    if modified {
        let name = edited_name(&waker, editor).await;
        let prompt = format!("File {name} was modified. Save?");
        match ask(&waker, "Warning", prompt, "yes-no-cancel", None)
            .await
            .get::<bool>()
        {
            None => return,
            Some(true) if !save(waker.clone(), editor).await => return,
            _ => {}
        }
    }
    let Some(path) = ask_file(
        &waker,
        editor,
        "Open a File",
        "~N~ame",
        "edit_open",
        Some("~O~pen"),
    )
    .await
    else {
        return;
    };
    let document = match load_document(&waker, &path, false).await {
        Ok(Some(document)) => document,
        // Cancelled, or too large -- said already: the text stays.
        Ok(None) => return,
        Err(error) => {
            let reason = error_text(&error);
            say(&waker, format!("Cannot open {}: {reason}", path.display())).await;
            return;
        }
    };
    waker
        .ask(move |context| {
            let tree = &mut context.tree;
            let window = tree.parent(editor)?;
            tree.get::<EditWindow>(window)?.remember_history(tree);
            tree.get::<FileEditor>(editor)?
                .use_document(&path, document);
            let on = tree.get::<EditWindow>(window)?;
            on.base
                .title
                .set(EditWindow::title_for(on.is_smartpad(), &path));
            EditWindow::recall_history(tree, window);
            tree.focus(editor);
            Some(())
        })
        .await;
}

/// `SaveFileAs`: the text under a name asked in *Save File As*, `hsEditSave`.
///
/// An existing file is asked about first (`CheckForOver`) -- without the
/// *Append* DN offered, a departure: appending the whole text to another
/// file and then editing that file under its name left an editor showing
/// less than was on disk, for the next F2 to throw away.  The window takes
/// the new name and its title, and the text counts as saved.
pub async fn save_as(waker: Waker, editor: WidgetId) {
    let Some(path) = ask_file(
        &waker,
        editor,
        "Save File As",
        "~S~ave File As",
        "edit_save",
        None,
    )
    .await
    else {
        return;
    };
    let Some((_, restore)) = check_for_over(&waker, &path, false).await else {
        return;
    };
    let written = write(&waker, editor, path.clone(), false).await;
    restore_mode(&path, restore);
    match written {
        Err(error) => {
            let reason = error_text(&error);
            say(&waker, format!("Cannot write {}: {reason}", path.display())).await;
        }
        Ok(false) => {}
        Ok(true) => waker.call(move |context| {
            let tree = &mut context.tree;
            let Some(on) = tree.get::<FileEditor>(editor) else {
                return;
            };
            on.path.set(Some(path.clone()));
            on.lock_file();
            let Some(window) = tree.parent(editor) else {
                return;
            };
            if let Some(on) = tree.get::<EditWindow>(window) {
                on.base
                    .title
                    .set(EditWindow::title_for(on.is_smartpad(), &path));
            }
            emit_saved(tree, editor, path);
        }),
    }
}

/// `dlQueryModified`: save, lose, or stay open -- SmartPad saves unasked.
/// True when the window may close.
async fn ask_to_close(waker: Waker, editor: WidgetId, smartpad: bool) -> bool {
    if smartpad {
        return save(waker, editor).await;
    }
    let name = edited_name(&waker, editor).await;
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
        if let Some(editor) = tree.get::<FileEditor>(self.editor) {
            editor.unlock_file();
        }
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
            EventType::of::<SaveAll>(),
            EventType::of::<StartSearch>(),
            EventType::of::<Replace>(),
            EventType::of::<ContSearch>(),
            EventType::of::<ReverseSearch>(),
            EventType::of::<LoadText>(),
            EventType::of::<SaveTextAs>(),
            EventType::of::<BlockRead>(),
            EventType::of::<BlockWrite>(),
            EventType::of::<PrintBlock>(),
            EventType::of::<PrintFile>(),
            EventType::of::<GotoLineNumber>(),
            EventType::of::<SetMargins>(),
            EventType::of::<AsciiTable>(),
        ]
    }

    /// ^K W and Shift+F8 wait for a block.
    fn enables(&self, id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        let command_any = command as &dyn std::any::Any;
        if command_any.is::<BlockWrite>() || command_any.is::<PrintBlock>() {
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
        // Ctrl+F2: the editors are listed now, while this window is the one
        // lifted out (its own editor is named here, the rest found).
        if event.is::<SaveAll>() {
            if let Some(waker) = tree.waker() {
                let mut editors = vec![self.editor];
                if let Some(desktop) = tree.parent(id) {
                    editors.extend(
                        navml::widgets::desktop::Desktop::windows(tree, desktop)
                            .into_iter()
                            .rev()
                            .filter(|&window| window != id)
                            .filter_map(|window| tree.get::<EditWindow>(window))
                            .map(|window| window.editor),
                    );
                }
                let _ = tree.spawn(save_all(waker, editors));
            }
            return handled(true);
        }
        // F7, Ctrl+F7, Shift+F7, Alt+F7: tasks, since they ask.
        let searching = [
            event.is::<StartSearch>(),
            event.is::<Replace>(),
            event.is::<ContSearch>(),
            event.is::<ReverseSearch>(),
        ];
        if searching.contains(&true) {
            if let Some(waker) = tree.waker() {
                let (editor, every) = (self.editor, self.replace_all.clone());
                let _ = match searching {
                    [true, ..] => tree.spawn(start_search(waker, editor, false, every)),
                    [_, true, ..] => tree.spawn(start_search(waker, editor, true, every)),
                    [_, _, true, _] => tree.spawn(async move {
                        search(waker, editor, every, false, None).await;
                    }),
                    _ => tree.spawn(async move {
                        search(waker, editor, every, true, None).await;
                    }),
                };
            }
            return handled(true);
        }
        // F3 and Shift+F2: tasks, since they ask for a file's name.
        if event.is::<LoadText>() || event.is::<SaveTextAs>() {
            if let Some(waker) = tree.waker() {
                let editor = self.editor;
                let _ = if event.is::<LoadText>() {
                    tree.spawn(load_text(waker, editor))
                } else {
                    tree.spawn(save_as(waker, editor))
                };
            }
            return handled(true);
        }
        // ^K R and ^K W: tasks, since they ask for a file's name.
        if event.is::<BlockRead>() || event.is::<BlockWrite>() {
            if let Some(waker) = tree.waker() {
                let editor = self.editor;
                let _ = if event.is::<BlockRead>() {
                    tree.spawn(read_block(waker, editor))
                } else {
                    tree.spawn(write_block(waker, editor))
                };
            }
            return handled(true);
        }
        // Paragraph > Margins: a task, since it asks for them.
        if event.is::<SetMargins>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(set_margins(waker, self.editor));
            }
            return handled(true);
        }
        // Alt+G: a task, since it asks for the line.
        if event.is::<GotoLineNumber>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(goto_line(waker, self.editor));
            }
            return handled(true);
        }
        // Ctrl+P: a task, since it asks for the character.
        if event.is::<AsciiTable>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(ascii_table(waker, self.editor));
            }
            return handled(true);
        }
        // F8 and Shift+F8: tasks, since they ask first.
        if event.is::<PrintBlock>() || event.is::<PrintFile>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(print(waker, self.editor, event.is::<PrintBlock>()));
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
