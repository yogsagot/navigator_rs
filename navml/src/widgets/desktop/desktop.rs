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
//! **Tile and Cascade are DOS Navigator's own arithmetic**, ported from
//! `TDesktop.Tile` and `TDesktop.Cascade` in `DNAPP.PAS` rather than
//! invented: they arrange every `tileable` window (all of them unless one opts
//! out -- a deliberate departure from `ofTileable`'s opt-in), count the bottom
//! one first, and leave the z-order alone.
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
    CascadeWindows, CloseAllWindows, CloseWindow, NextWindow, PreviousWindow, SizeMoveWindow,
    TileWindows, WindowManager, ZoomWindow,
};
use crate::widgets::dialog::dialog::Dialog;
use crate::widgets::window::Window;
use crate::widgets::window::window::TakeKeyboard;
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
    /// Each opened window's [`Window::set_take_keyboard`], kept for the same
    /// reason.
    takers: HashMap<WidgetId, TakeKeyboard>,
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
            takers: HashMap::new(),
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

    /// `window`'s [`Window::set_take_keyboard`]: the copy kept when it was
    /// opened, else the window's own, if it is in the tree.
    fn taker(&self, tree: &Tree, window: WidgetId) -> Option<TakeKeyboard> {
        self.takers
            .get(&window)
            .cloned()
            .or_else(|| tree.find::<Window>(window)?.keyboard_taker())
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
            if let Some(taker) = on.keyboard_taker() {
                self.takers.insert(window, taker);
            }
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
            Some(holding) => {
                let taker = self.taker(tree, window);
                Window::take_keyboard_with(tree, window, holding, taker.as_ref());
            }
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
        self.takers.remove(&window);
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

    /// The windows Tile and Cascade arrange, bottom to top.
    pub fn tileable_windows(tree: &Tree, id: WidgetId) -> Vec<WidgetId> {
        Desktop::windows(tree, id)
            .into_iter()
            .filter(|&window| {
                tree.geometry(window).visible.get()
                    && tree
                        .find::<Window>(window)
                        .is_some_and(|window| window.tileable.get())
            })
            .collect()
    }

    /// Window > Tile: share desktop `id` out between the tileable windows.
    ///
    /// More rows than columns, as DOS Navigator's `TileColumnsFirst` was never
    /// set -- two windows lie one above the other -- and the columns a grid
    /// cannot fill evenly, the rightmost ones, take a row more.  The bottom
    /// window gets the top-left tile.  A desktop too small for the grid is
    /// left as it was, which is all `TileError` ever did.
    pub fn tile(tree: &Tree, id: WidgetId) {
        let windows = Desktop::tileable_windows(tree, id);
        let count = windows.len() as i32;
        if count == 0 {
            return;
        }
        let frame = tree.frame(id);
        let (width, height) = (frame.width, frame.height);
        let (columns, rows) = most_equal_divisors(count, true);
        if width / columns == 0 || height / rows == 0 {
            return;
        }
        let left_over = count % columns;
        let even = (columns - left_over) * rows;
        for (position, &window) in windows.iter().enumerate() {
            let position = position as i32;
            let (column, row, column_rows) = if position < even {
                (position / rows, position % rows, rows)
            } else {
                (
                    (position - even) / (rows + 1) + columns - left_over,
                    (position - even) % (rows + 1),
                    rows + 1,
                )
            };
            let x = divider(0, width, columns, column);
            let y = divider(0, height, column_rows, row);
            if let Some(window) = tree.find::<Window>(window) {
                window.locate(
                    x,
                    y,
                    divider(0, width, columns, column + 1) - x,
                    divider(0, height, column_rows, row + 1) - y,
                );
            }
        }
    }

    /// Window > Cascade: every tileable window a cell down and right of the
    /// one under it, **all the same size**.
    ///
    /// A departure from `TDesktop.Cascade`, which kept every window's
    /// bottom-right corner on the desktop's, so each one lower in the stack was
    /// larger and, raised, covered every window above it.  Here the size is
    /// the desktop's less the steps the stack takes, so only the top window
    /// reaches the corner, and a window brought forward still leaves the edges
    /// of the ones above it showing.  Left alone when that size is below some
    /// window's minimum -- `TileError` was empty.
    pub fn cascade(tree: &Tree, id: WidgetId) {
        let windows: Vec<&Window> = Desktop::tileable_windows(tree, id)
            .into_iter()
            .filter_map(|window| tree.find::<Window>(window))
            .collect();
        if windows.is_empty() {
            return;
        }
        let steps = windows.len() as i32 - 1;
        let frame = tree.frame(id);
        let (width, height) = (frame.width - steps, frame.height - steps);
        if windows
            .iter()
            .any(|window| window.min_width.get() > width || window.min_height.get() > height)
        {
            return;
        }
        for (offset, window) in windows.iter().enumerate() {
            window.locate(offset as i32, offset as i32, width, height);
        }
    }

    /// Window > Close all: close every window that has a close icon.
    ///
    /// `cmClearDesktop` broadcast `cmClose`, which a window without one
    /// ignores.  Closed front to back, and the last to go raises
    /// [`EmptiedEvent`] as a single close would.  If any must ask first, the
    /// whole round is [`Desktop::close_all_asking`], started as a task.
    pub fn close_all(&mut self, id: WidgetId, tree: &mut Tree) {
        let windows = Desktop::closable_windows(tree, id);
        if windows.iter().any(|&window| Window::must_ask(tree, window)) {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(Desktop::close_all_asking(waker, id));
            }
            return;
        }
        for window in windows {
            self.close_window(id, tree, window);
        }
    }

    /// The windows on desktop `id` that have a close icon, front to back.
    fn closable_windows(tree: &Tree, id: WidgetId) -> Vec<WidgetId> {
        Desktop::windows(tree, id)
            .into_iter()
            .rev()
            .filter(|&window| {
                tree.find::<Window>(window)
                    .is_some_and(|window| window.closable.get_untracked())
            })
            .collect()
    }

    /// Close every closable window on desktop `id`, asking those that must,
    /// front to back.
    ///
    /// A window that says no stops the rest, as a *Cancel* did in DN: the
    /// answer is about the whole command, not about that one window.  True
    /// when every one closed.
    pub async fn close_all_asking(waker: Waker, id: WidgetId) -> bool {
        let Some(windows) = waker
            .ask(move |context| Desktop::closable_windows(&context.tree, id))
            .await
        else {
            return false;
        };
        for window in windows {
            let present = waker
                .ask(move |context| {
                    let tree = &mut context.tree;
                    if !tree.contains(window) || tree.parent(window) != Some(id) {
                        return false;
                    }
                    Desktop::with(tree, id, |on, tree| on.activate(id, tree, window));
                    true
                })
                .await;
            if present != Some(true) {
                continue;
            }
            if !Window::close_asking(waker.clone(), window).await {
                return false;
            }
        }
        true
    }

    /// Run a window command on the active window; false if it is not
    /// one, or there is no window to run it on.
    fn window_command(&mut self, id: WidgetId, tree: &mut Tree, event: &dyn CustomEvent) -> bool {
        let event_any = event as &dyn Any;
        if event_any.is::<TileWindows>() {
            Desktop::tile(tree, id);
            return true;
        }
        if event_any.is::<CascadeWindows>() {
            Desktop::cascade(tree, id);
            return true;
        }
        if event_any.is::<CloseAllWindows>() {
            self.close_all(id, tree);
            return true;
        }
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
            // What `Window::request_close` does on a desktop; this desktop is
            // the one running, so a window with nothing to ask is closed by
            // it directly.
            if Window::must_ask(tree, window) {
                Window::spawn_close_asking(tree, window);
            } else {
                self.close_window(id, tree, window);
            }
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
    /// is the same menu's *List*, `cmWindowManager`.  Tile, Cascade and Close
    /// all have no key, because the original gave them none.  Consulted after the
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
            EventType::of::<TileWindows>(),
            EventType::of::<CascadeWindows>(),
            EventType::of::<CloseAllWindows>(),
        ]
    }

    /// Every window command needs a window; zooming one needs it zoomable,
    /// and closing it closable.  Tile and Cascade need a window that is
    /// tileable, and Close all one that is closable, wherever it is in the
    /// stack.
    fn enables(&self, id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        let any = command as &dyn Any;
        if any.is::<TileWindows>() || any.is::<CascadeWindows>() {
            return !Desktop::tileable_windows(tree, id).is_empty();
        }
        if any.is::<CloseAllWindows>() {
            return Desktop::windows(tree, id).into_iter().any(|window| {
                tree.find::<Window>(window)
                    .is_some_and(|window| window.closable.get())
            });
        }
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

/// Columns and rows for `count` tiles: `MostEqualDivisors`, favouring rows.
fn most_equal_divisors(count: i32, favor_rows: bool) -> (i32, i32) {
    let mut i = count.isqrt();
    if count % i != 0 && count % (i + 1) == 0 {
        i += 1;
    }
    i = i.max(count / i);
    if favor_rows {
        (count / i, i)
    } else {
        (i, count / i)
    }
}

/// Where the `position`-th of `parts` equal parts of `low`..`high` starts:
/// `DividerLoc`.
fn divider(low: i32, high: i32, parts: i32, position: i32) -> i32 {
    (high - low) * position / parts + low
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
