//! The widget base.
//!
//! A widget owns a rectangle of the screen and knows how to paint it.  It
//! never touches the terminal, and it never learns where on the screen it is:
//! [`Widget::render`] receives a [`Surface`] covering the widget's own area,
//! so it paints from `0, 0` in its own `width` x `height` and anything it
//! aims outside itself is clipped away.  Positions -- `x`, `y` and the
//! coordinates a [`MouseClickEvent`] carries -- are relative to the parent, not to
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
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use slotmap::{SlotMap, new_key_type};

use crate::application::Waker;
use crate::commands::{
    ApplicationCommands, Binding, Command, KeyTable, Target, chord_prefixes, handled_commands,
    key_table,
};
use crate::events::{
    CustomEvent, DoubleClickEvent, EventType, KeyEvent, KeyReleaseEvent, Modifiers, MouseAction,
    MouseClickEvent, PasteEvent,
};
use crate::glyphs::{
    BOX_CHARSET_NAMES, BoxCharset, BoxJoins, DEFAULT_BOX, GLYPHS_UNICODE, charset, joins,
};
use crate::reactive::{Computed, Effect, Reactive, effect, revision};
use crate::screen::Surface;
use crate::style::{DEFAULT_STYLE, SHADOW, Style};
use crate::stylesheet::{
    Declarations, PartRequest, STYLE_FIELDS, Stylable, StyleProperty, Stylesheet, Value, parts_of,
};
use crate::tasks::{SpawnError, Tasks};
use crate::terminal::CURSOR_SHAPE_NAMES;
use crate::timers::{Repeat, Repeats, TickFuture};

/// Which box-drawing characters a widget frames itself with.  A widget
/// property rather than a `Style` field because a character set produces no
/// SGR sequence and is an input to a drawing operation rather than an
/// appearance a cell can carry.  Declared by the kit rather than by the
/// application because [`Geometry::box_charset`] reads it and
/// [`crate::glyphs`] owns its vocabulary; it is registered from the start.
pub const BORDER: StyleProperty = StyleProperty::keyword("border", DEFAULT_BOX, &BOX_CHARSET_NAMES);

/// What the terminal's own cursor looks like while it sits on a widget.
/// `default` leaves the shape the user configured alone, which is what
/// anything that is not a text field should want.  A widget property for the
/// same reason [`BORDER`] is one: a shape is an input to an escape sequence
/// rather than an appearance a cell can carry.  Registered from the start.
pub const CARET: StyleProperty = StyleProperty::keyword("caret", "default", &CURSOR_SHAPE_NAMES);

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
    /// Whether this widget takes the keyboard when focus is moved onto it.
    /// False by default, so a container, a label and a frame stay out of the
    /// tab order by saying nothing; a widget that wants keys opts in.
    /// Reactive, so a widget can withdraw from the order while disabled, and
    /// a binding can decide it.
    pub can_focus: Reactive<bool>,
    /// Whether this widget takes *all* input while it is mounted: keys go to
    /// it or to what it contains, focus cannot leave it, and a click outside
    /// it reaches nothing.  Read when the widget is mounted, because that is
    /// when the tree is told -- a dialog says it before it is opened.
    pub modal: Reactive<bool>,
    /// Refused input, painted greyed, and out of the tab order -- together
    /// with everything beneath it, which is [`Geometry::inert`].  This is the
    /// flag anybody sets; `inert` is what anybody asks.  Spelled positively
    /// as `disabled` rather than `enabled` because it is the one that gets
    /// set: a widget is enabled by saying nothing.  A stylesheet state.
    pub disabled: Reactive<bool>,
    /// Whether this widget or any ancestor is [`Geometry::disabled`] --
    /// HTML's word for a subtree that takes no input.  Disabling a container
    /// disables what it holds without anybody walking it, and re-enabling it
    /// gives back exactly the flags the children had of their own.  Asked at
    /// delivery, the way `visible` is, so nothing chases the focus out of a
    /// subtree that has just been disabled: it stops being delivered to.  A
    /// stylesheet state.
    pub inert: Computed<bool>,
    /// Whether the focused widget is this one or somewhere beneath it: CSS's
    /// `:focus-within`, spelled as the state it is (`Widget:focus_within`).
    /// What lets a frame light up while any control inside it has the
    /// keyboard, which `:focused` alone says of one widget.
    pub focus_within: Computed<bool>,
    /// Whether the mouse pointer is over this widget or anything in it -- an
    /// ancestor of the widget under the pointer is under it too, as in CSS.
    /// Read off [`Tree::hovered`], which the application moves on every
    /// report of the pointer's position.  A stylesheet state.
    pub hovered: Computed<bool>,
    /// Whether the tree sends keys here; see [`Geometry::is_focused`].
    /// Written only by the tree, which moves it with the focus.
    focused: Reactive<bool>,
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
    ///
    /// Named to match [`Tree::stylesheet`], which is the same thing one layer
    /// up: the sheet an object *brings*.  What a widget *resolves against* is
    /// [`Geometry::effective_stylesheet`], which is derived and cannot be
    /// assigned.  Markup assigns this one like any other reactive, rather
    /// than through a spelling of its own.
    pub stylesheet: Reactive<Option<Rc<Stylesheet>>>,
    /// The sheet this widget resolves against: the nearest one carried by it
    /// or a widget above it, and otherwise the tree's.  That is what lets a
    /// self-contained screen -- or a test holding one widget -- be styled
    /// without a tree around it.  Derived, so replacing any of those sheets
    /// restyles everything below it without anything walking the tree.
    ///
    /// Named apart from [`Geometry::stylesheet`] because they are different
    /// questions: that one is the sheet this widget *brings*, and is
    /// assigned; this one is the sheet it *resolves against*.  Most widgets
    /// bring none and resolve against one.
    pub effective_stylesheet: Computed<Rc<Stylesheet>>,
    /// The tree's sheet, shared by every widget in it.
    tree_stylesheet: Reactive<Rc<Stylesheet>>,
    /// The tree's glyph tier -- what its terminal's font can draw -- shared
    /// the same way.  See [`Geometry::glyphs`].
    tree_glyphs: Reactive<u8>,
    /// The geometry of the widget holding the tree's keyboard, shared the
    /// same way.  See [`Geometry::tree_focus`].
    tree_focused: Reactive<Option<Geometry>>,
    /// The keys of a chord the tree's keyboard is waiting to complete, shared
    /// the same way.  See [`Geometry::tree_chord`].
    tree_chord: Reactive<String>,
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
    /// The `::part`s this widget paints -- what its [`Widget::parts`] and its
    /// bases' said when it was inserted, which [`Geometry::part_style`]
    /// checks every name against.
    parts: Reactive<Vec<&'static str>>,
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
    focused: Reactive<bool>,
    disabled: Reactive<bool>,
    inert: Computed<bool>,
    focus_within: Computed<bool>,
    hovered: Computed<bool>,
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
    /// so a state that matches also restyles when it flips.  `focused`,
    /// `disabled`, `inert`, `focus_within` and `hovered` are every widget's
    /// without registering them, as Python's attributes matched through the
    /// same lookup as any other.
    fn state(&self, state: &str) -> bool {
        match state {
            "focused" => return self.focused.get(),
            "disabled" => return self.disabled.get(),
            "inert" => return self.inert.get(),
            "focus_within" => return self.focus_within.get(),
            "hovered" => return self.hovered.get(),
            _ => {}
        }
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

/// Whether the widget whose `x` cell is `own` is `start` or one of its
/// ancestors -- read reactively, so a reparenting re-answers it.
/// The shadow of a widget at `frame`, into its parent's `surface`, over what
/// is there.
///
/// Part of painting the widget itself, as Turbo Vision drew it: a sibling
/// painted later covers it, one painted earlier is shaded by it.  Laid after
/// a modal's dim, so a dialog's own shadow is at full strength.  A wide
/// character's empty continuation cell is left alone, and so is anything
/// outside the surface, which a view clips.
fn paint_shadow(frame: &Frame, surface: &mut dyn Surface) {
    let (x0, y0, width, height) = (frame.x, frame.y, frame.width, frame.height);
    let right = (1..=height).flat_map(|y| [(x0 + width, y0 + y), (x0 + width + 1, y0 + y)]);
    let bottom = (2..width).map(|x| (x0 + x, y0 + height));
    for (x, y) in right.chain(bottom) {
        if x < 0 || y < 0 || x >= surface.width() || y >= surface.height() {
            continue;
        }
        if let Some(char) = surface.get(x, y).text.chars().next() {
            surface.set_cell(x, y, char, SHADOW);
        }
    }
}

fn holds(own: Reactive<i32>, start: Option<Geometry>) -> bool {
    let mut current = start;
    while let Some(geometry) = current {
        if geometry.x == own {
            return true;
        }
        current = geometry.parent.get();
    }
    false
}

/// What every widget of one tree shares: the tree's sheet and glyph tier, and
/// where its keyboard and its pointer are, which `focus_within` and `hovered`
/// are read off.  A geometry made outside a tree gets cells of its own.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TreeCells {
    stylesheet: Reactive<Rc<Stylesheet>>,
    glyphs: Reactive<u8>,
    focused: Reactive<Option<Geometry>>,
    hovered: Reactive<Option<Geometry>>,
    chord: Reactive<String>,
}

impl Default for TreeCells {
    fn default() -> TreeCells {
        TreeCells {
            stylesheet: stylesheet_value(Stylesheet::default()),
            glyphs: Reactive::new(GLYPHS_UNICODE).named("Widget.glyphs"),
            focused: Reactive::new(None).named("Tree.focused_geometry"),
            hovered: Reactive::new(None).named("Tree.hovered_geometry"),
            chord: Reactive::new(String::new()).named("Tree.chord"),
        }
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
        Geometry::in_tree(frame, TreeCells::default())
    }

