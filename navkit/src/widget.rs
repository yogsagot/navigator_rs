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
//!
//! A widget's style is not assigned but derived, by the cascade in
//! [`crate::stylesheet`]: the parent's resolved style (so appearance
//! inherits), then the rules of the governing stylesheet matching the widget
//! -- the nearest one a widget up the tree carries, else the tree's -- then the
//! widget's own inline declarations.  Its name, classes, registered states
//! and inline declarations are observable as well, so changing any of them --
//! or replacing the sheet -- restyles exactly the widgets it concerns.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use slotmap::{SlotMap, new_key_type};

use crate::events::{CustomEvent, KeyEvent, MouseEvent};
use crate::glyphs::{BOX_CHARSET_NAMES, BoxCharset, DEFAULT_BOX, GLYPHS_UNICODE, charset};
use crate::reactive::{Computed, Reactive, revision};
use crate::screen::Surface;
use crate::style::{DEFAULT_STYLE, Style};
use crate::stylesheet::{
    Declarations, PartRequest, STYLE_FIELDS, Stylable, StyleProperty, Stylesheet, Value,
};

/// Which box-drawing characters a widget frames itself with.  A widget
/// property rather than a `Style` field because a character set produces no
/// SGR sequence and is an input to a drawing operation rather than an
/// appearance a cell can carry.  Declared by the kit rather than by the
/// application because [`Geometry::box_charset`] reads it and
/// [`crate::glyphs`] owns its vocabulary; it is registered from the start.
pub const BORDER: StyleProperty = StyleProperty::keyword("border", DEFAULT_BOX, &BOX_CHARSET_NAMES);

new_key_type! {
    /// A handle to a widget in a [`Tree`].
    pub struct WidgetId;
}

/// What every widget has -- its rectangle, its style and whether it is shown
/// -- as plain values: what a widget is created with and what it is painted
/// with.  [`Geometry`] holds the live, observable version.
///
/// Painted with, `style` is the resolved style.  Created with, it is the
/// widget's inline style -- unless it is [`DEFAULT_STYLE`], which means
/// nothing was authored and everything inherits.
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

/// A widget's observable attributes: one reactive value per attribute, and
/// the style derived from them.
///
/// `Copy`, because it is only handles: a binding captures the geometry it
/// reads from, and `parent` holds the parent's geometry, so an expression
/// written in terms of the parent needs no access to the tree and is
/// re-evaluated when the widget moves to a different one.
///
/// `style` is a [`Computed`], not a value to assign: author through
/// `inline_style` or [`Geometry::merge_style`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub x: Reactive<i32>,
    pub y: Reactive<i32>,
    pub width: Reactive<i32>,
    pub height: Reactive<i32>,
    pub visible: Reactive<bool>,
    pub parent: Reactive<Option<Geometry>>,
    /// What `#name` matches.  Deliberately not a navml `id`, which is a
    /// compile-time label with no run-time existence.
    pub name: Reactive<String>,
    /// What `.tag` matches.  Replaced, never changed in place -- use
    /// [`Geometry::add_class`] and [`Geometry::remove_class`].
    pub classes: Reactive<BTreeSet<String>>,
    /// Declarations authored for this widget alone.  Partial: it overlays the
    /// cascade property by property rather than replacing it, so it does not
    /// stop the properties it leaves alone from being inherited.
    pub inline_style: Reactive<Declarations>,
    /// A sheet governing this widget and everything under it, overriding
    /// the tree's.  Normally `None`; set it with
    /// [`Geometry::set_stylesheet`] on the root of a screen that brings its
    /// own look.
    pub own_stylesheet: Reactive<Option<Rc<Stylesheet>>>,
    /// The sheet this widget resolves against: the nearest one carried by it
    /// or a widget above it, and otherwise the tree's.  That is what lets a
    /// self-contained screen -- or a test holding one widget -- be styled
    /// without a tree around it.  Derived, so replacing any of those sheets
    /// restyles everything below it without anything walking the tree.
    pub stylesheet: Computed<Rc<Stylesheet>>,
    /// The tree's sheet, shared by every widget in it.
    tree_stylesheet: Reactive<Rc<Stylesheet>>,
    /// The tree's glyph tier -- what its terminal's font can draw -- shared
    /// the same way.  See [`Geometry::glyphs`].
    tree_glyphs: Reactive<u8>,
    /// Everything the cascade says about this widget: matching rules in
    /// `(specificity, order)`, then the inline declarations on top.
    ///
    /// Named for the half of the cascade it carries rather than just
    /// `declarations`, which would read as the reactive state a widget
    /// declares -- a different thing at a different level.
    pub style_declarations: Computed<Declarations>,
    /// How this widget's own cells look, cascade and inheritance resolved.
    pub style: Computed<Style>,
    /// What a type selector matches, most specific first; see
    /// [`Widget::type_names`].
    type_names: Reactive<Vec<&'static str>>,
    /// What `:state` matches; see [`Geometry::add_state`].
    states: Reactive<Vec<(String, Reactive<bool>)>>,
    part_styles: Computed<Rc<PartResolver>>,
}

