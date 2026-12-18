//! The part every generated markup half shares.
//!
//! Python's `navml/component.py`, the base class every generated class
//! derives from.  It holds what was otherwise going to be repeated in every
//! file the code generator writes:
//!
//! * [`Component::layout`], which sizes the widget and **does not cascade into
//!   its children**, because a component whose children are all placed by
//!   markup does not want the cascade.  It was byte-identical in all four
//!   hand-written stand-ins, which is what the argument for a base rested on.
//! * [`Component::SOURCE`], the markup a component was generated from --
//!   somewhere for provenance to live, which it had not had.
//!
//! Python's base also holds a constructor that takes a component's declared
//! properties by keyword, because `Widget.__init__` is closed and runs the
//! mount walk.  Rust has no keyword constructor to extend, and needs none:
//! `insert` makes a component without joining the tree, so whatever is set
//! between `insert` and [`navkit::Tree::add`] is in place before `mounted`
//! runs.
//!
//! Python's base is a class and Rust's a trait, which the generated
//! `<Name>Markup` implements -- composition, as the two halves are joined.
//! The class's one visible consequence is kept: a type selector matches by
//! class name walking the MRO, so `Component { }` is a live `.nss` selector
//! matching every markup-built widget and no hand-written one.  Here a
//! generated `TYPE_NAMES` ends with [`TYPE_NAME`] for the same membership.
//!
//! **What this is not is a test of componenthood.**  It is true of a
//! component written in markup and false of one written in Rust --
//! [`crate::widgets::Spacer`] is a component and is not a `Component` -- so it
//! answers *built from markup* and may never be read as *is a component*.

use navkit::widget::Geometry;

/// The type name every generated component answers to, after its own and its
/// bases': what a `Component { }` selector matches.
pub const TYPE_NAME: &str = "Component";

/// A widget whose tree was declared in markup.
pub trait Component {
    /// The document this was generated from, as a file name.
    const SOURCE: &'static str;

    /// The component's own geometry.
    fn geometry(&self) -> Geometry;

    /// Size only this widget: its children are placed by the markup.
    ///
    /// [`navkit::Widget::layout`]'s default cascades the parent's size into
    /// every child whose own size is not bound, which is what a hand-written
    /// widget wants and what a generated one must not have: markup has
    /// already said where each child goes.  Stopping here is also what lets a
    /// literal `height: 1` compile to a plain assignment rather than to a
    /// binding that exists only to protect the constant from the cascade.
    ///
    /// A markup child that says nothing about its size therefore stays zero
    /// rather than silently filling its parent, which is the honest failure:
    /// the size is missing from the document and the screen says so.
    fn layout(&self, width: i32, height: i32) {
        let geometry = self.geometry();
        if !geometry.width.is_bound() {
            geometry.width.set(width);
        }
        if !geometry.height.is_bound() {
            geometry.height.set(height);
        }
    }
}
