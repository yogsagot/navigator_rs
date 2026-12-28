//! The viewer's commands: what `FileWindow` handles.
//!
//! Python's `navigator/widgets/viewer/commands.py`.

use navkit::commands::Command;
use navkit::events::CustomEvent;

use crate::commands::commands;
use crate::widgets::viewer::file_viewer::ViewMode;

// `StatusDef hcView`: bound in `file_window.nml`, captioned as DN captioned
// them there, so the key bar is the viewer's while a viewer has the
// keyboard.
commands! {
    /// F2, `cmUnWrap`: wrap long lines, or stop.
    Unwrap => "(Un)Wrap";
    /// F4, `cmHexMode`: text, hex, dump, and round again.
    ///
    /// DN's `Hex/ASCII/Dump`: its text mode is UTF-8 here, not ASCII.
    HexMode => "Hex/Text/Dump";
    /// F5, `cmGotoCell`: go to a hex address.  Hex and dump only, as in DN.
    GotoAddress => "Goto";
    /// F6, `cmAddFilter`: no filter, `{ASCII}`, `{Printable}`.
    AddFilter => "Filter";
    /// F7, `cmSearchFor`: the *Find* dialog.
    SearchFor => "Search";
    /// Ctrl+F7, `cmReverseSearch`: the last search again, the other way.
    ReverseSearch => "Reverse Search";
    /// Shift+F7, `cmContinueSearch`: the last search again.
    ContinueSearch => "Continue Search";
    /// Ctrl+L: `cmContinueSearch` again, bound with no caption as DN bound it.
    SearchAgain => "";
    /// F3 in a viewer: close it, as Midnight Commander's F3 does.
    ///
    /// Not DOS Navigator's -- its `hcView` bound nothing to F3 -- and so bound
    /// with no caption: the key that opened the viewer closes it again, and
    /// the status line stays DN's.
    CloseViewer => "";
}

/// View > Text, Hex or Dump: one of the modes F4 cycles through.  A menu
/// entry each, ticked while it is the viewer's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SetViewMode(pub ViewMode);

impl CustomEvent for SetViewMode {}

impl Command for SetViewMode {
    fn title(&self) -> &'static str {
        ""
    }
}

/// View > No filter, ASCII or Printable: one of the filters F6 cycles
/// through, by its index in `FILTER_TAGS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SetViewFilter(pub u8);

impl CustomEvent for SetViewFilter {}

impl Command for SetViewFilter {
    fn title(&self) -> &'static str {
        ""
    }
}
