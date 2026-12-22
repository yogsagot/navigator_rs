//! The layer windows live on: their z-order, and which one is active.
//!
//! Turbo Vision's `TDeskTop`, less the background: **a desktop paints
//! nothing**, so whatever is behind it -- in Navigator, the console -- shows
//! between the windows, and a click on bare background falls through to it,
//! because nothing here claims one.
//!
//! **The z-order is the order of the children**, which navkit already paints
//! forwards and hit-tests backwards; bringing a window forward is
//! [`Tree::raise_child`], a reorder and never a re-add, so the window stays
//! mounted and keeps its keyboard.  [`Desktop::active_window`] exists because
//! the children list is not reactive -- it is the top window, and the one
//! thing every window's `:active` state reads.
//!
//! **The focus travels with the activation, in the same call.**  Each window's
//! focus is remembered when it goes to the back and given back when it comes
//! forward.  Done here rather than from an effect for the reason
//! `toggle_console` gives: an effect runs after the whole batch, and a key
//! arriving in the same batch as the click would be routed by a focus that
//! had not moved yet.  Python keeps it on the window; here the desktop keeps
//! it, since a window activated by its own press is out of the tree while
//! that press runs.
//!
//! A desktop never holds a modal.  A modal is overlaid on the root, which is
//! a level above this, so no window can be raised past it.
//!
//! Rust only, as Python's is Python only: there is nothing to declare.

use std::any::Any;
use std::collections::HashMap;

use navkit::application::Waker;
use navkit::commands::{Binding, Command, binding};
use navkit::events::{CustomEvent, EventType};
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::commands::{
    CloseWindow, NextWindow, PreviousWindow, SizeMoveWindow, WindowManager, ZoomWindow,
};
use crate::widgets::dialog::dialog::Dialog;
use crate::widgets::window::Window;
use crate::widgets::window_manager::WindowManagerDialog;

/// A window was opened on a desktop.
///
/// Whoever can hide the desktop listens for it, so that a window opened while
/// the desktop is out of sight is brought into view by being opened -- not by
/// every command that opens one remembering to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenedEvent;

impl CustomEvent for OpenedEvent {}

/// The last window on a desktop was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EmptiedEvent;

impl CustomEvent for EmptiedEvent {}

/// The layer windows live on.
pub struct Desktop {
    pub geometry: Geometry,
    /// The top window, which has the keyboard.  None on an empty desktop.
    pub active_window: Reactive<Option<WidgetId>>,
    /// What had the keyboard in each window when it last stopped being the
    /// active one.
    saved_focus: HashMap<WidgetId, WidgetId>,
    /// Each opened window's [`Window::is_holding_keyboard`], read while that
    /// window is out of the tree -- as it is while a press on it activates
    /// it.
    holding: HashMap<WidgetId, Reactive<bool>>,
}

