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

use std::collections::HashMap;

use navkit::events::{CustomEvent, EventType, KeyEvent};
use navkit::reactive::Reactive;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

use crate::widgets::window::Window;

/// The last window on a desktop was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EmptiedEvent;

impl CustomEvent for EmptiedEvent {}

/// What a window key does to the active window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKey {
    Move,
    Zoom,
    Next,
    Previous,
    Close,
}

/// The window keys, and what each one does to the active window.  One table
/// so that the bindings can be checked against DOS Navigator's own menus in
/// one place; Turbo Vision's F5 and F6 are Copy and Move in the panels, so
/// the zoom and next-window keys take a modifier.
pub const WINDOW_KEYS: [(&str, WindowKey); 5] = [
    ("ctrl+f5", WindowKey::Move),
    ("shift+f5", WindowKey::Zoom),
    ("ctrl+f6", WindowKey::Next),
    ("ctrl+shift+f6", WindowKey::Previous),
    ("alt+f3", WindowKey::Close),
];

/// The layer windows live on.
pub struct Desktop {
    pub geometry: Geometry,
    /// The top window, which has the keyboard.  None on an empty desktop.
    pub active_window: Reactive<Option<WidgetId>>,
    /// What had the keyboard in each window when it last stopped being the
    /// active one.
    saved_focus: HashMap<WidgetId, WidgetId>,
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
        }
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
    pub fn open(&mut self, id: WidgetId, tree: &mut Tree, window: WidgetId) -> WidgetId {
        if let Some(on) = tree.find::<Window>(window) {
            on.desktop.set(Some(self.active_window));
        }
        tree.add(id, window);
        if tree.is_mounted(id) {
            let (width, height) = (self.geometry.width.get(), self.geometry.height.get());
            tree.layout(window, width, height);
        }
        self.activate(id, tree, window);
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
        if let Some(&saved) = self.saved_focus.get(&window)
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
        match tree.focusable(window).first() {
            Some(&first) => {
                tree.focus(first);
            }
            None => tree.set_focused(None),
        }
    }

    /// Take `window` off, and give the keyboard to the one under it.
    pub fn close_window(&mut self, id: WidgetId, tree: &mut Tree, window: WidgetId) {
        if !tree.children(id).contains(&window) {
            return;
        }
        let was_active = self.active_window.get_untracked() == Some(window);
        tree.remove(id, window);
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

    /// The window keys, reached after the active window's own children.
    fn window_key(&mut self, id: WidgetId, tree: &mut Tree, event: &KeyEvent) -> bool {
        let Some(window) = self.active_window.get_untracked() else {
            return false;
        };
        for (spec, action) in WINDOW_KEYS {
            if !event.matches(&[spec]) {
                continue;
            }
            let flag = |tree: &Tree, read: fn(&Window) -> bool| {
                tree.find::<Window>(window).is_some_and(read)
            };
            match action {
                WindowKey::Move => {
                    Window::with(tree, window, |on, tree| on.begin_move(window, tree));
                }
                WindowKey::Zoom => {
                    if !flag(tree, |on| on.zoomable.get()) {
                        return false;
                    }
                    Window::with(tree, window, |on, _| on.toggle_zoom());
                }
                WindowKey::Next => self.next_window(id, tree),
                WindowKey::Previous => self.previous_window(id, tree),
                WindowKey::Close => {
                    if !flag(tree, |on| on.closable.get()) {
                        return false;
                    }
                    // What `Window::close` does on a desktop; this desktop is
                    // the one running, so it is asked directly.
                    self.close_window(id, tree, window);
                }
            }
            return true;
        }
        false
    }
}

impl Widget for Desktop {
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        if let Some(window) = self.active_window.get_untracked() {
            self.activate(id, tree, window);
        }
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(self.window_key(id, tree, event))
    }

    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<EmptiedEvent>()]
    }
}
