//! The widget base.
//!
//! A widget owns a rectangle of the screen and knows how to paint it.  It
//! never touches the terminal: [`Widget::render`] receives the
//! [`ScreenBuffer`] the frame is being composed in.
//!
//! Widgets live in a [`Tree`], an arena addressed by [`WidgetId`].  The tree
//! keeps what every widget has -- parent, children, geometry, style,
//! visibility -- in a [`Frame`]; a widget's own state and behaviour are the
//! boxed [`Widget`] trait object beside it.
//!
//! Observable attributes -- where assigning one recomputes every attribute
//! that references it -- will be layered on later; until then, any mutable
//! access through the tree marks it dirty.

use std::any::Any;

use slotmap::{SlotMap, new_key_type};

use crate::events::{KeyEvent, MouseEvent};
use crate::screen::ScreenBuffer;
use crate::style::{DEFAULT_STYLE, Style};

new_key_type! {
    /// A handle to a widget in a [`Tree`].
    pub struct WidgetId;
}

/// What every widget has: its rectangle, its style and whether it is shown.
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

    /// True if screen position `x`, `y` falls inside this frame.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    /// Place this frame at `x`, `y` with the given size.
    pub fn place(&mut self, x: i32, y: i32, width: i32, height: i32) {
        self.x = x;
        self.y = y;
        self.width = width;
        self.height = height;
    }
}

/// A rectangular, nestable piece of user interface.
///
/// Every method has a default, so a plain container is `struct Box; impl
/// Widget for Box {}`.
pub trait Widget: Any {
    /// Paint this widget -- but not its children -- into `buffer`.
    fn render(&self, _frame: &Frame, _buffer: &mut ScreenBuffer) {}

    /// Fit this widget into `width` x `height`.
    ///
    /// Called on the root widget whenever the terminal is resized.  The
    /// default fills the area and hands the same size to every child;
    /// containers override this to place their children.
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
    frame: Frame,
    /// `None` only while one of its methods runs with the tree borrowed.
    behaviour: Option<Box<dyn Widget>>,
}

/// The arena all widgets live in.
#[derive(Default)]
pub struct Tree {
    nodes: SlotMap<WidgetId, Node>,
    root: Option<WidgetId>,
    dirty: bool,
}

impl Tree {
    pub fn new() -> Tree {
        Tree::default()
    }

    // -- tree ---------------------------------------------------------------

    /// Put `widget` into the arena, unattached, and return its id.
    pub fn insert(&mut self, widget: impl Widget, frame: Frame) -> WidgetId {
        self.nodes.insert(Node {
            parent: None,
            children: Vec::new(),
            frame,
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
        self.invalidate();
    }

    /// Detach `child` from `parent`; it stays in the arena.
    pub fn remove(&mut self, parent: WidgetId, child: WidgetId) {
        let children = &mut self.nodes[parent].children;
        if let Some(index) = children.iter().position(|&id| id == child) {
            children.remove(index);
            self.nodes[child].parent = None;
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

    pub fn frame(&self, id: WidgetId) -> &Frame {
        &self.nodes[id].frame
    }

    /// The frame of `id`, for changing; marks the tree dirty.
    pub fn frame_mut(&mut self, id: WidgetId) -> &mut Frame {
        self.dirty = true;
        &mut self.nodes[id].frame
    }

    /// The widget `id` as a `T`, if it is one.
    pub fn get<T: Widget>(&self, id: WidgetId) -> Option<(&T, &Frame)> {
        let node = self.nodes.get(id)?;
        let widget: &dyn Any = node.behaviour.as_deref()?;
        Some((widget.downcast_ref::<T>()?, &node.frame))
    }

    /// The widget `id` as a `T` with its frame, for changing; marks the tree
    /// dirty.
    pub fn get_mut<T: Widget>(&mut self, id: WidgetId) -> Option<(&mut T, &mut Frame)> {
        self.dirty = true;
        let node = self.nodes.get_mut(id)?;
        let widget: &mut dyn Any = node.behaviour.as_deref_mut()?;
        Some((widget.downcast_mut::<T>()?, &mut node.frame))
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

    /// True if something changed since the last frame.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Ask for a repaint on the next turn of the event loop.
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Called by the application once a frame is flushed.
    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    /// Paint `id` and then, on top of it, its children.
    pub fn render_tree(&self, id: WidgetId, buffer: &mut ScreenBuffer) {
        let node = &self.nodes[id];
        if !node.frame.visible {
            return;
        }
        if let Some(widget) = &node.behaviour {
            widget.render(&node.frame, buffer);
        }
        for &child in &node.children {
            self.render_tree(child, buffer);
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

    /// The default layout: fill the area and hand the same size to every
    /// child.
    pub fn default_layout(&mut self, id: WidgetId, width: i32, height: i32) {
        let frame = self.frame_mut(id);
        frame.width = width;
        frame.height = height;
        for child in self.nodes[id].children.clone() {
            self.layout(child, width, height);
        }
    }

    // -- events -------------------------------------------------------------

    /// Offer a key to the children (topmost first), then to `id` itself.
    pub fn dispatch_key(&mut self, id: WidgetId, event: &KeyEvent) -> bool {
        for child in self.nodes[id].children.clone().into_iter().rev() {
            if self.nodes[child].frame.visible && self.dispatch_key(child, event) {
                return true;
            }
        }
        self.with_widget(id, |widget, tree| widget.on_key(id, tree, event))
            .unwrap_or(false)
    }

    /// Offer a mouse action to the child under the pointer, then to `id`.
    pub fn dispatch_mouse(&mut self, id: WidgetId, event: &MouseEvent) -> bool {
        for child in self.nodes[id].children.clone().into_iter().rev() {
            let frame = &self.nodes[child].frame;
            if frame.visible
                && frame.contains(event.x, event.y)
                && self.dispatch_mouse(child, event)
            {
                return true;
            }
        }
        self.with_widget(id, |widget, tree| widget.on_mouse(id, tree, event))
            .unwrap_or(false)
    }
}
