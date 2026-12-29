//! The chrome and the dragging behind `window.nml`.
//!
//! Four things are worth reading this file for.
//!
//! **The first click on a background window is not swallowed.**  A press on a
//! window that is not the active one brings it forward and restores its
//! focus, and is *then* delivered as though it had been active all along --
//! Turbo Vision's rule, and the one that lets a click on a file in the other
//! window both select that window and move the cursor to the file.  The one
//! exception is the chrome: an icon on a window that was not active a moment
//! ago is not there to be clicked, because an inactive window does not paint
//! it.
//!
//! **Chrome is tested before the children, not after.**  A frameless window
//! -- the file manager, whose panels' frames *are* its frame -- has children
//! on row 0, and they would otherwise claim every press on its title.  So
//! [`Widget::intercept_mouse_click`] asks [`Window::chrome_hit`] first, and
//! painting and hit-testing read one column table, so the two cannot drift
//! apart.  (Python overrides the walk itself, `dispatch_mouse`; a Rust widget
//! is offered the press before its children instead.)
//!
//! **A drag holds the mouse.**  Routing is by position and the pointer
//! outruns the window routinely, so a move or a resize calls
//! [`Tree::capture_mouse`] and every action until the release arrives here,
//! in this window's coordinates, whatever is under the pointer.
//!
//! **The rectangle is state.**  Nothing binds `x`, `y`, `width` or `height`,
//! because everything here assigns them.  [`Widget::layout`] is consequently
//! not the cascade navkit runs: a window keeps its own size, and the
//! desktop's size only clamps it -- or, zoomed, becomes it.
//!
//! Two Rust stand-ins.  `active` is a bound `Reactive` (a state must be one)
//! reading the active-window cell of the desktop the window is on, which the
//! desktop hands it ([`Window::desktop`]); Python's is a `@computed` reading
//! `self.parent.active_window`.  And the focus a window had when it went to
//! the back is kept by the desktop rather than on the window, because the
//! window is out of the tree while its own handler runs -- which is exactly
//! when a press activates it.

use navkit::events::{DoubleClickEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::GLYPHS_UNICODE;
use navkit::reactive::{Reactive, untracked};
use navkit::screen::Surface;
use navkit::stylesheet::StyleProperty;
use navkit::widget::{BORDER, Geometry, find_mut};
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use navkit::application::Waker;

use crate::widgets::desktop::Desktop;

/// What a window list calls a window; see [`Window::set_list_name`].
pub type ListName = Rc<dyn Fn(&Tree, WidgetId) -> String>;

/// How a window hands out the keyboard when it is activated; see
/// [`Window::set_take_keyboard`].
pub type TakeKeyboard = Rc<dyn Fn(&mut Tree, WidgetId)>;

/// Whether closing a window needs its say first; see
/// [`Window::set_close_question`].
pub type MustAsk = Rc<dyn Fn(&Tree) -> bool>;

/// What a window asks before it closes, answering whether it may: started
/// by a task, which may show a dialog.  `Send`, so a task can fetch it from
/// the loop; the question it starts runs on the loop's thread and need not
/// be.
pub type AskToClose = Arc<dyn Fn(Waker) -> Pin<Box<dyn Future<Output = bool>>> + Send + Sync>;

mod window_nml {
    include!(concat!(env!("OUT_DIR"), "/widgets/window/window_nml.rs"));
}

pub use window_nml::WindowMarkup;

/// The chrome, Turbo Vision's layout: close on the left, zoom on the right,
/// one cell of content between brackets so it survives an ASCII terminal.
pub const CLOSE_ICON: &str = "[■]";
pub const ASCII_CLOSE_ICON: &str = "[x]";
pub const ZOOM_ICON: &str = "[↑]";
pub const ASCII_ZOOM_ICON: &str = "[^]";
pub const UNZOOM_ICON: &str = "[↕]";
pub const ASCII_UNZOOM_ICON: &str = "[v]";
pub const GRIP: &str = "─┘";
pub const ASCII_GRIP: &str = "-+";

/// Where the close icon starts, counted from the left edge.
pub const CLOSE_X: i32 = 2;

/// How much of a window a drag must leave on the desktop, so that there is
/// always a title to take hold of again.
pub const KEEP_VISIBLE: i32 = 8;

/// The keyboard move/size mode, one cell per press.
const MOVES: [(&str, i32, i32); 4] = [
    ("left", -1, 0),
    ("right", 1, 0),
    ("up", 0, -1),
    ("down", 0, 1),
];

/// `x`, `y`, `width`, `height`.
pub type Rect = (i32, i32, i32, i32);

/// What a cell of chrome does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chrome {
    Close,
    Zoom,
    Move,
    Resize,
}

