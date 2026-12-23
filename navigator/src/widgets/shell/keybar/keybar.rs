//! The status line: DOS Navigator's key hints, and what each one asks for now.
//!
//! Python's `navigator/widgets/shell/keybar/keybar.py`.  Turbo Vision's
//! `TStatusLine`, drawn the way `TStatusLine.DrawSelect` draws it: the items
//! packed from the left edge, each a space, its key in the *Shortcut* colour,
//! its caption, and a space -- ` F1 Help  F2 User  F3 View `.  **The items
//! are read off the bindings, not written here.**  Each function key that
//! asks for a command from where the keyboard is gets an item captioned with
//! that command's title, and a key nothing binds gets none, so the line
//! closes up round it the way the original's did round a key its status
//! definition left out.  An item whose command cannot run is greyed whole,
//! key included, in the status line's *Disabled* slot.
//!
//! **While Alt, Ctrl or Shift is held the whole line is that modifier's** --
//! the `-`, `+` and `:` items of `StatusDef hcFilePanel` -- read off the same
//! bindings: every key bound with exactly the modifiers held, the function
//! keys first and in order, then the letters in the order the tables declare
//! them.  Each item shows the key alone, `F6` or `B`, as the original did --
//! the row is what says which modifier is down.  The held set is
//! [`Tree::modifiers`], which is reactive, so the row swaps on the press and
//! swaps back on the release; only a terminal speaking the kitty keyboard
//! protocol reports either, and on any other the plain row is all there is.
//!
//! What a key asks for depends on the rest of the tree, which a widget's
//! `render` cannot see, so the line paints from [`Widget::render_in_tree`].

use navkit::commands::{Binding, key_label, layer_key};
use navkit::events::{MouseAction, MouseButton, MouseClickEvent};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId};

use crate::widgets::char_count;

/// How many function keys the line looks for.
pub const KEYS: usize = 10;

/// One item on the line: its key, its command, where it starts and how wide
/// it is, the space either side counted.
pub struct Item {
    pub key: String,
    pub command: Binding,
    pub start: i32,
    pub width: i32,
}

/// The status line across the bottom of the screen.
pub struct KeyBar {
    pub geometry: Geometry,
}

impl KeyBar {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| KeyBar { geometry })
    }

    /// `(key, command, start, width)` for each item, left to right.
    ///
    /// `key` is the binding's full spec -- `"alt+f6"` while Alt is held --
    /// and the item shows it without the modifiers.  `width` counts the
    /// space either side, as `DrawSelect` advances by it; an item is left out
    /// unless its text, without those two spaces, ends before the right edge
    /// -- `I + L < Size.X` there, which lets the last item's trailing space
    /// fall off the end.
    pub fn items(tree: &Tree, width: i32) -> Vec<Item> {
        let mut found = Vec::new();
        let mut column = 0;
        for (key, command) in KeyBar::row(tree) {
            let wide = char_count(&shown(&key)) + 1 + char_count(command.title()) + 2;
            if column + wide - 2 >= width {
                break;
            }
            found.push(Item {
                key,
                command,
                start: column,
                width: wide,
            });
            column += wide;
        }
        found
    }

    /// The titled bindings for the modifiers held, in the line's order: the
    /// function keys first and in order, then -- with a modifier held -- the
    /// letters in the order the tables declare them.
    fn row(tree: &Tree) -> Vec<(String, Binding)> {
        let bound = tree.bindings();
        let held = tree.modifiers().names();
        let mut keys: Vec<String> = (1..=KEYS)
            .map(|index| layer_key(held.iter(), &format!("f{index}")))
            .collect();
        if !held.is_empty() {
            let letters: Vec<String> = ('a'..='z')
                .map(|letter| layer_key(held.iter(), &letter.to_string()))
                .collect();
            keys.extend(bound.keys().filter(|key| letters.contains(key)).cloned());
        }
        keys.into_iter()
            .filter_map(|key| {
                let command = bound.get(&key)?.clone();
                (!command.title().is_empty()).then_some((key, command))
            })
            .collect()
    }
}

impl Widget for KeyBar {
    /// An item's key, and its caption.  Both take `:disabled`, because Turbo
    /// Vision greys an unavailable item whole, its key included.
    fn parts(&self) -> &'static [&'static str] {
        &["key", "label"]
    }

    fn render_in_tree(&self, _id: WidgetId, tree: &Tree, frame: &Frame, surface: &mut dyn Surface) {
        let part = |name: &str, disabled: bool| {
            self.geometry
                .part_style(name, &[], &[("disabled", disabled)])
        };
        surface.fill(0, 0, frame.width, 1, ' ', part("label", false));
        for item in KeyBar::items(tree, frame.width) {
            let disabled = !tree.command_enabled(&*item.command);
            let label = part("label", disabled);
            let name = shown(&item.key);
            surface.draw_text(item.start, 0, " ", label, None);
            surface.draw_text(item.start + 1, 0, &name, part("key", disabled), None);
            surface.draw_text(
                item.start + 1 + char_count(&name),
                0,
                &format!(" {} ", item.command.title()),
                label,
                None,
            );
        }
    }

    /// A press on an item asks for its command, as the key would.
    ///
    /// Claimed wherever it lands, so that a click on a greyed item or on the
    /// empty end of the line does not fall through to what is behind it.
    /// While a modifier is held the row is that modifier's, and so is what a
    /// click on it runs.
    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        let width = self.geometry.width.get_untracked();
        Box::pin(async move {
            if event.action != MouseAction::Press || event.button != MouseButton::Left {
                return false;
            }
            let chosen = KeyBar::items(tree, width)
                .into_iter()
                .find(|item| item.start <= event.x && event.x < item.start + item.width);
            if let Some(item) = chosen {
                tree.run_command(&item.command).await;
            }
            true
        })
    }
}

/// How an item spells its key: `"alt+f6"` is `F6`, as `~F6~` was.
fn shown(key: &str) -> String {
    key_label(key.rsplit('+').next().unwrap_or(key))
}
