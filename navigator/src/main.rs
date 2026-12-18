//! Navigator -- a recreation of DOS Navigator for POSIX terminals.
//!
//! This is the application entry point.  For now it is a thin shell over
//! navkit: a menu bar, two directory panels and the function key bar, drawn
//! by hand.  As navml grows, these screens move into `*.nml` markup and this
//! module keeps only the event handlers.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use navkit::style::{BLACK, BLUE, CYAN, LIGHT_CYAN, RED, WHITE};
use navkit::{
    AppContext, Application, Frame, Hooks, KeyEvent, MouseAction, MouseButton, MouseEvent,
    ScreenBuffer, Style, Tree, Widget, WidgetId,
};

const PANEL: Style = Style::new(LIGHT_CYAN, BLUE);
const PANEL_TEXT: Style = Style::new(LIGHT_CYAN, BLUE);
const PANEL_DIR: Style = Style {
    bold: true,
    ..Style::new(WHITE, BLUE)
};
const PANEL_TITLE: Style = Style::new(BLACK, CYAN);
const PANEL_TITLE_DIM: Style = Style::new(LIGHT_CYAN, BLUE);
const CURSOR: Style = Style::new(BLACK, CYAN);
const MENU: Style = Style::new(BLACK, CYAN);
const MENU_HOTKEY: Style = Style::new(RED, CYAN);
const KEYBAR_NUMBER: Style = Style::new(WHITE, BLACK);
const KEYBAR_LABEL: Style = Style::new(BLACK, CYAN);
const DESKTOP: Style = Style::new(CYAN, BLACK);

const MENU_ITEMS: [&str; 5] = ["Left", "Files", "Commands", "Options", "Right"];
const FUNCTION_KEYS: [&str; 10] = [
    "Help", "Menu", "View", "Edit", "Copy", "RenMov", "Mkdir", "Delete", "PullDn", "Quit",
];

/// The number of characters in `text`: the panels lay out by character, not
/// by cell width, as the original did.
fn char_count(text: &str) -> i32 {
    text.chars().count() as i32
}

/// One line in a panel: a name, whether it is a directory, and its size.
struct DirEntry {
    name: String,
    is_dir: bool,
    size: u64,
}

impl DirEntry {
    /// ".." first, then directories, then files -- as in the original.
    fn sort_key(&self) -> (bool, bool, String) {
        (self.name != "..", !self.is_dir, self.name.to_lowercase())
    }

    fn display_size(&self) -> String {
        if self.name == ".." {
            return " UP--DIR".to_string();
        }
        if self.is_dir {
            return "     DIR".to_string();
        }
        let mut size = self.size as f64;
        for unit in ["", "K", "M", "G", "T"] {
            if size < 1024.0 || unit == "T" {
                return if unit.is_empty() {
                    format!("{:>8}", self.size)
                } else {
                    format!("{size:>7.0}{unit}")
                };
            }
            size /= 1024.0;
        }
        format!("{:>8}", self.size)
    }
}

/// The text of an I/O error without Rust's " (os error N)" suffix.
fn error_text(error: &std::io::Error) -> String {
    let text = error.to_string();
    match text.find(" (os error") {
        Some(end) => text[..end].to_string(),
        None => text,
    }
}

/// A file listing panel with a frame, a header and a cursor.
struct Panel {
    path: PathBuf,
    entries: Vec<DirEntry>,
    cursor: i32,
    scroll: i32,
    active: bool,
    error: Option<String>,
}

impl Panel {
    fn new(path: PathBuf) -> Panel {
        let mut panel = Panel {
            path,
            entries: Vec::new(),
            cursor: 0,
            scroll: 0,
            active: false,
            error: None,
        };
        panel.reload();
        panel
    }

    // -- model ---------------------------------------------------------------

    /// Re-read the directory this panel shows.
    fn reload(&mut self) {
        let mut entries = Vec::new();
        self.error = None;
        if self.path.parent().is_some() {
            entries.push(DirEntry {
                name: "..".to_string(),
                is_dir: true,
                size: 0,
            });
        }
        match std::fs::read_dir(&self.path) {
            Ok(scan) => {
                for item in scan.flatten() {
                    // Follow symbolic links, as os.scandir's is_dir() and
                    // stat() do.
                    let (is_dir, size) = match std::fs::metadata(item.path()) {
                        Ok(metadata) if metadata.is_dir() => (true, 0),
                        Ok(metadata) => (false, metadata.len()),
                        Err(_) => (false, 0),
                    };
                    entries.push(DirEntry {
                        name: item.file_name().to_string_lossy().into_owned(),
                        is_dir,
                        size,
                    });
                }
            }
            Err(error) => self.error = Some(error_text(&error)),
        }
        entries.sort_by_key(DirEntry::sort_key);
        self.entries = entries;
        self.cursor = 0;
        self.scroll = 0;
    }