impl Desktop {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Desktop::build)
    }

    pub fn build(_tree: &mut Tree, _id: WidgetId, geometry: Geometry) -> Desktop {
        Desktop {
            geometry,
            active_window: Reactive::new(None).named("Desktop.active_window"),
            saved_focus: HashMap::new(),
            holding: HashMap::new(),
        }
    }

    /// What had the keyboard in `window` when it last stopped being the
    /// active one -- what it will get back.
    pub fn saved_focus(&self, window: WidgetId) -> Option<WidgetId> {
        self.saved_focus.get(&window).copied()
    }

    /// `window`'s [`Window::is_holding_keyboard`]: the copy kept when it was
    /// opened, else the window's own, if it is in the tree.
    fn holding(&self, tree: &Tree, window: WidgetId) -> Option<Reactive<bool>> {
        self.holding.get(&window).copied().or_else(|| {
            tree.find::<Window>(window)
                .map(|window| window.is_holding_keyboard)
        })
    }

    /// Run `call` with desktop `id` taken out of the tree; None if it is
    /// busy -- its own method is running further down the stack.
    pub fn with<R>(
        tree: &mut Tree,
        id: WidgetId,
        call: impl FnOnce(&mut Desktop, &mut Tree) -> R,
    ) -> Option<R> {
        let mut taken = tree.take_widget::<Desktop>(id)?;
        let answer = call(&mut taken, tree);
        tree.restore_widget(id, taken);
        Some(answer)
    }

    /// The windows on desktop `id`, bottom to top.  Told apart by type name,
    /// which a window keeps while it is out of the tree running a handler.
    pub fn windows(tree: &Tree, id: WidgetId) -> Vec<WidgetId> {
        tree.children(id)
            .iter()
            .copied()
            .filter(|&child| tree.geometry(child).type_names().contains(&"Window"))
            .collect()
    }

    /// Remember that `focused` had the keyboard in `window`, to give it back
    /// when the window is next activated.
    pub fn save_focus(&mut self, window: WidgetId, focused: WidgetId) {
        self.saved_focus.insert(window, focused);
    }

    // -- opening, raising, closing ------------------------------------------

    /// Put `window` on top of the others and give it the keyboard.
    ///
    /// Raises [`OpenedEvent`] once the application is running -- a window
    /// opened while the tree is being built has nothing to announce.  Emitted
    /// after the dispatch ([`Tree::emit_soon`], Python's `spawn(emit(..))`),
    /// since this desktop is lifted while it opens one.
    pub fn open(&mut self, id: WidgetId, tree: &mut Tree, window: WidgetId) -> WidgetId {
        if let Some(on) = tree.find::<Window>(window) {
            on.desktop.set(Some(self.active_window));
            self.holding.insert(window, on.is_holding_keyboard);
        }
        tree.add(id, window);
        if tree.is_mounted(id) {
            let (width, height) = (self.geometry.width.get(), self.geometry.height.get());
            tree.layout(window, width, height);
        }
        self.activate(id, tree, window);
        tree.emit_soon(id, OpenedEvent);
        window
    }

    /// Bring `window` forward and hand it back the keyboard it had.
    pub fn activate(&mut self, id: WidgetId, tree: &mut Tree, window: WidgetId) {
        let previous = self.active_window.get_untracked();
        let focused = tree.focused();
        if let (Some(previous), Some(focused)) = (previous, focused)
            && previous != window
            && tree.holds(previous, Some(focused))
        {
            self.saved_focus.insert(previous, focused);
        }
        tree.raise_child(id, window);
        self.active_window.set(Some(window));
        if !tree.is_mounted(id) {
            return;
        }
        if let Some(modal) = tree.modal()
            && !tree.holds(modal, Some(window))
        {
            // A modal is up: the window comes forward, the keyboard stays.
            return;
        }
        let holding = self.holding(tree, window);
        let mut saved = self.saved_focus.get(&window).copied();
        if saved == Some(window) && holding.is_some_and(|cell| cell.get_untracked()) {
            // Held only for want of anything else: ask again, in case there is.
            saved = None;
        }
        if let Some(saved) = saved
            && tree.contains(saved)
            && tree.is_mounted(saved)
            && tree.holds(window, Some(saved))
            && tree.focus(saved)
        {
            return;
        }
        if tree.holds(window, tree.focused()) {
            return;
        }
        match holding {
            Some(holding) => Window::take_keyboard(tree, window, holding),
            // Not a `Window` at all: the first thing in it that will take
            // the keyboard, else nothing.
            None => match tree.focusable(window).first() {
                Some(&first) => {
                    tree.focus(first);
                }
                None => tree.set_focused(None),
            },
        }
    }

    /// Take `window` off, and give the keyboard to the one under it.
    pub fn close_window(&mut self, id: WidgetId, tree: &mut Tree, window: WidgetId) {
        if !tree.children(id).contains(&window) {
            return;
        }
        let was_active = self.active_window.get_untracked() == Some(window);
        tree.remove(id, window);
        self.holding.remove(&window);
        self.saved_focus.remove(&window);
        if !was_active {
            return;
        }
        self.active_window.set(None);
        match Desktop::windows(tree, id).last() {
            Some(&top) => self.activate(id, tree, top),
            None => tree.emit_soon(id, EmptiedEvent),
        }
    }

    /// Bring the bottom window to the top: repeated, it visits them all.
    pub fn next_window(&mut self, id: WidgetId, tree: &mut Tree) {
        let windows = Desktop::windows(tree, id);
        if windows.len() > 1 {
            self.activate(id, tree, windows[0]);
        }
    }

    /// Send the top window to the bottom, and activate the one under it.
    pub fn previous_window(&mut self, id: WidgetId, tree: &mut Tree) {
        let windows = Desktop::windows(tree, id);
        if let Some(&top) = windows.last()
            && windows.len() > 1
        {
            tree.lower_child(id, top);
            if let Some(&under) = Desktop::windows(tree, id).last() {
                self.activate(id, tree, under);
            }
        }
    }

    /// Run a window command on the active window; false if it is not
    /// one, or there is no window to run it on.
    fn window_command(&mut self, id: WidgetId, tree: &mut Tree, event: &dyn CustomEvent) -> bool {
        let Some(window) = self.active_window.get_untracked() else {
            return false;
        };
        let event = event as &dyn Any;
        if event.is::<SizeMoveWindow>() {
            Window::with(tree, window, |on, tree| on.begin_move(window, tree));
        } else if event.is::<ZoomWindow>() {
            Window::with(tree, window, |on, _| on.toggle_zoom());
        } else if event.is::<NextWindow>() {
            self.next_window(id, tree);
        } else if event.is::<PreviousWindow>() {
            self.previous_window(id, tree);
        } else if event.is::<WindowManager>() {
            // Started, not awaited: a handler that waits for a dialog holds
            // the loop that would paint it.
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(window_manager(waker, id));
            }
        } else if event.is::<CloseWindow>() {
            // What `Window::close` does on a desktop; this desktop is the one
            // running, so it is asked directly.
            self.close_window(id, tree, window);
        } else {
            return false;
        }
        true
    }
}

