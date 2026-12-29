//! The widget library.
//!
//! Every directory in here is a component, in one of the three shapes the
//! crate documentation describes -- its files sit inside it and its `mod.rs`
//! re-exports the type -- or a **group** of them: `dialog/` (the Colors
//! dialog's *Dialogs* group: every control a dialog is made of, beside
//! `Modal` and `Dialog` themselves) and `layout/`.  A group's `mod.rs`
//! declares its components and re-exports none of them.  The re-exports below
//! are the ordinary way in -- `navml::widgets::Button` -- and they also mean
//! the shape a component happens to be written in, and the group it sits in,
//! never reach the call site.
//!
//! **A component is a directory**: `button/` holds `button.nml`, `button.rs`
//! and a `mod.rs` that re-exports `Button` (and anything it declares beside it,
//! `ClickEvent` and `ButtonMarkup`), so a `use crate::widgets::dialog::button::Button`
//! line names the directory and the files that make one component sit together.  The
//! files repeat the directory's name, because everything navml prints is a
//! bare filename (`button.nml:3: ...`), and every component gets a directory,
//! Rust-only ones included, so gaining a markup half adds files rather than
//! moving them.  The module inside repeats its directory's name too, which is
//! what Clippy's `module_inception` warns about; each `mod.rs` allows it there,
//! since the repetition is the rule.  The flat shape stays legal -- navml-build
//! requires no directory, and its own tests build flat crates on purpose.

pub mod desktop;
pub mod dialog;
pub mod layout;
pub mod menu;
pub mod progress_bar;
pub mod spacer;
pub mod spinner;
pub mod timer;
pub mod window;
pub mod window_list;
pub mod window_manager;

pub use desktop::Desktop;
pub use dialog::button::Button;
pub use dialog::check_boxes::CheckBoxes;
pub use dialog::choice_field::ChoiceField;
pub use dialog::choice_line::ChoiceLine;
pub use dialog::cluster::Cluster;
pub use dialog::control::Control;
pub use dialog::date_button::{Calendar, DateButton};
pub use dialog::date_field::DateField;
pub use dialog::dialog::Dialog;
pub use dialog::drop_down::DropDown;
pub use dialog::field::Field;
pub use dialog::file_dialog::FileDialog;
pub use dialog::file_list::{FileInfoPane, FileList};
pub use dialog::history::History;
pub use dialog::input_line::InputLine;
pub use dialog::label::Label;
pub use dialog::list_viewer::ListViewer;
pub use dialog::masked_field::MaskedField;
pub use dialog::masked_line::MaskedLine;
pub use dialog::modal::Modal;
pub use dialog::radio_buttons::RadioButtons;
pub use dialog::scroll_bar::ScrollBar;
pub use dialog::static_text::StaticText;
pub use dialog::time_button::{TimeButton, TimePicker};
pub use dialog::time_field::TimeField;
pub use dialog::tree_view::TreeView;
pub use layout::dock_layout::DockLayout;
pub use layout::grid_layout::GridLayout;
pub use layout::horizontal_layout::HorizontalLayout;
pub use layout::layout::Layout;
pub use layout::stack_layout::StackLayout;
pub use layout::vertical_layout::VerticalLayout;
pub use menu::menu_bar::MenuBar;
pub use menu::menu_box::MenuBox;
pub use menu::menu_item::MenuItem;
pub use menu::menu_line::MenuLine;
pub use menu::popup_menu::PopupMenu;
pub use menu::sub_menu::SubMenu;
pub use progress_bar::ProgressBar;
pub use spacer::Spacer;
pub use spinner::Spinner;
pub use timer::Timer;
pub use window::Window;
pub use window_list::WindowList;
pub use window_manager::WindowManagerDialog;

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
    dialog::cluster::LOOK.register();
    layout::BASIS.register();
    layout::GROW.register();
    layout::dock_layout::DOCK.register();
    dialog::scroll_bar::CHARS.register();
    progress_bar::CHARS.register();
    spinner::FRAMES.register();
}
