//! The completions for the word at the command line's caret, to choose from.
//!
//! Not DOS Navigator's: its command line completed nothing.  The drop-down it
//! did have is Turbo Vision's history list, so this is one -- the same framed,
//! modal list, the same colours (a `HistoryList` rule matches it, its type
//! names carrying the base's), the same keys: Enter or a double click takes
//! the entry, Esc leaves the line alone.  Typing goes on into the line, and
//! the list follows it.
//!
//! **Where Python calls back, this raises.**  Python's list is handed two
//! callables; here what it chose and what was typed past it walk up to the
//! `Shell` as [`CompletionChosen`] and [`CompletionTyped`], and the `Shell`
//! narrows the list through its reactive cells while the list is out of the
//! tree running its own key.

use navkit::events::{CustomEvent, DoubleClickEvent, KeyEvent, MouseClickEvent};
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::history::HistoryList;
use navml::widgets::dialog::history::history::close;
use navml::widgets::dialog::list_viewer::ListKey;

/// The entry the list's user took: it goes onto the line, the word ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionChosen {
    pub text: String,
}

impl CustomEvent for CompletionChosen {}

/// A printable key or Backspace typed while the list is open: it edits the
/// line underneath, and the list narrows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionTyped {
    pub event: KeyEvent,
}

impl CustomEvent for CompletionTyped {}

/// A history list whose entry goes wherever the `Shell` puts it.
///
/// **Typing goes past it**, to the line: the word can be finished by hand as
/// well as chosen.  The line it edits stays at full strength -- this modal
/// dims nothing behind it.
pub struct CompletionList {
    pub base: HistoryList,
}

impl CompletionList {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, |tree, id, geometry| {
            let base = HistoryList::build(tree, id, geometry, None);
            // Over the command line, not a dialog: a click past it is left
            // alone, as it was before drop-downs closed on one.
            base.drop_down.close_on_outside_click.set(false);
            CompletionList { base }
        })
    }

    /// Enter or a double click: the entry, and the list goes.
    async fn choose(&self, id: WidgetId, tree: &mut Tree) {
        let text = self.base.selected();
        // Raised before the list leaves its parent, which is the way up.
        if let Some(text) = text {
            tree.emit_above(id, CompletionChosen { text }).await;
        }
        close(id, tree);
    }
}

impl Widget for CompletionList {
    /// Keep the rectangle the `Shell` worked out; a cascade must not refit it.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["CompletionList"];
        names.extend(self.base.type_names());
        names
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.base.mounted(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.base.render(frame, surface);
    }

    /// What it would dim is the line being typed on.
    fn dims_beneath(&self) -> bool {
        false
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            let is_typed =
                (event.is_printable() && event.char.is_some()) || event.matches(&["backspace"]);
            if is_typed {
                tree.emit_above(
                    id,
                    CompletionTyped {
                        event: event.clone(),
                    },
                )
                .await;
            } else if event.matches(&["escape"]) {
                close(id, tree);
            } else if self.base.list.take_key(event) == ListKey::Choose {
                self.choose(id, tree).await;
            }
            // A modal list keeps every key: nothing behind it may act.
            true
        })
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        handled(self.base.list.take_press(id, tree, event))
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if self.base.list.take_double_click(event) != ListKey::Choose {
                return false;
            }
            self.choose(id, tree).await;
            true
        })
    }
}
