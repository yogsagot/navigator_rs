//! A line that is chosen into, never typed into.
//!
//! Not Turbo Vision's: its dialogs had only the input line and its history.
//! This is the third shape a dialog needs once a value has to be one of a
//! fixed list -- a user, a group -- and a typo is not something to be told
//! about on OK but something that cannot happen.
//!
//! **Every key it is offered drops the list**, Enter included, apart from
//! the ones that belong to the dialog around it: Tab and Shift+Tab move on,
//! Esc dismisses, Alt+letter is a shortcut, and Up and Down are left for a
//! dialog that moves between its lines with them -- one that does not
//! leaves them doing nothing, which a line that cannot be typed into loses
//! nothing by.  A printable key also starts the list's quick search with
//! itself, so typing `ro` on the line lands on `root` -- the free typing the
//! line refuses, put where it can only name something in the list.  A click
//! drops it too, and a paste is refused.
//!
//! It is an [`InputLine`] underneath so that it looks like one, takes the
//! focus like one and is linked by the `▐↓▌` button like one; the button is
//! what drops the list (`History::choices`), and the line only asks it to.
//! Rust alone, as Python's is.

use navkit::events::{
    CustomEvent, DoubleClickEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent, PasteEvent,
};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};

use crate::component::Component;
use crate::widgets::dialog::control::ActivateEvent;
use crate::widgets::dialog::history::{History, HistoryList};
use crate::widgets::dialog::input_line::{InputLine, InputLineMarkup};

/// An input line whose text comes only from its button's list.
pub struct ChoiceLine {
    pub line: InputLine,
}

impl std::ops::Deref for ChoiceLine {
    type Target = InputLine;

    fn deref(&self) -> &InputLine {
        &self.line
    }
}

impl ChoiceLine {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, ChoiceLine::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> ChoiceLine {
        ChoiceLine {
            line: InputLine::build(tree, id, geometry),
        }
    }

    /// Drop the list, searching it for `typed`; false if there is none.
    pub fn drop_list(&self, tree: &mut Tree, typed: &str) -> bool {
        let window = self
            .history
            .and_then(|button| History::handle_of(tree, button))
            .and_then(|handle| handle.open(tree, Some(self.value.get_untracked())));
        let Some(window) = window else {
            return false;
        };
        if !typed.is_empty()
            && let Some(list) = tree.get::<HistoryList>(window)
        {
            list.search_for(typed);
        }
        true
    }

    /// Nothing to select: the text is never edited, so it is never marked.
    pub fn select_all(&self) {
        self.cursor.set(0);
    }

    fn is_inert(&self) -> bool {
        self.line.control().geometry.inert.get_untracked()
    }
}

impl Widget for ChoiceLine {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.line.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.line)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.line)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["ChoiceLine"];
        names.extend(InputLineMarkup::TYPE_NAMES);
        names
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.line.mounted(id, tree);
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if self.is_inert()
            || event.alt
            || event.matches(&["tab", "shift+tab", "escape", "up", "down"])
        {
            return handled(false);
        }
        let typed = match event.char {
            Some(char) if event.is_printable() => char.to_string(),
            _ => String::new(),
        };
        self.drop_list(tree, &typed);
        handled(true)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if self.is_inert() || event.button != MouseButton::Left {
            return handled(false);
        }
        if event.action == MouseAction::Press {
            tree.focus(id);
            self.drop_list(tree, "");
        }
        handled(true)
    }

    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        handled(!self.is_inert())
    }

    fn on_paste<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a PasteEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// A shortcut aimed at the line puts the keyboard in it, selecting
    /// nothing: the line's own `select_all`.
    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if let Some(activate) = event.downcast_ref::<ActivateEvent>()
            && activate.reaches(self.line.control().shortcut_match(&activate.letter))
        {
            let taken = tree.focus(id);
            if taken {
                self.select_all();
            }
            return handled(taken);
        }
        self.line.on_custom_event(id, tree, event)
    }

    /// No caret: nothing typed here would land.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        None
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.line.render(frame, surface);
    }
}
