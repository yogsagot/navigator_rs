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

use std::fs::{OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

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
use crate::editor::document::{Code, decode, encode_into};
use crate::editor::save::write_file;
use crate::file_history::{place_window, recorded, window_values};
use crate::fileerase::writable;
use crate::models::edit_record::EditRecord;
use crate::models::file_record::FileRecord;
use crate::printing::Spooler;
use crate::widgets::editor::commands::{
    AsciiTable, BlockRead, BlockWrite, GotoLineNumber, PrintBlock, SaveText,
};
use crate::widgets::editor::file_editor::{FileEditor, InfoLine};
use crate::widgets::editor::goto_line_dialog::GotoLineDialog;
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
        // The info line's clicks are the editor's (Python's `parent.editor`).
        if let Some(info) = tree.get_mut::<InfoLine>(markup.info) {
            info.file_editor = Some(editor);
        }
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

/// The history DN's ^K R and ^K W shared, `hsEditPasteFrom`.
pub const BLOCK_FILE_HISTORY: &str = "edit_paste_from";

/// `GetFileNameDialog`: DN's file dialog, with OK and Help; the full path
/// chosen, or none.
///
/// It lists the active panel's directory first, which was DN's current one;
/// without a file manager, the edited file's.  Dot-files are listed as the
/// System setup's *Show hidden files* says.
async fn block_file(
    waker: &Waker,
    editor: WidgetId,
    title: &'static str,
    label: &'static str,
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
            history_id: BLOCK_FILE_HISTORY.to_string(),
            directory,
            hidden: crate::settings::shared().system.show_hidden.get_untracked(),
            ..FileDialogSetup::default()
        };
        FileDialog::insert_with(tree, Frame::default(), setup)
    })
    .await
    .ok()?;
    let name = answer.get::<String>().filter(|name| !name.is_empty())?;
    Some(PathBuf::from(name))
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

/// A `title` box asking `prompt` with `buttons`; `no`, if given, the No
/// button's caption.
async fn ask(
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
    let mut append = false;
    let mut restore = None;
    if path.exists() {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let prompt = format!("File {name}\nalready exists.\nOK to overwrite it?");
        let Some(&replace) = ask(&waker, "Warning", prompt, "yes-no-cancel", Some("A~p~pend"))
            .await
            .get::<bool>()
        else {
            return;
        };
        append = !replace;
        if !writable(&path) {
            let prompt = format!("File {name}\nis marked as Read-Only.\nModify it anyway?");
            if ask(&waker, "Warning", prompt, "ok-cancel", None)
                .await
                .get::<bool>()
                != Some(&true)
            {
                return;
            }
            let made_writable = std::fs::metadata(&path).and_then(|metadata| {
                let mode = metadata.permissions().mode();
                std::fs::set_permissions(&path, Permissions::from_mode(mode | 0o200))?;
                Ok(mode)
            });
            match made_writable {
                Ok(mode) => restore = Some(mode),
                Err(error) => {
                    let reason = error_text(&error);
                    say(&waker, format!("Cannot write {}: {reason}", path.display())).await;
                    return;
                }
            }
        }
    }
    let written = if append {
        OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut file| file.write_all(&data))
    } else {
        write_file(&path, &data)
    }
    .and_then(|()| match restore {
        Some(mode) => std::fs::set_permissions(&path, Permissions::from_mode(mode & 0o7777)),
        None => Ok(()),
    });
    if let Err(error) = written {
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

/// ^K R, `BlockRead`: a file's text at the cursor, which the editor marks.
pub async fn read_block(waker: Waker, editor: WidgetId) {
    let Some(path) = block_file(&waker, editor, "Paste from File", "~P~aste from").await else {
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
            EventType::of::<BlockRead>(),
            EventType::of::<BlockWrite>(),
            EventType::of::<PrintBlock>(),
            EventType::of::<PrintFile>(),
            EventType::of::<GotoLineNumber>(),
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