    /// Observable values starting from `frame`, resolving against the tree's
    /// stylesheet unless a sheet nearer to the widget says otherwise -- which
    /// is how a [`Tree`] hands every widget its sheet -- drawing with what
    /// its glyph tier admits to, and asking it where the keyboard and the
    /// pointer are.
    pub(crate) fn in_tree(frame: Frame, cells: TreeCells) -> Geometry {
        let TreeCells {
            stylesheet: tree_stylesheet,
            glyphs: tree_glyphs,
            focused: tree_focused,
            hovered: tree_hovered,
            chord: tree_chord,
        } = cells;
        let parent = Reactive::new(None::<Geometry>).named("Widget.parent");
        let brought_stylesheet =
            Reactive::with_equal(None::<Rc<Stylesheet>>, |old, new| match (old, new) {
                (Some(old), Some(new)) => Rc::ptr_eq(old, new),
                (old, new) => old.is_none() && new.is_none(),
            })
            .named("Widget.stylesheet");
        // The nearest sheet wins: this widget's own, else whatever governs
        // its parent -- which ends at the tree's.
        let effective_stylesheet = Computed::with_equal(
            move || {
                brought_stylesheet.get().unwrap_or_else(|| {
                    parent.get().map_or_else(
                        || tree_stylesheet.get(),
                        |parent| parent.effective_stylesheet.get(),
                    )
                })
            },
            Rc::ptr_eq,
        )
        .named("Widget.effective_stylesheet");
        let inline = if frame.style == DEFAULT_STYLE {
            Declarations::new()
        } else {
            Declarations::from(frame.style)
        };
        let inline_style = Reactive::new(inline).named("Widget.inline_style");
        let x = Reactive::new(frame.x).named("Widget.x");
        let disabled = Reactive::new(false).named("Widget.disabled");
        let inert = Computed::new(move || {
            disabled.get() || parent.get().is_some_and(|parent| parent.inert.get())
        })
        .named("Widget.inert");
        // This widget is told apart from the others by its `x` cell, the one
        // handle that exists before the geometry does.
        let focus_within =
            Computed::new(move || holds(x, tree_focused.get())).named("Widget.focus_within");
        let hovered = Computed::new(move || holds(x, tree_hovered.get())).named("Widget.hovered");
        let target = StyleTarget {
            type_names: Reactive::new(Vec::new()).named("Widget.type_names"),
            name: Reactive::new(String::new()).named("Widget.name"),
            classes: Reactive::new(BTreeSet::new()).named("Widget.classes"),
            states: Reactive::new(Vec::new()).named("Widget.states"),
            focused: Reactive::new(false).named("Widget.focused"),
            disabled,
            inert,
            focus_within,
            hovered,
            parent,
        };
        let style_declarations = Computed::new(move || {
            let mut resolved = effective_stylesheet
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
                    sheet: effective_stylesheet.get(),
                    base: style.get(),
                    target,
                    cache: RefCell::new(HashMap::new()),
                })
            },
            Rc::ptr_eq,
        )
        .named("Widget.part_styles");
        Geometry {
            x,
            y: Reactive::new(frame.y).named("Widget.y"),
            width: Reactive::new(frame.width).named("Widget.width"),
            height: Reactive::new(frame.height).named("Widget.height"),
            visible: Reactive::new(frame.visible).named("Widget.visible"),
            can_focus: Reactive::new(false).named("Widget.can_focus"),
            modal: Reactive::new(false).named("Widget.modal"),
            disabled,
            inert,
            focus_within,
            hovered,
            focused: target.focused,
            parent,
            name: target.name,
            classes: target.classes,
            inline_style,
            stylesheet: brought_stylesheet,
            effective_stylesheet,
            tree_stylesheet,
            tree_glyphs,
            tree_focused,
            tree_chord,
            style_declarations,
            style,
            type_names: target.type_names,
            states: target.states,
            parts: Reactive::new(Vec::new()).named("Widget.parts"),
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
            focused: self.focused,
            disabled: self.disabled,
            inert: self.inert,
            focus_within: self.focus_within,
            hovered: self.hovered,
            parent: self.parent,
        }
    }

    /// Whether this widget is the one its tree sends keys to.  Reactive, so
    /// it is also a stylesheet state: `Panel:focused` matches it, and moving
    /// the focus restyles both widgets without anybody asking for a repaint.
    pub fn is_focused(&self) -> bool {
        self.focused.get()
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

    /// Say which `::part`s this widget paints; see [`Geometry::part_style`].
    pub fn set_parts(&self, parts: Vec<&'static str>) {
        self.parts.set(parts);
    }

    /// The `::part`s this widget paints -- what [`crate::stylesheet::parts_of`]
    /// said of it when it was inserted.
    pub fn parts(&self) -> Vec<&'static str> {
        self.parts.get_untracked()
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
    ///
    /// The name is checked against what the widget declared in
    /// [`Widget::parts`], which is the only place it *can* be checked: a
    /// `.nss` selector matches by type name and may legally name a type the
    /// parser has never heard of, so the sheet half of the question has no
    /// type to ask.  Here there is one, and a typo panics at the first paint
    /// naming the widget and what it really paints -- Python's `LookupError`.
    pub fn part_style(&self, part: &str, classes: &[&str], states: &[(&str, bool)]) -> Style {
        let parts = self.parts.get_untracked();
        if !parts.contains(&part) {
            let owner = self
                .type_names
                .get_untracked()
                .first()
                .copied()
                .unwrap_or("Widget");
            let mut known = parts.clone();
            known.sort_unstable();
            let known = if known.is_empty() {
                "none".to_string()
            } else {
                known.join(", ")
            };
            panic!(
                "{owner} paints no part '{part}'; it declares {known}.  A part is named in \
                 `Widget::parts` on the type that paints it."
            );
        }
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

    /// The geometry of whichever widget in this one's tree holds the
    /// keyboard, read reactively: what a binding that depends on *another*
    /// widget's focus reads, since it cannot hold the tree (navml's
    /// `Button::am_default`).  A detached widget's is its own `None`.
    pub fn tree_focus(&self) -> Option<Geometry> {
        self.tree_focused.get()
    }

    /// The keys of a chord this widget's tree is waiting to complete
    /// ([`Tree::chord`]), read reactively: what an editor's info line shows,
    /// since a binding cannot hold the tree.  A detached widget's is empty.
    pub fn tree_chord(&self) -> String {
        self.tree_chord.get()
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
        charset(&self.border_name(border), self.glyphs())
    }

    /// The five tee characters that match this widget's frame.
    ///
    /// Read off the same `border` property rather than one of its own, so a
    /// divider inside a double frame cannot end up drawn with single tees.
    /// See [`crate::glyphs::joins`].
    pub fn box_joins(&self) -> BoxJoins {
        self.box_joins_of(&BORDER)
    }

    /// [`Geometry::box_joins`] for a widget that declared `border` again.
    pub fn box_joins_of(&self, border: &StyleProperty) -> BoxJoins {
        joins(&self.border_name(border), self.glyphs())
    }

    fn border_name(&self, border: &StyleProperty) -> String {
        match self.property(border) {
            Value::Keyword(name) => name,
            _ => DEFAULT_BOX.to_string(),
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
        self.stylesheet.set(Some(Rc::new(sheet)));
    }

    /// Take every value out of the reactive graph.  The tree's stylesheet is
    /// shared and stays.
    pub fn dispose(&self) {
        self.part_styles.dispose();
        self.style.dispose();
        self.style_declarations.dispose();
        self.effective_stylesheet.dispose();
        self.stylesheet.dispose();
        for value in [self.x, self.y, self.width, self.height] {
            value.dispose();
        }
        self.visible.dispose();
        self.can_focus.dispose();
        self.modal.dispose();
        self.hovered.dispose();
        self.focus_within.dispose();
        self.inert.dispose();
        self.disabled.dispose();
        self.focused.dispose();
        self.parent.dispose();
        self.name.dispose();
        self.classes.dispose();
        self.inline_style.dispose();
        self.type_names.dispose();
        self.states.dispose();
    }
}

/// One reactive field of [`Geometry`], as a code generator needs to know it.
///
/// What Python's `navkit.reactive.declarations(Widget)` answers: navml's
/// generator, which runs in a `build.rs` and can look nothing up in a live
/// type, reads this table to tell `width` (a field of the geometry every
/// widget has) from `text` (a field of the widget's own), and a computed
/// field, which can never be assigned, from a writable one.  It is kept
/// beside the struct it describes, and a test holds the two together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeometryField {
    pub name: &'static str,
    /// The value's type, spelled in full so generated code can name it
    /// whatever its own `use` lines say.
    pub type_name: &'static str,
    /// A [`Computed`], read but never written.
    pub is_computed: bool,
}

impl GeometryField {
    const fn reactive(name: &'static str, type_name: &'static str) -> GeometryField {
        GeometryField {
            name,
            type_name,
            is_computed: false,
        }
    }

    const fn computed(name: &'static str, type_name: &'static str) -> GeometryField {
        GeometryField {
            name,
            type_name,
            is_computed: true,
        }
    }
}

/// Every reactive field of [`Geometry`], in declaration order.
pub const GEOMETRY_FIELDS: &[GeometryField] = &[
    GeometryField::reactive("x", "i32"),
    GeometryField::reactive("y", "i32"),
    GeometryField::reactive("width", "i32"),
    GeometryField::reactive("height", "i32"),
    GeometryField::reactive("visible", "bool"),
    GeometryField::reactive("can_focus", "bool"),
    GeometryField::reactive("modal", "bool"),
    GeometryField::reactive("disabled", "bool"),
    GeometryField::computed("inert", "bool"),
    GeometryField::computed("focus_within", "bool"),
    GeometryField::computed("hovered", "bool"),
    GeometryField::reactive(
        "parent",
        "::std::option::Option<::navkit::widget::Geometry>",
    ),
    GeometryField::reactive("name", "::std::string::String"),
    GeometryField::reactive(
        "classes",
        "::std::collections::BTreeSet<::std::string::String>",
    ),
    GeometryField::reactive("inline_style", "::navkit::stylesheet::Declarations"),
    GeometryField::reactive(
        "stylesheet",
        "::std::option::Option<::std::rc::Rc<::navkit::stylesheet::Stylesheet>>",
    ),
    GeometryField::computed(
        "effective_stylesheet",
        "::std::rc::Rc<::navkit::stylesheet::Stylesheet>",
    ),
    GeometryField::computed("style_declarations", "::navkit::stylesheet::Declarations"),
    GeometryField::computed("style", "::navkit::style::Style"),
];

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

    /// Paint over this widget's children, into the same surface.
    ///
    /// Empty by default.  For a widget whose own decoration has to sit on
    /// top of what its children draw -- a frameless window whose icons go on
    /// the top edge of the panels inside it.  Everything else paints in
    /// [`Widget::render`] and never needs this.
    fn render_after(&self, _frame: &Frame, _surface: &mut dyn Surface) {}

    /// Paint this widget, asking the tree what it needs to: what
    /// [`Tree::render_tree`] calls, and by default [`Widget::render`].
    ///
    /// Python's `render` reaches the application through `self.application`;
    /// a Rust widget's `render` has only its frame.  A widget whose look
    /// depends on the rest of the tree -- a key bar showing what each key
    /// would run from where the keyboard is -- overrides this instead.
    fn render_in_tree(
        &self,
        _id: WidgetId,
        _tree: &Tree,
        frame: &Frame,
        surface: &mut dyn Surface,
    ) {
        self.render(frame, surface);
    }

    /// Whether, as the top modal, this widget has what it blocks painted
    /// faint ([`Tree::set_dim_modal`]).  True; a modal layer that is no
    /// dialog says no.
    ///
    /// Python's walk dims from `Widget.render_tree`, which a menu layer
    /// overrides to lay its shadows, so an open menu never dims; Rust's walk
    /// is the tree's, so the menu says so instead.
    fn dims_beneath(&self) -> bool {
        true
    }

    /// Whether this widget casts Turbo Vision's drop shadow (`sfShadow`):
    /// two columns down its right and one row along its bottom, offset one
    /// row and two columns, painted [`crate::style::SHADOW`] over whatever is
    /// already there.  Painted by [`Tree::render_tree`] into the *parent's*
    /// surface, since it lies outside the widget, so the parent clips it.
    /// Python's `shadow` class attribute: read once, when the widget is
    /// inserted, and true if any of its [`Widget::base`]s says so;
    /// [`Tree::set_shadow`] changes one widget's, as Python's instance
    /// assignment does.
    fn has_shadow(&self) -> bool {
        false
    }

    /// Paint on this widget's surface just before `child` is painted, over
    /// whatever the children before it left there.
    ///
    /// Python overrides `render_tree` for this: a menu layer lays each box's
    /// shadow down before that box, so a nested box shades the box it opened
    /// from, which painting every shadow first would bury.  Rust's walk is
    /// the tree's, so the hook sits inside it instead.  Called only for a
    /// visible widget, and for every child, visible or not.
    fn render_before_child(
        &self,
        _id: WidgetId,
        _tree: &Tree,
        _child: WidgetId,
        _surface: &mut dyn Surface,
    ) {
    }

    /// Fit this widget into `width` x `height`.
    ///
    /// Called on the root widget whenever the terminal is resized.  The
    /// default fills the area and hands its own size to every child;
    /// containers either override this or bind their children's geometry.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        tree.default_layout(id, width, height);
    }

    /// Handle a key press.  Resolve to true to stop it propagating.
    ///
    /// Every handler is asynchronous, as Python's `async def on_*` are: it
    /// returns a [`Handled`] future the dispatch awaits, so a handler may
    /// await -- a timer, a child process, a dialog's answer -- without
    /// blocking the loop's other work.  It still cannot cause a repaint
    /// mid-batch: frames are painted only between batches.  A handler with
    /// nothing to await answers with [`handled`].  Python refuses a
    /// synchronous `on_*` when the class is created; here the return type
    /// does, at `cargo build`.
    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// Handle a key let go, offered to the focused widget alone; see
    /// [`KeyReleaseEvent`] and [`Tree::dispatch_key_release`].
    fn on_key_release<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a KeyReleaseEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// Handle a mouse action.  Resolve to true to stop it propagating.
    fn on_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// Handle a double-click.  Resolve to true to stop it propagating.
    ///
    /// Delivered *as well as* the press that completed it, which has already
    /// reached [`Widget::on_mouse_click`].  Declining -- the default -- lets it fall
    /// outward to an ancestor, as an unhandled press does, so no widget needs
    /// a stub.
    fn on_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// Handle pasted text.  Resolve to true to keep it.
    ///
    /// Offered down the focus path as a key is ([`Tree::dispatch_paste`]),
    /// once the application's `on_paste` has declined it: what is pasted
    /// goes where typing would.  Declining -- the default -- passes it on.
    fn on_paste<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a PasteEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// Offered a key *before* this widget's key table is, on the focus path.
    /// Resolve to true to keep it from the table and from [`Widget::on_key`].
    ///
    /// Python's widget overrides `_run_key`, the step that runs its table,
    /// and calls the base's when it is done; a Rust widget cannot replace the
    /// tree's step, so the walk asks this first.  An editor drawing lines
    /// needs it: a table hands a command on without the Shift or Ctrl that
    /// decide between drawing, erasing and moving.  Declines by default.
    fn intercept_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a KeyEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// Offered a press *before* its children are, in this widget's own
    /// coordinates.  Resolve to true to keep it from them.
    ///
    /// Python's widget overrides `dispatch_mouse` itself, the walk, and calls
    /// the base's when it is done; a Rust widget cannot replace the tree's
    /// walk, so the walk asks this first.  A window needs it: its chrome is
    /// on row 0, where a frameless window's children are too, and a press on
    /// a background window has to bring it forward before a child sees it.
    /// Declines by default, which is the plain walk.
    fn intercept_mouse_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// [`Widget::intercept_mouse_click`] for a double-click.
    fn intercept_double_click<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// Where the terminal's cursor belongs, in this widget's coordinates.
    ///
    /// `None` -- the default -- means this widget does not want one, which
    /// is every widget that is not editable.  A text field returns the
    /// column and row of its insertion point and gets a real caret: the
    /// terminal's own, blinking the way the user configured it, in the shape
    /// [`CARET`] asks for.  Only a widget on the focus path is asked, nearest
    /// the keyboard first, and the first answer wins -- so a widget need not
    /// check whether it is focused, and an ancestor that types what its
    /// focused descendant declines may answer for it.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        None
    }

    /// Called once this widget is part of the displayed tree.
    ///
    /// The place for anything that needs a size or the tree's sheet: the
    /// geometry is settled.  It is also **where effects belong** for a widget
    /// that can be removed and put back, registered with [`Tree::effect`],
    /// because unmounting disposes them.
    ///
    /// **Not an `on_*` handler, and synchronous**, which is forced rather
    /// than chosen: it runs from [`Tree::add`], which a constructor calls,
    /// and a constructor cannot await.  It takes no event for the same
    /// reason it is not called `on_mount`: nothing is being dispatched, the
    /// tree is telling a widget where it now is.
    fn mounted(&mut self, _id: WidgetId, _tree: &mut Tree) {}

    /// Called before this widget leaves the displayed tree: still parented,
    /// still sized, still reachable.  Anything outside the reactive graph --
    /// a subprocess, an open file, a timer -- is released here; the effects
    /// registered with [`Tree::effect`] are the tree's to dispose.
    /// Synchronous and eventless, for the reasons [`Widget::mounted`] gives.
    fn unmounting(&mut self, _id: WidgetId, _tree: &mut Tree) {}

    /// Called after [`Tree::add`], [`Tree::remove`], [`Tree::raise_child`] or
    /// [`Tree::lower_child`] changed this widget's children.
    ///
    /// The children list is not reactive, so a widget that arranges its
    /// children (navml's layouts) hears of a change here -- Python's layout
    /// overrides `add` and `remove` instead, which a Rust widget cannot,
    /// since they are the tree's.  Not called while the widget is out of the
    /// tree (being built, or running its own handler).
    fn children_changed(&mut self, _id: WidgetId, _tree: &mut Tree) {}

    /// Handle a widget's own event, travelling up from the widget that
    /// raised it; see [`Tree::emit`].  Tell event types apart with
    /// `event.downcast_ref::<ClickEvent>()`.  Resolve to true to claim it.
    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        _event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        handled(false)
    }

    /// The event types this widget emits, as its own declaration -- read
    /// through [`crate::events::emitted`], which adds what [`Widget::base`]
    /// emits, so a derived component names only what it adds.  It is the
    /// component's public surface: what a reader, a test and navml's code
    /// generator ask instead of hunting for [`Widget::emit`] calls.  Widgets
    /// that emit nothing of their own say nothing.
    fn emits(&self) -> Vec<EventType> {
        Vec::new()
    }

    /// Keys this widget binds to commands, as `vec![("f7",
    /// binding(MakeDirectory))]` -- read through
    /// [`crate::commands::key_table`], which merges the tables down
    /// [`Widget::base`] with the derived component's binding winning.
    /// Consulted when a key reaches this widget on the focus path, before
    /// [`Widget::on_key`].  Python's `keys` class attribute; read once, when
    /// the widget is inserted, and a table that cannot mean anything panics
    /// there.
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        Vec::new()
    }

    /// The commands this widget's [`Widget::on_custom_event`] runs -- read
    /// through [`crate::commands::handled_commands`], which adds its bases'.  Python
    /// asks whether a widget has a method of the command's handler name;
    /// Rust cannot, so a widget says.  A handler [`Tree::set_handler`] gave
    /// one widget for a command's type counts without being declared.  Read
    /// once, when the widget is inserted.
    fn handles(&self) -> Vec<EventType> {
        Vec::new()
    }

    /// Whether this widget takes typed text as a whole -- a multi-line
    /// editor -- so that keys an application binds for *another* text field
    /// (a command line's Enter, Home, End) should step aside while it holds
    /// the keyboard.  A fact about the widget, read by whoever binds such
    /// keys through [`Tree::edits_text`]; navkit itself only carries it.
    /// Python's `edits_text` class attribute: read once, when the widget is
    /// inserted, and true if any of its [`Widget::base`]s says so.
    fn edits_text(&self) -> bool {
        false
    }

    /// The changing form of [`Widget::edits_text`], for a widget that takes
    /// typed text only some of the time -- a file panel while its quick
    /// search runs.  Python's `edits_text` became a property there; Rust
    /// reads a node's answer while its widget is lifted, so the widget hands
    /// over a cell at insert, read each time [`Tree::edits_text`] is asked.
    /// Opt-in: `None`, the default, leaves the fixed answer alone.  The first
    /// base that offers one gives it.
    fn edits_text_now(&self) -> Option<Computed<bool>> {
        None
    }

    /// Whether this widget will run `command` now.  Asked only of a widget
    /// that handles it, and only when it is the nearest one to the focus
    /// that does -- see [`Tree::command_target`].
    ///
    /// Override it to say *not here, not now*: a desktop whose window cannot
    /// be zoomed vetoes `ZoomWindow`.  Read it from reactive state, and a key
    /// bar or a menu showing the command greys it out by itself.
    fn enables(&self, _id: WidgetId, _tree: &Tree, _command: &dyn Command) -> bool {
        true
    }

    /// Whether `command` is a toggle that is on (`Some(true)`) or off
    /// (`Some(false)`) here, or `None` for a command that toggles nothing.
    /// Asked of the same widget [`Widget::enables`] is -- see
    /// [`Tree::command_checked`] -- and a menu ticks the entry that is on.
    /// Read it from reactive state, as `enables` is read.  Asked down
    /// [`Widget::base`], the first level with an answer giving it, as a
    /// Python subclass inherits its base's unless it overrides it.
    fn checks(&self, _id: WidgetId, _tree: &Tree, _command: &dyn Command) -> Option<bool> {
        None
    }

    /// The names this widget paints as `::part`s, its public styling surface
    /// beside the properties it declares.  Read through
    /// [`crate::stylesheet::parts_of`], which adds what [`Widget::base`]
    /// paints, the way [`Widget::emits`] is and for the same reason: a derived
    /// component that paints a new part adds to what its base paints.
    /// [`Geometry::part_style`] refuses a name that is not here.
    fn parts(&self) -> &'static [&'static str] {
        &[]
    }

    /// The component this one is built on, if it embeds one -- navml's
    /// derived component holds its base (`FramedButtonMarkup { base: Button,
    /// .. }`).  What Python finds in the class's MRO; read by
    /// [`crate::events::emitted`].
    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        None
    }

    /// The tab order of this widget's subtree, given the one
    /// [`Tree::focusable`] collected in tree order.
    ///
    /// Asked of the widget a walk is scoped to -- the root, or the modal --
    /// so a container can say which of its controls come first; Python's
    /// overridable `focusable()`.  A dialog uses it to put its own buttons
    /// last, after the controls a derived dialog added beneath them.
    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        order
    }

    fn base(&self) -> Option<&dyn Widget> {
        None
    }

    /// Emit `event` from inside one of this widget's own methods: offer it
    /// to this widget first -- an assigned handler, then
    /// [`Widget::on_custom_event`] -- and then up the tree, as [`Tree::emit`]
    /// does.  Python's `await self.emit(event)`; a widget calling
    /// `tree.emit(id, ..)` from its own method would be skipped, being busy.
    #[allow(async_fn_in_trait)]
    async fn emit<E: CustomEvent>(&mut self, id: WidgetId, tree: &mut Tree, event: E) -> bool
    where
        Self: Sized,
    {
        let kind = TypeId::of::<E>();
        if let Some(handler) = tree.nodes[id].handlers.get(&kind).cloned() {
            if handler(tree, &event).await {
                return true;
            }
        } else if self.on_custom_event(id, tree, &event).await {
            return true;
        }
        tree.emit_above(id, event).await
    }

    /// The names a stylesheet type selector matches this widget by, most
    /// specific first.  The default is the type's own name; a widget standing
    /// in for a subclass of another adds that one's name after its own, as
    /// Python matched along the class hierarchy.  `Widget` always matches.
    fn type_names(&self) -> Vec<&'static str> {
        vec![short_type_name(std::any::type_name::<Self>())]
    }
}

