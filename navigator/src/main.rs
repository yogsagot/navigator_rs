//! Navigator -- a recreation of DOS Navigator for POSIX terminals.
//!
//! This is the application entry point.  For now it is a thin shell over
//! navkit: a menu bar, two directory panels and the function key bar, drawn
//! by hand.  As navml grows, these screens move into `*.nml` markup and this
//! module keeps only the event handlers.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use navkit::capabilities::{TerminalInfo, VGA_PALETTE};
use navkit::console::{ConsoleScreen, seed_from_host};
use navkit::glyphs::{GLYPHS_NERD, tier_named};
use navkit::process::PtyProcess;
use navkit::reactive::{Computed, Reactive, effect};
use navkit::stylesheet::{Source, StyleProperty, Stylesheet, StylesheetError, Value, read};
use navkit::terminal::{Terminal, encode_key, is_a_tty};
use navkit::widget::Geometry;
use navkit::{
    AppContext, Application, DoubleClickEvent, Frame, Handled, Hooks, KeyEvent, MouseAction,
    MouseButton, MouseClickEvent, Surface, Tree, Widget, WidgetId, handled,
};

/// What the screens are made of: the rules, in terms of variables it does
/// not define.  It does not parse on its own; a palette always follows it.
///
/// Compiled into the binary, so `nav` needs no file beside it at run time and
/// an installed copy carries its scheme -- what Python needed a package and
/// `importlib.resources` for.
const SCHEME: &str = include_str!("../styles/navigator.nss");

// The palettes, one per colour scheme, each defining every variable the sheet
// above reads.  They are DOS Navigator's own `COLORS/*.PAL` files decoded by
// `tools/palconv`, so retheming is picking one rather than writing one.
include!(concat!(env!("OUT_DIR"), "/themes.rs"));

/// The scheme DOS Navigator itself starts in -- `DEFAULT.PAL`.
const DEFAULT_THEME: &str = "default";

/// Every theme that can be asked for by name, sorted.
fn theme_names() -> Vec<&'static str> {
    THEMES.iter().map(|(name, _)| *name).collect()
}

