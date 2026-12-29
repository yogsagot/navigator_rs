//! navml -- the markup language and the widget library built on [`navkit`].
//!
//! A component is written as markup (`button.nml`), as Rust (`button.rs`), or
//! as both, and the consumer writes `navml::widgets::Button` whichever shape
//! it is.  Python joins the two halves at import time, rebasing the
//! hand-written class onto the generated one; Rust joins them at compile
//! time, by composition:
//!
//! | shape       | files                      | the component                                    |
//! |-------------|----------------------------|--------------------------------------------------|
//! | Rust only   | `spacer.rs`                | an ordinary [`navkit::Widget`]                   |
//! | markup only | `field.nml`                | generated whole: `FieldMarkup` and `Field`       |
//! | both        | `button.nml`, `button.rs`  | `button.rs`'s `Button`, embedding `ButtonMarkup` |
//!
//! Each component's files sit in a directory of its own, `widgets/dialog/button/`,
//! beside a `mod.rs` that re-exports the type -- see [`widgets`].
//!
//! The build script runs [`navml_build`] over every `.nml` under `src`, and
//! writes `<stem>_nml.rs` into `OUT_DIR`, where the module beside the
//! document `include!`s it: generated code is never checked in, so it cannot
//! drift from its markup.
//!
//! A document says where its types come from with `use` lines above its root
//! block, copied into the generated half verbatim, and writes a bare
//! `Button:` to extend `Widget` -- `FramedButton(Button):` names a type it
//! imported.  The generated half is its own module (`button_nml`, inside
//! `button.rs`, as Python's `button_nml.py` is), so those lines cannot collide
//! with the hand-written half's; and what the generator needs for itself is
//! spelled as full `::navkit::` paths, so it binds no name at all and a
//! document may import anything -- Python's underscored `_bind`, `_Widget`.
//! The generated half declares `<Name>Markup`: the properties the
//! document declares, the ids of the children it builds, the component's own
//! [`navkit::widget::Geometry`], a `build` that makes the children, and a
//! `layout` that sizes only the component.  The hand-written half owns the
//! component -- `struct Button { markup: ButtonMarkup, .. }`, dereferencing to
//! it -- and its `impl Widget`; it calls `build` first, so every id is live
//! from its next line, which is the contract Python's `super().__init__()`
//! keeps.  A component derived from another (`FramedButton(Button)` in
//! markup) embeds the base *component* in its markup part, so the deref chain
//! runs `FramedButton` -> `FramedButtonMarkup` -> `Button` -> `ButtonMarkup`
//! and the base's tree is built first.
//!
//! A child's event reaches the hand-written half under `on_<id>_<event>`:
//! the generated half declares a trait of declining stubs (`DialogEvents`),
//! the hand-written half implements it, overriding what it wants, and `build`
//! wires each id'd child to its stub.  An explicit `on_click:` line on a
//! child replaces that child's stub.
//!
//! What Python's merge has to guard -- a hand-written half whose base
//! contradicts the markup's, or that lacks the component, or a class that
//! cannot be spliced -- is a compile error here, so there is no loader and no
//! registration.  What is given up is that a component cannot gain or lose its
//! markup half without its hand-written half changing.
//!
//! Nothing here depends on the file manager, and nothing in navkit depends on
//! this.

// Generated code names navml by its full path, `::navml::component`, as it
// will from any crate a document lives in; this makes that path resolve
// inside navml itself too.
extern crate self as navml;

pub mod background;
pub mod commands;
pub mod component;
pub mod datetime;
pub mod fnmatch;
pub mod history;
pub mod models;
pub mod quick_search;
pub mod widgets;

pub use navml_build::MarkupError;
/// The `.nml` parser, which lives in `navml-build` so a build script can run
/// it; re-exported so `navml::parser` stays where a reader looks for it.
pub use navml_build::parser;

pub use navkit::reactive::{Computed, Reactive, computed, effect, reactive};
pub use navkit::{Frame, Tree, Widget, WidgetId};