/// What a drag in progress does with the pointer's moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    /// Taken by a zoomed window's title: the first move unzooms, then moves.
    Unzoom,
    Move,
    Resize,
}

/// The cells a window's rectangle is made of: what a fit reads and writes,
/// `Copy`, so an effect can hold it without the tree.
#[derive(Clone, Copy)]
pub struct Shape {
    geometry: Geometry,
    zoomed: Reactive<bool>,
    min_width: Reactive<i32>,
    min_height: Reactive<i32>,
}

impl Shape {
    fn rect(&self) -> Rect {
        let geometry = self.geometry;
        (
            geometry.x.get(),
            geometry.y.get(),
            geometry.width.get(),
            geometry.height.get(),
        )
    }

    fn set_rect(&self, (x, y, width, height): Rect) {
        let geometry = self.geometry;
        geometry.x.set(x);
        geometry.y.set(y);
        geometry.width.set(width);
        geometry.height.set(height);
    }

    /// Fit into a desktop of `width` x `height` -- by clamping, not filling.
    ///
    /// Zoomed, the desktop's size *is* this window's.  Otherwise the window
    /// keeps its own rectangle and is only pulled back far enough to leave a
    /// title to take hold of, and shrunk if the desktop got smaller than it.
    /// A window nobody has sized yet opens at three quarters of the desktop,
    /// centred.  The children are not cascaded into: a component's children
    /// are placed by its markup.
    pub fn fit(&self, width: i32, height: i32) {
        if self.zoomed.get() {
            self.set_rect((0, 0, width, height));
            return;
        }
        let (_, _, own_width, own_height) = self.rect();
        if own_width <= 0 || own_height <= 0 {
            let w = width.min(self.min_width.get().max((width * 3).div_euclid(4)));
            let h = height.min(self.min_height.get().max((height * 3).div_euclid(4)));
            self.set_rect(((width - w).div_euclid(2), (height - h).div_euclid(2), w, h));
        }
        self.clamp(width, height);
    }

    fn clamp(&self, width: i32, height: i32) {
        let (x, y, own_width, own_height) = self.rect();
        let w = self.min_width.get().min(width).max(own_width.min(width));
        let h = self
            .min_height
            .get()
            .min(height)
            .max(own_height.min(height));
        let x = x
            .min((width - KEEP_VISIBLE).max(0))
            .max((KEEP_VISIBLE - w).min(0));
        let y = y.min((height - 1).max(0)).max(0);
        self.set_rect((x, y, w, h));
    }
}

/// A detached window on a desktop.
pub struct Window {
    pub markup: WindowMarkup,
    /// Whether this window draws its own frame.  A fact about what the window
    /// *is* rather than a look, so it is not a sheet property: the file
    /// manager is frameless because its panels already are the frame.  A
    /// frameless window paints its icons in [`Widget::render_after`], on top
    /// of whatever its children drew on row 0.  Python's class attribute; a
    /// derived window sets it in its `build`.
    pub framed: bool,
    /// Whether this is the desktop's top window: the `:active` state.
    pub active: Reactive<bool>,
    /// The active-window cell of the desktop this window is on, or None.
    /// Handed over by [`Desktop::open`] and when the window is mounted on a
    /// desktop, taken back when it is unmounted.
    pub desktop: Reactive<Option<Reactive<Option<WidgetId>>>>,
    /// The rectangle a zoom set aside, to come back to.
    restore: Option<Rect>,
    /// What is being dragged, and where in the window it was taken hold of
    /// (for a resize, how far the grip is from the bottom-right corner).
    drag: Option<(Drag, i32, i32)>,
    /// What had the keyboard, and the rectangle, when keyboard move/size mode
    /// began -- the first to give back, the second for Escape.
    key_move: Option<(Option<WidgetId>, Rect)>,
    /// Whether `can_focus` is on only because nothing inside can take the
    /// keyboard -- see [`Window::take_keyboard`].  A cell, so the desktop
    /// can read it while this window is out of the tree running a handler.
    pub is_holding_keyboard: Reactive<bool>,
    /// What a window list calls this window, when it knows better than its
    /// title; see [`Window::list_name`].
    list_name: Option<ListName>,
    /// Whether to ask before closing, and what; see
    /// [`Window::set_close_question`].
    close_question: Option<(MustAsk, AskToClose)>,
    /// How this window hands out the keyboard in place of
    /// [`Window::take_keyboard`]; see [`Window::set_take_keyboard`].
    keyboard_taker: Option<TakeKeyboard>,
}

