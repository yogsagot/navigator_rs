//! SmartPad: DOS Navigator's notepad (`OpenSmartpad` in `MICROED.PAS`).
//!
//! One editor window on one file, [`crate::settings::smartpad_path`], opened
//! by Alt+Q from anywhere and never more than once: a second Alt+Q brings the
//! one open to the front.  Every opening stamps the text's end with the date
//! and time (`InsertInfo`) and leaves the cursor on a fresh line under it, so
//! the pad reads as a log of what was noted when.  The window fills the
//! desktop less two cells all round, is titled *SmartPad(TM) - * and the
//! file, keeps no edit history, and saves itself on closing without a
//! question -- the window, [`EditWindow`], knows itself by
//! [`EditWindow::is_smartpad`].

use std::io;

use navkit::Tree;
use navkit::widget::{Frame, WidgetId};
use navml::datetime;
use navml::widgets::desktop::Desktop;
use navml::widgets::window::Window;

use crate::fileattr::{DATE_FORMAT, TIME_FORMAT};
use crate::settings::smartpad_path;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::file_editor::FileEditor;

/// `InsertInfo`'s line: `──────< date time >` and a run of rule after it.
///
/// The clock is navml's, which a test pins with `datetime::set_clock`.
pub fn stamp_text() -> String {
    let date = datetime::format_date(DATE_FORMAT, datetime::today());
    let clock = datetime::format_time(TIME_FORMAT, datetime::now());
    format!("──────< {date} {clock} >{}", "─".repeat(36))
}

/// SmartPad on `desktop`: the one open brought up, or a new one; stamped
/// either way.  An error when the file cannot be opened.
pub fn open_smartpad(tree: &mut Tree, desktop: WidgetId) -> io::Result<WidgetId> {
    let open = Desktop::windows(tree, desktop).into_iter().find(|&window| {
        tree.get::<EditWindow>(window)
            .is_some_and(EditWindow::is_smartpad)
    });
    if let Some(window) = open {
        Desktop::with(tree, desktop, |on, tree| on.activate(desktop, tree, window));
        stamp(tree, window);
        return Ok(window);
    }
    let path = smartpad_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let window = EditWindow::insert_with(tree, Frame::default(), &path, true, true)?;
    Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, window));
    // `Desktop^.GetExtent(R); R.Grow(-2, -2)`.
    let geometry = tree.geometry(desktop);
    let (width, height) = (
        geometry.width.get_untracked(),
        geometry.height.get_untracked(),
    );
    Window::with(tree, window, |on, _| {
        on.locate(2, 2, (width - 4).max(1), (height - 4).max(1));
        on.refit();
    });
    navkit::reactive::flush_effects();
    stamp(tree, window);
    Ok(window)
}

fn stamp(tree: &Tree, window: WidgetId) {
    let Some(editor) = tree.get::<EditWindow>(window).map(|on| on.editor) else {
        return;
    };
    if let Some(on) = tree.get::<FileEditor>(editor) {
        on.stamp(&stamp_text());
    }
}