/// The rules, with `theme`'s palette merged over them, then `extra`.
///
/// Merged rather than concatenated: the palette is only variable
/// definitions, and those resolve across sheets before any rule is read, so a
/// palette needs no rules of its own and cannot accidentally out-specify one.
/// `extra` is anything [`read`] accepts, loaded last -- a sheet of one's own.
///
/// `border` is not a field of `Style` -- a box-drawing character set is an
/// input to a drawing operation, not an appearance a cell can carry -- so the
/// widget that reads it has to declare it before a sheet may name it.
fn load_scheme(theme: &str, extra: &[Source<'_>]) -> Result<Stylesheet, String> {
    let Some((_, palette)) = THEMES.iter().find(|(name, _)| *name == theme) else {
        return Err(format!(
            "no theme '{theme}'; there is {}",
            theme_names().join(", ")
        ));
    };
    // A sheet is checked against the properties widgets declare, so
    // `navigator.nss`'s `icons: auto` cannot be read until `Panel::ICONS` is
    // registered -- the price of catching a misspelled property at its `.nss`
    // line.  Python pays it by defining `Panel` before parsing; `border` is
    // navkit's and registered from the start.
    Panel::ICONS.register();
    let theme_file = format!("themes/{theme}.nss");
    let mut sources = vec![
        Source::Text {
            name: "navigator.nss",
            text: SCHEME,
        },
        Source::Text {
            name: &theme_file,
            text: palette,
        },
    ];
    sources.extend_from_slice(extra);
    read(&sources).map_err(|error| error.to_string())
}

/// The default scheme, as a desktop that asks for no theme gets it.
#[cfg(test)]
fn scheme() -> Stylesheet {
    load_scheme(DEFAULT_THEME, &[]).expect("the built-in scheme parses")
}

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
#[derive(Debug, Clone, PartialEq)]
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
///
/// The model is declarative: `path` is the only thing a command really
/// assigns, and the listing, the cursor and the scroll offset follow it.  So
/// the invariants -- the cursor sits on a row that exists, the scroll keeps it
/// visible -- hold no matter which path changed the state, including a
/// terminal resize, which the old imperative version got wrong.
struct Panel {
    geometry: Geometry,
    path: Reactive<PathBuf>,
    entries: Reactive<Vec<DirEntry>>,
    error: Reactive<Option<String>>,
    cursor: Reactive<i32>,
    scroll: Reactive<i32>,
    active: Reactive<bool>,
    /// Bumped to re-read a directory whose path has not changed.
    reload_token: Reactive<u64>,
    /// How many listing lines fit between the top and bottom frame.
    rows: Computed<i32>,
    /// The entry the cursor is on, if the listing has one.
    selected: Computed<Option<DirEntry>>,
    /// The path across the top frame, clipped to fit.
    title_text: Computed<String>,
    /// The selected name, or an item count when there is nothing to name.
    footer_text: Computed<String>,
    /// How much of a listing line is left once the size column is taken.
    name_width: Computed<i32>,
    /// Set by [`Panel::enter`] for the rescan that is about to happen, so the
    /// cursor can land on the directory we just climbed out of.
    return_to: Rc<RefCell<Option<String>>>,
}

/// Read `path` as a panel lists it: ".." first, then directories, then
/// files; an error replaces the listing but keeps "..".
fn read_directory(path: &Path) -> (Vec<DirEntry>, Option<String>) {
    let mut entries = Vec::new();
    let mut error = None;
    if path.parent().is_some() {
        entries.push(DirEntry {
            name: "..".to_string(),
            is_dir: true,
            size: 0,
        });
    }
    match std::fs::read_dir(path) {
        Ok(scan) => {
            for item in scan.flatten() {
                // Follow symbolic links, as os.scandir's is_dir() and stat()
                // do.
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
        Err(problem) => error = Some(error_text(&problem)),
    }
    entries.sort_by_key(DirEntry::sort_key);
    (entries, error)
}

impl Panel {
    /// Whether a listing shows a Nerd Font glyph beside each name.  `auto`
    /// means "whenever the terminal can draw one" and `none` refuses even
    /// then, which is what a sheet aiming at strict DOS fidelity sets.  The
    /// application's to declare rather than the kit's: navkit draws box
    /// frames and knows nothing about icons.
    const ICONS: StyleProperty = StyleProperty::keyword("icons", "auto", &["auto", "none"]);

    /// A panel listing `.` until its path is set: how markup will build one.
    ///
    /// A child block compiles to `insert(tree, frame)` and nothing else --
    /// markup sets every property *after* construction -- so a required path
    /// is what would keep this widget out of a document altogether.  `.` is
    /// what Python's reactive defaults to, and the cost is one directory scan
    /// against it before a bound `path:` arrives.  Nothing builds one this
    /// way until the desktop is written in markup.
    #[cfg_attr(not(test), allow(dead_code))]
    fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| Panel::new(PathBuf::from("."), geometry))
    }

    fn new(path: PathBuf, geometry: Geometry) -> Panel {
        let path = Reactive::new(path).named("Panel.path");
        let entries = Reactive::new(Vec::<DirEntry>::new()).named("Panel.entries");
        let error = Reactive::new(None::<String>).named("Panel.error");
        let cursor = Reactive::new(0).named("Panel.cursor");
        let scroll = Reactive::new(0).named("Panel.scroll");
        let active = Reactive::new(false).named("Panel.active");
        // What `Panel:active` matches: the frame and title follow it only
        // because the scheme says so.
        geometry.add_state("active", active);
        let reload_token = Reactive::new(0_u64).named("Panel.reload_token");
        let return_to = Rc::new(RefCell::new(None::<String>));

        let rows = Computed::new(move || (geometry.height.get() - 2).max(0)).named("Panel.rows");
        let selected = Computed::new(move || {
            let cursor = cursor.get();
            entries.with(|entries| {
                usize::try_from(cursor)
                    .ok()
                    .and_then(|index| entries.get(index).cloned())
            })
        })
        .named("Panel.selected");
        let title_text = Computed::new(move || {
            let mut title = path.with(|path| path.to_string_lossy().into_owned());
            let room = (geometry.width.get() - 4).max(1);
            if char_count(&title) > room {
                let keep = (room - 3).max(0) as usize;
                let skip = title.chars().count() - keep;
                title = format!("...{}", title.chars().skip(skip).collect::<String>());
            }
            format!(" {title} ")
        })
        .named("Panel.title_text");
        let footer_text = Computed::new(move || {
            let summary = match selected.get() {
                Some(entry) => format!(" {} ", entry.name),
                None => format!(" {} items ", entries.with(Vec::len)),
            };
            let room = (geometry.width.get() - 4).max(1);
            if char_count(&summary) > room {
                summary
                    .chars()
                    .take((room - 1) as usize)
                    .collect::<String>()
                    + " "
            } else {
                summary
            }
        })
        .named("Panel.footer_text");
        let name_width =
            Computed::new(move || (geometry.width.get() - 12).max(1)).named("Panel.name_width");

        // Creation order is flush order: rebuild the listing, put the cursor
        // somewhere real, then scroll to it.
        let note = return_to.clone();
        effect(move || {
            // Re-read the directory whenever the path or the token changes.
            reload_token.get(); // read for the dependency; this is what Ctrl+R moves
            let (listing, problem) = path.with(|path| read_directory(path));
            let target = note.borrow_mut().take();
            let index = target
                .and_then(|target| listing.iter().position(|item| item.name == target))
                .unwrap_or(0);
            entries.set(listing);
            error.set(problem);
            cursor.set(index as i32);
            scroll.set(0);
        })
        .named("Panel.rescan");
        effect(move || {
            // Keep the cursor on a row that exists, however the listing
            // changed.  Assigning what it also reads is allowed here: an
            // effect's own writes are part of the run it is in.
            let last = entries.with(Vec::len) as i32 - 1;
            let current = cursor.get();
            cursor.set(if last >= 0 { current.clamp(0, last) } else { 0 });
        })
        .named("Panel.clamp_cursor");
        effect(move || {
            // Scroll just far enough to keep the cursor on screen.  The
            // scroll is read untracked because this is the effect that
            // assigns it; subscribing to it would be a loop.
            let (current, rows) = (cursor.get(), rows.get());
            let offset = scroll.get_untracked();
            if current < offset {
                scroll.set(current);
            } else if current >= offset + rows {
                scroll.set(current - rows + 1);
            }
        })
        .named("Panel.follow_cursor");

        Panel {
            geometry,
            path,
            entries,
            error,
            cursor,
            scroll,
            active,
            reload_token,
            rows,
            selected,
            title_text,
            footer_text,
            name_width,
            return_to,
        }
    }

    // -- model ---------------------------------------------------------------

    /// Re-read the directory this panel shows.
    fn reload(&self) {
        self.reload_token.update(|token| token + 1);
    }

    fn move_cursor(&self, delta: i32) {
        if self.entries.with(Vec::is_empty) {
            return;
        }
        // Deliberately unclamped: the clamping effect owns that invariant.
        self.cursor.update(|cursor| cursor + delta);
    }

    /// Descend into the selected directory.
    fn enter(&self) {
        let Some(entry) = self.selected.get() else {
            return;
        };
        if !entry.is_dir {
            return;
        }
        let path = self.path.get();
        // The rescan is deferred, so the cursor we want afterwards has to be
        // left behind as a note rather than applied on the next line.
        *self.return_to.borrow_mut() = if entry.name == ".." {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        } else {
            None
        };
        let target = path.join(&entry.name);
        self.path
            .set(std::fs::canonicalize(&target).unwrap_or(target));
    }

    // -- painting ------------------------------------------------------------

    fn render_title(&self, frame: &Frame, surface: &mut dyn Surface) {
        let label = self.title_text.get();
        let style = self.geometry.part_style("title", &[], &[]);
        let x = ((frame.width - char_count(&label)) / 2).max(1);
        surface.draw_text(x, 0, &label, style, None);
    }

    /// Whether to reserve the icon gutter.
    ///
    /// Both halves have to agree, the way a terminal's mouse support and the
    /// caller's wish for it do: the sheet says whether icons are wanted and
    /// the terminal says whether its font could draw one.
    fn show_icons(&self) -> bool {
        self.geometry.property(&Panel::ICONS) != Value::Keyword("none".to_string())
            && self.geometry.glyphs() >= GLYPHS_NERD
    }

    /// Columns held back at the left of a row for the icon.
    ///
    /// Two, not one.  A Nerd Font *Mono* build patches its icons to a single
    /// cell but the plain build does not, and no width table records which is
    /// installed; spending the second cell on a space means a glyph that comes
    /// out double-width covers it instead of shoving the name along.
    fn gutter(&self) -> i32 {
        if self.show_icons() { 2 } else { 0 }
    }

    fn render_entries(&self, frame: &Frame, surface: &mut dyn Surface) {
        if let Some(error) = self.error.get() {
            let style = self.geometry.part_style("error", &[], &[]);
            surface.draw_text(2, 2, &error, style, Some(frame.width - 4));
            return;
        }
        // Still an explicit limit: the name stops where the size column
        // begins, which is nearer than the edge the surface would clip at.
        let gutter = self.gutter();
        let (name_width, scroll, cursor, active) = (
            (self.name_width.get() - gutter).max(1),
            self.scroll.get(),
            self.cursor.get(),
            self.active.get(),
        );
        self.entries.with(|entries| {
            for row in 0..self.rows.get() {
                let index = scroll + row;
                let Some(entry) = usize::try_from(index)
                    .ok()
                    .and_then(|index| entries.get(index))
                else {
                    break;
                };
                // The cursor only shows on the panel that has focus, so the
                // two conditions are ANDed here rather than left to an
                // `:active` selector: the row fill below is gated on the same
                // answer.
                let selected = index == cursor && active;
                let classes: &[&str] = if entry.is_dir { &["directory"] } else { &[] };
                let style = self
                    .geometry
                    .part_style("row", classes, &[("selected", selected)]);
                let y = 1 + row;
                if selected {
                    surface.fill(1, y, frame.width - 2, 1, ' ', style);
                }
                if gutter > 0 {
                    let icon = icons::icon_for(&entry.name, entry.is_dir).to_string();
                    surface.draw_text(1, y, &icon, style, Some(gutter));
                }
                surface.draw_text(1 + gutter, y, &entry.name, style, Some(name_width));
                surface.draw_text(frame.width - 9, y, &entry.display_size(), style, Some(8));
            }
        });
    }

    fn render_footer(&self, frame: &Frame, surface: &mut dyn Surface) {
        let summary = self.footer_text.get();
        let x = ((frame.width - char_count(&summary)) / 2).max(1);
        let style = self.geometry.part_style("footer", &[], &[]);
        surface.draw_text(x, frame.height - 1, &summary, style, None);
    }
}

impl Widget for Panel {
    /// Open the row that was double-clicked: a directory, or `..` up.
    ///
    /// The original's mouse, and the panel's own rather than the
    /// application's -- this needs nothing but the panel it lands on, so it
    /// belongs to the panel, the way `Manager::on_key` holds the keys that
    /// need to know which panel is active and `Console::on_key` holds the
    /// scrollback.  Routing here is by position, so the event arrives in this
    /// panel's coordinates and the listing row is `event.y - 1`, the 1 being
    /// the top frame.
    ///
    /// It only has to enter.  navkit delivers the press that completed the
    /// double-click *as well*, and that press has already moved the cursor
    /// onto this row -- which is what the additive delivery is for.
    /// [`Panel::enter`] does nothing on a file and on a row with nothing on
    /// it, and treats `..` as the directory it is, so the guard here is only
    /// about rows inside the listing rather than the frame.
    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        if event.button != MouseButton::Left {
            return handled(false);
        }
        if (0..self.rows.get()).contains(&(event.y - 1)) {
            self.enter();
        }
        handled(true)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.draw_box(
            0,
            0,
            frame.width,
            frame.height,
            frame.style,
            self.geometry.box_charset(),
            Some(' '),
        );
        self.render_title(frame, surface);
        self.render_entries(frame, surface);
        self.render_footer(frame, surface);
    }
}

