//! DOS Navigator's command line: a prompt, and a line that runs on Enter.
//!
//! `TCommandLine` (`CMDLINE.PAS`), one row directly above the key bar.  It is
//! an [`InputLine`] in everything but three respects, each of which is the
//! original's:
//!
//! * **It never holds the keyboard.**  DOS Navigator's line was
//!   `ofPostProcess` and not selectable: it got the keys the focused panel
//!   left alone, which is every printable character and the editing keys a
//!   list has no use for.  Here that is `Shell`'s `on_key`, which is where a
//!   key the panel declined walks up to -- so the caret is drawn by the
//!   `Shell`'s `cursor_position` rather than by focus, and the line is never
//!   in anybody's tab order.
//! * **It paints its prompt** before the text, and scrolls the text in the
//!   room that is left.  No `◄`/`►` margins: the original scrolled silently.
//!   The prompt is the shell's own, colours and all (`prompt_cells`), and DOS
//!   Navigator's `<directory>$` (`prompt`) only until the shell has printed
//!   one for the directory in front -- the one place this line is not the
//!   original's, whose `SetDirShape` ignored `PROMPT`.
//! * **Esc clears it and Ctrl+E / Ctrl+X walk the command history**, the keys
//!   `CMDLINE.PAS` answers to while the panel eats Up and Down.
//!
//! Enter is not here.  It runs the line only while there is something on it
//! and belongs to the panel otherwise, which is a question about the line
//! asked by a key table -- `ExecuteCommandLine` in `crate::commands`.
//!
//! **Where Python binds, this reads when it paints.**  Python's `prompt` is a
//! reactive the `Shell` binds to a computed of the active panel's directory;
//! finding the active panel takes the tree, which a binding cannot hold.  So
//! the `Shell` hands the line a [`PromptSource`] and the line asks it from
//! [`Widget::render_in_tree`], keeping what it painted -- the prompt, the
//! scroll, the caret -- for the questions asked without a tree.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use navkit::events::{CustomEvent, DoubleClickEvent, KeyEvent, MouseClickEvent};
use navkit::screen::{Cell as ScreenCell, Surface};
use navkit::style::Style;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};
use navml::component::Component;
use navml::history;
use navml::widgets::dialog::input_line::{InputLine, InputLineMarkup};

/// The history list the command line keeps, in [`navml::history::shared`].
pub const HISTORY_ID: &str = "command";

/// What ends a word for `cmInsertName`: `CMDLINE.PAS`'s `Separators`,
/// less `\`, DOS's path separator and a POSIX shell's escape.
const SEPARATORS: &str = ":.,/[]+><|; ";

/// What the prompt says, asked of the tree each time the line paints: DOS
/// Navigator's `<directory>$`, and the shell's own prompt as cells, which is
/// painted instead whenever it holds any.
pub type PromptSource = Rc<dyn Fn(&Tree) -> (String, Vec<ScreenCell>)>;

/// A prompt and one line of input, above the key bar.
pub struct CommandLine {
    pub base: InputLine,
    /// Where the prompt comes from; `None` paints the last one set.
    prompt_source: Option<PromptSource>,
    /// What is painted before the text -- the active panel's directory and
    /// `>` -- as it was last asked.
    pub prompt: RefCell<String>,
    /// The shell's prompt as cells, each in the style the shell asked for,
    /// as it was last asked.  Painted instead of `prompt` whenever it holds
    /// any.
    pub prompt_cells: RefCell<Vec<ScreenCell>>,
    /// The first character of the text shown, as the last paint scrolled it.
    /// The line's own, not `InputLine::first`: the room it scrolls in is
    /// what the prompt leaves.
    first: Cell<usize>,
    /// Where Ctrl+E / Ctrl+X have got to in the history, or -1 for the line
    /// the user is typing.
    recalled: Cell<isize>,
    /// The caret, in the line's own cells, as the last paint placed it; shared
    /// with whoever answers for the line (the `Shell`).
    caret: Rc<Cell<Option<(i32, i32)>>>,
}

impl std::ops::Deref for CommandLine {
    type Target = InputLine;

    fn deref(&self) -> &InputLine {
        &self.base
    }
}

fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

impl CommandLine {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, CommandLine::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> CommandLine {
        CommandLine {
            // Not a dialog control: keys reach it without the focus.
            base: InputLine::build_accepting(tree, id, geometry, false),
            prompt_source: None,
            prompt: RefCell::new(String::new()),
            prompt_cells: RefCell::new(Vec::new()),
            first: Cell::new(0),
            recalled: Cell::new(-1),
            caret: Rc::new(Cell::new(None)),
        }
    }