    /// How many listing lines fit between the top and bottom frame.
    fn rows(frame: &Frame) -> i32 {
        (frame.height - 2).max(0)
    }

    fn selected(&self) -> Option<&DirEntry> {
        usize::try_from(self.cursor)
            .ok()
            .and_then(|index| self.entries.get(index))
    }

    fn move_cursor(&mut self, frame: &Frame, delta: i32) {
        if self.entries.is_empty() {
            return;
        }
        let last = self.entries.len() as i32 - 1;
        self.cursor = (self.cursor + delta).clamp(0, last);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + Panel::rows(frame) {
            self.scroll = self.cursor - Panel::rows(frame) + 1;
        }
    }

    /// Descend into the selected directory.
    fn enter(&mut self, frame: &Frame) {
        let Some(entry) = self.selected() else { return };
        if !entry.is_dir {
            return;
        }
        let name = entry.name.clone();
        let previous = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let target = self.path.join(&name);
        self.path = std::fs::canonicalize(&target).unwrap_or(target);
        self.reload();
        if name == ".."
            && let Some(previous) = previous
            && let Some(index) = self.entries.iter().position(|item| item.name == previous)
        {
            // Put the cursor back on the directory we came out of.
            self.move_cursor(frame, index as i32);
        }
    }

    // -- painting ------------------------------------------------------------

    fn render_title(&self, frame: &Frame, buffer: &mut ScreenBuffer) {
        let mut title = self.path.to_string_lossy().into_owned();
        let room = (frame.width - 4).max(1);
        if char_count(&title) > room {
            let keep = (room - 3).max(0) as usize;
            let skip = title.chars().count() - keep;
            title = format!("...{}", title.chars().skip(skip).collect::<String>());
        }
        let label = format!(" {title} ");
        let style = if self.active {
            PANEL_TITLE
        } else {
            PANEL_TITLE_DIM
        };
        let x = frame.x + ((frame.width - char_count(&label)) / 2).max(1);
        buffer.draw_text(x, frame.y, &label, style, None);
    }

    fn render_entries(&self, frame: &Frame, buffer: &mut ScreenBuffer) {
        if let Some(error) = &self.error {
            buffer.draw_text(
                frame.x + 2,
                frame.y + 2,
                error,
                PANEL_TEXT,
                Some(frame.width - 4),
            );
            return;
        }
        let name_width = (frame.width - 12).max(1);
        for row in 0..Panel::rows(frame) {
            let index = (self.scroll + row) as usize;
            let Some(entry) = self.entries.get(index) else {
                break;
            };
            let selected = index as i32 == self.cursor && self.active;
            let style = if selected {
                CURSOR
            } else if entry.is_dir {
                PANEL_DIR
            } else {
                PANEL_TEXT
            };
            let y = frame.y + 1 + row;
            if selected {
                buffer.fill(frame.x + 1, y, frame.width - 2, 1, ' ', style);
            }
            buffer.draw_text(frame.x + 1, y, &entry.name, style, Some(name_width));
            buffer.draw_text(
                frame.x + frame.width - 9,
                y,
                &entry.display_size(),
                style,
                Some(8),
            );
        }
    }

    fn render_footer(&self, frame: &Frame, buffer: &mut ScreenBuffer) {
        let mut summary = match self.selected() {
            Some(entry) => format!(" {} ", entry.name),
            None => format!(" {} items ", self.entries.len()),
        };
        let room = (frame.width - 4).max(1);
        if char_count(&summary) > room {
            let keep = (room - 1) as usize;
            summary = summary.chars().take(keep).collect::<String>() + " ";
        }
        let x = frame.x + ((frame.width - char_count(&summary)) / 2).max(1);
        buffer.draw_text(x, frame.y + frame.height - 1, &summary, PANEL, None);
    }
}