/// The pull-down menu bar across the top of the screen.
struct MenuBar {
    geometry: Geometry,
}

impl Widget for MenuBar {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let (label, hotkey_style) = (frame.style, self.geometry.part_style("hotkey", &[], &[]));
        surface.fill(0, 0, frame.width, 1, ' ', label);
        let mut column = 1;
        for item in MENU_ITEMS {
            let (hotkey, rest) = item.split_at(1);
            surface.draw_text(column, 0, hotkey, hotkey_style, None);
            surface.draw_text(column + 1, 0, rest, label, None);
            column += char_count(item) + 2;
        }
    }
}

/// The F1..F10 hint bar across the bottom of the screen.
struct KeyBar {
    geometry: Geometry,
}

impl Widget for KeyBar {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let label_style = frame.style;
        let number_style = self.geometry.part_style("number", &[], &[]);
        surface.fill(0, 0, frame.width, 1, ' ', label_style);
        let slot = (frame.width / FUNCTION_KEYS.len() as i32).max(3);
        for (index, label) in FUNCTION_KEYS.iter().enumerate() {
            let column = index as i32 * slot;
            if column >= frame.width {
                break;
            }
            let number = (index + 1).to_string();
            let number_width = char_count(&number);
            surface.draw_text(column, 0, &number, number_style, None);
            let label_width = (slot - number_width).max(0) as usize;
            surface.draw_text(
                column + number_width,
                0,
                &format!("{label:<label_width$}"),
                label_style,
                Some(slot - number_width),
            );
        }
    }
}