/// What an event handler returns: a future resolving to whether it claimed
/// the event.  Boxed, because [`Widget`] is used as `dyn Widget` and a trait
/// object cannot have native `async fn`s; local, because the loop runs on one
/// thread and the reactive state a handler touches is thread-local.
///
/// A handler that awaits writes its body as `Box::pin(async move { .. })`;
/// one with nothing to await answers with [`handled`]:
///
/// ```
/// use navkit::{Handled, KeyEvent, Tree, Widget, WidgetId, handled};
///
/// struct Quiet;
///
/// impl Widget for Quiet {
///     fn on_key<'a>(&'a mut self, _: WidgetId, _: &'a mut Tree, event: &'a KeyEvent) -> Handled<'a> {
///         handled(event.matches(&["escape"]))
///     }
/// }
/// ```
///
/// Python refuses a synchronous `on_*` when the class is created; here it
/// does not compile:
///
/// ```compile_fail,E0053
/// use navkit::{KeyEvent, Tree, Widget, WidgetId};
///
/// struct Slow;
///
/// impl Widget for Slow {
///     fn on_key(&mut self, _: WidgetId, _: &mut Tree, _: &KeyEvent) -> bool {
///         false
///     }
/// }
/// ```
///
/// Nor does a synchronous handler assigned onto one widget, which Python can
/// only catch when it is first called:
///
/// ```compile_fail,E0308
/// use navkit::{CustomEvent, Frame, Tree, Container};
///
/// #[derive(Debug)]
/// struct ClickEvent;
/// impl CustomEvent for ClickEvent {}
///
/// let mut tree = Tree::new();
/// let button = tree.insert(Container, Frame::default());
/// tree.set_handler::<ClickEvent, _>(button, |_tree, _event| true);
/// ```
pub type Handled<'a> = Pin<Box<dyn Future<Output = bool> + 'a>>;

/// A handler's answer when it has nothing to await.
pub fn handled<'a>(claimed: bool) -> Handled<'a> {
    Box::pin(std::future::ready(claimed))
}

/// `widget` as a `T`, if it is one or is built on one.
///
/// Walks [`Widget::base`], the embedded base component that is Rust's
/// stand-in for the MRO, so a `MkdirDialog` answers for `Dialog` as Python's
/// `isinstance` does.
pub fn find<T: Widget>(widget: &dyn Widget) -> Option<&T> {
    match (widget as &dyn Any).downcast_ref::<T>() {
        Some(found) => Some(found),
        None => widget.base().and_then(find::<T>),
    }
}

/// [`find`], mutably -- what a generated handler takes its component out of
/// the tree with, whichever component derived from it is actually there.
pub fn find_mut<T: Widget>(widget: &mut dyn Widget) -> Option<&mut T> {
    if (widget as &dyn Any).is::<T>() {
        return (widget as &mut dyn Any).downcast_mut::<T>();
    }
    widget.base_mut().and_then(find_mut::<T>)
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
    /// Whether this widget is under the root of the tree; see
    /// [`Tree::is_mounted`].  A plain flag: it changes exactly when the
    /// mount walk sets it, and that walk already calls the hook.
    mounted: bool,
    /// Effects registered on this widget with [`Tree::effect`], disposed
    /// when it is unmounted.
    effects: Vec<Effect>,
    /// What [`crate::commands::key_table`] said of the widget at insert.
    keys: Rc<KeyTable>,
    /// What [`crate::commands::handled_commands`] said of it, by type.
    handles: Rc<BTreeSet<TypeId>>,
    /// What [`Widget::edits_text`] said of it, down its bases.
    edits_text: bool,
    /// What [`Widget::edits_text_now`] handed over, down its bases.
    edits_text_now: Option<Computed<bool>>,
    /// What [`Widget::has_shadow`] said of it, down its bases, or what
    /// [`Tree::set_shadow`] said since.
    has_shadow: bool,
}

impl Node {
    fn new(geometry: Geometry, behaviour: Option<Box<dyn Widget>>) -> Node {
        Node {
            parent: None,
            children: Vec::new(),
            geometry,
            behaviour,
            handlers: HashMap::new(),
            mounted: false,
            effects: Vec::new(),
            keys: Rc::default(),
            handles: Rc::default(),
            edits_text: false,
            edits_text_now: None,
            has_shadow: false,
        }
    }

    /// Read what `widget` declares about commands; panics on a key table
    /// that cannot mean anything, as Python's class creation raises.
    fn declare(&mut self, widget: &dyn Widget) {
        self.keys = Rc::new(key_table(widget).unwrap_or_else(|error| panic!("{error}")));
        self.handles = Rc::new(
            handled_commands(widget)
                .into_iter()
                .map(|kind| kind.type_id)
                .collect(),
        );
        let mut level = Some(widget);
        self.edits_text = false;
        self.edits_text_now = None;
        self.has_shadow = false;
        while let Some(widget) = level {
            self.edits_text |= widget.edits_text();
            if self.edits_text_now.is_none() {
                self.edits_text_now = widget.edits_text_now();
            }
            self.has_shadow |= widget.has_shadow();
            level = widget.base();
        }
    }
}

/// A handler assigned onto one widget, for one [`CustomEvent`] type.  It is
/// handed the tree, as a widget's own methods are, since a handler closes
/// over ids rather than over the widgets themselves; and it is asynchronous,
/// as every handler is.
type Handler = Rc<dyn for<'a> Fn(&'a mut Tree, &'a dyn CustomEvent) -> Handled<'a>>;

/// Fixes a closure's signature as a [`Handler`]'s: a closure handed straight
/// to `Rc::new` would not be inferred higher-ranked.
fn as_handler<F>(handler: F) -> F
where
    F: for<'a> Fn(&'a mut Tree, &'a dyn CustomEvent) -> Handled<'a>,
{
    handler
}

/// What a widget asked of the clipboard, for the application to carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardRequest {
    Copy { text: String, primary: bool },
    Paste { primary: bool },
}

/// Who the real terminal is lent to: every byte read is handed to it, with
/// the tree, and it answers what of them is still the application's.  See
/// [`Tree::release_terminal`].
pub type TerminalBorrower = Box<dyn FnMut(&mut Tree, &[u8]) -> Vec<u8>>;

/// What a widget asked of the real terminal, for the application to carry
/// out after the dispatch, in order.
pub enum TerminalRequest {
    /// Lend it out: [`Tree::release_terminal`].
    Release(TerminalBorrower),
    /// Take it back: [`Tree::reclaim_terminal`].
    Reclaim,
    /// Bytes for it as they are: [`Tree::write_to_terminal`].
    Write(Vec<u8>),
}