impl Widget for Panel {
    fn render(&self, frame: &Frame, buffer: &mut ScreenBuffer) {
        buffer.draw_box(
            frame.x,
            frame.y,
            frame.width,
            frame.height,
            PANEL,
            self.active,
            Some(' '),
        );
        self.render_title(frame, buffer);
        self.render_entries(frame, buffer);
        self.render_footer(frame, buffer);
    }
}

/// The pull-down menu bar across the top of the screen.
struct MenuBar;

impl Widget for MenuBar {
    fn render(&self, frame: &Frame, buffer: &mut ScreenBuffer) {
        buffer.fill(frame.x, frame.y, frame.width, 1, ' ', MENU);
        let mut column = frame.x + 1;
        for item in MENU_ITEMS {
            let (hotkey, rest) = item.split_at(1);
            buffer.draw_text(column, frame.y, hotkey, MENU_HOTKEY, None);
            buffer.draw_text(column + 1, frame.y, rest, MENU, None);
            column += char_count(item) + 2;
        }
    }
}

/// The F1..F10 hint bar across the bottom of the screen.
struct KeyBar;

impl Widget for KeyBar {
    fn render(&self, frame: &Frame, buffer: &mut ScreenBuffer) {
        buffer.fill(frame.x, frame.y, frame.width, 1, ' ', KEYBAR_LABEL);
        let slot = (frame.width / FUNCTION_KEYS.len() as i32).max(3);
        for (index, label) in FUNCTION_KEYS.iter().enumerate() {
            let column = frame.x + index as i32 * slot;
            if column >= frame.x + frame.width {
                break;
            }
            let number = (index + 1).to_string();
            let number_width = char_count(&number);
            buffer.draw_text(column, frame.y, &number, KEYBAR_NUMBER, None);
            let label_width = (slot - number_width).max(0) as usize;
            buffer.draw_text(
                column + number_width,
                frame.y,
                &format!("{label:<label_width$}"),
                KEYBAR_LABEL,
                Some(slot - number_width),
            );
        }
    }
}

/// The Navigator desktop: menu bar, two panels and the key bar.
struct Manager {
    menu: WidgetId,
    left: WidgetId,
    right: WidgetId,
    keybar: WidgetId,
}

impl Manager {
    /// Build the desktop in `tree` and return its id.
    fn build(tree: &mut Tree, left: PathBuf, right: PathBuf) -> WidgetId {
        let id = tree.insert(
            Manager {
                menu: WidgetId::default(),
                left: WidgetId::default(),
                right: WidgetId::default(),
                keybar: WidgetId::default(),
            },
            Frame::styled(DESKTOP),
        );
        let menu = tree.insert_child(id, MenuBar, Frame::styled(MENU));
        let left = tree.insert_child(id, Panel::new(left), Frame::styled(PANEL));
        let right = tree.insert_child(id, Panel::new(right), Frame::styled(PANEL));
        let keybar = tree.insert_child(id, KeyBar, Frame::styled(KEYBAR_LABEL));
        if let Some((panel, _)) = tree.get_mut::<Panel>(left) {
            panel.active = true;
        }
        if let Some((manager, _)) = tree.get_mut::<Manager>(id) {
            *manager = Manager {
                menu,
                left,
                right,
                keybar,
            };
        }
        id
    }
}

impl Widget for Manager {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        let frame = tree.frame_mut(id);
        frame.width = width;
        frame.height = height;
        tree.frame_mut(self.menu).place(0, 0, width, 1);
        tree.frame_mut(self.keybar)
            .place(0, (height - 1).max(1), width, 1);

        let body_height = (height - 2).max(3);
        let half = width / 2;
        tree.frame_mut(self.left).place(0, 1, half, body_height);
        tree.frame_mut(self.right)
            .place(half, 1, width - half, body_height);
    }

    fn render(&self, frame: &Frame, buffer: &mut ScreenBuffer) {
        buffer.fill(frame.x, frame.y, frame.width, frame.height, ' ', DESKTOP);
    }
}

/// The file manager application.
struct Navigator {
    manager: WidgetId,
}

impl Navigator {
    fn panels(&self, tree: &Tree) -> (WidgetId, WidgetId) {
        let (manager, _) = tree
            .get::<Manager>(self.manager)
            .expect("the root is a Manager");
        (manager.left, manager.right)
    }

    fn active_panel(&self, tree: &Tree) -> WidgetId {
        let (left, right) = self.panels(tree);
        match tree.get::<Panel>(left) {
            Some((panel, _)) if panel.active => left,
            _ => right,
        }
    }

