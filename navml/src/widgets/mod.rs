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
pub mod check_boxes;
pub mod cluster;
pub mod control;
pub mod desktop;
pub mod dialog;
pub mod field;
pub mod input_line;
pub mod label;
pub mod layout;
pub mod list_viewer;
pub mod modal;
pub mod radio_buttons;
pub mod scroll_bar;
pub mod spacer;
pub mod static_text;
pub mod timer;
pub mod window;

pub use button::Button;
pub use check_boxes::CheckBoxes;
pub use cluster::Cluster;
pub use control::Control;
pub use desktop::Desktop;
pub use dialog::Dialog;
pub use field::Field;
pub use input_line::InputLine;
pub use label::Label;
pub use layout::dock_layout::DockLayout;
pub use layout::grid_layout::GridLayout;
pub use layout::horizontal_layout::HorizontalLayout;
pub use layout::layout::Layout;
pub use layout::stack_layout::StackLayout;
pub use layout::vertical_layout::VerticalLayout;
pub use list_viewer::ListViewer;
pub use modal::Modal;
pub use radio_buttons::RadioButtons;
pub use scroll_bar::ScrollBar;
pub use spacer::Spacer;
pub use static_text::StaticText;
pub use timer::Timer;
pub use window::Window;

/// Register every style property the library declares.
///
/// **What a stylesheet needs before it can be parsed.**  A declaration key is
/// valid if it names a `Style` field or a property some widget declares, and
/// the parser refuses one nobody declared -- so a sheet naming `look` or
/// `chars` cannot be read until those are registered.  With one such widget
/// an application can register it by hand; with a library of them that list
/// is a thing to forget, so this is the one call that cannot go stale.
/// Python's `import_all()`, which imports every component so that each class
/// body registers what it declares: Rust has no such moment, so the list is
/// here.  `border` and `caret`, which a window and an input line re-declare
/// with other defaults, are navkit's and registered from the start.
pub fn register_properties() {
    cluster::LOOK.register();
    layout::BASIS.register();
    layout::GROW.register();
    layout::dock_layout::DOCK.register();
    scroll_bar::CHARS.register();
}