impl fmt::Debug for TerminalRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TerminalRequest::Release(_) => formatter.write_str("Release"),
            TerminalRequest::Reclaim => formatter.write_str("Reclaim"),
            TerminalRequest::Write(data) => write!(formatter, "Write({data:?})"),
        }
    }
}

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
    /// application; see [`Tree::emit`].
    unclaimed: Vec<Rc<dyn CustomEvent>>,
    /// Events to emit once the current dispatch returns; see
    /// [`Tree::emit_soon`].
    soon: Vec<(WidgetId, Rc<dyn CustomEvent>)>,
    /// The widget keys are sent to, or `None` while nothing holds the
    /// keyboard.  Observable, as Python's `Application.focused` is.
    focused: Reactive<Option<WidgetId>>,
    /// The innermost widget under the mouse pointer; see [`Tree::hovered`].
    hovered: Reactive<Option<WidgetId>>,
    /// The geometries of the focused and the hovered widget, which every
    /// widget's `focus_within` and `hovered` are read off.
    focused_geometry: Reactive<Option<Geometry>>,
    hovered_geometry: Reactive<Option<Geometry>>,
    /// The modifier keys held down; see [`Tree::modifiers`].
    modifiers: Reactive<Modifiers>,
    /// The keys of a chord pressed so far; see [`Tree::chord`].
    chord: Reactive<String>,
    /// Modal widgets, innermost last, each with whatever held the focus when
    /// it took over.  Maintained by the mount walks.
    modals: Vec<(WidgetId, Option<WidgetId>)>,
    /// Counts modals opened and closed; see [`Tree::modal_changes`].
    modal_changes: u64,
    /// The widget every mouse action goes to regardless of position; see
    /// [`Tree::capture_mouse`].
    mouse_capture: Option<WidgetId>,
    /// Set by [`Tree::exit`], for the application to act on.
    is_exit_requested: Cell<bool>,
    /// What [`Tree::copy_to_clipboard`] and [`Tree::request_clipboard`]
    /// asked, for the application to act on.
    clipboard_requests: RefCell<Vec<ClipboardRequest>>,
    /// What [`Tree::release_terminal`] and the rest asked, for the
    /// application to act on.
    terminal_requests: RefCell<Vec<TerminalRequest>>,
    /// Whether the terminal is lent out, as of the last request.
    is_terminal_released: Cell<bool>,
    /// Whether the application draws on a real terminal; see [`Tree::is_tty`].
    is_tty: Cell<bool>,
    /// See [`Tree::system_clipboard`].
    system_clipboard: Reactive<bool>,
    /// Whether what lies beneath the top modal is painted faint; see
    /// [`Tree::set_dim_modal`].
    is_dim_modal: bool,
    /// [`Tree::focused`], read-only, for a binding that has no tree to ask;
    /// see [`Tree::focus_cell`].
    focus_cell: Computed<Option<WidgetId>>,
    /// The work [`Tree::spawn`] started.
    tasks: Tasks,
    repeats: Repeats,
    /// The application's part in every command; see
    /// [`Tree::set_application_commands`].
    application_commands: ApplicationCommands,
}

impl Default for Tree {
    fn default() -> Tree {
        let focused = Reactive::new(None).named("Tree.focused");
        Tree {
            nodes: SlotMap::default(),
            root: None,
            dirty: false,
            clean_revision: 0,
            stylesheet: stylesheet_value(Stylesheet::default()),
            glyphs: Reactive::new(GLYPHS_UNICODE).named("Tree.glyphs"),
            unclaimed: Vec::new(),
            soon: Vec::new(),
            focused,
            hovered: Reactive::new(None).named("Tree.hovered"),
            focused_geometry: Reactive::new(None).named("Tree.focused_geometry"),
            hovered_geometry: Reactive::new(None).named("Tree.hovered_geometry"),
            modifiers: Reactive::new(Modifiers::NONE).named("Tree.modifiers"),
            chord: Reactive::new(String::new()).named("Tree.chord"),
            modals: Vec::new(),
            modal_changes: 0,
            mouse_capture: None,
            is_exit_requested: Cell::new(false),
            clipboard_requests: RefCell::new(Vec::new()),
            terminal_requests: RefCell::new(Vec::new()),
            is_terminal_released: Cell::new(false),
            is_tty: Cell::new(false),
            system_clipboard: Reactive::new(true).named("Tree.system_clipboard"),
            is_dim_modal: false,
            focus_cell: Computed::new(move || focused.get()).named("Tree.focus_cell"),
            tasks: Tasks::default(),
            repeats: Repeats::default(),
            application_commands: ApplicationCommands::default(),
        }
    }
}

impl Tree {
    pub fn new() -> Tree {
        Tree::default()
    }

