//! The widget library.
//!
//! Every directory in here is a component, in one of the three shapes the
//! crate documentation describes -- its files sit inside it and its `mod.rs`
//! re-exports the type.  The re-exports below are the ordinary way in --
//! `navml::widgets::Button` -- and they also mean the shape a component
//! happens to be written in never reaches the call site.
//!
//! **A component is a directory**: `button/` holds `button.nml`, `button.rs`
//! and a `mod.rs` that re-exports `Button` (and anything it declares beside it,
//! `ClickEvent` and `ButtonMarkup`), so a `use crate::widgets::button::Button`
//! line is unchanged and the files that make one component sit together.  The
//! files repeat the directory's name, because everything navml prints is a
//! bare filename (`button.nml:3: ...`), and every component gets a directory,
//! Rust-only ones included, so gaining a markup half adds files rather than
//! moving them.  The module inside repeats its directory's name too, which is
//! what Clippy's `module_inception` warns about; each `mod.rs` allows it there,
//! since the repetition is the rule.  The flat shape stays legal -- navml-build
//! requires no directory, and its own tests build flat crates on purpose.

pub mod button;
pub mod control;
pub mod dialog;
pub mod field;
pub mod framed_button;
pub mod label;
pub mod spacer;
pub mod static_text;

pub use button::Button;
pub use control::Control;
pub use dialog::Dialog;
pub use field::Field;
pub use framed_button::FramedButton;
pub use label::Label;
pub use spacer::Spacer;
pub use static_text::StaticText;