impl std::ops::Deref for Window {
    type Target = WindowMarkup;

    fn deref(&self) -> &WindowMarkup {
        &self.markup
    }
}

impl Window {
    /// Single when inactive; `Window:active { border: double }` in a sheet is
    /// what makes the one with the keyboard stand out, as in the original.
    pub const BORDER: StyleProperty = BORDER.with_default("single");

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Window::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Window {
        let markup = WindowMarkup::build(tree, id, geometry);
        let desktop: Reactive<Option<Reactive<Option<WidgetId>>>> =
            Reactive::new(None).named("Window.desktop");
        let active = Reactive::new(false).named("Window.active");
        active.bind(move || desktop.get().is_some_and(|cell| cell.get() == Some(id)));
        geometry.add_state("active", active);
        Window {
            markup,
            framed: true,
            active,
            desktop,
            restore: None,
            drag: None,
            key_move: None,
            is_holding_keyboard: Reactive::new(false).named("Window.is_holding_keyboard"),
            list_name: None,
            close_question: None,
            keyboard_taker: None,
        }
    }

    // -- the keyboard -------------------------------------------------------

    /// Give the keyboard to the first control inside window `id`, or hold it
    /// there.
    ///
    /// **A window with nothing focusable holds the keyboard itself**, as a
    /// Turbo Vision `TWindow` was the selected view when it had nothing else
    /// to select.  Left with no focus at all, a key would reach no widget --
    /// not this window's own key table, not the desktop's window keys -- and
    /// the only ways out would be the mouse and the application's table.
    /// Decided again on every activation, so a window that has since gained
    /// a control hands it the keyboard instead.  `holding` is the window's
    /// [`Window::is_holding_keyboard`], passed in because the window may be
    /// out of the tree.
    pub fn take_keyboard(tree: &mut Tree, id: WidgetId, holding: Reactive<bool>) {
        // Under the root, as Python's `self.application` answers by walking
        // up -- not the mount flag, which a desktop's own `mounted` runs
        // before its windows get.
        if !tree.root().is_some_and(|root| tree.holds(root, Some(id))) {
            return;
        }
        let geometry = tree.geometry(id);
        if holding.get_untracked() {
            holding.set(false);
            geometry.can_focus.set(false);
        }
        if let Some(&first) = tree.focusable(id).first() {
            tree.focus(first);
            return;
        }
        holding.set(true);
        geometry.can_focus.set(true);
        tree.focus(id);
    }

    /// Hand the keyboard into window `id` on its activation: `taker`, the
    /// window's [`Window::set_take_keyboard`], if it has one, else
    /// [`Window::take_keyboard`].  Both are passed in because the window may
    /// be out of the tree.
    pub fn take_keyboard_with(
        tree: &mut Tree,
        id: WidgetId,
        holding: Reactive<bool>,
        taker: Option<&TakeKeyboard>,
    ) {
        match taker {
            Some(take) => take(tree, id),
            None => Window::take_keyboard(tree, id, holding),
        }
    }

    /// Hand the keyboard into this window otherwise than to its first
    /// control: a derived window's `take_keyboard()`, as
    /// [`Window::set_list_name`] is its `list_name()`.  The desktop asks it
    /// on every activation *after* saving which widget the window below had;
    /// a window that took the keyboard from `mounted` instead would take it
    /// inside [`Desktop::open`]'s `add`, before that save, and closing it
    /// would give the keyboard to the wrong widget below.
    pub fn set_take_keyboard(&mut self, take: impl Fn(&mut Tree, WidgetId) + 'static) {
        self.keyboard_taker = Some(Rc::new(take));
    }

    /// The window's [`Window::set_take_keyboard`], for the desktop to keep a
    /// copy of.
    pub fn keyboard_taker(&self) -> Option<TakeKeyboard> {
        self.keyboard_taker.clone()
    }