    /// What every widget made in this tree shares with it.
    fn cells(&self) -> TreeCells {
        TreeCells {
            stylesheet: self.stylesheet,
            glyphs: self.glyphs,
            focused: self.focused_geometry,
            hovered: self.hovered_geometry,
            chord: self.chord,
        }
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

    /// Paint what lies beneath the top modal faint while it is open: Python's
    /// `Application.dim_modal`, the tree's because the render walk is.  Off
    /// by default and experimental; [`crate::Application::with_dim_modal`]
    /// sets it.
    ///
    /// Just before the top modal paints, [`Tree::render_tree`] restyles every
    /// cell painted so far `dim`: that is what the modal blocks.
    /// Everything after it -- the modal, its children, and any overlay a
    /// control inside it opened, such as a history drop-down -- is painted
    /// over the dimmed cells at full strength.  Only the *top* modal dims, so
    /// a dialog opened from a dialog dims the first one once, not twice.
    /// Rewriting cells after they are painted needs no widget's cooperation,
    /// which is why it is done here rather than by a style state.  It only
    /// marks the cells `dim`; what faint *looks* like is decided at the edge,
    /// in [`crate::capabilities::TerminalInfo::adapt_style`], because SGR 2
    /// alone is ignored for direct-RGB colours by VTE-based terminals.
    pub fn set_dim_modal(&mut self, dim: bool) {
        self.is_dim_modal = dim;
    }

    pub fn is_dim_modal(&self) -> bool {
        self.is_dim_modal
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
        let geometry = Geometry::in_tree(frame, self.cells());
        let widget = make(geometry);
        geometry.set_type_names(widget.type_names());
        geometry.set_parts(parts_of(&widget));
        let mut node = Node::new(geometry, None);
        node.declare(&widget);
        node.behaviour = Some(Box::new(widget));
        self.nodes.insert(node)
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
        let geometry = Geometry::in_tree(frame, self.cells());
        let id = self.nodes.insert(Node::new(geometry, None));
        let widget = build(self, id, geometry);
        geometry.set_type_names(widget.type_names());
        geometry.set_parts(parts_of(&widget));
        self.nodes[id].declare(&widget);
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
    ///
    /// A child added to a *mounted* widget is laid out and mounted at once.
    /// Without the layout it stays 0x0 until the next terminal resize, so a
    /// dialog opened at run time paints nothing at all, silently, unless
    /// every one of its sizes carries a binding.
    ///
    /// A tree still being assembled is left alone, because it has no size to
    /// cascade yet and setting the root lays the whole of it out.  That also
    /// keeps the cascade where it was: `layout` hands the parent's size to
    /// every child that is not bound, so laying out earlier than this would
    /// overwrite a size the caller had just given in its frame.
    pub fn add(&mut self, parent: WidgetId, child: WidgetId) {
        if let Some(previous) = self.nodes[child].parent {
            self.remove(previous, child);
        }
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
        let parent_geometry = self.nodes[parent].geometry;
        self.nodes[child].geometry.parent.set(Some(parent_geometry));
        if self.nodes[parent].mounted {
            let frame = parent_geometry.frame();
            self.layout(child, frame.width, frame.height);
            self.mount(child);
        }
        self.invalidate();
        self.children_changed(parent);
    }

    /// Tell `parent` its children changed; see [`Widget::children_changed`].
    fn children_changed(&mut self, parent: WidgetId) {
        self.with_widget(parent, |widget, tree| widget.children_changed(parent, tree));
    }

    /// Detach `child` from `parent`, unmounting it and everything under it
    /// first; it stays in the arena.
    pub fn remove(&mut self, parent: WidgetId, child: WidgetId) {
        if !self.nodes[parent].children.contains(&child) {
            return;
        }
        // Both of these happen before the unlink, and have to.  The focused
        // widget can still be walked back to `child` -- a focus left pointing
        // into a detached subtree would send every key to a widget that is no
        // longer on screen.  And an unmount handler is owed the place it is
        // being removed from.
        if self.holds(child, self.focused.get_untracked()) {
            self.set_focused(None);
        }
        if self.holds(child, self.hovered.get_untracked()) {
            self.set_hovered(None);
        }
        self.unmount(child);
        let children = &mut self.nodes[parent].children;
        if let Some(index) = children.iter().position(|&id| id == child) {
            children.remove(index);
        }
        self.nodes[child].parent = None;
        self.nodes[child].geometry.parent.set(None);
        self.invalidate();
        self.children_changed(parent);
    }

    /// Move `child` to the top of `parent`'s z-order: painted last, hit
    /// first.
    ///
    /// **A reorder, never a re-add.**  [`Tree::add`] would move it too, but
    /// by detaching it first -- which unmounts the subtree, disposes its
    /// effects, takes the focus away if the focus was inside it and pops it
    /// off the modal stack.  Bringing a window forward must do none of that:
    /// it is the same window, still holding the same keyboard.  The children
    /// list is not reactive, so the repaint is asked for by hand.
    pub fn raise_child(&mut self, parent: WidgetId, child: WidgetId) {
        let children = &mut self.nodes[parent].children;
        if let Some(index) = children.iter().position(|&id| id == child)
            && index + 1 != children.len()
        {
            children.remove(index);
            children.push(child);
            self.invalidate();
            self.children_changed(parent);
        }
    }

    /// Move `child` to position `index` among `parent`'s children (clamped
    /// to the end).  A reorder like [`Tree::raise_child`]: no unmount, no
    /// remount.  Python edits its children list in place; this is that edit,
    /// for a widget whose children are an ordered list rather than a z-order
    /// -- a menu's entries.
    pub fn place_child(&mut self, parent: WidgetId, child: WidgetId, index: usize) {
        let children = &mut self.nodes[parent].children;
        if let Some(at) = children.iter().position(|&id| id == child) {
            children.remove(at);
            let index = index.min(children.len());
            children.insert(index, child);
            if at != index {
                self.invalidate();
                self.children_changed(parent);
            }
        }
    }

    /// Move `child` to the bottom of `parent`'s z-order.  See
    /// [`Tree::raise_child`].
    pub fn lower_child(&mut self, parent: WidgetId, child: WidgetId) {
        let children = &mut self.nodes[parent].children;
        if let Some(index) = children.iter().position(|&id| id == child)
            && index != 0
        {
            children.remove(index);
            children.insert(0, child);
            self.invalidate();
            self.children_changed(parent);
        }
    }

    // -- mouse capture ------------------------------------------------------

    /// The widget holding the mouse, or None.
    pub fn mouse_capture(&self) -> Option<WidgetId> {
        self.mouse_capture
    }

    /// Send every mouse action to `id` until the button is released.
    ///
    /// What a drag needs.  Routing is by position, and a pointer dragging a
    /// window's edge is routinely *outside* the window by the time the
    /// terminal reports it -- a fast hand, or a resize the window refuses
    /// past its minimum -- so without this the drag stops the moment the
    /// pointer outruns what it is dragging.  While held, an action is
    /// delivered straight to `id`'s handler in its own coordinates, with no
    /// hit test ([`Tree::dispatch_captured`]); the application's own hook
    /// still sees it first.
    ///
    /// Released by itself after a release is delivered, when `id` is
    /// unmounted, and when a modal opens that does not hold it.  On the tree
    /// rather than the application, as the focus is: a widget reaches only
    /// the tree.
    pub fn capture_mouse(&mut self, id: WidgetId) {
        self.mouse_capture = Some(id);
    }

    /// Let the mouse route by position again.
    pub fn release_mouse(&mut self) {
        self.mouse_capture = None;
    }

    /// Deliver `event`, in screen coordinates, to the widget holding the
    /// mouse, and answer whether one did -- in which case nothing else may
    /// see it.  A release ends the capture once it has been delivered.
    pub async fn dispatch_captured<P: PointerEvent>(&mut self, event: &P) -> bool {
        let Some(capture) = self.mouse_capture else {
            return false;
        };
        if !self.nodes.contains_key(capture) {
            self.mouse_capture = None;
            return false;
        }
        let (offset_x, offset_y) = self.offset(capture);
        let geometry = self.nodes[capture].geometry;
        let local = event.translated(
            -offset_x - geometry.x.get_untracked(),
            -offset_y - geometry.y.get_untracked(),
        );
        self.offer_mouse(capture, &local).await;
        if event.mouse().action == MouseAction::Release && self.mouse_capture == Some(capture) {
            self.mouse_capture = None;
        }
        true
    }

    /// Take `id` and everything under it out of the arena for good.
    ///
    /// Detached first, so the unmount walk runs; then each node's effects
    /// and reactive state are disposed and the slot is freed.  What Python's
    /// collector does for a widget nothing refers to any more -- a dialog
    /// that has answered -- and which an arena has to be told.  A widget
    /// whose method is running further down the stack is freed too, and its
    /// [`Tree::restore_widget`] then puts it back into nothing.
    pub fn discard(&mut self, id: WidgetId) {
        if !self.nodes.contains_key(id) {
            return;
        }
        if let Some(parent) = self.nodes[id].parent {
            self.remove(parent, id);
        }
        self.discard_subtree(id);
        self.invalidate();
    }

    fn discard_subtree(&mut self, id: WidgetId) {
        for child in self.nodes[id].children.clone() {
            self.discard_subtree(child);
        }
        self.dispose_effects(id);
        if let Some(node) = self.nodes.remove(id) {
            node.geometry.dispose();
        }
    }

    /// Whether `id` names a widget still in the arena.
    pub fn contains(&self, id: WidgetId) -> bool {
        self.nodes.contains_key(id)
    }

    /// True if `other` is `id` or somewhere beneath it.
    pub fn holds(&self, id: WidgetId, other: Option<WidgetId>) -> bool {
        let mut current = other;
        while let Some(widget) = current {
            if widget == id {
                return true;
            }
            current = self.nodes[widget].parent;
        }
        false
    }

    /// Where `id`'s parent's coordinates start, in screen ones: the sum of
    /// every ancestor's position, the root sitting at the origin.  What
    /// [`Tree::dispatch_mouse`] needs to be handed an event for a widget that
    /// is not the root: it takes one in its *parent's* frame.
    pub fn offset(&self, id: WidgetId) -> (i32, i32) {
        let (mut x, mut y) = (0, 0);
        let mut current = self.nodes[id].parent;
        while let Some(node) = current {
            let geometry = self.nodes[node].geometry;
            x += geometry.x.get();
            y += geometry.y.get();
            current = self.nodes[node].parent;
        }
        (x, y)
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

    /// Make `root` the widget filling the screen, mounting it and
    /// unmounting the one it replaces.  [`crate::AppContext::set_root`] also
    /// lays it out first, which a tree without an application has no size
    /// for.
    pub fn set_root(&mut self, root: Option<WidgetId>) {
        self.replace_root(root, None);
    }

    /// [`Tree::set_root`], laying the new root out to `size` before it is
    /// mounted: a mount handler is owed a settled geometry, which is most of
    /// why it exists.
    pub fn replace_root(&mut self, root: Option<WidgetId>, size: Option<(i32, i32)>) {
        if let Some(old) = self.root {
            // Unmounted while it is still the root, so a handler sees the
            // tree it is leaving, and before the focus into it goes stale.
            self.unmount(old);
            if self.focused.get_untracked().is_some() {
                self.set_focused(None);
            }
        }
        self.root = root;
        if let Some(root) = root {
            if let Some((width, height)) = size {
                self.layout(root, width, height);
            }
            self.mount(root);
        }
        self.invalidate();
    }

    /// Ask the application owning this tree to stop after the current batch
    /// of events.  What a widget calls where Python's says
    /// `self.application.exit()`: a widget reaches the tree and not the
    /// application.
    pub fn exit(&self) {
        self.is_exit_requested.set(true);
    }

    /// Whether [`Tree::exit`] was called since the last time this was asked.
    pub fn take_exit_request(&self) -> bool {
        self.is_exit_requested.replace(false)
    }

    /// Put `text` on the clipboard, or on the primary selection -- Python's
    /// `self.application.copy_to_clipboard`, which the application carries
    /// out after the dispatch ([`crate::Application::copy_to_clipboard`]).
    /// Nothing to copy is not a copy.
    pub fn copy_to_clipboard(&self, text: &str, primary: bool) {
        if !text.is_empty() {
            self.clipboard_requests
                .borrow_mut()
                .push(ClipboardRequest::Copy {
                    text: text.to_string(),
                    primary,
                });
        }
    }

    /// Ask for the clipboard, or the primary selection; what it holds arrives
    /// later as a paste ([`crate::Application::request_clipboard`]).
    pub fn request_clipboard(&self, primary: bool) {
        self.clipboard_requests
            .borrow_mut()
            .push(ClipboardRequest::Paste { primary });
    }

    /// Whether a copy reaches the desktop's clipboard and a paste reads it
    /// -- Python's `Application.system_clipboard`.  Off, the clipboard is a
    /// private one inside the application, as Turbo Vision's was
    /// ([`crate::Application::copy_to_clipboard`]).  The tree's, since a
    /// widget reaches only the tree; a handle, so an effect can switch it.
    pub fn system_clipboard(&self) -> Reactive<bool> {
        self.system_clipboard
    }

    /// What the two above asked since the last time this was asked.
    pub fn take_clipboard_requests(&self) -> Vec<ClipboardRequest> {
        std::mem::take(&mut self.clipboard_requests.borrow_mut())
    }

    // -- lending the terminal -------------------------------------------------

    /// Whether the application draws on a real terminal with somebody at it
    /// -- Python's `application.terminal.is_tty`, which a widget asks
    /// through the tree.  The application says so when it starts; a test
    /// pretends with [`Tree::set_tty`].
    pub fn is_tty(&self) -> bool {
        self.is_tty.get()
    }

    pub fn set_tty(&self, is_tty: bool) {
        self.is_tty.set(is_tty);
    }

    /// Whether the terminal is lent out by [`Tree::release_terminal`] --
    /// Python's `application.released`.  Answers as of the last request, so
    /// a handler that lent it sees it lent before the application has acted.
    pub fn is_terminal_released(&self) -> bool {
        self.is_terminal_released.get()
    }

    /// Lend the real terminal out, as Midnight Commander's Ctrl+O does --
    /// Python's `application.release_terminal`, carried out after the
    /// dispatch ([`crate::Application`]): the screen and its modes given
    /// back ([`crate::TerminalDevice::suspend`]), nothing painted, and every
    /// byte read handed raw to `borrower`, which answers whatever of it is
    /// still the application's -- the bytes after the key that ended the
    /// loan, once it has called [`Tree::reclaim_terminal`].  The loop goes
    /// on running, so timers, pty output and resizes are still handled.
    pub fn release_terminal(&self, borrower: TerminalBorrower) {
        self.is_terminal_released.set(true);
        self.terminal_requests
            .borrow_mut()
            .push(TerminalRequest::Release(borrower));
    }

    /// End a [`Tree::release_terminal`] loan: the screen back, repainted
    /// whole.  Nothing if it is not lent out.
    pub fn reclaim_terminal(&self) {
        if self.is_terminal_released.replace(false) {
            self.terminal_requests
                .borrow_mut()
                .push(TerminalRequest::Reclaim);
        }
    }

    /// Write `data` to the real terminal as it is -- a relayed program's own
    /// output, which need not be UTF-8 -- Python's `terminal.write_bytes`.
    pub fn write_to_terminal(&self, data: &[u8]) {
        if !data.is_empty() {
            self.terminal_requests
                .borrow_mut()
                .push(TerminalRequest::Write(data.to_vec()));
        }
    }

    /// What the three above asked since the last time this was asked.
    pub fn take_terminal_requests(&self) -> Vec<TerminalRequest> {
        std::mem::take(&mut self.terminal_requests.borrow_mut())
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

    /// Lift the widget `id` out of the arena while one of its handlers runs
    /// -- which may await, so the lift lasts across those awaits.  `None` if
    /// it is busy already.  Put it back with [`Tree::restore_widget`].
    pub fn lift_widget(&mut self, id: WidgetId) -> Option<Box<dyn Widget>> {
        self.nodes.get_mut(id)?.behaviour.take()
    }

    /// The `T` the widget `id` is or is built on -- itself, or a base it
    /// embeds ([`Widget::base`]).  [`Tree::get`] answers only for the exact
    /// type; this is Python's `isinstance`, which a component derived from
    /// `T` also passes.
    pub fn find<T: Widget>(&self, id: WidgetId) -> Option<&T> {
        find::<T>(self.nodes.get(id)?.behaviour.as_deref()?)
    }

    /// [`Tree::find`], mutably.
    pub fn find_mut<T: Widget>(&mut self, id: WidgetId) -> Option<&mut T> {
        find_mut::<T>(self.nodes.get_mut(id)?.behaviour.as_deref_mut()?)
    }

    /// Take the widget `id` out of the arena as a `T`, so one of its own
    /// methods can run with the tree: how a handler assigned onto a child
    /// reaches the component that assigned it, where Python's closes over
    /// `self`.  None if `id` is not a `T`, or is already out -- its own
    /// method is running further down the stack.  While it is out the tree
    /// treats it as busy; hand it back with [`Tree::restore_widget`].
    pub fn take_widget<T: Widget>(&mut self, id: WidgetId) -> Option<Box<T>> {
        let node = self.nodes.get_mut(id)?;
        let is_type = node
            .behaviour
            .as_deref()
            .is_some_and(|widget| (widget as &dyn Any).is::<T>());
        if !is_type {
            return None;
        }
        let widget: Box<dyn Any> = node.behaviour.take()?;
        widget.downcast::<T>().ok()
    }

    /// Put back a widget [`Tree::take_widget`] took out.
    pub fn restore_widget(&mut self, id: WidgetId, widget: Box<dyn Widget>) {
        if let Some(node) = self.nodes.get_mut(id) {
            node.behaviour = Some(widget);
        }
    }

    /// The handler [`Tree::set_handler`] gave `id` for events of type `kind`.
    fn instance_handler(&self, id: WidgetId, kind: TypeId) -> Option<Handler> {
        self.nodes[id].handlers.get(&kind).cloned()
    }

    /// Await `id`'s [`Widget::on_key`]; false if it is busy.
    ///
    /// A handler [`Tree::set_handler`] gave this one widget for `KeyEvent`
    /// is asked instead: Python's instance attribute `on_key` is found before
    /// the class's method, and a markup `on_key:` line is one.
    async fn offer_key(&mut self, id: WidgetId, event: &KeyEvent) -> bool {
        if let Some(handler) = self.instance_handler(id, TypeId::of::<KeyEvent>()) {
            return handler(self, event).await;
        }
        let Some(mut widget) = self.lift_widget(id) else {
            return false;
        };
        let claimed = widget.on_key(id, self, event).await;
        self.restore_widget(id, widget);
        claimed
    }

    /// Await `id`'s [`Widget::on_mouse_click`]; false if it is busy.
    /// An instance handler for `P` is asked instead, as for a key.
    async fn offer_mouse<P: PointerEvent>(&mut self, id: WidgetId, event: &P) -> bool {
        if let Some(handler) = self.instance_handler(id, TypeId::of::<P>()) {
            return handler(self, event).await;
        }
        let Some(mut widget) = self.lift_widget(id) else {
            return false;
        };
        let claimed = event.offer(widget.as_mut(), id, self).await;
        self.restore_widget(id, widget);
        claimed
    }

    /// Await `id`'s [`Widget::intercept_key`]; false if it is busy.
    async fn intercept_key(&mut self, id: WidgetId, event: &KeyEvent) -> bool {
        let Some(mut widget) = self.lift_widget(id) else {
            return false;
        };
        let claimed = widget.intercept_key(id, self, event).await;
        self.restore_widget(id, widget);
        claimed
    }

    /// Await `id`'s [`Widget::intercept_mouse_click`] (or its double-click
    /// twin); false if it is busy.
    async fn intercept_mouse<P: PointerEvent>(&mut self, id: WidgetId, event: &P) -> bool {
        let Some(mut widget) = self.lift_widget(id) else {
            return false;
        };
        let claimed = event.intercept(widget.as_mut(), id, self).await;
        self.restore_widget(id, widget);
        claimed
    }

    /// Offer `event` to `id` alone, and answer whether it claimed it.
    ///
    /// No walk: the event is not *raised* by `id` but handed to it, the way
    /// Python calls one method on one widget -- `control.activate(letter)`.
    /// Rust cannot call a method a widget's concrete type may or may not
    /// have, so a container that wants to ask "do this, if you can" asks it
    /// with an event, and a widget that does not know the event declines.
    /// An instance handler for the event's type is asked first, as for
    /// every other event.
    pub async fn deliver(&mut self, id: WidgetId, event: &dyn CustomEvent) -> bool {
        let kind = (event as &dyn Any).type_id();
        match self.instance_handler(id, kind) {
            Some(handler) => handler(self, event).await,
            None => self.offer_custom(id, event).await,
        }
    }

    /// Await `id`'s [`Widget::on_custom_event`]; false if it is busy.
    async fn offer_custom(&mut self, id: WidgetId, event: &dyn CustomEvent) -> bool {
        let Some(mut widget) = self.lift_widget(id) else {
            return false;
        };
        let claimed = widget.on_custom_event(id, self, event).await;
        self.restore_widget(id, widget);
        claimed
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
        if self.is_dim_modal
            && self.modal() == Some(id)
            && node
                .behaviour
                .as_ref()
                .is_none_or(|widget| widget.dims_beneath())
        {
            // The whole screen, whichever view it is asked through.
            surface.restyle_whole(&mut |style| Style { dim: true, ..style });
        }
        if node.has_shadow {
            paint_shadow(&frame, surface);
        }
        let mut own = surface.view(frame.x, frame.y, frame.width, frame.height);
        if let Some(widget) = &node.behaviour {
            widget.render_in_tree(id, self, &frame, &mut own);
        }
        for &child in &node.children {
            if let Some(widget) = &node.behaviour {
                widget.render_before_child(id, self, child, &mut own);
            }
            self.render_tree(child, &mut own);
        }
        if let Some(widget) = &node.behaviour {
            widget.render_after(&frame, &mut own);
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

    // -- emitting -----------------------------------------------------------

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
    /// running -- the one emitting, usually -- is busy, and offers only an
    /// assigned handler: [`Widget::emit`] is how it offers itself first.
    ///
    /// Python's walk ends at the application and its answer is part of the
    /// return value.  A widget's methods have the tree but not the
    /// application, so here the answer is the tree's: an event that reaches
    /// the root unclaimed is queued, and the application offers it to
    /// [`crate::Hooks::on_custom_event`] as soon as the current dispatch
    /// returns, before the next frame.  One from a widget outside the
    /// displayed tree is emitted into nothing, as Python's detached widget's
    /// is.
    pub async fn emit(&mut self, id: WidgetId, event: impl CustomEvent) -> bool {
        self.emit_shared(id, Rc::new(event)).await
    }

    /// [`Tree::emit`] starting at `id`'s parent: what a widget calls once it
    /// has declined its own event; see [`Widget::emit`].
    pub async fn emit_above(&mut self, id: WidgetId, event: impl CustomEvent) -> bool {
        let event: Rc<dyn CustomEvent> = Rc::new(event);
        match self.nodes[id].parent {
            Some(parent) => self.emit_shared(parent, event).await,
            None => {
                self.queue_if_displayed(id, event);
                false
            }
        }
    }

    async fn emit_shared(&mut self, id: WidgetId, event: Rc<dyn CustomEvent>) -> bool {
        let kind = (&*event as &dyn Any).type_id();
        let mut current = id;
        loop {
            let handler = self.nodes[current].handlers.get(&kind).cloned();
            let claimed = match handler {
                Some(handler) => handler(self, &*event).await,
                None => self.offer_custom(current, &*event).await,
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

    /// Emit `event` from `id` once the current dispatch has returned, if an
    /// application is running; otherwise drop it.
    ///
    /// Python's `self.spawn(self.emit(event))`, what a widget does when it
    /// has something to say from a method that is not a handler -- a desktop
    /// whose last window was closed by a plain call.  A spawned Rust task has
    /// no tree to emit on, so the tree keeps the event and the application
    /// emits it after the dispatch that queued it, before the next frame
    /// ([`Tree::emit_queued`]).
    pub fn emit_soon(&mut self, id: WidgetId, event: impl CustomEvent) {
        if self.waker().is_some() {
            self.soon.push((id, Rc::new(event)));
        }
    }

    /// Emit what [`Tree::emit_soon`] queued, oldest first, skipping a widget
    /// that has left the arena; answer whether there was anything.
    pub async fn emit_queued(&mut self) -> bool {
        let soon = std::mem::take(&mut self.soon);
        let any = !soon.is_empty();
        for (id, event) in soon {
            if self.nodes.contains_key(id) {
                self.emit_shared(id, event).await;
            }
        }
        any
    }

    /// The emitted events no widget claimed, oldest first, for the
    /// application.
    pub fn take_unclaimed(&mut self) -> Vec<Rc<dyn CustomEvent>> {
        std::mem::take(&mut self.unclaimed)
    }

    // -- commands -----------------------------------------------------------

    /// Say what the application's part in every command is: its key table,
    /// what its hooks run, and its veto.  [`crate::Application::new`] calls
    /// it; a tree with no application answers that the application handles
    /// nothing.
    pub fn set_application_commands(&mut self, commands: ApplicationCommands) {
        self.application_commands = commands;
    }

    /// The application's key table, as registered.
    pub fn application_keys(&self) -> &KeyTable {
        &self.application_commands.keys
    }

    /// The widget a command starts from: the one holding the keyboard.
    ///
    /// Asked the way [`Tree::dispatch_key`] asks it -- the focus path inside
    /// the modal, or inside the root -- so a command never starts somewhere a
    /// key could not have reached.  With nothing holding the keyboard it
    /// starts at the modal or the root itself.
    pub fn origin(&self) -> Option<WidgetId> {
        self.origin_from(None)
    }

    /// [`Tree::origin`], or `start` when there is one.
    ///
    /// `start` overrides all of that with a widget of the caller's choosing.
    /// A menu is the case it is for: while one is open it holds the input,
    /// so the question it asks -- *could Mkdir run?* -- is about the focus
    /// behind it.  Python's optional `start` argument, here a `_from` twin of
    /// each query.
    pub fn origin_from(&self, start: Option<WidgetId>) -> Option<WidgetId> {
        if start.is_some() {
            return start;
        }
        let scope = self.modal().or(self.root)?;
        Some(self.focus_path(scope).first().copied().unwrap_or(scope))
    }

    /// The origin and its ancestors, innermost first: where a command goes
    /// before it reaches the application.
    pub fn chain(&self) -> Vec<WidgetId> {
        self.chain_from(None)
    }

    /// [`Tree::chain`] from `start`; see [`Tree::origin_from`].
    pub fn chain_from(&self, start: Option<WidgetId>) -> Vec<WidgetId> {
        let mut chain = Vec::new();
        let mut current = self.origin_from(start);
        while let Some(id) = current {
            chain.push(id);
            current = self.nodes[id].parent;
        }
        chain
    }

    /// Whoever would run `command` now, or `None` if it is disabled.
    ///
    /// The nearest handler on [`Tree::chain`], then the application, decides:
    /// it runs the command unless its `enables` says no, and a no from it is
    /// final.  Asking further out would let a distant handler answer for a
    /// command the nearer one has just declared impossible here.  A widget
    /// whose own method is running cannot be asked, and does not veto.
    ///
    /// The widget is asked down [`Widget::base`], and any level may veto:
    /// Python's derived class inherits its base's `enables` unless it
    /// overrides it, and a Rust widget does not inherit its embedded base's
    /// methods, so a derived dialog would otherwise forget that Enter needs
    /// a default button.
    pub fn command_target(&self, command: &dyn Command) -> Option<Target> {
        self.command_target_from(command, None)
    }

    /// [`Tree::command_target`] from `start`; see [`Tree::origin_from`].
    pub fn command_target_from(
        &self,
        command: &dyn Command,
        start: Option<WidgetId>,
    ) -> Option<Target> {
        let kind = (command as &dyn Any).type_id();
        for id in self.chain_from(start) {
            let node = &self.nodes[id];
            if node.handlers.contains_key(&kind) || node.handles.contains(&kind) {
                let enabled = node.behaviour.as_ref().is_none_or(|widget| {
                    let mut level: Option<&dyn Widget> = Some(&**widget);
                    while let Some(current) = level {
                        if !current.enables(id, self, command) {
                            return false;
                        }
                        level = current.base();
                    }
                    true
                });
                return enabled.then_some(Target::Widget(id));
            }
        }
        let application = &self.application_commands;
        let handles = application
            .handles
            .iter()
            .any(|handled| handled.type_id == kind);
        (handles && (application.enables)(self, command)).then_some(Target::Application)
    }

    /// Whether `command` is a toggle that is on now, off now, or neither
    /// (`None`): asked of whoever would run it ([`Tree::command_target`]),
    /// through its [`Widget::checks`] or the application's
    /// [`crate::Hooks::checks`].  A disabled command is neither, and so is
    /// one whose widget is out of the tree while its own method runs.
    pub fn command_checked(&self, command: &dyn Command) -> Option<bool> {
        self.command_checked_from(command, None)
    }

    /// [`Tree::command_checked`] from `start`; see [`Tree::origin_from`].
    pub fn command_checked_from(
        &self,
        command: &dyn Command,
        start: Option<WidgetId>,
    ) -> Option<bool> {
        match self.command_target_from(command, start)? {
            Target::Application => (self.application_commands.checks)(self, command),
            Target::Widget(id) => {
                let mut level: Option<&dyn Widget> = Some(&**self.nodes[id].behaviour.as_ref()?);
                while let Some(current) = level {
                    if let Some(answer) = current.checks(id, self, command) {
                        return Some(answer);
                    }
                    level = current.base();
                }
                None
            }
        }
    }

    /// Whether asking for `command` now would run it.
    pub fn command_enabled(&self, command: &dyn Command) -> bool {
        self.command_target(command).is_some()
    }

    /// [`Tree::command_enabled`] from `start`; see [`Tree::origin_from`].
    pub fn command_enabled_from(&self, command: &dyn Command, start: Option<WidgetId>) -> bool {
        self.command_target_from(command, start).is_some()
    }

    /// Ask for `binding`'s command, as if its key had been pressed: what a
    /// key bar button and a menu item call.  False if the command is
    /// disabled or nobody claimed it.
    ///
    /// Emitted from [`Tree::origin`], so it walks the same chain
    /// [`Tree::command_target`] looked along; a handler returning false
    /// passes it outward as with any event.  One the application runs ends
    /// the walk unclaimed and is queued for its hooks, which hear it once the
    /// dispatch returns -- so it counts as claimed here, where Python has the
    /// application's own answer.
    pub async fn run_command(&mut self, binding: &Binding) -> bool {
        let Some(target) = self.command_target(&**binding) else {
            return false;
        };
        let event: Rc<dyn CustomEvent> = binding.clone();
        match self.origin() {
            Some(origin) => self.emit_shared(origin, event).await || target == Target::Application,
            // No tree at all: the application is the whole chain.
            None => {
                self.unclaimed.push(event);
                true
            }
        }
    }

    /// Every key that asks for a command right now, and the command it asks
    /// for: what a key bar shows.
    ///
    /// The tables along [`Tree::chain`], the nearest binding of a key
    /// winning -- and the application's own table last of all, since it is
    /// consulted before any widget's and so wins every tie.  **Ordered
    /// nearest first**, each table in its own declaration order and the
    /// application's after them all, which is the order a key bar shows a row
    /// of letters in -- the focused window's own before the desktop's.  While
    /// a modal is up the application's table is not consulted, and is not
    /// shown.
    pub fn bindings(&self) -> KeyTable {
        self.bindings_from(None)
    }

    /// [`Tree::bindings`] from `start`, which also shows the application's
    /// table under a modal: a caller naming the widget to ask from is asking
    /// about the focus behind the modal rather than inside it.
    pub fn bindings_from(&self, start: Option<WidgetId>) -> KeyTable {
        let mut found = KeyTable::new();
        for id in self.chain_from(start) {
            for (key, binding) in self.nodes[id].keys.iter() {
                if !found.contains_key(key) {
                    found.insert(key.clone(), binding.clone());
                }
            }
        }
        if self.modal().is_none() || start.is_some() {
            found.extend(
                self.application_commands
                    .keys
                    .iter()
                    .map(|(key, binding)| (key.clone(), binding.clone())),
            );
        }
        found
    }

    /// Run the command `id`'s key table binds `event` to, if any.
    ///
    /// False when the key is unbound here, when its command is disabled, and
    /// when nobody claimed it -- each of which leaves the key to `on_key` and
    /// to the widgets further out, exactly as an unbound key would be.
    async fn run_key(&mut self, id: WidgetId, event: &KeyEvent) -> bool {
        let Some(binding) = self.nodes[id].keys.get(&event.name()).cloned() else {
            return false;
        };
        self.run_command(&binding).await
    }

    /// Give `id` a handler of its own for `E`, shadowing its
    /// [`Widget::on_custom_event`] for that type.
    ///
    /// What a markup handler compiles to -- Python assigns a one-argument
    /// function onto the instance under the event's handler name.  Assigning
    /// again replaces it.
    ///
    /// The handler gets the tree as well as the event: Python's closes over
    /// its widget, which reaches everything; a Rust one closes over ids,
    /// which need the tree to mean anything.  It is asynchronous, as every
    /// handler is: it returns a [`Handled`], [`handled`] when it has nothing
    /// to await.  Python checks an assigned handler is `async def` when it is
    /// called; the closure's type checks it here.
    pub fn set_handler<E, F>(&mut self, id: WidgetId, handler: F)
    where
        E: CustomEvent,
        F: for<'a> Fn(&'a mut Tree, &'a E) -> Handled<'a> + 'static,
    {
        let handler: Handler = Rc::new(as_handler(move |tree, event| {
            match event.downcast_ref::<E>() {
                Some(event) => handler(tree, event),
                None => handled(false),
            }
        }));
        self.nodes[id].handlers.insert(TypeId::of::<E>(), handler);
    }

    // -- mounting -----------------------------------------------------------

    /// Whether `id` is part of the displayed tree: under the root, mounted by
    /// the walk that [`Tree::set_root`], [`Tree::add`] and [`Tree::remove`]
    /// drive.  Python's says "in a tree an application owns"; the tree with
    /// a root is what a Rust widget has of an application.
    pub fn is_mounted(&self, id: WidgetId) -> bool {
        self.nodes[id].mounted
    }

    /// Whether `id` takes typed text as a whole: what its
    /// [`Widget::edits_text`] said at insert, or else what the cell its
    /// [`Widget::edits_text_now`] handed over says now.  Read off the node,
    /// so it answers while the widget is out of the tree running a handler.
    pub fn edits_text(&self, id: WidgetId) -> bool {
        self.nodes
            .get(id)
            .is_some_and(|node| node.edits_text || node.edits_text_now.is_some_and(|now| now.get()))
    }

    /// Whether `id` casts a shadow: what its [`Widget::has_shadow`] said at
    /// insert, unless [`Tree::set_shadow`] said otherwise since.
    pub fn has_shadow(&self, id: WidgetId) -> bool {
        self.nodes.get(id).is_some_and(|node| node.has_shadow)
    }

    /// Make `id` cast a shadow, or not -- Python's `widget.shadow = True`
    /// on one instance.  Repaints.
    pub fn set_shadow(&mut self, id: WidgetId, has_shadow: bool) {
        if let Some(node) = self.nodes.get_mut(id) {
            node.has_shadow = has_shadow;
            self.invalidate();
        }
    }

    /// Mount this subtree, then let the tree settle the focus.
    ///
    /// Two steps rather than one because a modal only knows what it can focus
    /// once its children are mounted, and because a mount handler that
    /// focuses something itself should not then be overruled by a default.
    fn mount(&mut self, id: WidgetId) {
        if self.nodes[id].mounted {
            return;
        }
        self.mount_tree(id);
        self.claim_focus();
    }

    /// Mount `id` and then everything under it.
    ///
    /// Parents first, so a child's handler finds every ancestor already
    /// mounted, and depth-first in child order so the tree is visited in
    /// the order it is written.  A modal is registered *before* its own
    /// handler runs, so the handler already sees it holding the input.
    fn mount_tree(&mut self, id: WidgetId) {
        if self.nodes[id].mounted {
            return;
        }
        self.nodes[id].mounted = true;
        if self.nodes[id].geometry.modal.get_untracked() {
            let restore = self.focused.get_untracked();
            self.modal_changes += 1;
            // Whatever held the mouse is behind the modal now, unless it is
            // inside it.
            if self.mouse_capture.is_some() && !self.holds(id, self.mouse_capture) {
                self.mouse_capture = None;
            }
            self.modals.push((id, restore));
        }
        self.with_widget(id, |widget, tree| widget.mounted(id, tree));
        for child in self.nodes[id].children.clone() {
            self.mount_tree(child);
        }
    }

    /// Unmount everything under `id` and then `id` itself.
    ///
    /// The mirror of mounting: children first, so a child is taken apart
    /// while its parent is still whole, and the widget's own handler runs
    /// before its effects are disposed rather than after.
    fn unmount(&mut self, id: WidgetId) {
        if !self.nodes[id].mounted {
            return;
        }
        for child in self.nodes[id].children.clone().into_iter().rev() {
            self.unmount(child);
        }
        self.with_widget(id, |widget, tree| widget.unmounting(id, tree));
        self.dispose_effects(id);
        self.nodes[id].mounted = false;
        if self.mouse_capture == Some(id) {
            self.mouse_capture = None;
        }
        // Last, and while the widget is still attached: releasing the input
        // is the final thing a modal does, and the focus it hands back has to
        // be reachable.
        if self.nodes[id].geometry.modal.get_untracked() {
            self.pop_modal(id);
        }
    }

    /// Run `reaction` now and whenever what it reads changes, for as long as
    /// `id` stays mounted: unmounting disposes it.
    ///
    /// Python registers an effect on any object and `dispose_effects(obj)`
    /// stops them; a Rust effect belongs to no object, so the tree keeps the
    /// list per widget.  An effect is eager, so one whose expression stops
    /// making sense -- reading the parent's width after the widget was
    /// detached -- is queued by the very write that broke it and fails at
    /// the next flush; disposing it on the way out is what stops that.  So a
    /// widget that can be removed and put back registers its effects in
    /// [`Widget::mounted`], not where it is made.
    pub fn effect(&mut self, id: WidgetId, reaction: impl Fn() + 'static) -> Effect {
        let effect = effect(reaction);
        self.nodes[id].effects.push(effect);
        effect
    }

    /// Stop every effect registered on `id` with [`Tree::effect`], and
    /// return how many there were.  Cleared as well, so a widget put back to
    /// work registers a fresh set rather than accumulating dead ones.
    pub fn dispose_effects(&mut self, id: WidgetId) -> usize {
        let effects = std::mem::take(&mut self.nodes[id].effects);
        for effect in &effects {
            effect.dispose();
        }
        effects.len()
    }

    // -- modal and overlay --------------------------------------------------

    /// The widget holding all input, or `None`.  The innermost, if nested.
    ///
    /// Maintained by the mount walks rather than by a caller: a widget whose
    /// [`Geometry::modal`] is set claims the input when it is mounted and
    /// releases it when it is unmounted, so every route out of the tree --
    /// [`Tree::remove`], a replaced root, an ancestor going with it -- gives
    /// the input back without anybody remembering to.
    pub fn modal(&self) -> Option<WidgetId> {
        self.modals.last().map(|(modal, _)| *modal)
    }

    /// Put `id` on top of everything, and return it.
    ///
    /// The last child of the root: rendering walks children forwards and
    /// hit-testing backwards, so last is on top and asked first.  Closing it
    /// is `tree.remove(root, id)`, which unmounts the subtree, disposes its
    /// effects, releases the input if it was modal and hands the focus back
    /// to whatever had it.  Panics without a root, as Python raises.
    pub fn overlay(&mut self, id: WidgetId) -> WidgetId {
        let root = self.root.expect("no root widget to put an overlay on");
        self.add(root, id);
        id
    }

    /// How many times a modal has opened or closed.
    ///
    /// Something else is under the pointer each time, so a press before it
    /// and one after it are not two clicks on one thing: the application
    /// forgets its run of clicks when this has moved.  Python's application
    /// resets its tracker from the modal push and pop themselves; here those
    /// are the tree's, and the tree does not reach the application.
    pub fn modal_changes(&self) -> u64 {
        self.modal_changes
    }

    /// Called by the unmount walk.  Hands the focus back if it was on top.
    ///
    /// A modal that is not the top one -- removed out of order, or carried
    /// off with an ancestor -- simply leaves the stack: the focus belongs to
    /// whatever is still holding the input, not to the thing behind it.
    fn pop_modal(&mut self, id: WidgetId) {
        self.modal_changes += 1;
        let Some(index) = self.modals.iter().position(|(held, _)| *held == id) else {
            return;
        };
        let (_, restore) = self.modals.remove(index);
        if index == self.modals.len() {
            self.set_focused(None);
            if let Some(restore) = restore
                && self.nodes.get(restore).is_some_and(|node| node.mounted)
            {
                self.focus(restore);
            }
        }
    }

    /// Put the focus inside the active modal, if it is not there already.
    ///
    /// Run once a subtree has finished mounting, so a modal is choosing from
    /// children that exist.  A modal with nothing focusable in it takes the
    /// focus away rather than leaving it outside, where it would keep a
    /// widget the user can no longer reach looking like the live one.
    fn claim_focus(&self) {
        let Some(modal) = self.modal() else {
            return;
        };
        let focused = self.focused.get_untracked();
        if focused.is_some() && self.holds(modal, focused) {
            return;
        }
        self.set_focused(self.focusable(modal).first().copied());
    }

    // -- work that outlives a handler --------------------------------------

    /// Run `work` beside the event loop, so that it may wait for input; see
    /// [`crate::tasks`].
    ///
    /// The shorthand a widget reaches for, because the thing most likely to
    /// need it is a widget opening a dialog: a handler that *awaits* one holds
    /// the event queue's only consumer, so the dialog is never painted and
    /// the key that would dismiss it is never dispatched.  Spawning the work
    /// instead lets the handler return and the frame appear.  Refused while
    /// the application is not running -- Python's `RuntimeError`.
    pub fn spawn<F>(&mut self, work: F) -> Result<tokio::task::JoinHandle<F::Output>, SpawnError>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        self.tasks.spawn(work)
    }

    /// The work [`Tree::spawn`] started: how much is still pending, and the
    /// application's way to start and stop accepting it.
    pub fn tasks(&mut self) -> &mut Tasks {
        &mut self.tasks
    }

    /// Every callback [`Tree::call_every`] runs: a shared handle, so an
    /// effect can hold it without the tree.
    pub fn repeats(&self) -> Repeats {
        self.repeats.clone()
    }

    /// Await `callback` every `period`, inside a batch, until the returned
    /// [`Repeat`] is cancelled or the application stops; see
    /// [`Repeats::call_every`].
    pub fn call_every<F>(&self, period: std::time::Duration, callback: F) -> Repeat
    where
        F: for<'a> Fn(&'a mut Tree) -> TickFuture<'a> + 'static,
    {
        self.repeats.call_every(period, callback)
    }

    /// How spawned work reaches the tree while the application runs; see
    /// [`Tasks::waker`].  `None` when nothing runs.
    pub fn waker(&self) -> Option<Waker> {
        self.tasks.waker()
    }

    // -- focus --------------------------------------------------------------

    /// The widget keys are sent to, or `None` while nothing holds the
    /// keyboard.
    pub fn focused(&self) -> Option<WidgetId> {
        self.focused.get()
    }

    /// [`Tree::focused`] as a handle a binding can hold, which it cannot hold
    /// the tree: `label.selected` follows whether its link has the keyboard
    /// with `move || link.get().is_some() && link.get() == focus.get()`.
    /// Read-only -- the focus moves through [`Tree::focus`] and
    /// [`Tree::set_focused`], which keep every widget's `:focused` in step.
    pub fn focus_cell(&self) -> Computed<Option<WidgetId>> {
        self.focus_cell
    }

    /// Point the keyboard at `id`, or at nothing.  Unpoliced, as assigning
    /// Python's `app.focused` is: [`Tree::focus`] is the door with the
    /// checks on it, and delivery re-checks what it needs anyway.
    pub fn set_focused(&self, id: Option<WidgetId>) {
        let previous = self.focused.get_untracked();
        if previous == id {
            return;
        }
        if let Some(node) = previous.and_then(|previous| self.nodes.get(previous)) {
            node.geometry.focused.set(false);
        }
        if let Some(node) = id.and_then(|id| self.nodes.get(id)) {
            node.geometry.focused.set(true);
        }
        self.focused.set(id);
        self.focused_geometry.set(
            id.and_then(|id| self.nodes.get(id))
                .map(|node| node.geometry),
        );
    }

    // -- hover --------------------------------------------------------------

    /// The innermost widget under the mouse pointer, or `None`.  Moved by
    /// the application on every report of the pointer's position -- a plain
    /// motion, which reaches no widget, and a press -- so
    /// [`Geometry::hovered`] and the `:hovered` state follow it the way
    /// `:focused` follows the keyboard.  Kept on the tree, where Python keeps
    /// it on the application, for the reason the focus is.
    pub fn hovered(&self) -> Option<WidgetId> {
        self.hovered.get()
    }

    /// The modifier keys held down right now: Python's
    /// `Application.modifiers`, the tree's because a widget reaches only the
    /// tree.
    ///
    /// Moved only by a [`crate::ModifiersEvent`], which only a terminal
    /// speaking the kitty keyboard protocol sends, so elsewhere it is always
    /// empty.  Reactive, so a key bar reading it while it paints swaps its
    /// row while Alt is held and swaps it back on the release.
    pub fn modifiers(&self) -> Modifiers {
        self.modifiers.get()
    }

    /// The keys of a chord pressed so far -- `"ctrl+k"` after Ctrl+K, when
    /// some table on the way to the focus binds a chord beginning with it --
    /// or empty: Python's `Application.chord`, the tree's because a widget
    /// reaches only the tree.
    ///
    /// The next key completes the chord or abandons it, and is swallowed
    /// either way, as WordStar's was.  Reactive, so whatever shows that a
    /// chord is pending (an editor's info line, through
    /// [`Geometry::tree_chord`]) follows it.
    pub fn chord(&self) -> String {
        self.chord.get()
    }

    /// The tables a key is looked up in, in the order it is: the
    /// application's (not past a modal), then the focus path's, nearest
    /// first.
    fn key_tables(&self) -> Vec<&KeyTable> {
        let mut tables = Vec::new();
        if self.modal().is_none() {
            tables.push(&self.application_commands.keys);
        }
        if let Some(scope) = self.modal().or(self.root()) {
            let mut path = self.focus_path(scope);
            if path.is_empty() {
                path.push(scope);
            }
            tables.extend(path.into_iter().map(|id| &*self.nodes[id].keys));
        }
        tables
    }

    /// A key that begins, continues or ends a chord; false for any other.
    ///
    /// A key completing a chord runs the first binding of it found where a
    /// key is looked up ([`Tree::run_command`]).  One that neither completes
    /// nor continues the chord held is swallowed with it -- it was typed as
    /// the chord's second key, not as text.  Only the tables on the current
    /// path count, so Ctrl+K is held for an editor's chords and still
    /// reaches a program in the console.  The application calls it before
    /// any table or `on_key` sees the key.
    pub async fn chord_key(&mut self, event: &KeyEvent) -> bool {
        let name = event.name();
        if name.is_empty() {
            return false;
        }
        let held = self.chord.get_untracked();
        let sequence = if held.is_empty() {
            name.clone()
        } else {
            format!("{held} {name}")
        };
        if !held.is_empty() {
            self.chord.set(String::new());
            let binding = self
                .key_tables()
                .into_iter()
                .find_map(|table| table.get(&sequence).cloned());
            if let Some(binding) = binding {
                self.run_command(&binding).await;
                return true;
            }
        }
        if self
            .key_tables()
            .into_iter()
            .any(|table| chord_prefixes(table).contains(&sequence))
        {
            self.chord.set(sequence);
            return true;
        }
        sequence != name
    }

    /// Say what is held: the application's, on a [`crate::ModifiersEvent`].
    pub fn set_modifiers(&self, held: Modifiers) {
        if self.modifiers.get_untracked() != held {
            self.modifiers.set(held);
        }
    }

    /// Point the hover at `id`, or at nothing.  Unpoliced, as
    /// [`Tree::set_focused`] is.
    pub fn set_hovered(&self, id: Option<WidgetId>) {
        if self.hovered.get_untracked() == id {
            return;
        }
        self.hovered.set(id);
        self.hovered_geometry.set(
            id.and_then(|id| self.nodes.get(id))
                .map(|node| node.geometry),
        );
    }

    /// The innermost widget at `x`, `y` -- in the coordinates of `id`'s
    /// parent, the ones its own `x` and `y` are in.
    ///
    /// The hit test [`Tree::dispatch_mouse`] makes, as a question rather than
    /// a delivery: topmost child first, skipping what is invisible or
    /// [`Geometry::inert`], and answering `id` itself when no child is
    /// there.  `None` if the point is not inside `id` at all.
    pub fn widget_at(&self, id: WidgetId, x: i32, y: i32) -> Option<WidgetId> {
        let node = &self.nodes[id];
        let frame = node.geometry.frame();
        if !frame.visible || node.geometry.inert.get_untracked() || !frame.contains(x, y) {
            return None;
        }
        let (x, y) = (x - frame.x, y - frame.y);
        node.children
            .iter()
            .rev()
            .find_map(|&child| self.widget_at(child, x, y))
            .or(Some(id))
    }

    /// Give `id` the keyboard.  False if it cannot have it.
    ///
    /// It must be [`Geometry::can_focus`], visible, not
    /// [`Geometry::inert`], under the root, and inside the active modal if
    /// there is one.  Under the root rather than
    /// mounted, as Python asks for an application rather than the flag: a
    /// mount handler runs before its children are mounted, and may focus
    /// one of them.  Whether it is *reachable* -- inside a
    /// container that is itself visible -- is not asked here but at
    /// delivery, in [`Tree::dispatch_key`], so that hiding a container does
    /// not have to chase the focus that happens to be inside it.
    pub fn focus(&self, id: WidgetId) -> bool {
        let node = &self.nodes[id];
        if !self.root.is_some_and(|root| self.holds(root, Some(id)))
            || !node.geometry.can_focus.get_untracked()
            || !node.geometry.visible.get_untracked()
            || node.geometry.inert.get_untracked()
        {
            return false;
        }
        if let Some(modal) = self.modal()
            && !self.holds(modal, Some(id))
        {
            return false;
        }
        self.set_focused(Some(id));
        true
    }

    /// The tab order of `id`'s subtree: visible, focusable, in tree order.
    ///
    /// Pre-order, so a container that can take focus itself comes before the
    /// children it contains.  Scoped to a subtree because that is what a
    /// modal needs -- it runs the same walk over itself and nothing outside
    /// it is reachable.
    pub fn focusable(&self, id: WidgetId) -> Vec<WidgetId> {
        let mut order = Vec::new();
        self.collect_focusable(id, &mut order);
        match self.nodes[id].behaviour.as_deref() {
            Some(widget) => widget.focus_order(order),
            None => order,
        }
    }

    fn collect_focusable(&self, id: WidgetId, order: &mut Vec<WidgetId>) {
        let node = &self.nodes[id];
        if !node.geometry.visible.get_untracked() || node.geometry.inert.get_untracked() {
            return;
        }
        if node.geometry.can_focus.get_untracked() {
            order.push(id);
        }
        for &child in &node.children {
            self.collect_focusable(child, order);
        }
    }

    /// Move the focus along the tab order, wrapping, and return the new
    /// holder.
    ///
    /// The order is the root's [`Tree::focusable`], or the active modal's,
    /// which is the whole of what makes a dialog's Tab stay inside the
    /// dialog.  Taken fresh each time rather than kept, because the tree is
    /// reactive and a cached order would be wrong the moment a widget is
    /// added, hidden or disabled.  A focus no longer in the order -- the
    /// widget was hidden, or removed -- does not stop the move: the search
    /// starts from the end it came from.
    pub fn focus_next(&self, reverse: bool) -> Option<WidgetId> {
        let order = self
            .modal()
            .or(self.root)
            .map(|scope| self.focusable(scope))
            .unwrap_or_default();
        if order.is_empty() {
            return None;
        }
        let focused = self.focused.get_untracked();
        let index = match order.iter().position(|&id| Some(id) == focused) {
            Some(index) if reverse => index + order.len() - 1,
            Some(index) => index + 1,
            None if reverse => order.len() - 1,
            None => 0,
        };
        let next = order[index % order.len()];
        self.set_focused(Some(next));
        Some(next)
    }

    /// The focused widget and its ancestors up to `scope`, innermost first.
    ///
    /// Empty if the focus is outside `scope` or behind something invisible
    /// or [`Geometry::inert`], which is the eligibility test [`Tree::dispatch_key`] makes at delivery
    /// time rather than when the focus was set.
    pub fn focus_path(&self, scope: WidgetId) -> Vec<WidgetId> {
        let mut path = Vec::new();
        let mut current = self.focused.get_untracked();
        while let Some(id) = current {
            let Some(node) = self.nodes.get(id) else {
                return Vec::new();
            };
            if !node.geometry.visible.get_untracked() || node.geometry.inert.get_untracked() {
                return Vec::new();
            }
            path.push(id);
            if id == scope {
                return path;
            }
            current = node.parent;
        }
        Vec::new()
    }

    /// Where `id` wants the terminal's cursor, in its own coordinates; see
    /// [`Widget::cursor_position`].  `None` while one of its methods runs.
    pub fn cursor_position(&self, id: WidgetId) -> Option<(i32, i32)> {
        self.nodes[id].behaviour.as_ref()?.cursor_position()
    }

    /// Offer a key to the focused widget under `id`, then up to `id`.
    ///
    /// The same walk [`Tree::emit`] makes, starting where the keyboard
    /// is rather than where the event was raised -- so an unhandled key
    /// reaches the container that holds the focused widget, and a container
    /// can carry the bindings its children share.
    ///
    /// At each widget its key table is consulted first: a bound key whose
    /// command runs is claimed, and one whose command is disabled carries on
    /// to [`Widget::on_key`] as an unbound key would.
    ///
    /// With nothing focused, or with the focus outside `id` or behind
    /// something invisible, `id` alone is offered the key.  That is
    /// deliberately *not* touring every descendant until one claims it: a
    /// key belongs to whatever holds the keyboard.
    /// Offer a paste to the focused widget under `id`, then up to `id` --
    /// [`Tree::dispatch_key`]'s walk, for text rather than a key.
    pub async fn dispatch_paste(&mut self, id: WidgetId, event: &PasteEvent) -> bool {
        let mut path = self.focus_path(id);
        if path.is_empty() {
            path.push(id);
        }
        for widget in path {
            let Some(mut lifted) = self.lift_widget(widget) else {
                continue;
            };
            let claimed = lifted.on_paste(widget, self, event).await;
            self.restore_widget(widget, lifted);
            if claimed {
                return true;
            }
        }
        false
    }

    /// Offer a key's release to the focused widget alone: no key table, no
    /// walk up, since a release means something only to whoever took the
    /// press.  Inside the modal, as a key would be, so a dialog that opened
    /// between press and release does not hand it to what is under.  An
    /// instance handler for [`KeyReleaseEvent`] is asked instead, as for a
    /// key.
    pub async fn dispatch_key_release(&mut self, event: &KeyReleaseEvent) -> bool {
        let Some(focused) = self.focused() else {
            return false;
        };
        if !self.nodes.contains_key(focused) {
            return false;
        }
        if let Some(modal) = self.modal()
            && !self.holds(modal, Some(focused))
        {
            return false;
        }
        if let Some(handler) = self.instance_handler(focused, TypeId::of::<KeyReleaseEvent>()) {
            return handler(self, event).await;
        }
        let Some(mut widget) = self.lift_widget(focused) else {
            return false;
        };
        let claimed = widget.on_key_release(focused, self, event).await;
        self.restore_widget(focused, widget);
        claimed
    }

    pub async fn dispatch_key(&mut self, id: WidgetId, event: &KeyEvent) -> bool {
        let mut path = self.focus_path(id);
        if path.is_empty() {
            path.push(id);
        }
        for widget in path {
            if self.intercept_key(widget, event).await
                || self.run_key(widget, event).await
                || self.offer_key(widget, event).await
            {
                return true;
            }
        }
        false
    }

    /// Offer a mouse action to the child under the pointer, then to `id`.
    ///
    /// `event` arrives in the parent's coordinates -- the same ones `id`'s
    /// `x` and `y` are in -- and is shifted into `id`'s own before going any
    /// further, so [`Widget::on_mouse_click`] always sees a position relative to
    /// the widget handling it.
    ///
    /// Boxed rather than `async fn`, being recursive.
    pub fn dispatch_mouse<'a, P: PointerEvent>(
        &'a mut self,
        id: WidgetId,
        event: &'a P,
    ) -> Handled<'a> {
        Box::pin(async move {
            let geometry = self.nodes[id].geometry;
            let local = event.translated(-geometry.x.get(), -geometry.y.get());
            if self.intercept_mouse(id, &local).await {
                return true;
            }
            for child in self.nodes[id].children.clone().into_iter().rev() {
                let child_geometry = self.nodes[child].geometry;
                let frame = child_geometry.frame();
                if frame.visible
                    && !child_geometry.inert.get_untracked()
                    && frame.contains(local.mouse().x, local.mouse().y)
                    && self.dispatch_mouse(child, &local).await
                {
                    return true;
                }
            }
            self.offer_mouse(id, &local).await
        })
    }
}

/// A mouse action routed by position: a plain [`MouseClickEvent`], or a
/// refinement of one, [`DoubleClickEvent`].
///
/// Python's dispatch walk looks the handler up under `event.handler`, which
/// is what makes a double-click reach `on_double_click` and nothing else; a
/// Rust walk cannot look a method up by name, so the event says which handler
/// it is offered to.  Everything else -- the inward shift, the hit test, the
/// modal reroute -- is one walk for both.
pub trait PointerEvent: CustomEvent {
    /// The press this is, or completes.
    fn mouse(&self) -> &MouseClickEvent;

    /// The same event, moved, and still of its own kind.
    fn translated(&self, dx: i32, dy: i32) -> Self
    where
        Self: Sized;

    /// Hand it to the widget's handler for its kind.
    fn offer<'a>(
        &'a self,
        widget: &'a mut dyn Widget,
        id: WidgetId,
        tree: &'a mut Tree,
    ) -> Handled<'a>;

    /// Hand it to the widget's handler for its kind that runs before the
    /// children ([`Widget::intercept_mouse_click`]).
    fn intercept<'a>(
        &'a self,
        widget: &'a mut dyn Widget,
        id: WidgetId,
        tree: &'a mut Tree,
    ) -> Handled<'a>;
}

impl PointerEvent for MouseClickEvent {
    fn mouse(&self) -> &MouseClickEvent {
        self
    }

    fn translated(&self, dx: i32, dy: i32) -> MouseClickEvent {
        MouseClickEvent::translated(self, dx, dy)
    }

    fn offer<'a>(
        &'a self,
        widget: &'a mut dyn Widget,
        id: WidgetId,
        tree: &'a mut Tree,
    ) -> Handled<'a> {
        widget.on_mouse_click(id, tree, self)
    }

    fn intercept<'a>(
        &'a self,
        widget: &'a mut dyn Widget,
        id: WidgetId,
        tree: &'a mut Tree,
    ) -> Handled<'a> {
        widget.intercept_mouse_click(id, tree, self)
    }
}

