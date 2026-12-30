//! The calculator's expression line: DN's `TCalcLine`.

use navkit::events::{CustomEvent, DoubleClickEvent, MouseClickEvent, PasteEvent};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::input_line::{InputLine, InputLineMarkup};

/// An input line that, holding a result *Evaluate* put in, lets a digit
/// replace it and anything else go on from it (`ResultSelected`): `*2` after
/// an answer doubles it, `7` starts afresh.
pub struct CalcLine {
    pub line: InputLine,
    /// Whether the line holds a result *Evaluate* put in, untouched since.
    pub result_selected: bool,
}

impl std::ops::Deref for CalcLine {
    type Target = InputLine;

    fn deref(&self) -> &InputLine {
        &self.line
    }
}

impl CalcLine {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, CalcLine::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> CalcLine {
        CalcLine {
            line: InputLine::build(tree, id, geometry),
            result_selected: false,
        }
    }
}

impl Widget for CalcLine {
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
        let mut names = vec!["CalcLine"];
        names.extend(InputLineMarkup::TYPE_NAMES);
        names
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.line.mounted(id, tree);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        if self.result_selected {
            self.result_selected = false;
            if event.is_printable() && event.char.is_some_and(|c| !c.is_numeric()) {
                self.anchor.set(None);
                self.cursor.set(self.value.get_untracked().chars().count());
            }
        }
        self.line.on_key(id, tree, event)
    }

    fn on_paste<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a PasteEvent,
    ) -> Handled<'a> {
        self.line.on_paste(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.line.on_mouse_click(id, tree, event)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.line.on_double_click(id, tree, event)
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.line.on_custom_event(id, tree, event)
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.line.cursor_position()
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.line.render(frame, surface);
    }
}