    /// What the window list calls window `id`: DOS Navigator's `cmGetName`.
    ///
    /// The title, unless the window was told better with
    /// [`Window::set_list_name`] -- Python's overridable `list_name()`.  An
    /// empty name keeps a window out of the list altogether, as it did in the
    /// original.  Asked of the tree, so the window must not be lifted.
    pub fn list_name(tree: &Tree, id: WidgetId) -> String {
        let Some(window) = tree.find::<Window>(id) else {
            return String::new();
        };
        match &window.list_name {
            Some(name) => name(tree, id),
            None => window.title.get(),
        }
    }

    /// Name this window for the window list otherwise than by its title: a
    /// derived window's `list_name`, as `Dialog::set_accept` is its `accept`.
    pub fn set_list_name(&mut self, name: impl Fn(&Tree, WidgetId) -> String + 'static) {
        self.list_name = Some(Rc::new(name));
    }

    /// Run `call` with the window `id` is, or embeds, taken out of the tree;
    /// None if it is busy or not a window.
    pub fn with<R>(
        tree: &mut Tree,
        id: WidgetId,
        call: impl FnOnce(&mut Window, &mut Tree) -> R,
    ) -> Option<R> {
        let mut taken = tree.lift_widget(id)?;
        let answer = find_mut::<Window>(&mut *taken).map(|window| call(window, tree));
        tree.restore_widget(id, taken);
        answer
    }

    /// The cells this window's rectangle is made of.
    pub fn shape(&self) -> Shape {
        Shape {
            geometry: self.geometry,
            zoomed: self.zoomed,
            min_width: self.min_width,
            min_height: self.min_height,
        }
    }

    /// The desktop `id` is on, if its parent is one.
    pub fn desktop_of(tree: &Tree, id: WidgetId) -> Option<WidgetId> {
        tree.parent(id)
            .filter(|&parent| tree.geometry(parent).type_names().contains(&"Desktop"))
    }

    /// The size of the desktop this window is on: what zooming fills and
    /// clamping keeps it inside.  Its own size while it has no parent.
    pub fn bounds(&self) -> (i32, i32) {
        let geometry = self.geometry;
        match geometry.parent.get_untracked() {
            Some(parent) => (parent.width.get_untracked(), parent.height.get_untracked()),
            None => (
                geometry.width.get_untracked(),
                geometry.height.get_untracked(),
            ),
        }
    }

    // -- geometry -----------------------------------------------------------

    /// Put the top-left corner at `x`, `y` of the desktop, within reason.
    pub fn move_to(&self, x: i32, y: i32) {
        self.geometry.x.set(x);
        self.geometry.y.set(y);
        let (width, height) = self.bounds();
        self.shape().clamp(width, height);
    }

    /// Take `width` x `height`, no smaller than the minimum and no larger
    /// than what is left of the desktop to the right of and below it.
    pub fn resize_to(&self, width: i32, height: i32) {
        let (desktop_width, desktop_height) = self.bounds();
        let geometry = self.geometry;
        let left = geometry.x.get().max(0);
        geometry.width.set(
            self.min_width
                .get()
                .min(desktop_width)
                .max(width.min(desktop_width - left)),
        );
        geometry.height.set(
            self.min_height
                .get()
                .min(desktop_height)
                .max(height.min(desktop_height - geometry.y.get())),
        );
    }

    /// Fit the desktop again: fill it while zoomed, else be pulled back
    /// inside it -- what a desktop resize does, for a window whose rectangle
    /// or zoom someone else has just set.
    pub fn refit(&self) {
        let (width, height) = self.bounds();
        self.shape().fit(width, height);
    }

    /// Take this rectangle outright, as Tile and Cascade hand it out.
    ///
    /// Turbo Vision's `Locate`: the size is raised to the minimum and nothing
    /// else is checked, and a zoomed window stops being one -- its rectangle
    /// is no longer the desktop's.
    pub fn locate(&self, x: i32, y: i32, width: i32, height: i32) {
        self.zoomed.set(false);
        let geometry = self.geometry;
        geometry.x.set(x);
        geometry.y.set(y);
        geometry.width.set(self.min_width.get().max(width));
        geometry.height.set(self.min_height.get().max(height));
    }

