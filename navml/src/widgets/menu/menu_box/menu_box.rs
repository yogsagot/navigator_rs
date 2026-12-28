//! One open submenu, painted the way Turbo Vision's `TMenuBox.Draw` does.
//!
//! Every measurement here is `MENUS.PAS`'s:
//!
//! * **A box is framed one column in**: a space, the frame, the entries, the
//!   frame, a space -- `' ┌─┐ '`, `' │ │ '` and `' └─┘ '` are its three line
//!   shapes, and a [`MenuLine`](crate::widgets::menu::menu_line::MenuLine) is `' ├─┤ '`.
//! * **An entry's colour fills the whole row inside the frame**, so the
//!   selection bar runs from frame to frame; its caption starts at column 3,
//!   and its key is right-aligned three columns in from the far edge.  A
//!   submenu gets `►` where the key would go.
//! * **A toggle that is on is ticked** in the column between the frame and
//!   the caption -- `√`, or `+` with no Unicode -- which Turbo Vision left
//!   blank, so a tick costs no width.  Whether it is on is the command's to
//!   say, through [`navkit::Widget::checks`].
//! * **Width is the widest entry plus six**, plus the key and two spaces, or
//!   plus three for a submenu's arrow; never under ten.  Height is one row per
//!   entry and two for the frame.
//!
//! **A box opened shorter than that scrolls** -- a departure: Turbo Vision's
//! boxes never had more entries than the screen had rows, but a popup listing
//! the user's own entries (the bookmarks) can.  The rows inside the frame show
//! a window of the entries that always holds the selection, and the frame
//! carries the scroll bar's `▲` or `▼` where entries are hidden above or
//! below.  A box at its measured height never scrolls, so every menu of the
//! bar is painted exactly as before.
//!
//! The frame uses the widget's `border` like any other frame, so a terminal
//! with no box-drawing characters gets `+-+` rather than replacement boxes.
//!
//! What is enabled, and which key a row shows, depend on the rest of the
//! tree, so the box paints from [`Widget::render_in_tree`].

use std::cell::Cell;

use navkit::commands::{key_for, key_label};
use navkit::glyphs::{ASCII_SCROLLBAR, DOS_SCROLLBAR, GLYPHS_ASCII, GLYPHS_UNICODE};
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Style, Surface, Tree, Widget, WidgetId};

use crate::widgets::dialog::control::parse_shortcut;
use crate::widgets::menu::menu_item::MenuItem;
use crate::widgets::menu::sub_menu::{Entry, entries, kind_of, text_of};

/// A framed column of entries, one of them selected.
pub struct MenuBox {
    pub geometry: Geometry,
    /// The submenu this box shows.
    pub menu: Option<WidgetId>,
    /// The widget whose point of view decides what is enabled -- the one
    /// that had the keyboard before the menu took it.  Set by whoever opens
    /// the box; `None` asks from wherever the focus is.
    pub behind: Option<WidgetId>,
    /// Which entry is selected, as an index into [`MenuBox::entries`]; -1
    /// for none.
    pub current: Reactive<i32>,
    /// The first entry shown, when there are more than the box has rows for.
    /// Not reactive: [`MenuBox::scroll`] derives it from `current` while
    /// painting, which is why it is never assigned from outside.
    pub top: Cell<i32>,
}

/// The number of characters in `text`, as `MENUS.PAS` counts a caption.
fn length(text: &str) -> i32 {
    text.chars().count() as i32
}

impl MenuBox {
    /// What ticks a toggle that is on -- the same character Navigator's
    /// panel tags a file with.
    pub const CHECK: char = '√';
    /// [`MenuBox::CHECK`] where the terminal draws ASCII only.
    pub const CHECK_ASCII: char = '+';

    /// Whether `entry` is an item whose command is a toggle that is on now.
    pub fn checked(tree: &Tree, entry: WidgetId, behind: Option<WidgetId>) -> bool {
        tree.get::<MenuItem>(entry)
            .and_then(|item| item.command.get())
            .is_some_and(|command| tree.command_checked_from(command, behind) == Some(true))
    }