impl Widget for Desktop {
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        if let Some(window) = self.active_window.get_untracked() {
            self.activate(id, tree, window);
        }
    }

    /// The window keys, checked against DOS Navigator's own *Window* menu
    /// (`dlgMainMenu` in `DN.DNR`): Size/Move Ctrl-F5, Zoom Alt-Z, Close
    /// Ctrl-F4.  Its menu gives Next and Previous as Alt-Tab and Ctrl-Tab,
    /// which a terminal cannot deliver -- the window manager takes the one,
    /// and the other arrives as a plain Tab -- so they take the keys its
    /// status lines bind `cmNext` and `cmPrev` to everywhere, F9 and
    /// Shift-F9.  That leaves Ctrl-F6 for DOS Navigator's Calculator.  Alt-0
    /// is the same menu's *List*, `cmWindowManager`.  Consulted after the
    /// active window's own children, because this desktop is further from
    /// the focus than they are.
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        vec![
            ("ctrl+f5", binding(SizeMoveWindow)),
            ("alt+z", binding(ZoomWindow)),
            ("f9", binding(NextWindow)),
            ("shift+f9", binding(PreviousWindow)),
            ("ctrl+f4", binding(CloseWindow)),
            ("alt+0", binding(WindowManager)),
        ]
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<SizeMoveWindow>(),
            EventType::of::<ZoomWindow>(),
            EventType::of::<NextWindow>(),
            EventType::of::<PreviousWindow>(),
            EventType::of::<CloseWindow>(),
            EventType::of::<WindowManager>(),
        ]
    }

    /// Every window command needs a window; zooming one needs it zoomable,
    /// and closing it closable.
    fn enables(&self, _id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        let Some(window) = self.active_window.get() else {
            return false;
        };
        let Some(window) = tree.find::<Window>(window) else {
            return false;
        };
        let command = command as &dyn Any;
        if command.is::<ZoomWindow>() {
            return window.zoomable.get();
        }
        if command.is::<CloseWindow>() {
            return window.closable.get();
        }
        true
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        handled(self.window_command(id, tree, event))
    }

    fn emits(&self) -> Vec<EventType> {
        vec![
            EventType::of::<OpenedEvent>(),
            EventType::of::<EmptiedEvent>(),
        ]
    }
}

/// Alt+0: *Windows Manager* over `desktop`, and the window chosen in it comes
/// forward.
///
/// Activated only once the dialog is down, so the keyboard goes to the
/// window rather than staying with the modal.  With no window worth listing
/// nothing opens, as in `COLORS.PAS` -- asked first, since
/// [`Dialog::execute`] shows whatever it builds.
async fn window_manager(waker: Waker, desktop: WidgetId) {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    waker.call(move |context| {
        let _ = sender.send(!WindowManagerDialog::listed(&context.tree, desktop).is_empty());
    });
    if receiver.await != Ok(true) {
        return;
    }
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        WindowManagerDialog::insert_for(tree, Frame::default(), desktop)
    })
    .await
    else {
        return;
    };
    let Some(&chosen) = answer.get::<WidgetId>() else {
        return;
    };
    waker.call(move |context| {
        let tree = &mut context.tree;
        if tree.contains(desktop) && Desktop::windows(tree, desktop).contains(&chosen) {
            Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, chosen));
        }
    });
}