    /// The rectangle a zoom set aside, to come back to: Python's `_restore`,
    /// which nav's file histories record and put back.
    pub fn restore(&self) -> Option<Rect> {
        self.restore
    }

    /// Say what unzooming goes back to.
    pub fn set_restore(&mut self, rect: Option<Rect>) {
        self.restore = rect;
    }

    /// Fill the desktop, or go back to the rectangle that filling it replaced.
    pub fn toggle_zoom(&mut self) {
        let (width, height) = self.bounds();
        let shape = self.shape();
        if self.zoomed.get() {
            self.zoomed.set(false);
            match self.restore {
                Some(rect) => shape.set_rect(rect),
                None => {
                    // Opened zoomed, so there is nothing to go back to: take
                    // the size a fresh window would.
                    self.geometry.width.set(0);
                    self.geometry.height.set(0);
                }
            }
        } else {
            self.restore = Some(shape.rect());
            self.zoomed.set(true);
        }
        shape.fit(width, height);
    }

    // -- the chrome ---------------------------------------------------------

    /// Which icons are showing, and the column each one starts at.
    ///
    /// The one table both painting and [`Window::chrome_hit`] read.  Only the
    /// active window has them, as in Turbo Vision: a background window's
    /// frame is plain, and clicking where an icon would be only brings the
    /// window forward.
    pub fn icons(&self) -> Vec<(Chrome, i32)> {
        if !self.active.get() {
            return Vec::new();
        }
        let width = self.geometry.width.get();
        let closable = self.closable.get();
        let mut icons = Vec::new();
        if closable && width >= CLOSE_X + 6 {
            icons.push((Chrome::Close, CLOSE_X));
        }
        let room = if closable { CLOSE_X + 9 } else { 8 };
        if self.zoomable.get() && width >= room {
            icons.push((Chrome::Zoom, width - 5));
        }
        icons
    }

    fn has_grip(&self) -> bool {
        let geometry = self.geometry;
        self.active.get()
            && self.resizable.get()
            && !self.zoomed.get()
            && geometry.width.get() >= 4
            && geometry.height.get() >= 2
    }

    /// What the chrome at `x`, `y` does: close, zoom, move, resize or nothing.
    pub fn chrome_hit(&self, x: i32, y: i32) -> Option<Chrome> {
        if y == 0 {
            for (chrome, start) in self.icons() {
                if (start..start + 3).contains(&x) {
                    return Some(chrome);
                }
            }
            return Some(Chrome::Move);
        }
        let geometry = self.geometry;
        if y == geometry.height.get() - 1 && x >= geometry.width.get() - 2 && self.has_grip() {
            return Some(Chrome::Resize);
        }
        None
    }

    fn paint_chrome(&self, surface: &mut dyn Surface) {
        let geometry = self.geometry;
        let unicode = geometry.glyphs() >= GLYPHS_UNICODE;
        let style = geometry.part_style("icon", &[], &[]);
        for (chrome, start) in self.icons() {
            let icon = match (chrome, self.zoomed.get(), unicode) {
                (Chrome::Close, _, true) => CLOSE_ICON,
                (Chrome::Close, _, false) => ASCII_CLOSE_ICON,
                (_, true, true) => UNZOOM_ICON,
                (_, true, false) => ASCII_UNZOOM_ICON,
                (_, false, true) => ZOOM_ICON,
                (_, false, false) => ASCII_ZOOM_ICON,
            };
            surface.draw_text(start, 0, icon, style, None);
        }
        if self.has_grip() {
            let grip = if unicode { GRIP } else { ASCII_GRIP };
            let (width, height) = (geometry.width.get(), geometry.height.get());
            surface.draw_text(width - 2, height - 1, grip, style, None);
        }
    }

    // -- closing ------------------------------------------------------------

    /// Say that closing this window needs its say first: Python's overridden
    /// `must_ask()` and `ask_to_close()`, as [`Window::set_list_name`] is its
    /// `list_name()`.
    ///
    /// `must_ask` is `Valid(cmClose)`'s question, asked on the loop: false
    /// unless the window has something to lose -- an editor with a text that
    /// has changed -- so closing a window with nothing to lose stays one
    /// call, with no task started for it.  `ask` is asked only when it says
    /// true, from a task, so it may show a dialog; it answers whether the
    /// window may close.
    pub fn set_close_question(
        &mut self,
        must_ask: impl Fn(&Tree) -> bool + 'static,
        ask: impl Fn(Waker) -> Pin<Box<dyn Future<Output = bool>>> + Send + Sync + 'static,
    ) {
        self.close_question = Some((Rc::new(must_ask), Arc::new(ask)));
    }

