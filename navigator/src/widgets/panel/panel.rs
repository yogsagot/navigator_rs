//! The file listing panel, and the entries it lists.
//!
//! Python's `navigator/widgets/panel.py`.  Its geometry is assigned by the
//! desktop's markup and its listing follows its `path` rather than being
//! refreshed by hand.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::glyphs::GLYPHS_NERD;
use navkit::reactive::{Computed, Reactive, effect};
use navkit::stylesheet::{StyleProperty, Value};
use navkit::widget::Geometry;
use navkit::{
    DoubleClickEvent, Frame, Handled, MouseButton, Surface, Tree, Widget, WidgetId, handled,
};

use crate::icons;
use crate::widgets::char_count;

/// One line in a panel: a name, whether it is a directory, and its size.
#[derive(Debug, Clone, PartialEq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

impl DirEntry {
    /// ".." first, then directories, then files -- as in the original.
    pub fn sort_key(&self) -> (bool, bool, String) {
        (self.name != "..", !self.is_dir, self.name.to_lowercase())
    }

    pub fn display_size(&self) -> String {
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
pub struct Panel {
    pub geometry: Geometry,
    pub path: Reactive<PathBuf>,
    pub entries: Reactive<Vec<DirEntry>>,
    pub error: Reactive<Option<String>>,
    pub cursor: Reactive<i32>,
    pub scroll: Reactive<i32>,
    pub active: Reactive<bool>,
    /// Bumped to re-read a directory whose path has not changed.
    pub reload_token: Reactive<u64>,
    /// How many listing lines fit between the top and bottom frame.
    pub rows: Computed<i32>,
    /// The entry the cursor is on, if the listing has one.
    pub selected: Computed<Option<DirEntry>>,
    /// The path across the top frame, clipped to fit.
    pub title_text: Computed<String>,
    /// The selected name, or an item count when there is nothing to name.
    pub footer_text: Computed<String>,
    /// How much of a listing line is left once the size column is taken.
    pub name_width: Computed<i32>,
    /// Set by [`Panel::enter`] for the rescan that is about to happen, so the
    /// cursor can land on the directory we just climbed out of.
    pub return_to: Rc<RefCell<Option<String>>>,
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
    pub const ICONS: StyleProperty = StyleProperty::keyword("icons", "auto", &["auto", "none"]);

    /// A panel listing `.` until its path is set: how markup builds one.
    ///
    /// A child block compiles to `insert(tree, frame)` and nothing else --
    /// markup sets every property *after* construction -- so a required path
    /// is what would keep this widget out of a document altogether.  `.` is
    /// what Python's reactive defaults to, and the cost is one directory scan
    /// against it before the desktop seeds the real one.
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| Panel::new(PathBuf::from("."), geometry))
    }

    pub fn new(path: PathBuf, geometry: Geometry) -> Panel {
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
    pub fn reload(&self) {
        self.reload_token.update(|token| token + 1);
    }

    pub fn move_cursor(&self, delta: i32) {
        if self.entries.with(Vec::is_empty) {
            return;
        }
        // Deliberately unclamped: the clamping effect owns that invariant.
        self.cursor.update(|cursor| cursor + delta);
    }

    /// Descend into the selected directory.
    pub fn enter(&self) {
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
    pub fn show_icons(&self) -> bool {
        self.geometry.property(&Panel::ICONS) != Value::Keyword("none".to_string())
            && self.geometry.glyphs() >= GLYPHS_NERD
    }

    /// Columns held back at the left of a row for the icon.
    ///
    /// Two, not one.  A Nerd Font *Mono* build patches its icons to a single
    /// cell but the plain build does not, and no width table records which is
    /// installed; spending the second cell on a space means a glyph that comes
    /// out double-width covers it instead of shoving the name along.
    pub fn gutter(&self) -> i32 {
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
    /// What a sheet may reach inside a listing: the path across the top
    /// frame, one row, the summary along the bottom, and the message a
    /// directory that would not open leaves in place of the rows.
    fn parts(&self) -> &'static [&'static str] {
        &["title", "row", "footer", "error"]
    }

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