    /// An empty box: a frame round no entries.
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        MenuBox::with(tree, frame, None, None)
    }

    /// A box for `menu` at `frame`, judged from `behind`.
    pub fn with(
        tree: &mut Tree,
        frame: Frame,
        menu: Option<WidgetId>,
        behind: Option<WidgetId>,
    ) -> WidgetId {
        tree.insert_with(frame, |geometry| MenuBox::new(geometry, menu, behind))
    }

    /// The box itself, for a widget that embeds one.
    pub fn new(geometry: Geometry, menu: Option<WidgetId>, behind: Option<WidgetId>) -> MenuBox {
        MenuBox {
            geometry,
            menu,
            behind,
            current: Reactive::new(-1).named("MenuBox.current"),
            top: Cell::new(0),
        }
    }

    /// The entries of the submenu this box shows.
    pub fn entries(&self, tree: &Tree) -> Vec<WidgetId> {
        self.menu.map_or_else(Vec::new, |menu| entries(tree, menu))
    }

    /// The `(width, height)` a box for `menu` takes, as `TMenuBox.Init`.
    pub fn measure(tree: &Tree, menu: WidgetId, behind: Option<WidgetId>) -> (i32, i32) {
        let (mut width, mut height) = (10, 2);
        for entry in entries(tree, menu) {
            height += 1;
            let kind = kind_of(tree, entry);
            if kind == Some(Entry::Line) {
                continue;
            }
            let mut wide = length(&parse_shortcut(&text_of(tree, entry)).0) + 6;
            if kind == Some(Entry::Sub) {
                wide += 3;
            } else {
                let key = key_caption(tree, entry, behind);
                if !key.is_empty() {
                    wide += length(&key) + 2;
                }
            }
            width = width.max(wide);
        }
        (width, height)
    }

    // -- what an entry is --------------------------------------------------

    /// Whether choosing `entry` would do anything, judged from `behind`.
    ///
    /// Not if it is `disabled`; otherwise a submenu always opens, and an
    /// item runs when its command would.
    pub fn enabled(tree: &Tree, entry: WidgetId, behind: Option<WidgetId>) -> bool {
        if tree.geometry(entry).disabled.get() {
            return false;
        }
        match kind_of(tree, entry) {
            Some(Entry::Sub) => true,
            Some(Entry::Item) => tree
                .get::<MenuItem>(entry)
                .and_then(|item| item.command.get())
                .is_some_and(|command| tree.command_enabled_from(command, behind)),
            _ => false,
        }
    }

    /// Every entry but a line can hold the selection, a disabled one too.
    pub fn selectable(&self, tree: &Tree, index: i32) -> bool {
        let entries = self.entries(tree);
        usize::try_from(index)
            .ok()
            .and_then(|index| entries.get(index))
            .is_some_and(|&entry| kind_of(tree, entry) != Some(Entry::Line))
    }

    /// Move the selection by one, skipping lines and wrapping round.
    pub fn step(&self, tree: &Tree, delta: i32) {
        let count = self.entries(tree).len() as i32;
        if count == 0 {
            return;
        }
        let mut index = self.current.get_untracked();
        for _ in 0..count {
            index = (index + delta).rem_euclid(count);
            if self.selectable(tree, index) {
                self.current.set(index);
                return;
            }
        }
    }

    /// How many entries fit inside the frame.
    pub fn rows(&self) -> i32 {
        (self.geometry.height.get_untracked() - 2).max(0)
    }

    /// Move [`MenuBox::top`] the least that shows the selection; the new top.
    ///
    /// Clamped too, so a box that has room for every entry shows them from
    /// the first, and one that loses entries does not leave rows empty.
    pub fn scroll(&self, tree: &Tree) -> i32 {
        let (count, rows) = (self.entries(tree).len() as i32, self.rows());
        let current = self.current.get_untracked();
        let mut top = self.top.get();
        if 0 <= current && current < count {
            top = top.min(current).max(current - rows + 1);
        }
        self.top.set(top.min(count - rows).max(0));
        self.top.get()
    }

    /// PgUp/PgDn: the selection a box's height up (-1) or down (1).
    pub fn page(&self, tree: &Tree, delta: i32) {
        self.move_selection(tree, delta * (self.rows() - 1).max(1));
    }

    /// The selection `delta` entries on, not wrapping round as
    /// [`MenuBox::step`] does: Python's `move`.
    ///
    /// It stops at the first or last entry that can hold it, skipping lines
    /// towards where it was going and back if there is none that way.
    pub fn move_selection(&self, tree: &Tree, delta: i32) {
        let count = self.entries(tree).len() as i32;
        if count == 0 || delta == 0 {
            return;
        }
        let target = (self.current.get_untracked() + delta).clamp(0, count - 1);
        let onwards: Vec<i32> = if delta > 0 {
            (target..count).collect()
        } else {
            (0..=target).rev().collect()
        };
        let back: Vec<i32> = if delta > 0 {
            (0..=target).rev().collect()
        } else {
            (target..count).collect()
        };
        if let Some(index) = onwards
            .into_iter()
            .chain(back)
            .find(|&index| self.selectable(tree, index))
        {
            self.current.set(index);
        }
    }

    /// The entry on `row` of this box, or -1 for the frame.
    pub fn entry_at(&self, tree: &Tree, row: i32) -> i32 {
        let index = row - 1;
        if !(0..self.rows()).contains(&index) {
            return -1;
        }
        let index = index + self.scroll(tree);
        if 0 <= index && index < self.entries(tree).len() as i32 {
            index
        } else {
            -1
        }
    }
}

impl Widget for MenuBox {
    /// A dropped box casts Turbo Vision's shadow, as every menu box did.
    fn has_shadow(&self) -> bool {
        true
    }

