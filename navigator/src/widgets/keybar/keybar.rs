//! The status line: DOS Navigator's key hints, and what each one asks for now.
//!
//! Python's `navigator/widgets/keybar/keybar.py`.  Turbo Vision's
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
//! The original also swapped the whole line while Alt, Ctrl or Shift was
//! held -- the `-`, `+` and `:` items of `StatusDef hcFilePanel`.  A terminal
//! reports no key releases, so a held modifier cannot be seen, and that half
//! is not attempted.
//!
//! What a key asks for depends on the rest of the tree, which a widget's
//! `render` cannot see, so the line paints from [`Widget::render_in_tree`].

use navkit::commands::{Binding, key_label};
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

    /// Each item, left to right, on a line `width` wide.
    ///
    /// `width` counts the space either side, as `DrawSelect` advances by it;
    /// an item is left out unless its text, without those two spaces, ends
    /// before the right edge -- `I + L < Size.X` there, which lets the last
    /// item's trailing space fall off the end.
    pub fn items(tree: &Tree, width: i32) -> Vec<Item> {
        let bound = tree.bindings();
        let mut found = Vec::new();
        let mut column = 0;
        for index in 1..=KEYS {
            let key = format!("f{index}");
            let Some(command) = bound.get(&key) else {
                continue;
            };
            if command.title().is_empty() {
                continue;
            }
            let wide = char_count(&key_label(&key)) + 1 + char_count(command.title()) + 2;
            if column + wide - 2 >= width {
                break;
            }
            found.push(Item {
                key,
                command: command.clone(),
                start: column,
                width: wide,
            });
            column += wide;
        }
        found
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
            let name = key_label(&item.key);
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
