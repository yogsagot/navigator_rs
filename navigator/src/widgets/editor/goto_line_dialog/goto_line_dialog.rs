//! What OK means in *Goto Line*: a line number, or nothing.
//!
//! Python overrides `accept()`; here `build` hands the dialog a closure
//! ([`Dialog::set_accept`]), and every other `Widget` method is the base's.

use std::cell::RefCell;

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::input_line::InputLine;

#[allow(dead_code)]
mod goto_line_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/editor/goto_line_dialog/goto_line_dialog_nml.rs"
    ));
}

pub use goto_line_dialog_nml::GotoLineDialogMarkup;

thread_local! {
    /// What was last typed, which the next *Goto Line* opens with:
    /// `GotoLine`'s `const S`, kept from one call to the next.  The thread's,
    /// as `history::shared` is, so each test starts empty.
    pub static LAST: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The line `text` names, counted from 1, or None: `Val` failing, or 0 and
/// less, did nothing in DN.
///
/// Python's `int` read by hand: an optional sign, then digits with single
/// underscores between them.  A number past what fits is past every line,
/// so it saturates rather than fail.
pub fn line_number(text: &str) -> Option<u64> {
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
        .fold(0u64, |value, digit| {
            value
                .saturating_mul(10)
                .saturating_add(u64::from(digit as u8 - b'0'))
        });
    (!negative && value > 0).then_some(value)
}

/// Alt+G: the line to go to, counted from 1.
pub struct GotoLineDialog {
    pub markup: GotoLineDialogMarkup,
}

impl std::ops::Deref for GotoLineDialog {
    type Target = GotoLineDialogMarkup;

    fn deref(&self) -> &GotoLineDialogMarkup {
        &self.markup
    }
}

impl GotoLineDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, GotoLineDialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> GotoLineDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = GotoLineDialogMarkup::build(tree, id, base);
        let field = tree.get::<Field>(markup.number).expect("a Field");
        let (value, entry) = (field.value, field.entry);
        value.set(LAST.with(|last| last.borrow().clone()));
        tree.find::<InputLine>(entry)
            .expect("an InputLine")
            .select_all();
        // The line as a number above 0, or a cancel, which is what Cancel
        // says too.
        markup.base.set_accept(move || {
            let text = value.get().trim().to_string();
            let number = line_number(&text);
            LAST.with(|last| *last.borrow_mut() = text);
            number.map_or(Answer::CANCEL, Answer::of)
        });
        GotoLineDialog { markup }
    }
}

impl Widget for GotoLineDialog {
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
        GotoLineDialogMarkup::TYPE_NAMES.to_vec()
    }
}
