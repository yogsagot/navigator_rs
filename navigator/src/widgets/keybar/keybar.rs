//! The function key bar: F1 to F10, and what each one asks for right now.
//!
//! Python's `navigator/widgets/keybar/keybar.py`.  DOS Navigator's status
//! line, which is Turbo Vision's `TStatusLine`: a row of key captions that are
//! also buttons.  **The captions are read off the bindings, not written
//! here.**  Each of the ten keys shows the title of the command it would run
//! from where the keyboard is -- the panel keys while a panel has it, the
//! application's own keys everywhere -- in the status line's *Disabled*
//! colour when that command cannot run, which today is every file operation
//! not yet written.  A key nothing binds shows its number alone.
//!
//! The original also swapped the whole row while Alt, Ctrl or Shift was
//! held.  A terminal reports no key releases, so a held modifier cannot be
//! seen, and that half is not attempted.
//!
//! What a key asks for depends on the rest of the tree, which a widget's
//! `render` cannot see, so the bar paints from
//! [`Widget::render_in_tree`].

use navkit::commands::Binding;
use navkit::events::{MouseAction, MouseButton, MouseClickEvent};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId};

use crate::widgets::char_count;

/// How many function keys the bar shows.
pub const KEYS: usize = 10;

/// The F1..F10 hint bar across the bottom of the screen.
pub struct KeyBar {
    pub geometry: Geometry,
}

impl KeyBar {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_with(frame, |geometry| KeyBar { geometry })
    }

    /// Columns per key: the bar shared evenly, never narrower than three.
    pub fn slot_width(width: i32) -> i32 {
        (width / KEYS as i32).max(3)
    }

    /// What F1 to F10 ask for now, in order; None for an unbound key.
    pub fn commands(tree: &Tree) -> Vec<Option<Binding>> {
        let bound = tree.bindings();
        (1..=KEYS)
            .map(|index| bound.get(&format!("f{index}")).cloned())
            .collect()
    }
}

impl Widget for KeyBar {
    /// The digit in front of each caption, and the caption.  Both take a
    /// `:disabled` state, because Turbo Vision greys an unavailable item
    /// whole, its key included.
    fn parts(&self) -> &'static [&'static str] {
        &["number", "label"]
    }

    fn render_in_tree(&self, _id: WidgetId, tree: &Tree, frame: &Frame, surface: &mut dyn Surface) {
        let part = |name: &str, disabled: bool| {
            self.geometry
                .part_style(name, &[], &[("disabled", disabled)])
        };
        surface.fill(0, 0, frame.width, 1, ' ', part("label", false));
        let slot = KeyBar::slot_width(frame.width);
        for (index, command) in KeyBar::commands(tree).into_iter().enumerate() {
            let column = index as i32 * slot;
            if column >= frame.width {
                break;
            }
            let disabled = command
                .as_ref()
                .is_some_and(|command| !tree.command_enabled(&**command));
            let number = (index + 1).to_string();
            let title = command.as_ref().map_or("", |command| command.title());
            let number_width = char_count(&number);
            surface.draw_text(column, 0, &number, part("number", disabled), None);
            let title_width = (slot - number_width).max(0) as usize;
            surface.draw_text(
                column + number_width,
                0,
                &format!("{title:<title_width$}"),
                part("label", disabled),
                Some(slot - number_width),
            );
        }
    }

    /// A press on a caption asks for its command, as the key would.
    ///
    /// Claimed whether or not it ran anything, so that a click on a greyed
    /// caption does not fall through to whatever is behind the bar.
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
            let index = event.x.div_euclid(KeyBar::slot_width(width));
            let commands = KeyBar::commands(tree);
            if let Some(Some(command)) = usize::try_from(index)
                .ok()
                .and_then(|index| commands.get(index))
            {
                tree.run_command(command).await;
            }
            true
        })
    }
}