    /// An entry's row and its marked letter.  Both take `:selected` and
    /// `:disabled`, which are the four combinations the Colors dialog's
    /// *Menus* group has a slot for.
    fn parts(&self) -> &'static [&'static str] {
        &["item", "hotkey"]
    }

    /// Keep the size it was opened with.
    ///
    /// A box is measured from its entries and placed by whoever opens it;
    /// adding it would otherwise lay it out into its parent's size the moment
    /// it joined, and a menu layer covers the whole screen.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn render_in_tree(&self, _id: WidgetId, tree: &Tree, frame: &Frame, surface: &mut dyn Surface) {
        self.paint(tree, frame, surface, MenuBox::enabled);
    }
}

impl MenuBox {
    /// Paint the box, asking `enabled` which entries are -- Python's
    /// overridable `enabled`, which a [`PopupBox`] answers its own way.
    ///
    /// [`PopupBox`]: crate::widgets::menu::popup_menu::PopupBox
    pub fn paint(
        &self,
        tree: &Tree,
        frame: &Frame,
        surface: &mut dyn Surface,
        enabled: fn(&Tree, WidgetId, Option<WidgetId>) -> bool,
    ) {
        let (width, normal) = (frame.width, frame.style);
        let [
            top_left,
            top_right,
            bottom_left,
            bottom_right,
            horizontal,
            vertical,
        ] = self.geometry.box_charset();
        let joins = self.geometry.box_joins();
        let arrow = if self.geometry.glyphs() >= GLYPHS_UNICODE {
            DOS_SCROLLBAR[3]
        } else {
            ASCII_SCROLLBAR[3]
        };
        let check = if self.geometry.glyphs() > GLYPHS_ASCII {
            MenuBox::CHECK
        } else {
            MenuBox::CHECK_ASCII
        };
        let frame_line =
            |surface: &mut dyn Surface, y: i32, ends: (char, char), middle: char, style: Style| {
                surface.draw_text(0, y, &format!(" {}", ends.0), normal, None);
                let run: String =
                    std::iter::repeat_n(middle, (width - 4).max(0) as usize).collect();
                surface.draw_text(2, y, &run, style, None);
                surface.draw_text(width - 2, y, &format!("{} ", ends.1), normal, None);
            };
        frame_line(surface, 0, (top_left, top_right), horizontal, normal);
        let entries = self.entries(tree);
        let current = self.current.get();
        let (top, rows) = (self.scroll(tree), self.rows());
        let shown = (top..(entries.len() as i32).min(top + rows)).map(|index| index as usize);
        for index in shown {
            let entry = entries[index];
            let y = index as i32 - top + 1;
            let kind = kind_of(tree, entry);
            if kind == Some(Entry::Line) {
                frame_line(surface, y, (joins[0], joins[1]), horizontal, normal);
                continue;
            }
            let states = [
                ("selected", index as i32 == current),
                ("disabled", !enabled(tree, entry, self.behind)),
            ];
            let row = self.geometry.part_style("item", &[], &states);
            frame_line(surface, y, (vertical, vertical), ' ', row);
            if MenuBox::checked(tree, entry, self.behind) {
                surface.draw_text(2, y, &check.to_string(), row, None);
            }
            let (caption, start, _) = parse_shortcut(&text_of(tree, entry));
            surface.draw_text(3, y, &caption, row, Some((width - 6).max(0)));
            if let Some(start) = start
                && let Some(letter) = caption.chars().nth(start)
            {
                surface.draw_text(
                    3 + start as i32,
                    y,
                    &letter.to_string(),
                    self.geometry.part_style("hotkey", &[], &states),
                    None,
                );
            }
            if kind == Some(Entry::Sub) {
                surface.draw_text(width - 4, y, &arrow.to_string(), row, None);
            } else {
                let key = key_caption(tree, entry, self.behind);
                if !key.is_empty() {
                    surface.draw_text(width - 3 - length(&key), y, &key, row, None);
                }
            }
        }
        let bottom = (entries.len() as i32).min(rows) + 1;
        frame_line(
            surface,
            bottom,
            (bottom_left, bottom_right),
            horizontal,
            normal,
        );
        if width >= 6 {
            let bars = if self.geometry.glyphs() >= GLYPHS_UNICODE {
                DOS_SCROLLBAR
            } else {
                ASCII_SCROLLBAR
            };
            if top > 0 {
                surface.draw_text(width - 4, 0, &bars[0].to_string(), normal, None);
            }
            if top + rows < entries.len() as i32 {
                surface.draw_text(width - 4, bottom, &bars[1].to_string(), normal, None);
            }
        }
    }
}

/// The key shown beside `item`: its live binding, else DOS Navigator's.
///
/// A bound key is read off the key tables, so a menu can never claim a key
/// that does something else; an entry nobody has bound yet shows the key the
/// original gave it, which is also the key it will get.
pub fn key_caption(tree: &Tree, item: WidgetId, behind: Option<WidgetId>) -> String {
    let Some(item) = tree.get::<MenuItem>(item) else {
        return String::new();
    };
    if let Some(command) = item.command.get()
        && let Some(key) = key_for(tree, command, behind)
    {
        return key_label(&key);
    }
    item.key.get()
}