    fn switch_panel(&self, tree: &mut Tree) {
        let (left, right) = self.panels(tree);
        for id in [left, right] {
            if let Some((panel, _)) = tree.get_mut::<Panel>(id) {
                panel.active = !panel.active;
            }
        }
    }
}

impl Hooks for Navigator {
    fn on_key(&mut self, context: &mut AppContext, event: &KeyEvent) -> bool {
        if event.matches(&["f10", "ctrl+q"]) {
            context.exit();
            return true;
        }
        if event.matches(&["tab"]) {
            self.switch_panel(&mut context.tree);
            return true;
        }
        let id = self.active_panel(&context.tree);
        let Some((panel, frame)) = context.tree.get_mut::<Panel>(id) else {
            return false;
        };
        let page = (Panel::rows(frame) - 1).max(1);
        let count = panel.entries.len() as i32;
        if event.matches(&["up"]) {
            panel.move_cursor(frame, -1);
        } else if event.matches(&["down"]) {
            panel.move_cursor(frame, 1);
        } else if event.matches(&["pageup"]) {
            panel.move_cursor(frame, -page);
        } else if event.matches(&["pagedown"]) {
            panel.move_cursor(frame, page);
        } else if event.matches(&["home"]) {
            panel.move_cursor(frame, -count);
        } else if event.matches(&["end"]) {
            panel.move_cursor(frame, count);
        } else if event.matches(&["enter"]) {
            panel.enter(frame);
        } else if event.matches(&["ctrl+r"]) {
            panel.reload();
        } else {
            return false;
        }
        true
    }

    fn on_mouse(&mut self, context: &mut AppContext, event: &MouseEvent) -> bool {
        let (left, right) = self.panels(&context.tree);
        for id in [left, right] {
            if !context.tree.frame(id).contains(event.x, event.y) {
                continue;
            }
            if self.active_panel(&context.tree) != id {
                self.switch_panel(&mut context.tree);
            }
            let Some((panel, frame)) = context.tree.get_mut::<Panel>(id) else {
                return false;
            };
            if event.is_wheel() {
                let delta = if event.button == MouseButton::WheelUp {
                    -3
                } else {
                    3
                };
                panel.move_cursor(frame, delta);
            } else if event.action == MouseAction::Press && event.button == MouseButton::Left {
                let row = event.y - frame.y - 1;
                if (0..Panel::rows(frame)).contains(&row) {
                    let delta = panel.scroll + row - panel.cursor;
                    panel.move_cursor(frame, delta);
                }
            }
            return true;
        }
        false
    }
}

/// Expand a leading `~` and make `argument` absolute, resolving symbolic
/// links where the path exists.
fn resolve(argument: &str) -> PathBuf {
    let path = match argument.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => match std::env::var_os("HOME") {
            Some(home) => Path::new(&home).join(rest.trim_start_matches('/')),
            None => PathBuf::from(argument),
        },
        _ => PathBuf::from(argument),
    };
    std::fs::canonicalize(&path)
        .or_else(|_| std::path::absolute(&path))
        .unwrap_or(path)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let left = match arguments.first() {
        Some(argument) => resolve(argument),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
    };
    let right = arguments
        .get(1)
        .map_or_else(|| left.clone(), |argument| resolve(argument));

    let mut application = Application::new(Navigator {
        manager: WidgetId::default(),
    })
    .with_title("Navigator")
    .with_background(DESKTOP);
    let manager = Manager::build(&mut application.context.tree, left, right);
    application.hooks.manager = manager;
    application.set_root(Some(manager));
    match application.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nav: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(size: u64) -> DirEntry {
        DirEntry {
            name: "f".to_string(),
            is_dir: false,
            size,
        }
    }

    #[test]
    fn display_size_matches_python() {
        assert_eq!(file(1023).display_size(), "    1023");
        assert_eq!(file(1536).display_size(), "      2K");
        assert_eq!(file(5 * 1024 * 1024).display_size(), "      5M");
    }

    #[test]
    fn dot_dot_then_directories_then_files() {
        let mut entries = [
            file(1),
            DirEntry {
                name: "Zed".into(),
                is_dir: true,
                size: 0,
            },
            DirEntry {
                name: "..".into(),
                is_dir: true,
                size: 0,
            },
        ];
        entries.sort_by_key(DirEntry::sort_key);
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["..", "Zed", "f"]);
    }
}
