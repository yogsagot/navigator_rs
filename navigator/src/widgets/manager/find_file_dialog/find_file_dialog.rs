//! What OK means in *Find File*: a [`FindRequest`].
//!
//! The dialog opens as it was last left -- DN kept `FindRec` and
//! `AdvanceSearchData` in its configuration; here they last the session,
//! the thread's (Python's module `_session`), as `history::shared` is.
//! *Advanced...* opens [`AdvancedSearchDialog`] from a spawned task, which
//! reaches this dialog back through the waker.

use std::cell::RefCell;
use std::rc::Rc;

use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Tree, Waker, WidgetId};
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::radio_buttons::RadioButtons;

use crate::filefind::{self, Advanced, FindRequest, parse_size, parse_time};
use crate::filetypes;
use crate::widgets::manager::advanced_search_dialog::{AdvancedSearchDialog, Limits};

#[allow(dead_code)]
mod find_file_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/find_file_dialog/find_file_dialog_nml.rs"
    ));
}

pub use find_file_dialog_nml::{FindFileDialogEvents, FindFileDialogMarkup};

/// *Advanced search*, the first of the four boxes.
const ADVANCED: i64 = 1;

/// The last answers: the four boxes as bits, the scope, and *Advanced
/// search*'s lines and kinds, as typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub options: i64,
    pub scope: i64,
    pub advanced: Limits,
}

impl Default for Session {
    fn default() -> Session {
        Session {
            options: 4, // *Recursive search*
            scope: filefind::SCOPES
                .iter()
                .position(|scope| *scope == "directory")
                .expect("a scope") as i64,
            advanced: Limits::default(),
        }
    }
}

thread_local! {
    static SESSION: RefCell<Session> = RefCell::default();
}

/// What the dialog opens on next.
pub fn session() -> Session {
    SESSION.with(|session| session.borrow().clone())
}

/// DN's `dlgFileFind`: what to look for, how, and where.
pub struct FindFileDialog {
    pub markup: FindFileDialogMarkup,
    option_bits: Reactive<i64>,
    scope_index: Reactive<i64>,
    /// *Advanced search*'s lines and kinds, as last answered.
    pub limits: Rc<RefCell<Limits>>,
}

impl FindFileDialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FindFileDialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FindFileDialog {
        let base = Dialog::build(tree, id, geometry);
        let markup = FindFileDialogMarkup::build(tree, id, base);
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let last = session();
        let options = tree
            .find::<CheckBoxes>(markup.options)
            .expect("CheckBoxes")
            .value;
        let scope = tree
            .find::<RadioButtons>(markup.scope)
            .expect("RadioButtons")
            .value;
        options.set(last.options);
        scope.set(last.scope);
        FindFileDialog {
            markup,
            option_bits: options,
            scope_index: scope,
            limits: Rc::new(RefCell::new(last.advanced)),
        }
    }

    /// The request the dialog stands at, kept for the next time it opens.
    pub fn accept(&self, tree: &Tree) -> FindRequest {
        let value = |field: WidgetId| {
            tree.get::<Field>(field)
                .expect("a Field")
                .value
                .get_untracked()
        };
        let options = self.option_bits.get_untracked();
        let scope = self.scope_index.get_untracked();
        let limits = self.limits.borrow().clone();
        SESSION.with(|session| {
            *session.borrow_mut() = Session {
                options,
                scope,
                advanced: limits.clone(),
            }
        });
        let kinds = filefind::KINDS
            .iter()
            .enumerate()
            .filter(|&(index, _)| limits.kinds & (1 << index) != 0)
            .map(|(_, kind)| *kind)
            .collect();
        let mask = value(self.markup.mask).replace(' ', "");
        FindRequest {
            mask: if mask.is_empty() {
                filetypes::ALL_FILES.to_string()
            } else {
                mask
            },
            text: value(self.markup.text),
            advanced: options & ADVANCED != 0,
            case: options & 2 != 0,
            recursive: options & 4 != 0,
            words: options & 8 != 0,
            scope: usize::try_from(scope)
                .ok()
                .and_then(|index| filefind::SCOPES.get(index))
                .copied()
                .unwrap_or("directory"),
            limits: Advanced {
                after: parse_time(&limits.after),
                before: parse_time(&limits.before),
                greater: parse_size(&limits.greater),
                less: parse_size(&limits.less),
                kinds,
            },
        }
    }
}

/// *Advanced...*: the limits, and *Advanced search* ticked once they are set.
async fn ask_advanced(waker: Waker, dialog: WidgetId) {
    let Some(limits) = waker
        .ask(move |context| {
            context
                .tree
                .get::<FindFileDialog>(dialog)
                .map(|found| found.limits.borrow().clone())
        })
        .await
        .flatten()
    else {
        return;
    };
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        AdvancedSearchDialog::insert_with(tree, Frame::default(), limits)
    })
    .await
    else {
        return;
    };
    let Some(limits) = answer.get::<Limits>().cloned() else {
        return;
    };
    waker.call(move |context| {
        if let Some(found) = context.tree.get::<FindFileDialog>(dialog) {
            *found.limits.borrow_mut() = limits;
            found.option_bits.update(|options| options | ADVANCED);
        }
    });
}

impl FindFileDialogEvents for FindFileDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        Dialog::record_history(id, tree);
        let request = self.accept(tree);
        self.markup.base.close(id, tree, Answer::of(request));
        true
    }

    async fn on_advanced_click(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ClickEvent,
    ) -> bool {
        if let Some(waker) = tree.waker() {
            let _ = tree.spawn(ask_advanced(waker, id));
        }
        true
    }
}

crate::widgets::dialog_widget!(FindFileDialog, FindFileDialogMarkup);
