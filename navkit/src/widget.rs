//! The widget base.
//!
//! A widget owns a rectangle of the screen and knows how to paint it.  It
//! never touches the terminal, and it never learns where on the screen it is:
//! [`Widget::render`] receives a [`Surface`] covering the widget's own area,
//! so it paints from `0, 0` in its own `width` x `height` and anything it
//! aims outside itself is clipped away.  Positions -- `x`, `y` and the
//! coordinates a [`MouseEvent`] carries -- are relative to the parent, not to
//! the terminal.  Only the root sits in screen coordinates, at the origin.
//!
//! Widgets live in a [`Tree`], an arena addressed by [`WidgetId`].  The tree
//! keeps what every widget has -- parent, children, and the [`Geometry`]
//! holding its rectangle, style and visibility; a widget's own state and
//! behaviour are the boxed [`Widget`] trait object beside it.
//!
//! Geometry, visibility, style and the link to the parent are observable:
//! assign one and everything derived from it goes out of date, and the screen
//! is marked for a repaint without anybody calling [`Tree::invalidate`] by
//! hand.  A size may also be *bound* to an expression --
//! `geometry.width.bind(move || geometry.container().width.get() / 2)` --
//! which is what markup compiles to and what makes a container able to place
//! its children without a [`Widget::layout`] method at all.

use std::any::Any;

use slotmap::{SlotMap, new_key_type};

use crate::events::{KeyEvent, MouseEvent};
use crate::reactive::{Reactive, revision};
use crate::screen::Surface;
use crate::style::{DEFAULT_STYLE, Style};

new_key_type! {
    /// A handle to a widget in a [`Tree`].
    pub struct WidgetId;
}

/// What every widget has -- its rectangle, its style and whether it is shown
/// -- as plain values: what a widget is created with and what it is painted
/// with.  [`Geometry`] holds the live, observable version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub style: Style,
    pub visible: bool,
}

impl Default for Frame {
    fn default() -> Frame {
        Frame {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            style: DEFAULT_STYLE,
            visible: true,
        }
    }
}

impl Frame {
    /// A visible frame with only the style set.
    pub fn styled(style: Style) -> Frame {
        Frame {
            style,
            ..Frame::default()
        }
    }

    /// True if `x`, `y` -- in the parent's coordinates -- is inside this.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

/// A widget's observable geometry: one reactive value per attribute.
///
/// `Copy`, because it is only handles: a binding captures the geometry it
/// reads from, and `parent` holds the parent's geometry, so an expression
/// written in terms of the parent needs no access to the tree and is
/// re-evaluated when the widget moves to a different one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub x: Reactive<i32>,
    pub y: Reactive<i32>,
    pub width: Reactive<i32>,
    pub height: Reactive<i32>,
    pub style: Reactive<Style>,
    pub visible: Reactive<bool>,
    pub parent: Reactive<Option<Geometry>>,
}

impl Geometry {
    /// Observable values starting from `frame`, without a parent.
    pub fn new(frame: Frame) -> Geometry {
        Geometry {
            x: Reactive::new(frame.x).named("Widget.x"),
            y: Reactive::new(frame.y).named("Widget.y"),
            width: Reactive::new(frame.width).named("Widget.width"),
            height: Reactive::new(frame.height).named("Widget.height"),
            style: Reactive::new(frame.style).named("Widget.style"),
            visible: Reactive::new(frame.visible).named("Widget.visible"),
            parent: Reactive::new(None).named("Widget.parent"),
        }
    }

    /// The current values, read like any others.
    pub fn frame(&self) -> Frame {
        Frame {
            x: self.x.get(),
            y: self.y.get(),
            width: self.width.get(),
            height: self.height.get(),
            style: self.style.get(),
            visible: self.visible.get(),
        }
    }

    /// The geometry of the widget this one sits in.  Panics on an orphan,
    /// as reading `parent.width` of nothing did in Python.
    pub fn container(&self) -> Geometry {
        self.parent.get().expect("the widget has no parent")
    }

    /// Place the widget at `x`, `y` with the given size.
    pub fn place(&self, x: i32, y: i32, width: i32, height: i32) {
        self.x.set(x);
        self.y.set(y);
        self.width.set(width);
        self.height.set(height);
    }

    /// Take every value out of the reactive graph.
    pub fn dispose(&self) {
        for value in [self.x, self.y, self.width, self.height] {
            value.dispose();
        }
        self.style.dispose();
        self.visible.dispose();
        self.parent.dispose();
    }
}

/// A rectangular, nestable piece of user interface.
///
/// Every method has a default, so a plain container is `struct Box; impl
/// Widget for Box {}`.
pub trait Widget: Any {
    /// Paint this widget -- but not its children -- into `surface`.
    ///
    /// `surface` covers exactly this widget, so paint from `0, 0`; there is
    /// no need to add `frame.x` and `frame.y`, and no way to reach a sibling.
    /// `frame` gives the widget's size and style.
    fn render(&self, _frame: &Frame, _surface: &mut dyn Surface) {}

