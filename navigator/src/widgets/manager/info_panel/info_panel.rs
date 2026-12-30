//! Ctrl+L: what DOS Navigator's `TDiskInfo` showed in the passive panel's
//! place.
//!
//! The lines are [`diskinfo::lines`]; the disk and the machine are read on a
//! thread ([`diskinfo::gather`]) whenever the directory it describes changes
//! or is re-read (`cmRereadInfo`), and what was read last stays up meanwhile.
//! A line is centred, as `Wrt` centred it, but for the information file's,
//! which start at the left; `~` runs are drawn in the `highlight` part, and
//! the file's rule across the frame's colour.
//!
//! Python's `show` is a method; here it is [`InfoHandle::show`], a `Clone`
//! handle of the panel's cells, since the manager's follow effect calls it and
//! an effect cannot hold the tree.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::glyphs;
use navkit::reactive::Reactive;
use navkit::timers::Repeats;
use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};
use navml::background::Background;

use crate::diskinfo::{self, DiskFacts, Line, Sources};
use crate::settings;
use crate::widgets::manager::panel::panel::DirEntry;

/// Where a box charset keeps its horizontal line.
pub const HORIZONTAL: usize = 4;

/// Where the panel reads the disk and the machine.
static READER: Background = Background::new("nav-info", 1);

/// Ctrl+L: the active panel's directory, its file system and the machine.
pub struct InfoPanel {
    pub geometry: Geometry,
    /// The directory described.
    pub directory: Reactive<Option<PathBuf>>,
    /// The entries it lists, for the totals.
    pub entries: Reactive<Vec<DirEntry>>,
    /// What the last read found.
    pub facts: Reactive<Option<DiskFacts>>,
    /// Columns left clear at each end of the top frame, as a panel's.
    pub title_margin: Reactive<i32>,
    handle: InfoHandle,
}

/// The cells [`InfoHandle::show`] writes, and the directory last asked for:
/// a read that lands after another was asked for is dropped.
#[derive(Clone)]
pub struct InfoHandle {
    directory: Reactive<Option<PathBuf>>,
    entries: Reactive<Vec<DirEntry>>,
    facts: Reactive<Option<DiskFacts>>,
    wanted: Rc<RefCell<Option<PathBuf>>>,
    repeats: Repeats,
}

impl InfoHandle {
    /// Describe `directory`, listing `entries`; `reread` reads the disk again
    /// even if it is the one already described.
    pub fn show(&self, directory: &Path, entries: Vec<DirEntry>, reread: bool) {
        let same = self.directory.get_untracked().as_deref() == Some(directory);
        self.entries.set(entries);
        if same && !reread {
            return;
        }
        let directory = directory.to_path_buf();
        self.directory.set(Some(directory.clone()));
        *self.wanted.borrow_mut() = Some(directory.clone());
        let (wanted, facts) = (self.wanted.clone(), self.facts);
        let reading = directory.clone();
        READER.run(
            &self.repeats,
            move || diskinfo::gather(&reading, &Sources::default()),
            move |found| {
                if wanted.borrow().as_ref() == Some(&directory) {
                    facts.set(Some(found));
                }
            },
        );
    }
}

impl InfoPanel {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        let repeats = tree.repeats();
        tree.insert_with(frame, move |geometry| InfoPanel::new(geometry, repeats))
    }

    fn new(geometry: Geometry, repeats: Repeats) -> InfoPanel {
        geometry.can_focus.set(true);
        let directory = Reactive::new(None).named("InfoPanel.directory");
        let entries = Reactive::new(Vec::new()).named("InfoPanel.entries");
        let facts = Reactive::new(None).named("InfoPanel.facts");
        InfoPanel {
            geometry,
            directory,
            entries,
            facts,
            title_margin: Reactive::new(0).named("InfoPanel.title_margin"),
            handle: InfoHandle {
                directory,
                entries,
                facts,
                wanted: Rc::new(RefCell::new(None)),
                repeats,
            },
        }
    }

    /// What steers the panel from an effect.
    pub fn handle(&self) -> InfoHandle {
        self.handle.clone()
    }

    /// The panel's lines, nothing until a directory is described.
    pub fn lines(&self) -> Vec<Line> {
        let Some(directory) = self.directory.get() else {
            return Vec::new();
        };
        let entries = self.entries.get();
        let facts = self.facts.get();
        diskinfo::lines(
            &directory,
            &entries,
            facts.as_ref(),
            &settings::shared().drive_info,
        )
    }
}

impl Widget for InfoPanel {
    fn parts(&self) -> &'static [&'static str] {
        &["title", "highlight"]
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let (width, height) = (frame.width, frame.height);
        if width < 2 || height < 2 {
            return;
        }
        let style = frame.style;
        surface.draw_box(
            0,
            0,
            width,
            height,
            style,
            self.geometry.box_charset(),
            Some(' '),
        );
        let title = " Information ";
        let length = title.chars().count() as i32;
        if length <= width - 4 - 2 * self.title_margin.get() {
            let title_style = self.geometry.part_style("title", &[], &[]);
            surface.draw_text((width - length) / 2, 0, title, title_style, None);
        }
        let highlight = self.geometry.part_style("highlight", &[], &[]);
        let inner = width - 2;
        for (row, (text, centred)) in self
            .lines()
            .into_iter()
            .take((height - 2) as usize)
            .enumerate()
        {
            let y = row as i32 + 1;
            if let Some(name) = text.strip_prefix('\0') {
                let name: Vec<char> = format!(" {name} ").chars().collect();
                let rule = glyphs::charset("single", self.geometry.glyphs())[HORIZONTAL];
                let mut line: Vec<char> = vec![rule; inner.max(0) as usize];
                let start = ((inner - name.len() as i32) / 2).max(0) as usize;
                // Python's `line[:start] + name + line[start + len(name):]`.
                let tail: Vec<char> = line.iter().skip(start + name.len()).copied().collect();
                line.truncate(start);
                line.extend(&name);
                line.extend(tail);
                line.truncate(inner.max(0) as usize);
                let line: String = line.into_iter().collect();
                surface.draw_text(1, y, &line, style, Some(inner));
                continue;
            }
            let plain = text.replace('~', "").chars().count() as i32;
            let mut x = if centred {
                1 + ((inner - plain) / 2).max(0)
            } else {
                1
            };
            let mut bright = false;
            for piece in text.split('~') {
                if !piece.is_empty() {
                    let room = 1 + inner - x;
                    if room <= 0 {
                        break;
                    }
                    let shown: String = piece.chars().take(room as usize).collect();
                    let piece_style = if bright { highlight } else { style };
                    surface.draw_text(x, y, &shown, piece_style, Some(room));
                    x += shown.chars().count() as i32;
                }
                bright = !bright;
            }
        }
    }
}
