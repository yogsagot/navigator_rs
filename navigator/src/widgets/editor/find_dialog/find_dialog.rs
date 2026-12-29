//! What OK and *Change all* mean in *Find* and *Replace*: `StartSearch`'s
//! `ExecResource`.
//!
//! The dialog opens on [`search_data`] -- what the last one was set to --
//! with the text to find replaced by the word at the cursor, as `StartSearch`
//! put it there.  OK writes the record back and answers [`FindChoice::Ok`];
//! *Change all* (`cmYes`) answers [`FindChoice::All`]; Cancel, a cancel.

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
use navml::widgets::dialog::radio_buttons::RadioButtons;

use crate::editor::search::{SearchData, search_data, set_search_data};

#[allow(dead_code)]
mod find_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/editor/find_dialog/find_dialog_nml.rs"
    ));
}

pub use find_dialog_nml::{FindDialogEvents, FindDialogMarkup};

/// What the dialog answered: OK, or *Change all*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindChoice {
    Ok,
    All,
}

/// The controls' values, which OK and *Change all* write back.
#[derive(Clone, Copy)]
struct Controls {
    replace: Reactive<bool>,
    text: Reactive<String>,
    new: Reactive<String>,
    options: Reactive<i64>,
    direction: Reactive<i64>,
    scope: Reactive<i64>,
    origin: Reactive<i64>,
}

impl Controls {
    /// The record as the controls say: written back for the next search.
    fn store(&self) {
        let mut data = search_data();
        data.text = self.text.get_untracked();
        let replace = self.replace.get_untracked();
        data.new = replace.then(|| self.new.get_untracked());
        let bits = self.options.get_untracked();
        data.case = bits & 1 != 0;
        data.whole = bits & 2 != 0;
        if replace {
            data.prompt = bits & 4 != 0;
        }
        data.backward = self.direction.get_untracked() == 1;
        data.selected = self.scope.get_untracked() == 1;
        data.from_cursor = self.origin.get_untracked() == 1;
        set_search_data(data);
    }
}

/// *Find* or, with `replace`, *Replace*: the search to run.
pub struct FindDialog {
    pub markup: FindDialogMarkup,
    controls: Controls,
}

impl std::ops::Deref for FindDialog {
    type Target = FindDialogMarkup;

    fn deref(&self) -> &FindDialogMarkup {
        &self.markup
    }
}

impl FindDialog {
    /// *Find* on the last search, nothing to find.
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        FindDialog::insert_with(tree, frame, "", false)
    }

    /// *Find*, or *Replace* with `replace`, on the last search with `word` to
    /// find, selected so typing replaces it.
    pub fn insert_with(tree: &mut Tree, frame: Frame, word: &str, replace: bool) -> WidgetId {
        let id = tree.insert_building(frame, FindDialog::build);
        let dialog = tree.get::<FindDialog>(id).expect("a FindDialog");
        dialog.replace.set(replace);
        let (controls, text) = (dialog.controls, dialog.text);
        let data: SearchData = search_data();
        controls.text.set(word.to_string());
        controls.new.set(data.new.clone().unwrap_or_default());
        controls
            .options
            .set(i64::from(data.case) | i64::from(data.whole) << 1 | i64::from(data.prompt) << 2);
        for (control, on) in [
            (dialog.direction, data.backward),
            (dialog.scope, data.selected),
            (dialog.origin, data.from_cursor),
        ] {
            let radio = tree.find::<RadioButtons>(control).expect("RadioButtons");
            radio.value.set(i64::from(on));
            radio.sel.set(i32::from(on));
        }
        let entry = tree.get::<Field>(text).expect("a Field").entry;
        if let Some(line) = tree.find::<InputLine>(entry) {
            line.select_all();
        }
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FindDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = FindDialogMarkup::build(tree, id, base);
        // Dialog's bottom row and message are not in this layout.
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let value = |tree: &Tree, field| tree.get::<Field>(field).expect("a Field").value;
        let cluster = |tree: &Tree, control| {
            tree.find::<navml::widgets::dialog::cluster::Cluster>(control)
                .expect("a Cluster")
                .value
        };
        let controls = Controls {
            replace: markup.replace,
            text: value(tree, markup.text),
            new: value(tree, markup.new),
            options: cluster(tree, markup.options),
            direction: cluster(tree, markup.direction),
            scope: cluster(tree, markup.scope),
            origin: cluster(tree, markup.origin),
        };
        markup.base.set_accept(move || {
            controls.store();
            Answer::of(FindChoice::Ok)
        });
        FindDialog { markup, controls }
    }

    fn choose(&mut self, id: WidgetId, tree: &mut Tree, choice: FindChoice) {
        Dialog::record_history(id, tree);
        self.controls.store();
        self.markup.base.close(id, tree, Answer::of(choice));
    }
}

impl FindDialogEvents for FindDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.choose(id, tree, FindChoice::Ok);
        true
    }

    async fn on_all_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.choose(id, tree, FindChoice::All);
        true
    }
}

impl Widget for FindDialog {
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
        FindDialogMarkup::TYPE_NAMES.to_vec()
    }
}