    /// Fit this widget into `width` x `height`.
    ///
    /// Called on the root widget whenever the terminal is resized.  The
    /// default fills the area and hands its own size to every child;
    /// containers either override this or bind their children's geometry.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        tree.default_layout(id, width, height);
    }

    /// Handle a key press.  Return true to stop it propagating.
    fn on_key(&mut self, _id: WidgetId, _tree: &mut Tree, _event: &KeyEvent) -> bool {
        false
    }

    /// Handle a mouse action.  Return true to stop it propagating.
    fn on_mouse(&mut self, _id: WidgetId, _tree: &mut Tree, _event: &MouseEvent) -> bool {
        false
    }
}

/// A widget with no behaviour of its own: a container.
pub struct Container;

impl Widget for Container {}

struct Node {
    parent: Option<WidgetId>,
    children: Vec<WidgetId>,
    geometry: Geometry,
    /// `None` only while one of its methods runs with the tree borrowed.
    behaviour: Option<Box<dyn Widget>>,
}

/// The arena all widgets live in.
#[derive(Default)]
pub struct Tree {
    nodes: SlotMap<WidgetId, Node>,
    root: Option<WidgetId>,
    dirty: bool,
    /// The reactive revision the last frame was painted at.
    clean_revision: u64,
}

impl Tree {
    pub fn new() -> Tree {
        Tree::default()
    }

    // -- tree ---------------------------------------------------------------

    /// Put `widget` into the arena, unattached, and return its id.
    pub fn insert(&mut self, widget: impl Widget, frame: Frame) -> WidgetId {
        self.insert_with(frame, |_| widget)
    }

    /// Put a widget into the arena whose own values derive from its
    /// geometry: `make` receives the geometry before the widget exists.
    pub fn insert_with<W: Widget>(
        &mut self,
        frame: Frame,
        make: impl FnOnce(Geometry) -> W,
    ) -> WidgetId {
        let geometry = Geometry::new(frame);
        let widget = make(geometry);
        self.nodes.insert(Node {
            parent: None,
            children: Vec::new(),
            geometry,
            behaviour: Some(Box::new(widget)),
        })
    }

    /// Insert `widget` as the last child of `parent` and return its id.
    pub fn insert_child(
        &mut self,
        parent: WidgetId,
        widget: impl Widget,
        frame: Frame,
    ) -> WidgetId {
        let id = self.insert(widget, frame);
        self.add(parent, id);
        id
    }

    /// Make `child` the last child of `parent`, detaching it from any other.
    pub fn add(&mut self, parent: WidgetId, child: WidgetId) {
        if let Some(previous) = self.nodes[child].parent {
            self.remove(previous, child);
        }
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
        let parent_geometry = self.nodes[parent].geometry;
        self.nodes[child].geometry.parent.set(Some(parent_geometry));
        self.invalidate();
    }

    /// Detach `child` from `parent`; it stays in the arena.
    pub fn remove(&mut self, parent: WidgetId, child: WidgetId) {
        let children = &mut self.nodes[parent].children;
        if let Some(index) = children.iter().position(|&id| id == child) {
            children.remove(index);
            self.nodes[child].parent = None;
            self.nodes[child].geometry.parent.set(None);
            self.invalidate();
        }
    }

    pub fn parent(&self, id: WidgetId) -> Option<WidgetId> {
        self.nodes[id].parent
    }

    pub fn children(&self, id: WidgetId) -> &[WidgetId] {
        &self.nodes[id].children
    }

    /// The widget filling the screen.
    pub fn root(&self) -> Option<WidgetId> {
        self.root
    }

    pub fn set_root(&mut self, root: Option<WidgetId>) {
        self.root = root;
        self.invalidate();
    }

    // -- access -------------------------------------------------------------

    /// The current geometry of `id`, as plain values.
    pub fn frame(&self, id: WidgetId) -> Frame {
        self.nodes[id].geometry.frame()
    }

    /// The observable geometry of `id`: assign to move or resize it.
    pub fn geometry(&self, id: WidgetId) -> Geometry {
        self.nodes[id].geometry
    }

    /// The widget `id` as a `T`, if it is one.
    pub fn get<T: Widget>(&self, id: WidgetId) -> Option<&T> {
        let widget: &dyn Any = self.nodes.get(id)?.behaviour.as_deref()?;
        widget.downcast_ref::<T>()
    }

