//! What every layout container has in common: it places its children.
//!
//! Every container in the tree used to place its children by arithmetic in
//! the markup -- `width: parent.width / 2` beside `x: parent.width / 2`, a
//! `button_row` property centring buttons eleven columns at a time.  A layout
//! says *how* the children are arranged instead, and works the numbers out
//! itself.
//!
//! **A child says how much room it wants with a style hint**, read off the
//! child by the layout it sits in -- CSS's `flex-grow` and `flex-basis`, not a
//! list of track sizes on the container:
//!
//! ```text
//! HorizontalLayout:
//!     Label:
//!         style:
//!             basis: 12
//!             grow: 0
//!     InputLine:
//! ```
//!
//! `basis` is the cells a child asks for along the layout's axis, `grow` its
//! weight in whatever is left over, and `grow` defaults to 1, so a child that
//! says nothing shares the space equally with its siblings.  The two are
//! [`StyleProperty`] declarations, and that bends the rule a sheet otherwise
//! keeps -- a declaration names a property *the widget it lands on*
//! interprets -- because here the child carries it and the parent reads it.
//! It is the one spelling in which a sheet rule (`Dialog Button { basis: 11;
//! grow: 0 }`) can say it for a whole class of children at once.
//!
//! **Arranging is an effect, not the `layout()` cascade.**  A markup parent
//! does not cascade [`Widget::layout`], so a resize reaches a layout as a
//! changed `width` and never as a call.  The effect reads the layout's size,
//! its own knobs, and every child's `visible` and hints, so restyling a child
//! or hiding one re-arranges the rest with nobody asking.  The children list
//! is not reactive, so [`Widget::children_changed`] asks by hand.
//!
//! **One difference from Python**: an effect cannot hold the tree, so the
//! effect assigns each child's rectangle directly -- a side carrying a
//! binding stepped around -- where Python calls the child's `layout()`.
//! [`Widget::layout`] (a cascading parent, or the application's resize) and
//! [`Widget::children_changed`] have the tree and do call it.  Every widget
//! here re-fits its own children from its own size, so the two agree.
//!
//! **The geometry a layout assigns is navigated**: the layout writes it on
//! every pass, so a child's markup must not bind it.  A side that carries a
//! binding anyway is stepped around, the way [`Tree::default_layout`] steps
//! around one, which is also what lets a child keep a bound size across the
//! layout's cross axis.  **A hidden child gets no slot**, and no spacing
//! either, and its geometry is left as it was.
//!
//! Python's subclasses override `plan`; here a concrete layout hands its
//! [`Layout`] core a [`Plan`].

use std::cell::RefCell;
use std::rc::Rc;

use navkit::reactive::{Reactive, untracked};
use navkit::stylesheet::{StyleProperty, Value};
use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};

/// One child's rectangle, in the layout's coordinates: x, y, width, height.
pub type Rect = (i32, i32, i32, i32);

/// The cells a child asks for along its layout's axis -- and a docked
/// child's thickness.  Read off the *child*.
pub const BASIS: StyleProperty = StyleProperty::number("basis", 0);

/// A child's weight in the space its layout has left once every basis is
/// granted.  Read off the *child*; 0 keeps it at its basis.
pub const GROW: StyleProperty = StyleProperty::number("grow", 1);

/// Where a linear layout puts its children when none of them grows.
pub const JUSTIFY: [&str; 3] = ["start", "center", "end"];

/// A numeric hint on a child, as an `i32`.
pub fn hint(child: &Geometry, property: &StyleProperty) -> i32 {
    match child.property(property) {
        Value::Number(number) => i32::try_from(number).unwrap_or(i32::MAX),
        _ => 0,
    }
}