impl PointerEvent for DoubleClickEvent {
    fn mouse(&self) -> &MouseClickEvent {
        &self.0
    }

    fn translated(&self, dx: i32, dy: i32) -> DoubleClickEvent {
        DoubleClickEvent::translated(self, dx, dy)
    }

    fn offer<'a>(
        &'a self,
        widget: &'a mut dyn Widget,
        id: WidgetId,
        tree: &'a mut Tree,
    ) -> Handled<'a> {
        widget.on_double_click(id, tree, self)
    }

    fn intercept<'a>(
        &'a self,
        widget: &'a mut dyn Widget,
        id: WidgetId,
        tree: &'a mut Tree,
    ) -> Handled<'a> {
        widget.intercept_double_click(id, tree, self)
    }
}

#[cfg(test)]
mod tests {
    use super::{GEOMETRY_FIELDS, Geometry};

    /// A type as its last path segments: `core::option::Option<x::Geometry>`
    /// and `::std::option::Option<::navkit::widget::Geometry>` both become
    /// `Option<Geometry>`.
    fn short(type_name: &str) -> String {
        let mut short = String::new();
        let mut word = String::new();
        for char in type_name.chars() {
            if matches!(char, '<' | '>' | ',' | ' ') {
                short.push_str(word.rsplit("::").next().unwrap_or(""));
                short.push(char);
                word.clear();
            } else {
                word.push(char);
            }
        }
        short.push_str(word.rsplit("::").next().unwrap_or(""));
        short
    }