    pub fn geometry(&self) -> Geometry {
        self.base.control().geometry
    }

    /// Ask `source` for the prompt each time the line paints.
    pub fn set_prompt_source(
        &mut self,
        source: impl Fn(&Tree) -> (String, Vec<ScreenCell>) + 'static,
    ) {
        self.prompt_source = Some(Rc::new(source));
    }

    /// The caret cell, for whoever places the terminal's cursor on the line's
    /// behalf.
    pub fn caret(&self) -> Rc<Cell<Option<(i32, i32)>>> {
        self.caret.clone()
    }

    /// The most a prompt may take: a third of the row stays for text.
    fn keep(&self) -> usize {
        let width = self.geometry().width.get_untracked();
        (width - (width / 3).max(1)).max(0) as usize
    }

    /// The prompt, cut from the left so a third of the row stays for text.
    pub fn shown_prompt(&self) -> String {
        let prompt = chars(&self.prompt.borrow());
        let skip = prompt.len().saturating_sub(self.keep());
        prompt[skip..].iter().collect()
    }

    /// The shell's prompt, cut from the left the same way.
    pub fn shown_cells(&self) -> Vec<ScreenCell> {
        let cells = self.prompt_cells.borrow();
        let skip = cells.len().saturating_sub(self.keep());
        let mut shown = cells[skip..].to_vec();
        if let Some(first) = shown.first_mut()
            && first.text.is_empty()
        {
            // The cut took the left half of a wide character.
            first.text = " ".into();
        }
        shown
    }

    /// How many columns the prompt takes, whichever of the two is painted.
    pub fn prompt_width(&self) -> usize {
        if self.prompt_cells.borrow().is_empty() {
            self.shown_prompt().chars().count()
        } else {
            self.shown_cells().len()
        }
    }

    /// The row, less the prompt and the column the caret sits in at the end.
    pub fn room(&self) -> usize {
        let width = self.geometry().width.get_untracked();
        (width - self.prompt_width() as i32 - 1).max(0) as usize
    }

    /// Where the input line would have to start its text for a click on it
    /// to land where this line paints it: Python's `text_origin`, the
    /// prompt's width, less this line's own scroll -- `InputLine`'s, which
    /// the click is counted from, stays at 0 here.
    pub fn text_origin(&self) -> i32 {
        self.prompt_width() as i32 - self.first.get() as i32
    }

    pub fn value(&self) -> String {
        self.base.value.get_untracked()
    }

    pub fn clear(&self) {
        self.base.value.set(String::new());
        self.base.cursor.set(0);
        self.first.set(0);
        self.base.anchor.set(None);
        self.recalled.set(-1);
    }

    pub fn set_text(&self, text: &str) {
        self.base.value.set(text.to_string());
        self.base.anchor.set(None);
        self.base.cursor.set(text.chars().count());
    }

    /// Type `name` at the caret as `cmInsertName` did (`CMDLINE.PAS`).
    ///
    /// A space goes after it, so the next name or argument can follow -- but
    /// not after a directory ending in `/`, which the next name continues.
    /// And a space goes before it if the caret sits right after a word, so a
    /// name is never glued onto one.
    pub fn insert_name(&self, name: &str) {
        let mut text = if name.ends_with('/') {
            name.to_string()
        } else {
            format!("{name} ")
        };
        let cursor = self.base.cursor.get_untracked();
        let before = self.value().chars().take(cursor).last();
        if before.is_some_and(|c| !SEPARATORS.contains(c)) {
            text.insert(0, ' ');
        }
        self.base.anchor.set(None);
        self.base.replace_selection(&text);
        self.recalled.set(-1);
    }

    pub fn home(&self) {
        self.base.move_to(0, false);
    }

    pub fn end(&self) {
        let length = self.value().chars().count();
        self.base.move_to(length as isize, false);
    }

    /// Type `text` at the caret, as though it had been typed.
    pub fn type_text(&self, text: &str) {
        self.base.replace_selection(text);
    }

    /// Ctrl+E goes back a command, Ctrl+X forward, and past the newest clears.
    fn recall(&self, step: isize) -> bool {
        let entries = history::shared().borrow().entries(HISTORY_ID);
        let index = self.recalled.get() + step;
        if index < -1 || index >= entries.len() as isize {
            return true;
        }
        self.recalled.set(index);
        let text = if index >= 0 {
            entries[index as usize].clone()
        } else {
            String::new()
        };
        self.set_text(&text);
        true
    }