    /// What this window would ask before closing now, if anything.
    fn question(&self, tree: &Tree) -> Option<AskToClose> {
        let (must_ask, ask) = self.close_question.as_ref()?;
        must_ask(tree).then(|| ask.clone())
    }

    /// Whether closing window `id` needs its say first.  Asked of the tree,
    /// so the window must not be lifted.
    pub fn must_ask(tree: &Tree, id: WidgetId) -> bool {
        Window::close_question(tree, id).is_some()
    }

    /// What window `id` would ask before closing now: None when it may close
    /// at once.
    pub fn close_question(tree: &Tree, id: WidgetId) -> Option<AskToClose> {
        tree.find::<Window>(id)?.question(tree)
    }

    /// Close window `id` as the user asked to: at once, or after its
    /// question.  What the close icon, Esc and Ctrl+F4 do; [`Window::close`]
    /// is the unconditional one, for a window that has already been asked.
    pub fn request_close(tree: &mut Tree, id: WidgetId) {
        if Window::must_ask(tree, id) {
            Window::spawn_close_asking(tree, id);
        } else {
            Window::close(tree, id);
        }
    }

    /// Start [`Window::close_asking`] for window `id`.  Started, not awaited:
    /// a handler that waited on a dialog would hold the loop the dialog's
    /// keys arrive on.
    pub fn spawn_close_asking(tree: &mut Tree, id: WidgetId) {
        if let Some(waker) = tree.waker() {
            let _ = tree.spawn(Window::close_asking(waker, id));
        }
    }

    /// Say whether window `id` may close: its question if it must ask, else
    /// yes.  Python's `ask_to_close`, called by whoever has already decided
    /// to ask -- quitting asks every editor before anything closes.
    pub async fn ask_to_close(waker: Waker, id: WidgetId) -> bool {
        let question = waker
            .ask(move |context| Window::close_question(&context.tree, id))
            .await
            .flatten();
        match question {
            Some(ask) => ask(waker).await,
            None => true,
        }
    }

    /// Ask if need be, close if allowed, and say whether it closed.
    pub async fn close_asking(waker: Waker, id: WidgetId) -> bool {
        if !Window::ask_to_close(waker.clone(), id).await {
            return false;
        }
        waker
            .ask(move |context| {
                if context.tree.contains(id) {
                    Window::close(&mut context.tree, id);
                }
            })
            .await
            .is_some()
    }

    /// Take window `id` off its desktop, which activates the next one.
    pub fn close(tree: &mut Tree, id: WidgetId) {
        match Window::desktop_of(tree, id) {
            Some(desktop) => {
                Desktop::with(tree, desktop, |on, tree| on.close_window(desktop, tree, id));
            }
            None => {
                if let Some(parent) = tree.parent(id) {
                    tree.remove(parent, id);
                }
            }
        }
    }

    // -- the mouse ----------------------------------------------------------

    fn press_chrome(&mut self, id: WidgetId, tree: &mut Tree, local: &MouseClickEvent) -> bool {
        match self.chrome_hit(local.x, local.y) {
            // This window is out of the tree, so it answers for itself.
            Some(Chrome::Close) => match self.question(tree) {
                Some(_) => Window::spawn_close_asking(tree, id),
                None => Window::close(tree, id),
            },
            Some(Chrome::Zoom) => self.toggle_zoom(),
            Some(kind @ (Chrome::Move | Chrome::Resize)) => self.start_drag(id, tree, kind, local),
            None => return false,
        }
        true
    }

    fn start_drag(&mut self, id: WidgetId, tree: &mut Tree, kind: Chrome, local: &MouseClickEvent) {
        let geometry = self.geometry;
        self.drag = Some(match kind {
            // Only a pointer that actually moves unzooms: a press alone is
            // half of what may be a double click, and that is what zooms.
            Chrome::Move if self.zoomed.get() => (Drag::Unzoom, local.x, local.y),
            Chrome::Move => (Drag::Move, local.x, local.y),
            _ => (
                Drag::Resize,
                geometry.width.get() - local.x,
                geometry.height.get() - local.y,
            ),
        });
        tree.capture_mouse(id);
    }