/// The screen a program Navigator started paints on.
///
/// This is what Ctrl+O reveals.  DOS Navigator could show the last command's
/// output behind its panels because in DOS there was one screen and the
/// output was still in it; a terminal will not give its cells back, so the
/// only way to have them is to have received them.  A shell runs on a pty
/// this widget owns, its output goes through [`ConsoleScreen`], and what
/// arrives is a grid of cells like any other -- which is why the menu bar and
/// the key bar can stay painted over it, and why it can be scrolled back
/// through.
struct Console {
    geometry: Geometry,
    cwd: PathBuf,
    /// Bumped whenever the child writes, so the reactive layer knows the cells
    /// moved.  The screen behind it is not observable -- it is a great deal of
    /// mutable state that changes together -- so one counter stands for it.
    revision: Reactive<u64>,
    screen: Rc<RefCell<ConsoleScreen>>,
    process: Rc<RefCell<Option<PtyProcess>>>,
    is_seeded: Cell<bool>,
    /// Never start a child: most of what Ctrl+O does is which widgets paint,
    /// and that is worth testing without a process in the way.
    is_quiet: Cell<bool>,
    /// When set, what [`Console::send`] would have typed is kept here instead.
    typed: RefCell<Option<Vec<Vec<u8>>>>,
}

impl Console {
    fn new(cwd: PathBuf, geometry: Geometry) -> Console {
        let screen = Rc::new(RefCell::new(ConsoleScreen::new(80, 24)));
        let process = Rc::new(RefCell::new(None::<PtyProcess>));
        // The pty is told how big it is whenever this widget is, which is the
        // whole of the resize handling: the kernel raises SIGWINCH on the
        // child itself once the size is set.
        let (follow_screen, follow_process) = (screen.clone(), process.clone());
        effect(move || {
            let (columns, lines) = (geometry.width.get().max(1), geometry.height.get().max(1));
            follow_screen.borrow_mut().resize(columns, lines);
            if let Some(process) = follow_process.borrow_mut().as_mut() {
                process.set_size(clamp_u16(columns), clamp_u16(lines));
            }
        })
        .named("Console.follow_size");
        // It has the screen, so it should have the keyboard -- which is what
        // `Navigator::on_key' always said in words.  Saying it to navkit as
        // well is what gets the child's own cursor drawn: the application
        // asks whichever widget the keys are going to where its caret belongs.
        geometry.can_focus.set(true);
        Console {
            geometry,
            cwd,
            revision: Reactive::new(0).named("Console.revision"),
            screen,
            process,
            is_seeded: Cell::new(false),
            is_quiet: Cell::new(false),
            typed: RefCell::new(None),
        }
    }

    // -- the child ------------------------------------------------------------

    /// Start a program on the console -- `$SHELL` unless `argv` says -- unless
    /// one is already running.  `id` is this widget's, which is how the
    /// child's output finds its way back here on the loop.
    fn start(&self, id: WidgetId, context: &AppContext, argv: Option<Vec<String>>) {
        if self.is_quiet.get() || self.is_running() {
            return;
        }
        if !self.is_seeded.get() {
            // Whatever was on the real screen before Navigator ran, if this
            // host happens to keep it.  Once only, and before the shell's
            // first prompt lands on top of it.
            self.is_seeded.set(true);
            seed_from_host(&mut self.screen.borrow_mut());
        }
        let shell = argv.unwrap_or_else(|| {
            vec![
                std::env::var("SHELL")
                    .ok()
                    .filter(|shell| !shell.is_empty())
                    .unwrap_or_else(|| "/bin/sh".to_string()),
            ]
        });
        let frame = self.geometry.frame();
        let mut process = PtyProcess::new(&shell)
            .with_cwd(self.cwd.clone())
            .with_size(clamp_u16(frame.width), clamp_u16(frame.height))
            .on_output(move |context, data| {
                if let Some(console) = context.tree.get::<Console>(id) {
                    console.on_output(&data);
                }
            })
            .on_exit(move |context, _status| {
                if let Some(console) = context.tree.get::<Console>(id) {
                    console.on_exit();
                }
            });
        if process.start(&context.waker()).is_ok() {
            *self.process.borrow_mut() = Some(process);
        }
    }