/// The handles the cascade matches selectors against.  Split out of
/// [`Geometry`] because the computeds inside a geometry need them before the
/// geometry itself exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleTarget {
    type_names: Reactive<Vec<&'static str>>,
    name: Reactive<String>,
    classes: Reactive<BTreeSet<String>>,
    states: Reactive<Vec<(String, Reactive<bool>)>>,
    parent: Reactive<Option<Geometry>>,
}

impl Stylable for StyleTarget {
    /// By type name, as CSS, Qt and Textual all do.  Every widget is a
    /// `Widget`, the one base all of them share.
    fn is_a(&self, type_name: &str) -> bool {
        type_name == "Widget" || self.type_names.with(|names| names.contains(&type_name))
    }

    fn has_name(&self, name: &str) -> bool {
        self.name.with(|own| own == name)
    }

    fn has_class(&self, class: &str) -> bool {
        self.classes.with(|classes| classes.contains(class))
    }

    /// Only a registered state matches, and a registered state is reactive:
    /// so a state that matches also restyles when it flips.
    fn state(&self, state: &str) -> bool {
        let found = self.states.with(|states| {
            states
                .iter()
                .find(|(name, _)| name == state)
                .map(|(_, on)| *on)
        });
        found.is_some_and(|on| on.get())
    }

    fn parent(&self) -> Option<StyleTarget> {
        self.parent.get().map(|parent| parent.target())
    }
}

impl Stylable for Geometry {
    fn is_a(&self, type_name: &str) -> bool {
        self.target().is_a(type_name)
    }

    fn has_name(&self, name: &str) -> bool {
        self.target().has_name(name)
    }

    fn has_class(&self, class: &str) -> bool {
        self.target().has_class(class)
    }

    fn state(&self, state: &str) -> bool {
        self.target().state(state)
    }

    fn parent(&self) -> Option<Geometry> {
        self.parent.get()
    }
}

/// Resolves the parts a widget paints itself, memoising for as long as it
/// lives -- which is until the sheet or the widget's own style changes.
struct PartResolver {
    sheet: Rc<Stylesheet>,
    base: Style,
    target: StyleTarget,
    cache: RefCell<HashMap<(PartRequest, BTreeSet<String>), Style>>,
}

impl Geometry {
    /// Observable values starting from `frame`, without a parent and with a
    /// stylesheet of its own that says nothing.
    pub fn new(frame: Frame) -> Geometry {
        Geometry::with_stylesheet(
            frame,
            stylesheet_value(Stylesheet::default()),
            Reactive::new(GLYPHS_UNICODE).named("Widget.glyphs"),
        )
    }