/// Share `total` cells between children asking for `bases` and `grows`.
///
/// The bases are granted first, in order, and a child that no longer fits is
/// clamped -- later children shrink to nothing rather than earlier ones being
/// squeezed.  What is left is split by `grow` weight in floor shares, and the
/// cells the floors lose go one each to the **trailing** growing children,
/// which is exactly `W / 2` and `W - W / 2` for two equal ones: the
/// arithmetic the file manager's panels were written in.
pub fn distribute(total: i32, bases: &[i32], grows: &[i32], spacing: i32) -> Vec<i32> {
    let gaps = spacing.max(0) * (bases.len() as i32 - 1).max(0);
    let mut remaining = (total - gaps).max(0);
    let mut sizes: Vec<i32> = bases
        .iter()
        .map(|&base| {
            let size = base.max(0).min(remaining);
            remaining -= size;
            size
        })
        .collect();
    let weight: i32 = grows.iter().map(|&grow| grow.max(0)).sum();
    if weight > 0 && remaining > 0 {
        let mut shares: Vec<i32> = grows
            .iter()
            .map(|&grow| remaining * grow.max(0) / weight)
            .collect();
        let mut left = remaining - shares.iter().sum::<i32>();
        for index in (0..grows.len()).rev() {
            if left == 0 {
                break;
            }
            if grows[index] > 0 {
                shares[index] += 1;
                left -= 1;
            }
        }
        for (size, share) in sizes.iter_mut().zip(shares) {
            *size += share;
        }
    }
    sizes
}

/// What a layout says: the rectangle each of its visible children gets.
pub trait Plan {
    /// `children` are the visible ones, in order; `None` leaves a child
    /// alone.  Runs inside the layout's effect, so whatever it reads -- the
    /// layout's knobs, a child's hints -- is what re-arranges.
    fn plan(&self, width: i32, height: i32, children: &[Geometry]) -> Vec<Option<Rect>>;
}

/// The plain `Layout`'s plan: nothing placed.
struct Nothing;

impl Plan for Nothing {
    fn plan(&self, _width: i32, _height: i32, children: &[Geometry]) -> Vec<Option<Rect>> {
        vec![None; children.len()]
    }
}

/// Children one after another along an axis, filling the other one: what
/// Python's `LinearLayout` says, which `HorizontalLayout` and
/// `VerticalLayout` hand their [`Layout`].
pub struct LinearPlan {
    pub horizontal: bool,
    /// Empty cells between two visible children.
    pub spacing: Reactive<i32>,
    /// `start`, `center` or `end`: where the children sit when they do not
    /// fill the axis, which is only ever when none of them grows.
    pub justify: Reactive<String>,
}

impl Plan for LinearPlan {
    /// # Panics
    ///
    /// On a `justify` outside [`JUSTIFY`], as Python raises `ValueError`.
    fn plan(&self, width: i32, height: i32, children: &[Geometry]) -> Vec<Option<Rect>> {
        let justify = self.justify.get();
        assert!(
            JUSTIFY.contains(&justify.as_str()),
            "justify is {justify:?}; it takes {}",
            JUSTIFY.join(", ")
        );
        let (along, across) = if self.horizontal {
            (width, height)
        } else {
            (height, width)
        };
        let spacing = self.spacing.get().max(0);
        let bases: Vec<i32> = children.iter().map(|child| hint(child, &BASIS)).collect();
        let grows: Vec<i32> = children.iter().map(|child| hint(child, &GROW)).collect();
        let sizes = distribute(along, &bases, &grows, spacing);
        let used = sizes.iter().sum::<i32>() + spacing * (sizes.len() as i32 - 1).max(0);
        let free = (along - used).max(0);
        let mut position = match justify.as_str() {
            "center" => free / 2,
            "end" => free,
            _ => 0,
        };
        sizes
            .into_iter()
            .map(|size| {
                let rect = if self.horizontal {
                    (position, 0, size, across)
                } else {
                    (0, position, across, size)
                };
                position += size + spacing;
                Some(rect)
            })
            .collect()
    }
}

/// The core every layout container embeds: its children, its [`Plan`], and
/// the effect that keeps them arranged.  Also a widget of its own, Python's
/// plain `Layout`, which places nothing.
pub struct Layout {
    pub geometry: Geometry,
    plan: Rc<dyn Plan>,
    /// The children as last heard of, for the effect, which cannot ask the
    /// tree; `changes` is what tells it they changed.
    children: Rc<RefCell<Vec<(WidgetId, Geometry)>>>,
    changes: Reactive<u64>,
}

