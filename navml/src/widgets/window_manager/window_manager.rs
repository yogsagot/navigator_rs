//! The handlers behind `window_manager.nml`: what the buttons do.
//!
//! Python's `navml/widgets/window_manager/window_manager.py`.
//! `WindowManager` in `COLORS.PAS` ran the dialog in a loop.  OK selected
//! the window under the cursor.  Close (`cmNo`) freed it, if it agreed to
//! close, listed the desktop again and **went round again**, with the cursor
//! on the same row or on the one above if that row had gone.  The last
//! window closing ended the dialog.  Here the loop is the dialog staying up:
//! [`WindowManagerDialog::close_selected`] lists the desktop again in place,
//! and `ListViewer`'s clamp puts the cursor back on a row.
//!
//! Cancel needs no handler: `Dialog`'s `on_custom_event` dismisses for any
//! button nobody claimed.

use navkit::events::{CustomEvent, KeyEvent, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};

use crate::component::Component;
use crate::widgets::desktop::Desktop;
use crate::widgets::dialog::button::ClickEvent;
use crate::widgets::dialog::dialog::{Answer, Dialog};
use crate::widgets::dialog::tree_view::ChosenEvent;
use crate::widgets::window::Window;
use crate::widgets::window_list::{WindowList, WindowRow};

mod window_manager_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/window_manager/window_manager_nml.rs"
    ));
}

pub use window_manager_nml::{WindowManagerDialogEvents, WindowManagerDialogMarkup};

/// *Windows Manager*: the windows on a desktop, top first.
pub struct WindowManagerDialog {
    pub markup: WindowManagerDialogMarkup,
    /// The desktop whose windows are listed; none lists nothing.
    pub desktop: Option<WidgetId>,
}

impl std::ops::Deref for WindowManagerDialog {
    type Target = WindowManagerDialogMarkup;

    fn deref(&self) -> &WindowManagerDialogMarkup {
        &self.markup
    }
}

impl WindowManagerDialog {
    /// Listing no desktop: Python's `WindowManagerDialog()`.
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, WindowManagerDialog::build)
    }

    /// The windows on `desktop`: Python's `WindowManagerDialog(desktop=..)`.
    pub fn insert_for(tree: &mut Tree, frame: Frame, desktop: WidgetId) -> WidgetId {
        let id = WindowManagerDialog::insert(tree, frame);
        if let Some(dialog) = tree.get_mut::<WindowManagerDialog>(id) {
            dialog.desktop = Some(desktop);
        }
        WindowManagerDialog::refresh_in(tree, id);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> WindowManagerDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = WindowManagerDialogMarkup::build(tree, id, base);
        // Dialog's bottom row and message are not in this layout.
        tree.geometry(markup.base.row).visible.set(false);
        tree.geometry(markup.base.message).visible.set(false);
        let selected = tree
            .get::<WindowList>(markup.windows)
            .expect("a WindowList")
            .selected;
        // OK answers the window under the cursor.
        markup.base.set_accept(move || {
            match selected
                .get()
                .and_then(|item| item.get::<WindowRow>().map(|row| row.window))
            {
                Some(window) => Answer::of(window),
                None => Answer::CANCEL,
            }
        });
        WindowManagerDialog {
            markup,
            desktop: None,
        }
    }

    /// The windows `desktop` would list: visible, named, top first.
    pub fn listed(tree: &Tree, desktop: WidgetId) -> Vec<WidgetId> {
        Desktop::windows(tree, desktop)
            .into_iter()
            .rev()
            .filter(|&window| tree.geometry(window).visible.get())
            .filter(|&window| !Window::list_name(tree, window).is_empty())
            .collect()
    }

    /// List the desktop's visible windows again, top first.
    pub fn refresh(&self, tree: &mut Tree) {
        let windows = match self.desktop {
            Some(desktop) => Desktop::windows(tree, desktop)
                .into_iter()
                .rev()
                .filter(|&window| tree.geometry(window).visible.get())
                .collect(),
            None => Vec::new(),
        };
        let list = self.windows;
        if let Some(mut taken) = tree.take_widget::<WindowList>(list) {
            taken.show(tree, &windows);
            tree.restore_widget(list, taken);
        }
    }

    /// [`WindowManagerDialog::refresh`] for dialog `id`, in the tree.
    fn refresh_in(tree: &mut Tree, id: WidgetId) {
        if let Some(taken) = tree.take_widget::<WindowManagerDialog>(id) {
            taken.refresh(tree);
            tree.restore_widget(id, taken);
        }
    }

    /// This dialog's own buttons, which the tab order puts after the list.
    ///
    /// No `focus_order` of its own: `Dialog` moves its hidden row last, and
    /// these are built after the list, so they already follow it.
    pub fn buttons_row(&self) -> [WidgetId; 4] {
        [self.pick, self.shut, self.abandon, self.helper]
    }

    /// The window under the cursor.
    pub fn accept(&self) -> Option<WidgetId> {
        self.markup.base.accept().get::<WidgetId>().copied()
    }

    /// Close the window under the cursor, and stay up while any are left.
    pub fn close_selected(&mut self, id: WidgetId, tree: &mut Tree) {
        let Some(window) = self.accept() else {
            return;
        };
        if !tree
            .find::<Window>(window)
            .is_some_and(|on| on.closable.get_untracked())
        {
            return;
        }
        if Window::must_ask(tree, window) {
            // Asked from a task, over this dialog; what is left is done once
            // the window has closed.
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(async move {
                    if Window::close_asking(waker.clone(), window).await {
                        waker.call(move |context| {
                            let tree = &mut context.tree;
                            if let Some(mut taken) = tree.take_widget::<WindowManagerDialog>(id) {
                                taken.closed(id, tree);
                                tree.restore_widget(id, taken);
                            }
                        });
                    }
                });
            }
            return;
        }
        Window::close(tree, window);
        self.closed(id, tree);
    }

    /// A window is gone: list again, and come down if none is left.
    fn closed(&mut self, id: WidgetId, tree: &mut Tree) {
        self.refresh(tree);
        let list = self.windows;
        let is_empty = tree
            .get::<WindowList>(list)
            .is_none_or(|on| on.items.with(Vec::is_empty));
        if is_empty {
            self.markup.base.close(id, tree, Answer::CANCEL);
            return;
        }
        tree.focus(list);
    }

    fn close_with_accept(&mut self, id: WidgetId, tree: &mut Tree) {
        let answer = self.markup.base.accept();
        self.markup.base.close(id, tree, answer);
    }
}

impl WindowManagerDialogEvents for WindowManagerDialog {
    async fn on_pick_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.close_with_accept(id, tree);
        true
    }

    /// Enter in the list is OK.
    async fn on_windows_chosen(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        _event: &ChosenEvent,
    ) -> bool {
        self.close_with_accept(id, tree);
        true
    }

    async fn on_shut_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.close_selected(id, tree);
        true
    }
}

impl Widget for WindowManagerDialog {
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

    /// Dialog's, then Close greyed while the window under the cursor will
    /// not close.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        let selected = tree
            .get::<WindowList>(self.windows)
            .expect("a WindowList")
            .selected;
        let shut = tree.geometry(self.shut);
        tree.effect(id, move || {
            let closable = selected
                .get()
                .and_then(|item| item.get::<WindowRow>().map(|row| row.closable.get()));
            shut.disabled.set(!closable.unwrap_or(false));
        })
        .named("WindowManagerDialog.close_follows_window");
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
        WindowManagerDialogMarkup::TYPE_NAMES.to_vec()
    }
}