    /// Scroll just far enough to keep the caret in `room`: `InputLine`'s
    /// rule, in the room the prompt leaves.
    fn follow_cursor(&self, room: usize) -> usize {
        let (cursor, shown) = (self.base.cursor.get(), self.first.get());
        let first = if cursor < shown {
            cursor
        } else if room > 0 && cursor >= shown + room {
            cursor - room + 1
        } else if shown > 0 && cursor <= shown {
            cursor
        } else {
            shown
        };
        self.first.set(first);
        first
    }
}

impl Widget for CommandLine {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.base.markup, width, height);
    }

    /// `::prompt` beside the input line's own parts.
    fn parts(&self) -> &'static [&'static str] {
        &["prompt"]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["CommandLine"];
        names.extend(InputLineMarkup::TYPE_NAMES);
        names
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if event.matches(&["escape"]) {
            if self.value().is_empty() {
                return handled(false);
            }
            self.clear();
            return handled(true);
        }
        if event.matches(&["ctrl+e"]) {
            return handled(self.recall(1));
        }
        if event.matches(&["ctrl+x"]) {
            return handled(self.recall(-1));
        }
        if ["up", "down", "enter", "tab"].contains(&event.key.as_str()) {
            return handled(false);
        }
        Box::pin(async move {
            let taken = self.base.on_key(id, tree, event).await;
            if taken {
                self.recalled.set(-1);
            }
            taken
        })
    }

    /// The input line's caret and selection, without its taking the focus.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        let origin = self.text_origin();
        handled(self.base.pointer(id, tree, event, origin))
    }

    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        let origin = self.text_origin();
        handled(self.base.select_word(tree, event, origin))
    }

    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.caret.get()
    }

    fn render_in_tree(&self, _id: WidgetId, tree: &Tree, frame: &Frame, surface: &mut dyn Surface) {
        if let Some(source) = &self.prompt_source {
            let (prompt, cells) = source(tree);
            *self.prompt.borrow_mut() = prompt;
            *self.prompt_cells.borrow_mut() = cells;
        }
        self.render(frame, surface);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 1 || frame.height < 1 {
            self.caret.set(None);
            return;
        }
        let geometry = self.geometry();
        let style = frame.style;
        surface.fill(0, 0, frame.width, frame.height, ' ', style);
        if self.prompt_cells.borrow().is_empty() {
            let prompt = self.shown_prompt();
            surface.draw_text(0, 0, &prompt, geometry.part_style("prompt", &[], &[]), None);
        } else {
            for (x, cell) in self.shown_cells().iter().enumerate() {
                if !cell.text.is_empty() {
                    surface.draw_text(x as i32, 0, &cell.text, over(cell.style, style), None);
                }
            }
        }
        let (start, room) = (self.prompt_width(), self.room());
        let first = self.follow_cursor(room);
        self.caret.set(Some((
            (start + self.base.cursor.get()) as i32 - first as i32,
            0,
        )));
        if room < 1 {
            return;
        }
        let value = chars(&self.value());
        let shown: String = value.iter().skip(first).take(room).collect();
        surface.draw_text(start as i32, 0, &shown, style, Some(room as i32));
        let (low, high) = self.base.selection();
        if low != high {
            let (from, to) = (low.max(first), high.min(first + room).min(value.len()));
            if from < to {
                let run: String = value[from..to].iter().collect();
                surface.draw_text(
                    (start + low.saturating_sub(first)) as i32,
                    0,
                    &run,
                    geometry.part_style("selection", &[], &[]),
                    Some(room as i32),
                );
            }
        }
    }
}

/// A prompt cell's style, with what the shell left unsaid taken from the line.
///
/// A cell the shell gave no colour is the terminal's default in a plain
/// terminal, and the line's own colour is this one's default -- so it takes
/// that whole, pinned palette included, keeping only the shell's attributes.
/// A cell with a colour of its own keeps it and fills in the other half.
fn over(cell: Style, line: Style) -> Style {
    if cell.fg.is_none() && cell.bg.is_none() {
        return Style {
            bold: line.bold || cell.bold,
            italic: line.italic || cell.italic,
            underline: line.underline || cell.underline,
            reverse: line.reverse || cell.reverse,
            ..line
        };
    }
    Style {
        fg: cell.fg.or(line.fg),
        bg: cell.bg.or(line.bg),
        ..cell
    }
}