    /// The field table and the struct must not drift apart: destructuring
    /// every field, private ones included, means a new field does not compile
    /// here until it is placed, and each public reactive one is held to its
    /// row by name, kind and type.
    #[test]
    fn the_field_table_describes_the_struct() {
        let Geometry {
            x,
            y,
            width,
            height,
            visible,
            can_focus,
            modal,
            disabled,
            inert,
            focus_within,
            hovered,
            focused: _,
            parent,
            name,
            classes,
            inline_style,
            stylesheet,
            effective_stylesheet,
            tree_stylesheet: _,
            tree_glyphs: _,
            tree_focused: _,
            tree_chord: _,
            style_declarations,
            style,
            type_names: _,
            states: _,
            parts: _,
            part_styles: _,
        } = Geometry::new(Default::default());
        let actual = [
            ("x", std::any::type_name_of_val(&x)),
            ("y", std::any::type_name_of_val(&y)),
            ("width", std::any::type_name_of_val(&width)),
            ("height", std::any::type_name_of_val(&height)),
            ("visible", std::any::type_name_of_val(&visible)),
            ("can_focus", std::any::type_name_of_val(&can_focus)),
            ("modal", std::any::type_name_of_val(&modal)),
            ("disabled", std::any::type_name_of_val(&disabled)),
            ("inert", std::any::type_name_of_val(&inert)),
            ("focus_within", std::any::type_name_of_val(&focus_within)),
            ("hovered", std::any::type_name_of_val(&hovered)),
            ("parent", std::any::type_name_of_val(&parent)),
            ("name", std::any::type_name_of_val(&name)),
            ("classes", std::any::type_name_of_val(&classes)),
            ("inline_style", std::any::type_name_of_val(&inline_style)),
            ("stylesheet", std::any::type_name_of_val(&stylesheet)),
            (
                "effective_stylesheet",
                std::any::type_name_of_val(&effective_stylesheet),
            ),
            (
                "style_declarations",
                std::any::type_name_of_val(&style_declarations),
            ),
            ("style", std::any::type_name_of_val(&style)),
        ];
        assert_eq!(actual.len(), GEOMETRY_FIELDS.len());
        for (field, (name, type_name)) in GEOMETRY_FIELDS.iter().zip(actual) {
            assert_eq!(field.name, name);
            let wrapper = if field.is_computed {
                "Computed"
            } else {
                "Reactive"
            };
            assert_eq!(
                short(type_name),
                format!("{wrapper}<{}>", short(field.type_name)),
                "{name}"
            );
        }
    }
}