    fn is_running(&self) -> bool {
        self.process
            .borrow()
            .as_ref()
            .is_some_and(PtyProcess::is_running)
    }

    fn stop(&self) {
        if let Some(mut process) = self.process.borrow_mut().take() {
            process.terminate();
            process.close();
        }
    }

    fn on_output(&self, data: &[u8]) {
        self.screen.borrow_mut().feed(data);
        self.revision.update(|revision| revision + 1);
    }

    fn on_exit(&self) {
        // Only the child that finished: a newer one may have been started
        // while its exit was on its way here.
        let mut process = self.process.borrow_mut();
        if process
            .as_ref()
            .is_some_and(|process| !process.is_running())
        {
            *process = None;
        }
        drop(process);
        self.revision.update(|revision| revision + 1);
    }

    // -- input ----------------------------------------------------------------

    /// Type `event` at the child; `false` if there is nobody to type at.
    fn send(&self, event: &KeyEvent) -> bool {
        if let Some(typed) = self.typed.borrow_mut().as_mut() {
            typed.push(encode_key(event));
            return true;
        }
        let process = self.process.borrow();
        let Some(process) = process.as_ref().filter(|process| process.is_running()) else {
            return false;
        };
        let data = encode_key(event);
        if data.is_empty() {
            return false;
        }
        process.write(&data);
        true
    }

    fn scroll_back(&self) {
        self.screen.borrow_mut().prev_page();
        self.revision.update(|revision| revision + 1);
    }

    fn scroll_forward(&self) {
        self.screen.borrow_mut().next_page();
        self.revision.update(|revision| revision + 1);
    }
}

fn clamp_u16(value: i32) -> u16 {
    value.clamp(1, i32::from(u16::MAX)) as u16
}

impl Widget for Console {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.revision.get(); // read for the dependency: this is what output moves
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
        self.screen.borrow_mut().blit_into(surface, 0, 0);
    }

    /// Where the child program put its cursor, for navkit to place ours.
    ///
    /// This used to be a reversed cell painted by hand, because the
    /// terminal's own cursor was hidden for the whole run.  The real one
    /// blinks the way the user configured it, is the shape they chose, and is
    /// where a screen reader and the terminal's own copy-mode agree it is.
    ///
    /// `None` while the view is scrolled back: the rows on screen are history
    /// then, and the live cursor's position means nothing among them.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        let screen = self.screen.borrow();
        if screen.scrolled_back() {
            return None;
        }
        let (column, row, is_hidden) = screen.cursor();
        (!is_hidden).then_some((column, row))
    }

    /// Everything typed while the console has the keyboard.
    ///
    /// It has the screen, so it has the keys: the two scrollback bindings are
    /// kept back and the rest goes to the child.  **Including the keys it has
    /// nobody to send to** -- a console with no child still swallows them
    /// rather than letting them fall through to the desktop underneath, which
    /// is showing nothing and would act on keys the user aimed at a shell.
    ///
    /// The way out is not here.  Ctrl+O and quit are the application's, and
    /// the application sees every key before the tree does.
    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if event.matches(&["shift+pageup"]) {
            self.scroll_back();
        } else if event.matches(&["shift+pagedown"]) {
            self.scroll_forward();
        } else {
            self.send(event);
        }
        handled(true)
    }
}

/// The Navigator desktop: menu bar, two panels and the key bar.
///
/// `Copy`, because it is only handles: the hooks take a copy out of the tree
/// and leave the tree free to change.
#[derive(Clone, Copy)]
struct Manager {
    menu: WidgetId,
    left: WidgetId,
    right: WidgetId,
    console: WidgetId,
    keybar: WidgetId,
    /// Whether Ctrl+O has swapped the panels for the console.  Reactive, so
    /// the three widgets that care bind to it and nothing has to be repainted
    /// by hand.
    console_visible: Reactive<bool>,
    left_active: Reactive<bool>,
    right_active: Reactive<bool>,
    /// Whichever panel currently has the cursor.
    active_panel: Computed<WidgetId>,
}

impl Manager {
    /// Build the desktop in `tree` and return its id.
    fn build(tree: &mut Tree, left: PathBuf, right: PathBuf, scheme: Stylesheet) -> WidgetId {
        let menu = tree.insert_with(Frame::default(), |geometry| MenuBar { geometry });
        let console = tree.insert_with(Frame::default(), |geometry| {
            Console::new(left.clone(), geometry)
        });
        let left = tree.insert_with(Frame::default(), |geometry| Panel::new(left, geometry));
        let right = tree.insert_with(Frame::default(), |geometry| Panel::new(right, geometry));
        let keybar = tree.insert_with(Frame::default(), |geometry| KeyBar { geometry });
        let left_active = tree.get::<Panel>(left).expect("a Panel").active;
        let right_active = tree.get::<Panel>(right).expect("a Panel").active;
        let active_panel = Computed::new(move || if left_active.get() { left } else { right })
            .named("Manager.active_panel");
        let manager = Manager {
            menu,
            left,
            right,
            console,
            keybar,
            console_visible: Reactive::new(false).named("Manager.console_visible"),
            left_active,
            right_active,
            active_panel,
        };
        let id = tree.insert(manager, Frame::default());
        // The desktop brings its own look, so the tree is styled with or
        // without an application around it.
        tree.geometry(id).set_stylesheet(scheme);
        for child in [menu, left, right, console, keybar] {
            tree.add(id, child);
        }
        manager.place(tree);
        left_active.set(true);
        id
    }