    /// The first move of a drag that began on a zoomed title.
    ///
    /// The window goes back to its own size under the pointer rather than
    /// wherever it used to be, and the drag carries on as an ordinary move.
    fn drag_out_of_zoom(&mut self, grab_x: i32, event: &MouseClickEvent) {
        let geometry = self.geometry;
        let pointer_x = geometry.x.get() + event.x;
        let pointer_y = geometry.y.get() + event.y;
        self.toggle_zoom();
        let grab = grab_x.min((geometry.width.get() - 1).max(0));
        self.move_to(pointer_x - grab, pointer_y);
        self.drag = Some((Drag::Move, grab, 0));
    }

    /// A double click on the title zooms, as in Turbo Vision.
    fn title_double_click(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        event: &MouseClickEvent,
    ) -> bool {
        if !self.zoomable.get() || event.y != 0 || self.chrome_hit(event.x, 0) != Some(Chrome::Move)
        {
            return false;
        }
        self.drag = None;
        if tree.mouse_capture() == Some(id) {
            tree.release_mouse();
        }
        self.toggle_zoom();
        true
    }

    // -- the keyboard move/size mode ----------------------------------------

    /// Whether the keyboard is moving or sizing this window.
    pub fn moving(&self) -> bool {
        self.key_move.is_some()
    }

    /// Take the keyboard: arrows move, Shift+arrows resize, Enter keeps it,
    /// Escape puts it back.  Turbo Vision's `dmDragMove`, off Ctrl+F5.
    pub fn begin_move(&mut self, id: WidgetId, tree: &mut Tree) {
        if self.key_move.is_some() || !tree.is_mounted(id) {
            return;
        }
        if self.zoomed.get() {
            self.toggle_zoom();
        }
        self.key_move = Some((tree.focused(), self.shape().rect()));
        self.geometry.can_focus.set(true);
        tree.focus(id);
    }

    /// Leave keyboard move/size mode, giving the keyboard back.
    pub fn end_move(&mut self, id: WidgetId, tree: &mut Tree, keep: bool) {
        let Some((previous, rect)) = self.key_move.take() else {
            return;
        };
        if !keep {
            self.shape().set_rect(rect);
        }
        let holding = self.is_holding_keyboard;
        if let Some(widget) = previous.filter(|&widget| {
            widget != id
                && tree.contains(widget)
                && tree.is_mounted(widget)
                && tree.holds(id, Some(widget))
        }) {
            tree.focus(widget);
            self.geometry.can_focus.set(holding.get_untracked());
            return;
        }
        self.geometry.can_focus.set(holding.get_untracked());
        Window::take_keyboard_with(tree, id, holding, self.keyboard_taker.as_ref());
    }

    /// The window's own keys, which are the move/size mode's alone.  A
    /// derived window that handles keys of its own and does not call this
    /// has no keyboard move mode, as in Python.
    pub fn move_key(&mut self, id: WidgetId, tree: &mut Tree, event: &KeyEvent) -> bool {
        if self.key_move.is_none() {
            return false;
        }
        if event.matches(&["enter"]) {
            self.end_move(id, tree, true);
        } else if event.matches(&["escape"]) {
            self.end_move(id, tree, false);
        } else {
            let geometry = self.geometry;
            for (name, dx, dy) in MOVES {
                if event.matches(&[name]) {
                    self.move_to(geometry.x.get() + dx, geometry.y.get() + dy);
                    break;
                }
                if event.matches(&[&format!("shift+{name}")]) {
                    self.resize_to(geometry.width.get() + dx, geometry.height.get() + dy);
                    break;
                }
            }
        }
        // Everything else is swallowed: a key that reached a panel in the
        // middle of a move would be a surprise, and Escape is the way out.
        true
    }

    /// Paint the frame, the title and the chrome: what [`Widget::render`]
    /// does, for a derived window to call.
    pub fn paint(&self, frame: &Frame, surface: &mut dyn Surface) {
        if !self.framed || frame.width < 2 || frame.height < 2 {
            return;
        }
        let geometry = self.geometry;
        surface.draw_box(
            0,
            0,
            frame.width,
            frame.height,
            frame.style,
            geometry.box_charset_of(&Window::BORDER),
            Some(' '),
        );
        let title = self.title.get();
        if !title.is_empty() {
            let label: String = format!(" {title} ")
                .chars()
                .take((frame.width - 2).max(0) as usize)
                .collect();
            let length = label.chars().count() as i32;
            surface.draw_text(
                (frame.width - length).div_euclid(2).max(1),
                0,
                &label,
                geometry.part_style("title", &[], &[]),
                None,
            );
        }
        self.paint_chrome(surface);
    }

