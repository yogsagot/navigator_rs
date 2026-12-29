//! What *ASCII Chart* answers: `TASCIIChart.Execute`.
//!
//! Esc cancels; Enter, Ctrl+B and Ctrl+P take the character under the cursor;
//! **any other character typed is taken at once**, as `Execute` did with
//! `SetData(Event.CharCode)` -- a key that is in code page 437 picks itself.
//! A double click in the table is Enter.  The answer is the code as a `u8`,
//! or a cancel.  The chart opens on the character last taken, which starts as
//! `p` (`const C: Char = #112`).
//!
//! A departure: DN opened the window where it was last left (`T :=
//! P^.Origin`); a navml dialog is centred.

use std::cell::Cell;

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::{Geometry, find_mut};
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::modal::Modal;
use navml::widgets::dialog::static_text::StaticText;
use navml::widgets::dialog::tree_view::ChosenEvent;

use crate::widgets::shell::char_table::CharTable;
use crate::widgets::shell::char_table::char_table::glyph;

#[allow(dead_code)]
mod ascii_chart_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/shell/ascii_chart/ascii_chart_nml.rs"
    ));
}

pub use ascii_chart_nml::{AsciiChartEvents, AsciiChartMarkup};

thread_local! {
    /// The code last taken: `ASCIITable`'s `const C`, kept between calls.
    /// The thread's, as `history::shared` is, so each test starts on `p`.
    pub static LAST: Cell<u8> = const { Cell::new(112) };
}

/// The code-page-437 code a typed `char` stands for, or None if it has none.
pub fn code_of(char: char) -> Option<u8> {
    if (' '..='~').contains(&char) {
        return Some(char as u8);
    }
    (1..=255u8).find(|&code| glyph(code) == char)
}

/// *ASCII Chart*: a code from 0 to 255, picked or typed.
pub struct AsciiChart {
    pub markup: AsciiChartMarkup,
    /// The table's code, kept here so the report and the answer read it while
    /// the table is out of the tree.
    pub code: Reactive<i32>,
}

impl std::ops::Deref for AsciiChart {
    type Target = AsciiChartMarkup;

    fn deref(&self) -> &AsciiChartMarkup {
        &self.markup
    }
}

impl AsciiChart {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, AsciiChart::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> AsciiChart {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = AsciiChartMarkup::build(tree, id, base);
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let code = tree
            .get::<CharTable>(markup.table)
            .expect("a CharTable")
            .code;
        code.set(i32::from(LAST.with(Cell::get)));
        markup.base.set_accept(move || {
            let taken = code.get_untracked() as u8;
            LAST.with(|last| last.set(taken));
            Answer::of(taken)
        });
        AsciiChart::keys_over(tree, id, code);
        AsciiChart { markup, code }
    }

    /// `Execute`'s keys, in front of the modal's own.
    ///
    /// `Modal` answers Alt+letter with an instance handler on this node,
    /// which a method here could not get in front of, so this replaces it
    /// and calls [`Modal::shortcut_key`] itself.  Enter reaches it: with the
    /// buttons hidden there is no default button for `Default` to press.
    fn keys_over(tree: &mut Tree, id: WidgetId, code: Reactive<i32>) {
        tree.set_handler::<KeyEvent, _>(id, move |tree, event| {
            Box::pin(async move {
                if event.matches(&["enter", "ctrl+b", "ctrl+p"]) {
                    AsciiChart::take(tree, id);
                    return true;
                }
                if event.is_printable() {
                    if let Some(typed) = event.char.and_then(code_of) {
                        code.set(i32::from(typed));
                        AsciiChart::take(tree, id);
                    }
                    return true;
                }
                Modal::shortcut_key(tree, id, event).await
            })
        });
    }

    /// Close the chart `id` on the character in hand.
    fn take(tree: &mut Tree, id: WidgetId) {
        let Some(mut taken) = tree.lift_widget(id) else {
            return;
        };
        if let Some(dialog) = find_mut::<Dialog>(&mut *taken) {
            let answer = dialog.accept();
            dialog.close(id, tree, answer);
        }
        tree.restore_widget(id, taken);
    }
}

impl AsciiChartEvents for AsciiChart {
    /// A double click on a character: Enter.
    async fn on_table_chosen(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ChosenEvent,
    ) -> bool {
        let answer = self.markup.base.accept();
        self.markup.base.close(id, tree, answer);
        true
    }
}

impl Widget for AsciiChart {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        self.markup.base.focus_order(order)
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        // `TReport.Draw`: `'  Char: %c Decimal: %0#%3d Hex: %0#%02x  '`.
        let code = self.code;
        let report = tree
            .get::<StaticText>(self.markup.report)
            .expect("a StaticText")
            .text;
        tree.effect(id, move || {
            let code = code.get();
            report.set(format!(
                "  Char: {} Decimal: {code:3} Hex: {code:02x}",
                glyph(code as u8)
            ));
        });
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.unmounting(id, tree);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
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

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        AsciiChartMarkup::TYPE_NAMES.to_vec()
    }
}
