//! The calculator's behaviour: the indicator, *Evaluate*, *Copy*, and a
//! dialog's keys in a window (`crate::calculator` does the sums).

use navkit::commands::Binding;
use navkit::events::{CustomEvent, DoubleClickEvent, EventType, MouseClickEvent};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::commands::{Cancel, Default, SelectNext, SelectPrevious};
use navml::widgets::dialog::modal::Modal;
use navml::widgets::dialog::radio_buttons::RadioButtons;
use navml::widgets::window::Window;

use crate::calculator;
use crate::widgets::shell::calculator_window::calc_line::CalcLine;

#[allow(dead_code)]
mod calculator_window_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/shell/calculator_window/calculator_window_nml.rs"
    ));
}

pub use calculator_window_nml::{CalculatorWindowEvents, CalculatorWindowMarkup};

/// The window's size, as `dlgCalculator`.
pub const WIDTH: i32 = 49;
pub const HEIGHT: i32 = 15;
/// Its place, as `R.Move(10, 5)`.
pub const X: i32 = 10;
pub const Y: i32 = 5;

/// The history the line remembers into: DN's `hsCalcLine`.
pub const HISTORY_ID: &str = "calc";

/// DN's calculator: one line in, five forms out.
pub struct CalculatorWindow {
    pub markup: CalculatorWindowMarkup,
}

impl std::ops::Deref for CalculatorWindow {
    type Target = CalculatorWindowMarkup;

    fn deref(&self) -> &CalculatorWindowMarkup {
        &self.markup
    }
}

impl CalculatorWindow {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, CalculatorWindow::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> CalculatorWindow {
        let base = Window::build(tree, id, geometry);
        let markup = CalculatorWindowMarkup::build(tree, id, base);
        // Alt and a marked letter: that control, as a dialog's Alt+letter
        // walk.  An instance handler, as `Modal`'s is: the window is out of
        // the tree while its own `on_key` runs, so the click a button's
        // shortcut raises would not find it.  Any other key is the window's.
        tree.set_handler::<KeyEvent, _>(id, move |tree, event| {
            Box::pin(async move {
                if Modal::shortcut_key(tree, id, event).await {
                    return true;
                }
                let Some(mut window) = tree.lift_widget(id) else {
                    return false;
                };
                let claimed = window.on_key(id, tree, event).await;
                tree.restore_widget(id, window);
                claimed
            })
        });
        CalculatorWindow { markup }
    }

    /// `TIndicator.Draw`'s five rows for `text`: *Error* alone in the middle
    /// when it cannot be worked out, *Overflow* for a form it is past.
    pub fn indicator(text: &str) -> Vec<String> {
        let Ok(value) = calculator::evaluate(text) else {
            return ["", "", "Error", "", ""].map(String::from).to_vec();
        };
        let mut rows = vec![calculator::decimal(value)];
        for base in [16, 2, 8] {
            rows.push(calculator::radix(value, base).unwrap_or_else(|| "Overflow".to_string()));
        }
        rows.push(calculator::exponent(value));
        rows
    }

    fn line_text(&self, tree: &Tree) -> String {
        tree.get::<CalcLine>(self.line)
            .map(|line| line.value.get_untracked())
            .unwrap_or_default()
    }

    // -- what the buttons and keys do ----------------------------------------

    /// `SetValues(On)`: the line becomes its value, selected, and what it was
    /// goes into the history.
    pub fn evaluate(&self, tree: &mut Tree) {
        let text = self.line_text(tree);
        let Ok(value) = calculator::evaluate(&text) else {
            return;
        };
        navml::history::shared()
            .borrow()
            .add(HISTORY_ID, text.trim());
        if let Some(line) = tree.get_mut::<CalcLine>(self.line) {
            line.value.set(calculator::decimal(value));
            line.select_all();
            line.result_selected = true;
        }
        tree.focus(self.line);
    }

    /// `cmCopyClip`: the value in *Copy As*'s form on the clipboard --
    /// nothing for an error, or a form it overflows.
    pub fn copy_value(&self, tree: &mut Tree) {
        let Ok(value) = calculator::evaluate(&self.line_text(tree)) else {
            return;
        };
        let form = tree
            .find::<RadioButtons>(self.copy_as)
            .map_or(0, |buttons| buttons.value.get_untracked());
        let form = calculator::COPY_AS[(form.max(0) as usize).min(calculator::COPY_AS.len() - 1)];
        if let Some(text) = calculator::shown(value, form) {
            tree.copy_to_clipboard(&text, false);
        }
    }

    /// Esc and *Close*: the line into the history, as `TCalcLine` put it,
    /// and the window gone.
    pub fn leave(&self, id: WidgetId, tree: &mut Tree) {
        let text = self.line_text(tree);
        navml::history::shared()
            .borrow()
            .add(HISTORY_ID, text.trim());
        Window::request_close(tree, id);
    }

    /// Tab within this window, wrapping, as a dialog's Tab stays in it.
    fn step(id: WidgetId, tree: &mut Tree, by: isize) {
        let order: Vec<WidgetId> = tree
            .focusable(id)
            .into_iter()
            .filter(|&widget| widget != id)
            .collect();
        if order.is_empty() {
            return;
        }
        let focused = tree.focused();
        let index = match order.iter().position(|&widget| Some(widget) == focused) {
            Some(index) => index as isize,
            None if by > 0 => -1,
            None => 0,
        };
        let next = (index + by).rem_euclid(order.len() as isize) as usize;
        tree.focus(order[next]);
    }
}

impl CalculatorWindowEvents for CalculatorWindow {
    async fn on_evaluate_button_click(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        self.evaluate(tree);
        true
    }

    async fn on_copy_button_click(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        self.copy_value(tree);
        true
    }

    async fn on_close_button_click(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        self.leave(id, tree);
        true
    }
}

impl Widget for CalculatorWindow {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.markup.base.layout(id, tree, width, height);
    }

    /// `SetValues(Off)`: the indicator follows the line as it stands.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        let rows = self.markup.rows;
        if let Some(value) = tree.get::<CalcLine>(self.line).map(|line| line.value) {
            tree.effect(id, move || {
                rows.set(CalculatorWindow::indicator(&value.get()));
            });
        }
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.unmounting(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn render_after(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render_after(frame, surface);
    }

    fn intercept_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.intercept_mouse_click(id, tree, event)
    }

    fn intercept_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.intercept_double_click(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_mouse_click(id, tree, event)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_double_click(id, tree, event)
    }

    /// Window's: the keyboard move mode Ctrl+F5 starts.  Reached through the
    /// instance handler `build` sets, after the Alt+letter walk.
    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
    }

    fn keys(&self) -> Vec<(&'static str, Binding)> {
        CalculatorWindowMarkup::keys()
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<Default>(),
            EventType::of::<Cancel>(),
            EventType::of::<SelectNext>(),
            EventType::of::<SelectPrevious>(),
        ]
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.downcast_ref::<Default>().is_some() {
            self.evaluate(tree);
            return handled(true);
        }
        if event.downcast_ref::<Cancel>().is_some() {
            self.leave(id, tree);
            return handled(true);
        }
        if event.downcast_ref::<SelectNext>().is_some() {
            CalculatorWindow::step(id, tree, 1);
            return handled(true);
        }
        if event.downcast_ref::<SelectPrevious>().is_some() {
            CalculatorWindow::step(id, tree, -1);
            return handled(true);
        }
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn type_names(&self) -> Vec<&'static str> {
        CalculatorWindowMarkup::TYPE_NAMES.to_vec()
    }
}