    /// Say how the desktop is divided, once, in terms of its own size.
    ///
    /// There is no `layout` method to go with this: every size that depends
    /// on the terminal is an expression, so a resize propagates by itself.
    /// This is the shape a `*.nml` file will compile to.
    fn place(&self, tree: &Tree) {
        let menu = tree.geometry(self.menu);
        menu.x.set(0);
        menu.y.set(0);
        menu.width.bind(move || menu.container().width.get());
        menu.height.bind(|| 1);

        let keybar = tree.geometry(self.keybar);
        keybar.x.set(0);
        keybar
            .y
            .bind(move || (keybar.container().height.get() - 1).max(1));
        keybar.width.bind(move || keybar.container().width.get());
        keybar.height.bind(|| 1);

        let left = tree.geometry(self.left);
        left.x.set(0);
        left.y.set(1);
        left.width.bind(move || left.container().width.get() / 2);
        left.height
            .bind(move || (left.container().height.get() - 2).max(3));

        let right = tree.geometry(self.right);
        right.y.set(1);
        right.x.bind(move || right.container().width.get() / 2);
        right.width.bind(move || {
            let width = right.container().width.get();
            width - width / 2
        });
        right
            .height
            .bind(move || (right.container().height.get() - 2).max(3));

        // The console covers the band the two panels share, and the three of
        // them take turns.  This is the whole of Ctrl+O: `visible' is
        // reactive, so flipping the flag repaints without a layout pass, and
        // the menu bar and key bar are simply left alone -- which is why they
        // stay drawn over the output, as they were in DOS Navigator.
        let console = tree.geometry(self.console);
        console.x.set(0);
        console.y.set(1);
        console.width.bind(move || console.container().width.get());
        console
            .height
            .bind(move || (console.container().height.get() - 2).max(1));
        let console_visible = self.console_visible;
        console.visible.bind(move || console_visible.get());
        left.visible.bind(move || !console_visible.get());
        right.visible.bind(move || !console_visible.get());
    }

    /// Show or hide the console, starting its shell the first time.
    ///
    /// The focus moves with the flag, and **in the same call rather than
    /// from an effect**.  An effect runs at the next flush, which is after
    /// the whole batch of events has been dispatched -- so a Ctrl+O and the
    /// keystroke behind it, arriving together as a paste or fast typing do,
    /// would be routed by a focus that had not moved yet and the second key
    /// would go to the panels.
    fn toggle_console(&self, context: &AppContext) {
        let is_showing = !self.console_visible.get();
        if is_showing && let Some(console) = context.tree.get::<Console>(self.console) {
            console.start(self.console, context, None);
        }
        self.console_visible.set(is_showing);
        if is_showing {
            context.tree.focus(self.console);
        } else if context.tree.focused() == Some(self.console) {
            context.tree.set_focused(None);
        }
    }

    fn console<'a>(&self, tree: &'a Tree) -> &'a Console {
        tree.get::<Console>(self.console).expect("a Console")
    }

    fn switch_panel(&self) {
        let (left, right) = (self.left_active.get(), self.right_active.get());
        self.left_active.set(right);
        self.right_active.set(left);
    }
}

impl Widget for Manager {
    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        surface.fill(0, 0, frame.width, frame.height, ' ', frame.style);
    }

    /// The desktop's own keys: moving about the panels, and Alt+X.
    ///
    /// Reached only when nothing nearer the keyboard claimed the key, which
    /// while the console is showing means never -- the console holds the
    /// focus and swallows what it does not use, so none of this needs to ask
    /// whether it is visible.  That question used to be an `if` at the top
    /// of `Navigator::on_key`; the focus path answers it now.
    ///
    /// Alt+X is here rather than with the other two ways out because it has
    /// always been a desktop key: with the console up it is a keystroke for
    /// the child, and the child gets it by this method never running.
    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(self.desktop_key(tree, event))
    }
}

impl Manager {
    /// [`Manager`]'s `on_key`, which has nothing to await.
    fn desktop_key(&self, tree: &mut Tree, event: &KeyEvent) -> bool {
        if event.matches(&["alt+x"]) {
            tree.exit();
            return true;
        }
        if event.matches(&["tab"]) {
            self.switch_panel();
            return true;
        }
        let Some(panel) = tree.get::<Panel>(self.active_panel.get()) else {
            return false;
        };
        let page = (panel.rows.get() - 1).max(1);
        let count = panel.entries.with(Vec::len) as i32;
        if event.matches(&["up"]) {
            panel.move_cursor(-1);
        } else if event.matches(&["down"]) {
            panel.move_cursor(1);
        } else if event.matches(&["pageup"]) {
            panel.move_cursor(-page);
        } else if event.matches(&["pagedown"]) {
            panel.move_cursor(page);
        } else if event.matches(&["home"]) {
            panel.move_cursor(-count);
        } else if event.matches(&["end"]) {
            panel.move_cursor(count);
        } else if event.matches(&["enter"]) {
            panel.enter();
        } else if event.matches(&["ctrl+r"]) {
            panel.reload();
        } else {
            return false;
        }
        true
    }
}

/// The file manager application.
struct Navigator {
    manager: WidgetId,
}

impl Navigator {
    /// The application, both panels built, titled and coloured; callers may
    /// still change its terminal.
    fn application(
        left: PathBuf,
        right: PathBuf,
        scheme: Stylesheet,
    ) -> Result<Application<Navigator>, StylesheetError> {
        let mut application = Application::new(Navigator {
            manager: WidgetId::default(),
        })
        .with_title("Navigator");
        let manager = Manager::build(&mut application.context.tree, left, right, scheme);
        application.hooks.manager = manager;
        application.set_root(Some(manager));
        Ok(application)
    }