    /// Observable values starting from `frame`, resolving against
    /// `tree_stylesheet` unless a sheet nearer to the widget says otherwise
    /// -- which is how a [`Tree`] hands every widget its sheet -- and drawing
    /// with what `tree_glyphs` admits to.
    pub fn with_stylesheet(
        frame: Frame,
        tree_stylesheet: Reactive<Rc<Stylesheet>>,
        tree_glyphs: Reactive<u8>,
    ) -> Geometry {
        let parent = Reactive::new(None::<Geometry>).named("Widget.parent");
        let own_stylesheet =
            Reactive::with_equal(None::<Rc<Stylesheet>>, |old, new| match (old, new) {
                (Some(old), Some(new)) => Rc::ptr_eq(old, new),
                (old, new) => old.is_none() && new.is_none(),
            })
            .named("Widget.own_stylesheet");
        // The nearest sheet wins: this widget's own, else whatever governs
        // its parent -- which ends at the tree's.
        let stylesheet = Computed::with_equal(
            move || {
                own_stylesheet.get().unwrap_or_else(|| {
                    parent
                        .get()
                        .map_or_else(|| tree_stylesheet.get(), |parent| parent.stylesheet.get())
                })
            },
            Rc::ptr_eq,
        )
        .named("Widget.stylesheet");
        let inline = if frame.style == DEFAULT_STYLE {
            Declarations::new()
        } else {
            Declarations::from(frame.style)
        };
        let inline_style = Reactive::new(inline).named("Widget.inline_style");
        let target = StyleTarget {
            type_names: Reactive::new(Vec::new()).named("Widget.type_names"),
            name: Reactive::new(String::new()).named("Widget.name"),
            classes: Reactive::new(BTreeSet::new()).named("Widget.classes"),
            states: Reactive::new(Vec::new()).named("Widget.states"),
            parent,
        };
        let style_declarations = Computed::new(move || {
            let mut resolved = stylesheet
                .get()
                .declarations_for(&target, &PartRequest::widget());
            resolved.merge(&inline_style.get());
            resolved
        })
        .named("Widget.style_declarations");
        // Inherits by starting from the parent's style rather than from
        // nothing, so a widget the sheet says nothing about looks like its
        // container.  Only what something actually declared stops descending.
        let style = Computed::new(move || {
            let base = parent
                .get()
                .map_or(DEFAULT_STYLE, |parent| parent.style.get());
            style_declarations.get().appearance(base)
        })
        .named("Widget.style");
        let part_styles = Computed::with_equal(
            move || {
                Rc::new(PartResolver {
                    sheet: stylesheet.get(),
                    base: style.get(),
                    target,
                    cache: RefCell::new(HashMap::new()),
                })
            },
            Rc::ptr_eq,
        )
        .named("Widget.part_styles");
        Geometry {
            x: Reactive::new(frame.x).named("Widget.x"),
            y: Reactive::new(frame.y).named("Widget.y"),
            width: Reactive::new(frame.width).named("Widget.width"),
            height: Reactive::new(frame.height).named("Widget.height"),
            visible: Reactive::new(frame.visible).named("Widget.visible"),
            parent,
            name: target.name,
            classes: target.classes,
            inline_style,
            own_stylesheet,
            stylesheet,
            tree_stylesheet,
            tree_glyphs,
            style_declarations,
            style,
            type_names: target.type_names,
            states: target.states,
            part_styles,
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

    /// The handles a selector is matched against.
    pub fn target(&self) -> StyleTarget {
        StyleTarget {
            type_names: self.type_names,
            name: self.name,
            classes: self.classes,
            states: self.states,
            parent: self.parent,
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

    // -- style ---------------------------------------------------------------

    /// Say what a type selector should match this widget by.
    pub fn set_type_names(&self, names: Vec<&'static str>) {
        self.type_names.set(names);
    }

    /// The names a type selector matches this widget by, most specific first
    /// -- what its [`Widget::type_names`] said when it was inserted.
    pub fn type_names(&self) -> Vec<&'static str> {
        self.type_names.get()
    }

    /// Let `:name` match while `on` is true.
    ///
    /// Python matched any attribute by name; a Rust widget says which of its
    /// values are states.  Only reactive ones can be, which removes Python's
    /// sharp edge of a plain attribute that matched but never restyled.
    pub fn add_state(&self, name: &str, on: Reactive<bool>) {
        self.states.update(|states| {
            let mut states: Vec<_> = states
                .iter()
                .filter(|(existing, _)| existing != name)
                .cloned()
                .collect();
            states.push((name.to_string(), on));
            states
        });
    }

    /// How a `part` this widget paints itself should look.
    ///
    /// The widget supplies the part's classes and state because it is the
    /// only thing that knows them -- `part_style("row", &[], &[("selected",
    /// index == cursor)])`.  Only states that are on count, so a flag can be
    /// passed straight through.
    ///
    /// The widget's own live states go into the cache key rather than being
    /// relied on as a dependency: a state naming only a part --
    /// `Panel:active::row` with no widget-level `Panel:active` rule -- never
    /// alters the widget's own style, so nothing would mark the resolver
    /// stale when it flips.
    pub fn part_style(&self, part: &str, classes: &[&str], states: &[(&str, bool)]) -> Style {
        let resolver = self.part_styles.get();
        let target = resolver.target;
        let own: BTreeSet<String> = resolver
            .sheet
            .state_names()
            .into_iter()
            .filter(|state| target.state(state))
            .collect();
        let request = PartRequest {
            part: Some(part.to_string()),
            classes: classes.iter().map(|class| class.to_string()).collect(),
            states: states
                .iter()
                .filter(|(_, on)| *on)
                .map(|(state, _)| state.to_string())
                .collect(),
        };
        let key = (request, own);
        if let Some(style) = resolver.cache.borrow().get(&key) {
            return *style;
        }
        let style = resolver
            .sheet
            .declarations_for(&target, &key.0)
            .appearance(resolver.base);
        resolver.cache.borrow_mut().insert(key, style);
        style
    }

    /// A declaration that is not a `Style` field -- `border`, say.
    ///
    /// Unlike appearance these do **not** inherit: a border that descended
    /// would hand a frame to every child of a framed widget.
    pub fn style_property(&self, name: &str) -> Option<Value> {
        if STYLE_FIELDS.contains(&name) {
            return None;
        }
        self.style_declarations
            .with(|declarations| declarations.get(name).cloned())
    }

    /// Which characters this widget may draw with -- a `GLYPHS_*` tier.
    ///
    /// A stylesheet says which character set is *wanted* and this says which
    /// can be *shown*; a widget that draws anything above ASCII owes both a
    /// look, the way [`crate::Terminal`] takes the caller's wish for a mouse
    /// and the terminal's ability to report one and lets either veto.
    ///
    /// The tree's, which the application sets from its terminal.  A detached
    /// widget assumes Unicode, which is what the kit assumes whenever it has
    /// no terminal to ask.
    pub fn glyphs(&self) -> u8 {
        self.tree_glyphs.get()
    }

    /// A declared widget property: what the cascade says, or the
    /// declaration's default when it says nothing.  Like
    /// [`Geometry::style_property`] it does not inherit, so an unstyled child
    /// of a framed widget answers the default rather than its parent's frame.
    pub fn property(&self, property: &StyleProperty) -> Value {
        self.style_property(property.name)
            .unwrap_or_else(|| property.default.value())
    }

    /// The six characters this widget's `border` asks for and can have.
    ///
    /// A widget wanting a different default frame reads its own declaration
    /// with [`Geometry::box_charset_of`] -- `BORDER.with_default("double")`;
    /// the vocabulary a sheet may use is the same either way.
    pub fn box_charset(&self) -> BoxCharset {
        self.box_charset_of(&BORDER)
    }

    /// [`Geometry::box_charset`] for a widget that declared `border` again.
    pub fn box_charset_of(&self, border: &StyleProperty) -> BoxCharset {
        match self.property(border) {
            Value::Keyword(name) => charset(&name, self.glyphs()),
            _ => charset(DEFAULT_BOX, self.glyphs()),
        }
    }

    /// Tag this widget, so `.name` selectors match it.
    pub fn add_class(&self, names: &[&str]) {
        self.classes.update(|classes| {
            let mut classes = classes.clone();
            classes.extend(names.iter().map(|name| name.to_string()));
            classes
        });
    }

    pub fn remove_class(&self, names: &[&str]) {
        self.classes.update(|classes| {
            let mut classes = classes.clone();
            for name in names {
                classes.remove(*name);
            }
            classes
        });
    }

    /// Overlay `declarations` onto whatever is already authored here.
    ///
    /// Merging rather than replacing is what makes this behave like the
    /// DOM's `el.style`: setting a background leaves an already-authored
    /// foreground alone.
    pub fn merge_style(&self, declarations: &Declarations) {
        self.inline_style.update(|inline| {
            let mut merged = inline.clone();
            merged.merge(declarations);
            merged
        });
    }

    /// Govern this widget and everything under it with `sheet`, whatever
    /// the tree's says.
    pub fn set_stylesheet(&self, sheet: Stylesheet) {
        self.own_stylesheet.set(Some(Rc::new(sheet)));
    }

    /// Take every value out of the reactive graph.  The tree's stylesheet is
    /// shared and stays.
    pub fn dispose(&self) {
        self.part_styles.dispose();
        self.style.dispose();
        self.style_declarations.dispose();
        self.stylesheet.dispose();
        self.own_stylesheet.dispose();
        for value in [self.x, self.y, self.width, self.height] {
            value.dispose();
        }
        self.visible.dispose();
        self.parent.dispose();
        self.name.dispose();
        self.classes.dispose();
        self.inline_style.dispose();
        self.type_names.dispose();
        self.states.dispose();
    }
}

/// A stylesheet as a reactive value.  Compared by identity: replacing the
/// sheet restyles even when the new one happens to say the same.
fn stylesheet_value(sheet: Stylesheet) -> Reactive<Rc<Stylesheet>> {
    Reactive::with_equal(Rc::new(sheet), Rc::ptr_eq).named("Tree.stylesheet")
}

/// The last segment of a type's path, generics dropped: `Panel` for
/// `navigator::Panel`.
fn short_type_name(full: &'static str) -> &'static str {
    let plain = full.split('<').next().unwrap_or(full);
    plain.rsplit("::").next().unwrap_or(plain)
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

    /// Handle an announcement -- a widget's own event, travelling up from the
    /// widget that raised it; see [`Tree::announce`].  Tell event types apart
    /// with `event.downcast_ref::<ClickEvent>()`.  Return true to claim it.
    fn on_custom_event(
        &mut self,
        _id: WidgetId,
        _tree: &mut Tree,
        _event: &dyn CustomEvent,
    ) -> bool {
        false
    }

    /// Announce `event` from inside one of this widget's own methods: offer it
    /// to this widget first -- an assigned handler, then
    /// [`Widget::on_custom_event`] -- and then up the tree, as
    /// [`Tree::announce`] does.  Python's `self.announce(event)`; a widget
    /// calling `tree.announce(id, ..)` from its own method would be skipped,
    /// being busy.
    fn announce<E: CustomEvent>(&mut self, id: WidgetId, tree: &mut Tree, event: E) -> bool
    where
        Self: Sized,
    {
        let kind = TypeId::of::<E>();
        if let Some(handler) = tree.nodes[id].handlers.get(&kind).cloned() {
            if handler(&event) {
                return true;
            }
        } else if self.on_custom_event(id, tree, &event) {
            return true;
        }
        tree.announce_above(id, event)
    }

    /// The names a stylesheet type selector matches this widget by, most
    /// specific first.  The default is the type's own name; a widget standing
    /// in for a subclass of another adds that one's name after its own, as
    /// Python matched along the class hierarchy.  `Widget` always matches.
    fn type_names(&self) -> Vec<&'static str> {
        vec![short_type_name(std::any::type_name::<Self>())]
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
    /// Handlers assigned onto this one widget, by event type; see
    /// [`Tree::set_handler`].
    handlers: HashMap<TypeId, Handler>,
}

/// A handler assigned onto one widget, for one [`CustomEvent`] type.
type Handler = Rc<dyn Fn(&dyn CustomEvent) -> bool>;

/// The arena all widgets live in.
pub struct Tree {
    nodes: SlotMap<WidgetId, Node>,
    root: Option<WidgetId>,
    dirty: bool,
    /// The reactive revision the last frame was painted at.
    clean_revision: u64,
    /// The sheet every widget in the tree resolves against.  Observable,
    /// which is what makes loading a theme restyle the tree: each widget's
    /// style is derived from this, so replacing it marks all of them stale.
    stylesheet: Reactive<Rc<Stylesheet>>,
    /// What the tree's terminal can draw, as a `GLYPHS_*` tier.  Set by the
    /// application from its terminal; Unicode until then.
    glyphs: Reactive<u8>,
    /// Announcements that reached the root unclaimed, waiting for the
    /// application; see [`Tree::announce`].
    unclaimed: Vec<Rc<dyn CustomEvent>>,
}

impl Default for Tree {
    fn default() -> Tree {
        Tree {
            nodes: SlotMap::default(),
            root: None,
            dirty: false,
            clean_revision: 0,
            stylesheet: stylesheet_value(Stylesheet::default()),
            glyphs: Reactive::new(GLYPHS_UNICODE).named("Tree.glyphs"),
            unclaimed: Vec::new(),
        }
    }
}

impl Tree {
    pub fn new() -> Tree {
        Tree::default()
    }

    // -- style --------------------------------------------------------------

    /// Restyle the whole tree against `sheet`.
    pub fn set_stylesheet(&self, sheet: Stylesheet) {
        self.stylesheet.set(Rc::new(sheet));
    }

    /// The sheet the tree resolves against.
    pub fn stylesheet(&self) -> Rc<Stylesheet> {
        self.stylesheet.get()
    }

    /// Say what the tree's terminal can draw: a `GLYPHS_*` tier.
    pub fn set_glyphs(&self, tier: u8) {
        self.glyphs.set(tier);
    }

    pub fn glyphs(&self) -> u8 {
        self.glyphs.get()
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
        let geometry = Geometry::with_stylesheet(frame, self.stylesheet, self.glyphs);
        let widget = make(geometry);
        geometry.set_type_names(widget.type_names());
        self.nodes.insert(Node {
            parent: None,
            children: Vec::new(),
            geometry,
            behaviour: Some(Box::new(widget)),
            handlers: HashMap::new(),
        })
    }

    /// Put a widget into the arena that builds children of its own.
    ///
    /// `build` runs with the node already in place -- its id, its geometry,
    /// and the tree to make children in -- but before the widget exists, so
    /// it can make each child under `id` and bind it there, then return the
    /// widget holding their ids.  This is how a navml component is
    /// constructed: Python's generated `__init__` makes `Label(parent=self)`
    /// with `self` already alive, and this is the same moment.  The node has
    /// no widget while `build` runs, as during any of its own methods, so
    /// nothing may dispatch to it until `build` returns.
    pub fn insert_building<W: Widget>(
        &mut self,
        frame: Frame,
        build: impl FnOnce(&mut Tree, WidgetId, Geometry) -> W,
    ) -> WidgetId {
        let geometry = Geometry::with_stylesheet(frame, self.stylesheet, self.glyphs);
        let id = self.nodes.insert(Node {
            parent: None,
            children: Vec::new(),
            geometry,
            behaviour: None,
            handlers: HashMap::new(),
        });
        let widget = build(self, id, geometry);
        geometry.set_type_names(widget.type_names());
        self.nodes[id].behaviour = Some(Box::new(widget));
        id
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

    // -- announcing ---------------------------------------------------------

    /// Offer `event` to `id`, then its ancestors, then the application.
    ///
    /// The other direction from [`Tree::dispatch_key`]: input arrives from
    /// outside and travels *down* to where the user pointed, while a widget's
    /// own event travels *up*, because it knows its sender and not its
    /// audience.  The walk stops at the first handler returning true, so the
    /// innermost claim wins -- the widget that raised it gets first refusal.
    ///
    /// At each widget a handler assigned with [`Tree::set_handler`] for this
    /// event's type is offered it, and otherwise
    /// [`Widget::on_custom_event`]; one declaring neither declines, so a new
    /// event type needs no stub anywhere.  A widget whose own method is
    /// running -- the one announcing, usually -- is busy, and offers only an
    /// assigned handler: [`Widget::announce`] is how it offers itself first.
    ///
    /// Python's walk ends at the application and its answer is part of the
    /// return value.  A widget's methods have the tree but not the
    /// application, so here the answer is the tree's: an announcement that
    /// reaches the root unclaimed is queued, and the application offers it to
    /// [`crate::Hooks::on_custom_event`] as soon as the current dispatch
    /// returns, before the next frame.  One from a widget outside the
    /// displayed tree announces into nothing, as Python's detached widget
    /// does.
    pub fn announce(&mut self, id: WidgetId, event: impl CustomEvent) -> bool {
        self.announce_shared(id, Rc::new(event))
    }

    /// [`Tree::announce`] starting at `id`'s parent: what a widget calls once
    /// it has declined its own event; see [`Widget::announce`].
    pub fn announce_above(&mut self, id: WidgetId, event: impl CustomEvent) -> bool {
        let event: Rc<dyn CustomEvent> = Rc::new(event);
        match self.nodes[id].parent {
            Some(parent) => self.announce_shared(parent, event),
            None => {
                self.queue_if_displayed(id, event);
                false
            }
        }
    }

    fn announce_shared(&mut self, id: WidgetId, event: Rc<dyn CustomEvent>) -> bool {
        let kind = (&*event as &dyn Any).type_id();
        let mut current = id;
        loop {
            let handler = self.nodes[current].handlers.get(&kind).cloned();
            let claimed = match handler {
                Some(handler) => handler(&*event),
                None => self
                    .with_widget(current, |widget, tree| {
                        widget.on_custom_event(current, tree, &*event)
                    })
                    .unwrap_or(false),
            };
            if claimed {
                return true;
            }
            match self.nodes[current].parent {
                Some(parent) => current = parent,
                None => break,
            }
        }
        self.queue_if_displayed(current, event);
        false
    }

    /// Queue `event` for the application if `top` -- where a walk ended --
    /// is the root the application displays.
    fn queue_if_displayed(&mut self, top: WidgetId, event: Rc<dyn CustomEvent>) {
        if self.root == Some(top) {
            self.unclaimed.push(event);
        }
    }

    /// The announcements no widget claimed, oldest first, for the
    /// application.
    pub fn take_unclaimed(&mut self) -> Vec<Rc<dyn CustomEvent>> {
        std::mem::take(&mut self.unclaimed)
    }

    /// Give `id` a handler of its own for `E`, shadowing its
    /// [`Widget::on_custom_event`] for that type.
    ///
    /// What a markup handler compiles to -- Python assigns a one-argument
    /// callable onto the instance under the event's handler name.  Assigning
    /// again replaces it.
    pub fn set_handler<E: CustomEvent>(
        &mut self,
        id: WidgetId,
        handler: impl Fn(&E) -> bool + 'static,
    ) {
        let handler: Handler =
            Rc::new(move |event: &dyn CustomEvent| event.downcast_ref::<E>().is_some_and(&handler));
        self.nodes[id].handlers.insert(TypeId::of::<E>(), handler);
    }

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