impl Layout {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Layout::build)
    }

    /// The plain layout, which places nothing: the Rust-only base's `build`.
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Layout {
        Layout::with_plan(tree, id, geometry, Rc::new(Nothing))
    }

    /// The core of a layout that arranges by `plan`.
    pub fn with_plan(
        _tree: &mut Tree,
        _id: WidgetId,
        geometry: Geometry,
        plan: Rc<dyn Plan>,
    ) -> Layout {
        // A child's `style:` block names these before any sheet is loaded,
        // so they are declared with the first layout, as Python's are with
        // the class.
        BASIS.register();
        GROW.register();
        Layout {
            geometry,
            plan,
            children: Rc::new(RefCell::new(Vec::new())),
            changes: Reactive::new(0),
        }
    }

    /// Hear the tree's children list again, and wake the effect.
    fn refresh(&self, id: WidgetId, tree: &Tree) {
        *self.children.borrow_mut() = tree
            .children(id)
            .iter()
            .map(|&child| (child, tree.geometry(child)))
            .collect();
        self.changes.update(|count| count + 1);
    }

    /// Work out every visible child's rectangle.  Tracked: this is what the
    /// effect depends on.
    fn planned(
        geometry: Geometry,
        plan: &dyn Plan,
        children: &[(WidgetId, Geometry)],
    ) -> Vec<(WidgetId, Geometry, Rect)> {
        let visible: Vec<(WidgetId, Geometry)> = children
            .iter()
            .copied()
            .filter(|(_, child)| child.visible.get())
            .collect();
        let geometries: Vec<Geometry> = visible.iter().map(|(_, child)| *child).collect();
        let rects = plan.plan(geometry.width.get(), geometry.height.get(), &geometries);
        visible
            .into_iter()
            .zip(rects)
            .filter_map(|((id, child), rect)| rect.map(|rect| (id, child, rect)))
            .collect()
    }

    /// Place a child's corner, stepping around a bound side.
    fn place(child: Geometry, (x, y, _, _): Rect) {
        if !child.x.is_bound() {
            child.x.set(x);
        }
        if !child.y.is_bound() {
            child.y.set(y);
        }
    }

    /// Arrange with the tree at hand: each child is placed and then laid out
    /// through its own [`Widget::layout`], as Python's `arrange` does.
    pub fn arrange(&self, id: WidgetId, tree: &mut Tree) {
        self.refresh(id, tree);
        let planned = untracked(|| {
            Layout::planned(self.geometry, self.plan.as_ref(), &self.children.borrow())
        });
        for (child, geometry, rect) in planned {
            Layout::place(geometry, rect);
            tree.layout(child, rect.2.max(0), rect.3.max(0));
        }
    }
}

impl Widget for Layout {
    /// Size this widget as any widget is sized, then place the children.
    ///
    /// Called only by a parent that cascades, and by [`Tree::add`]; under a
    /// markup parent the effect from [`Widget::mounted`] is what keeps up.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        if !self.geometry.width.is_bound() {
            self.geometry.width.set(width);
        }
        if !self.geometry.height.is_bound() {
            self.geometry.height.set(height);
        }
        self.arrange(id, tree);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.refresh(id, tree);
        let (geometry, plan, children, changes) = (
            self.geometry,
            self.plan.clone(),
            self.children.clone(),
            self.changes,
        );
        tree.effect(id, move || {
            changes.get();
            let planned = Layout::planned(geometry, plan.as_ref(), &children.borrow());
            untracked(|| {
                for (_, child, (x, y, width, height)) in planned {
                    Layout::place(child, (x, y, width, height));
                    if !child.width.is_bound() {
                        child.width.set(width.max(0));
                    }
                    if !child.height.is_bound() {
                        child.height.set(height.max(0));
                    }
                }
            });
        });
    }

    /// Python's `add` and `remove` overrides: arrange now, if mounted.
    fn children_changed(&mut self, id: WidgetId, tree: &mut Tree) {
        if tree.is_mounted(id) {
            self.arrange(id, tree);
        }
    }

    /// Nothing: whatever is behind a layout shows between its children.
    fn render(&self, _frame: &Frame, _surface: &mut dyn Surface) {}
}