    /// The widget `id` as a `T`, for changing.  A change to a plain field is
    /// not observed: call [`Tree::invalidate`] if the screen has to follow.
    pub fn get_mut<T: Widget>(&mut self, id: WidgetId) -> Option<&mut T> {
        let widget: &mut dyn Any = self.nodes.get_mut(id)?.behaviour.as_deref_mut()?;
        widget.downcast_mut::<T>()
    }

    /// Run `call` with the widget `id` lifted out of the arena, so it may use
    /// the tree too.
    fn with_widget<R>(
        &mut self,
        id: WidgetId,
        call: impl FnOnce(&mut dyn Widget, &mut Tree) -> R,
    ) -> Option<R> {
        let mut behaviour = self.nodes.get_mut(id)?.behaviour.take()?;
        let result = call(behaviour.as_mut(), self);
        if let Some(node) = self.nodes.get_mut(id) {
            node.behaviour = Some(behaviour);
        }
        Some(result)
    }

    // -- painting -----------------------------------------------------------

    /// True if something changed since the last frame: a repaint was asked
    /// for, or a reactive value changed.
    ///
    /// Any change counts, which is enough: the application tracks dirtiness
    /// with a single flag, and per-widget damage tracking would have to look
    /// at the derived values as well.
    pub fn is_dirty(&self) -> bool {
        self.dirty || revision() != self.clean_revision
    }

    /// Ask for a repaint on the next turn of the event loop.
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Called by the application once a frame is flushed.
    pub fn mark_clean(&mut self) {
        self.dirty = false;
        self.clean_revision = revision();
    }

    /// Paint `id` and then, on top of it, its children.
    ///
    /// `surface` covers the parent, so the first thing to do is narrow it to
    /// this widget.  Children are then painted through that, which is what
    /// keeps every widget's coordinates relative to the one above it.
    pub fn render_tree(&self, id: WidgetId, surface: &mut dyn Surface) {
        let node = &self.nodes[id];
        let frame = node.geometry.frame();
        if !frame.visible {
            return;
        }
        let mut own = surface.view(frame.x, frame.y, frame.width, frame.height);
        if let Some(widget) = &node.behaviour {
            widget.render(&frame, &mut own);
        }
        for &child in &node.children {
            self.render_tree(child, &mut own);
        }
    }

    // -- geometry -----------------------------------------------------------

    /// Fit `id` into `width` x `height` through its [`Widget::layout`].
    pub fn layout(&mut self, id: WidgetId, width: i32, height: i32) {
        if self
            .with_widget(id, |widget, tree| widget.layout(id, tree, width, height))
            .is_none()
        {
            self.default_layout(id, width, height);
        }
    }

    /// The default layout: fill the area and hand the resulting size to
    /// every child.
    ///
    /// A size that carries a binding is left alone.  The binding is the
    /// widget's own declaration of how big it wants to be, and assigning over
    /// it is an error rather than a silent override -- so the cascade has to
    /// step around it, or the first resize would take the whole tree down.
    pub fn default_layout(&mut self, id: WidgetId, width: i32, height: i32) {
        let geometry = self.nodes[id].geometry;
        if !geometry.width.is_bound() {
            geometry.width.set(width);
        }
        if !geometry.height.is_bound() {
            geometry.height.set(height);
        }
        let (width, height) = (geometry.width.get(), geometry.height.get());
        for child in self.nodes[id].children.clone() {
            self.layout(child, width, height);
        }
    }

    // -- events -------------------------------------------------------------

    /// Offer a key to the children (topmost first), then to `id` itself.
    pub fn dispatch_key(&mut self, id: WidgetId, event: &KeyEvent) -> bool {
        for child in self.nodes[id].children.clone().into_iter().rev() {
            if self.nodes[child].geometry.visible.get() && self.dispatch_key(child, event) {
                return true;
            }
        }
        self.with_widget(id, |widget, tree| widget.on_key(id, tree, event))
            .unwrap_or(false)
    }

    /// Offer a mouse action to the child under the pointer, then to `id`.
    ///
    /// `event` arrives in the parent's coordinates -- the same ones `id`'s
    /// `x` and `y` are in -- and is shifted into `id`'s own before going any
    /// further, so [`Widget::on_mouse`] always sees a position relative to
    /// the widget handling it.
    pub fn dispatch_mouse(&mut self, id: WidgetId, event: &MouseEvent) -> bool {
        let geometry = self.nodes[id].geometry;
        let local = event.translated(-geometry.x.get(), -geometry.y.get());
        for child in self.nodes[id].children.clone().into_iter().rev() {
            let frame = self.nodes[child].geometry.frame();
            if frame.visible
                && frame.contains(local.x, local.y)
                && self.dispatch_mouse(child, &local)
            {
                return true;
            }
        }
        self.with_widget(id, |widget, tree| widget.on_mouse(id, tree, &local))
            .unwrap_or(false)
    }
}