    /// Paint the chrome of a frameless window over its children.
    pub fn paint_after(&self, surface: &mut dyn Surface) {
        if !self.framed {
            self.paint_chrome(surface);
        }
    }
}

impl Widget for Window {
    /// A window casts Turbo Vision's shadow (`sfShadow`), framed or not.
    /// Zoomed, it falls outside the desktop and is clipped away.
    fn has_shadow(&self) -> bool {
        true
    }

    /// [`Shape::fit`]: clamped into the desktop, or filling it when zoomed.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        self.shape().fit(width, height);
    }

    /// The title across the top edge, and the icons beside it.
    fn parts(&self) -> &'static [&'static str] {
        &["title", "icon"]
    }

    /// On a desktop: take its active-window cell, and re-fit whenever its
    /// size moves.
    ///
    /// A desktop's size is bound by whoever placed it, so a resize reaches
    /// it as a changed value rather than as a `layout()` call -- a markup
    /// parent does not cascade.  Python's desktop runs one effect over all
    /// its windows; a Rust effect cannot reach the tree to find them, so each
    /// window watches its own desktop, which is the same set of re-fits.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        let Some(desktop) = Window::desktop_of(tree, id) else {
            return;
        };
        if let Some(on) = tree.get::<Desktop>(desktop) {
            self.desktop.set(Some(on.active_window));
        }
        let (shape, container) = (self.shape(), tree.geometry(desktop));
        tree.effect(id, move || {
            let (width, height) = (container.width.get(), container.height.get());
            untracked(|| shape.fit(width, height));
        })
        .named("Window.fit");
    }

    fn unmounting(&mut self, _id: WidgetId, _tree: &mut Tree) {
        self.desktop.set(None);
    }

    /// Bring the window forward, then try the chrome; the children next.
    fn intercept_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if event.action != MouseAction::Press || event.is_wheel() {
            return handled(false);
        }
        let was_active = self.active.get();
        if !was_active && let Some(desktop) = Window::desktop_of(tree, id) {
            Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, id));
        }
        let left = event.button == MouseButton::Left;
        if was_active && left && self.press_chrome(id, tree, event) {
            return handled(true);
        }
        if !was_active && left && event.y == 0 && self.chrome_hit(event.x, 0) == Some(Chrome::Move)
        {
            // Taking hold of a background window's title moves it, as well
            // as raising it -- but its icons were not showing.
            self.start_drag(id, tree, Chrome::Move, event);
            return handled(true);
        }
        handled(false)
    }

    fn intercept_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        handled(event.button == MouseButton::Left && self.title_double_click(id, tree, event))
    }

    /// A drag in progress -- delivered here by the capture, not by position
    /// -- else whatever the window's children left.
    ///
    /// **Always claimed**: a window is opaque, as a Turbo Vision one was, so
    /// an action nothing inside it wants -- a right click, say -- stops here
    /// rather than falling through to the window underneath, which would
    /// raise that one on any press and so swap the two on every click.
    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        let Some((kind, dx, dy)) = self.drag else {
            return handled(true);
        };
        match event.action {
            MouseAction::Release => self.drag = None,
            MouseAction::Move => {
                let geometry = self.geometry;
                match kind {
                    Drag::Unzoom => self.drag_out_of_zoom(dx, event),
                    Drag::Move => self.move_to(
                        geometry.x.get() + event.x - dx,
                        geometry.y.get() + event.y - dy,
                    ),
                    Drag::Resize => self.resize_to(event.x + dx, event.y + dy),
                }
            }
            MouseAction::Press => {}
        }
        handled(true)
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        // Claimed whatever the title says, as a press is (`on_mouse_click`).
        self.title_double_click(id, tree, event);
        handled(true)
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(self.move_key(id, tree, event))
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.paint(frame, surface);
    }

    fn render_after(&self, _frame: &Frame, surface: &mut dyn Surface) {
        self.paint_after(surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        WindowMarkup::TYPE_NAMES.to_vec()
    }
}