    /// The desktop: a copy of its handles.
    fn manager(&self, tree: &Tree) -> Manager {
        *tree
            .get::<Manager>(self.manager)
            .expect("the root is a Manager")
    }
}

impl Hooks for Navigator {
    async fn on_stop(&mut self, context: &mut AppContext) {
        // The shell would otherwise outlive the terminal it was talking to.
        self.manager(&context.tree).console(&context.tree).stop();
    }

    /// Only the keys that mean the same thing wherever the focus is.
    ///
    /// An application hook runs before the widgets, which is what makes it
    /// the right place for exactly these and the wrong place for anything
    /// else: whatever is kept here is kept from the console, from the panels
    /// and from every dialog that has not been written yet.  Ctrl+O is the
    /// way in and out of the console, and F10 and Ctrl+Q are the way out of
    /// Navigator -- both of which have to work while a child program is
    /// eating every other keystroke.
    ///
    /// Everything else went to the widget that owns it: `Console::on_key`
    /// for the console's scrollback and the child, `Manager::on_key` for
    /// moving about the panels and for Alt+X.
    async fn on_key(&mut self, context: &mut AppContext, event: &KeyEvent) -> bool {
        if event.matches(&["ctrl+o"]) {
            self.manager(&context.tree).toggle_console(context);
            return true;
        }
        if event.matches(&["f10", "ctrl+q"]) {
            context.exit();
            return true;
        }
        false
    }

