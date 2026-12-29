//! What OK means in *Format Margins*: `SetFormat`.
//!
//! The three numbers as they stand, each one that does not read as a number
//! left as it was (`Val` failing kept the old value), then put right as
//! [`fix_margins`] says.  The answer is `(left, right, indent)`, or a cancel.
//!
//! Python overrides `accept()`, which its OK button's handler calls; here the
//! handler calls a closure `build` made.  The dialog's own OK is hidden with
//! its row, so [`Dialog::set_accept`] would never be asked.

use std::rc::Rc;

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::input_line::InputLine;

use crate::editor::paragraph::fix_margins;

#[allow(dead_code)]
mod margins_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/editor/margins_dialog/margins_dialog_nml.rs"
    ));
}

pub use margins_dialog_nml::{MarginsDialogEvents, MarginsDialogMarkup};

/// A left margin, a right margin and a paragraph indent, in columns.
pub type Margins = (i64, i64, i64);

/// `text` as Python's `int` reads it, or None: blanks around it, an
/// optional sign, then digits with single underscores between them.  A
/// number past what fits saturates, where Python's integer has no end.
pub fn integer(text: &str) -> Option<i64> {
    let text = text.trim();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits
            .chars()
            .all(|char| char.is_ascii_digit() || char == '_')
    {
        return None;
    }
    let value = digits
        .chars()
        .filter(char::is_ascii_digit)
        .fold(0i64, |value, digit| {
            value
                .saturating_mul(10)
                .saturating_add(i64::from(digit as u8 - b'0'))
        });
    Some(if negative { -value } else { value })
}

/// Editor > Paragraph > *Margins...*: the margins of one editor.
pub struct MarginsDialog {
    pub markup: MarginsDialogMarkup,
    /// What OK answers, read off the three lines: Python's `accept`.
    accept: Rc<dyn Fn() -> Margins>,
}

impl std::ops::Deref for MarginsDialog {
    type Target = MarginsDialogMarkup;

    fn deref(&self) -> &MarginsDialogMarkup {
        &self.markup
    }
}

impl MarginsDialog {
    /// The dialog opened on `margins`, the editor's own.
    pub fn insert_with(tree: &mut Tree, frame: Frame, margins: Margins) -> WidgetId {
        tree.insert_building(frame, move |tree, id, geometry| {
            MarginsDialog::build(tree, id, geometry, margins)
        })
    }

    pub fn build(
        tree: &mut Tree,
        id: WidgetId,
        geometry: Geometry,
        margins: Margins,
    ) -> MarginsDialog {
        let base = Dialog::build(tree, id, geometry);
        let markup = MarginsDialogMarkup::build(tree, id, base);
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let value = |tree: &Tree, field: WidgetId| -> Reactive<String> {
            tree.get::<Field>(field).expect("a Field").value
        };
        let values = [
            value(tree, markup.left),
            value(tree, markup.right),
            value(tree, markup.indent),
        ];
        let old = [margins.0, margins.1, margins.2];
        for (cell, number) in values.iter().zip(old) {
            cell.set(number.to_string());
        }
        let entry = tree.get::<Field>(markup.left).expect("a Field").entry;
        tree.find::<InputLine>(entry)
            .expect("an InputLine")
            .select_all();
        let accept: Rc<dyn Fn() -> Margins> = Rc::new(move || {
            let read: Vec<i64> = values
                .iter()
                .zip(old)
                .map(|(cell, old)| integer(&cell.get_untracked()).unwrap_or(old))
                .collect();
            fix_margins(read[0], read[1], read[2])
        });
        MarginsDialog { markup, accept }
    }
}

impl MarginsDialogEvents for MarginsDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        let margins = (self.accept)();
        self.markup.base.close(id, tree, Answer::of(margins));
        true
    }
}

impl Widget for MarginsDialog {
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
        MarginsDialogMarkup::TYPE_NAMES.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_reads_as_python_s_int_reads_it() {
        assert_eq!(integer(" 4 "), Some(4));
        assert_eq!(integer("-3"), Some(-3));
        assert_eq!(integer("+1_0"), Some(10));
        assert_eq!(integer("x"), None);
        assert_eq!(integer(""), None);
        assert_eq!(integer("1__0"), None);
        assert_eq!(integer("_1"), None);
        assert_eq!(integer("1_"), None);
        assert_eq!(integer("99999999999999999999"), Some(i64::MAX));
    }
}
