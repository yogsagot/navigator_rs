//! What every drop-down shares: the box a button drops over the line it fills.
//!
//! `HistoryList`, `Calendar` and `TimePicker` are three different views -- a
//! list, a month, a clock face -- and one kind of thing: a framed modal window
//! casting Turbo Vision's shadow, laid over a dialog by [`Tree::overlay`],
//! taken down again by Esc, by a choice, or by a click past it.  They are not
//! dialogs (a drop-down has no buttons and answers through the button that
//! dropped it), so `Dialog`'s handler never reaches them; this is where theirs
//! lives instead, once.
//!
//! Python mixes `DropDown` in after the view (`class HistoryList(ListViewer,
//! DropDown)`).  Rust's [`Widget::base`] is one chain, so `Calendar` and
//! `TimePicker` embed a `DropDown` as their base, and `HistoryList`, whose
//! base is its `ListViewer`, holds one beside it; either way
//! [`DropDown::build`] puts the click-outside handler on the node, where it
//! answers while the widget is out of the tree.

use navkit::events::ClickOutsideEvent;
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Tree, Widget, WidgetId, handled};

/// A modal box over a dialog's line, closed by Esc or a click past it.
pub struct DropDown {
    /// Whether a click outside it closes it, as Esc does: the same property
    /// `Dialog` declares in its markup, on by default here because a
    /// drop-down holds nothing a click could lose.
    pub close_on_outside_click: Reactive<bool>,
}

impl DropDown {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, DropDown::build)
    }

    /// Make `id` modal, and close it on a press past it while
    /// [`DropDown::close_on_outside_click`] says so.
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> DropDown {
        geometry.modal.set(true);
        let close_on_outside_click = Reactive::new(true).named("DropDown.close_on_outside_click");
        tree.set_handler::<ClickOutsideEvent, _>(id, move |tree, _| {
            if !close_on_outside_click.get_untracked() {
                return handled(false);
            }
            close(id, tree);
            handled(true)
        });
        DropDown {
            close_on_outside_click,
        }
    }
}

/// Take drop-down `id` down, choosing nothing.  It leaves the arena once the
/// dispatch is over, since it is the widget whose input is being handled.
pub fn close(id: WidgetId, tree: &mut Tree) {
    if let Some(parent) = tree.parent(id) {
        tree.remove(parent, id);
    }
    if let Some(waker) = tree.waker() {
        waker.call(move |context| context.tree.discard(id));
    }
}

impl Widget for DropDown {
    /// `THistoryWindow` was a window, and cast a window's shadow.
    fn has_shadow(&self) -> bool {
        true
    }

    fn type_names(&self) -> Vec<&'static str> {
        vec!["DropDown"]
    }
}