    async fn on_mouse_click(&mut self, context: &mut AppContext, event: &MouseClickEvent) -> bool {
        let manager = self.manager(&context.tree);
        if manager.console_visible.get() {
            if event.is_wheel()
                && context
                    .tree
                    .frame(manager.console)
                    .contains(event.x, event.y)
            {
                let console = manager.console(&context.tree);
                if event.button == MouseButton::WheelUp {
                    console.scroll_back();
                } else {
                    console.scroll_forward();
                }
                return true;
            }
            return false;
        }
        for id in [manager.left, manager.right] {
            let frame = context.tree.frame(id);
            if !frame.contains(event.x, event.y) {
                continue;
            }
            if manager.active_panel.get() != id {
                manager.switch_panel();
            }
            let Some(panel) = context.tree.get::<Panel>(id) else {
                return false;
            };
            if event.is_wheel() {
                panel.move_cursor(if event.button == MouseButton::WheelUp {
                    -3
                } else {
                    3
                });
            } else if event.action == MouseAction::Press && event.button == MouseButton::Left {
                let row = event.y - frame.y - 1;
                if (0..panel.rows.get()).contains(&row) {
                    panel.move_cursor(panel.scroll.get() + row - panel.cursor.get());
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

const USAGE: &str = "\
usage: nav [-h] [--version] [--theme NAME] [--list-themes]
           [--palette {dos,terminal}] [--glyphs {auto,ascii,unicode,nerd}]
           [--reprogram-palette]
           [left] [right]";

const HELP: &str = "\
Navigator -- a recreation of DOS Navigator for POSIX terminals.

positional arguments:
  left           the directory the left panel opens
  right          the directory the right panel opens

options:
  -h, --help     show this help message and exit
  --version      print the version, and which copy of Navigator is running
  --theme NAME   a colour scheme from navigator/styles/themes (default: default)
  --list-themes  print the theme names and exit
  --palette {dos,terminal}
                 what a colour name in a theme means: the VGA register
                 value DOS Navigator asked for (default), or whatever the
                 terminal's own scheme paints for it
  --glyphs {auto,ascii,unicode,nerd}
                 which characters the terminal's font can draw: `ascii' for
                 plain +-| frames, `unicode' for box drawing, `nerd' to add a
                 Nerd Font icon beside each name (default: detect)
  --reprogram-palette
                 rewrite the terminal's sixteen colour registers to the DOS
                 palette for as long as Navigator runs -- the only thing
                 that helps on a terminal that names no other colours";

/// What the command line asked for.
#[derive(Debug, Default, PartialEq)]
struct Arguments {
    left: Option<String>,
    right: Option<String>,
    theme: Option<String>,
    list_themes: bool,
    /// `--palette`: `Some(true)` for `dos`, `Some(false)` for `terminal`.
    is_dos_palette: Option<bool>,
    /// `--glyphs`: a `GLYPHS_*` tier, or `None` for `auto`.
    glyphs: Option<u8>,
    reprogram_palette: bool,
    help: bool,
    version: bool,
}

/// Read the command line, as Python's argparse did: options may come before,
/// between or after the two directories, and `--theme=NAME` is `--theme NAME`.
fn parse_arguments(arguments: &[String]) -> Result<Arguments, String> {
    let mut parsed = Arguments::default();
    let mut positional = Vec::new();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "-h" | "--help" => parsed.help = true,
            // Acted on where it stands, as argparse's version action is: what
            // follows it is never read, so it cannot fail the command.
            "--version" => {
                parsed.version = true;
                return Ok(parsed);
            }
            "--list-themes" => parsed.list_themes = true,
            "--reprogram-palette" => parsed.reprogram_palette = true,
            "--palette" => match rest.next() {
                Some(choice) => parsed.is_dos_palette = Some(palette_choice(choice)?),
                None => return Err("argument --palette: expected one argument".to_string()),
            },
            option if option.starts_with("--palette=") => {
                parsed.is_dos_palette = Some(palette_choice(&option["--palette=".len()..])?);
            }
            "--glyphs" => match rest.next() {
                Some(choice) => parsed.glyphs = glyphs_choice(choice)?,
                None => return Err("argument --glyphs: expected one argument".to_string()),
            },
            option if option.starts_with("--glyphs=") => {
                parsed.glyphs = glyphs_choice(&option["--glyphs=".len()..])?;
            }
            "--theme" => match rest.next() {
                Some(theme) => parsed.theme = Some(theme.clone()),
                None => return Err("argument --theme: expected one argument".to_string()),
            },
            "--" => positional.extend(rest.by_ref().cloned()),
            option if option.starts_with("--theme=") => {
                parsed.theme = Some(option["--theme=".len()..].to_string());
            }
            option if option.starts_with('-') && option.len() > 1 => {
                return Err(format!("unrecognized arguments: {option}"));
            }
            _ => positional.push(argument.clone()),
        }
    }
    if positional.len() > 2 {
        return Err(format!(
            "unrecognized arguments: {}",
            positional[2..].join(" ")
        ));
    }
    let mut positional = positional.into_iter();
    parsed.left = positional.next();
    parsed.right = positional.next();
    Ok(parsed)
}

/// `--palette`'s value: `dos` pins the VGA registers, `terminal` does not.
fn palette_choice(choice: &str) -> Result<bool, String> {
    match choice {
        "dos" => Ok(true),
        "terminal" => Ok(false),
        _ => Err(format!(
            "argument --palette: invalid choice: '{choice}' (choose from 'dos', 'terminal')"
        )),
    }
}

/// `--glyphs`'s value: a tier, or `None` for `auto` -- whatever was detected.
fn glyphs_choice(choice: &str) -> Result<Option<u8>, String> {
    match choice {
        "auto" => Ok(None),
        "ascii" | "unicode" | "nerd" => Ok(tier_named(choice)),
        _ => Err(format!(
            "argument --glyphs: invalid choice: '{choice}' (choose from 'auto', 'ascii', 'unicode', 'nerd')"
        )),
    }
}

/// Report a command-line mistake the way argparse does, with status 2.
fn usage_error(message: &str) -> ExitCode {
    eprintln!("{USAGE}\nnav: error: {message}");
    ExitCode::from(2)
}

/// What `--version` prints: the version, and *which copy* is running.
///
/// The second half is the useful half.  Navigator can be installed several
/// ways at once -- a system package in `/usr/bin`, a `cargo install` copy in
/// `~/.cargo/bin`, a checkout's `target/` -- and a user's own directories come
/// before `/usr/bin` on nearly every PATH, so the one that runs is often not
/// the one that was just installed.  Printing the path turns that from a
/// mystery into a glance, which is why `pip --version` does it and why
/// Python's banner follows it.
///
/// The version is Cargo's, fixed when the binary was compiled, so unlike
/// Python's there is no installed metadata that could disagree with the
/// source.  The path is the executable itself, where Python names the package
/// directory and its interpreter: a native binary has no interpreter to name.
fn version_banner() -> String {
    let here = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_or_else(
            |_| "an unknown path".to_string(),
            |path| path.display().to_string(),
        );
    format!("nav {} from {here}", env!("CARGO_PKG_VERSION"))
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments = match parse_arguments(&arguments) {
        Ok(arguments) => arguments,
        Err(message) => return usage_error(&message),
    };
    if arguments.version {
        println!("{}", version_banner());
        return ExitCode::SUCCESS;
    }
    if arguments.help {
        println!("{USAGE}\n\n{HELP}");
        return ExitCode::SUCCESS;
    }
    if arguments.list_themes {
        println!("{}", theme_names().join("\n"));
        return ExitCode::SUCCESS;
    }
    let scheme = match load_scheme(arguments.theme.as_deref().unwrap_or(DEFAULT_THEME), &[]) {
        Ok(scheme) => scheme,
        Err(message) => return usage_error(&message),
    };

    let left = match &arguments.left {
        Some(argument) => resolve(argument),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
    };
    let right = arguments
        .right
        .as_deref()
        .map_or_else(|| left.clone(), resolve);

    // A theme that names its colours is transcribing a palette that left the
    // VGA registers alone, so `blue` means the value that adapter held and
    // not whatever this terminal calls blue -- which is why Navigator pins by
    // default where navkit, knowing nothing of DOS, does not.  Precedence runs
    // flag, then NAVKIT_PALETTE, then that default; `detect` handles the last
    // two, and an explicit flag is applied over its answer.
    let mut info = TerminalInfo::detect(is_a_tty(), Some(VGA_PALETTE), None);
    if let Some(is_dos) = arguments.is_dos_palette {
        info.palette = is_dos.then_some(VGA_PALETTE);
    }
    // Same three-step precedence for the character repertoire, and the same
    // reason for spelling it out: `detect` has already weighed NAVKIT_GLYPHS
    // against what it found, so the flag is applied over that answer.
    if let Some(glyphs) = arguments.glyphs {
        info.glyphs = glyphs;
    }
    let terminal =
        Terminal::with_info(true, info).reprogramming_palette(arguments.reprogram_palette);

    let outcome = Navigator::application(left, right, scheme)
        .map(|application| application.with_terminal(terminal))
        .map_err(|error| error.to_string())
        .and_then(|mut application| application.run().map_err(|error| error.to_string()));
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nav: {error}");
            ExitCode::FAILURE
        }
    }
}

mod icons;
#[cfg(test)]
mod tests;
