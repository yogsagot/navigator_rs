//! File View History and File Edit History: what a viewer or editor is left
//! as.
//!
//! DOS Navigator remembered, per file, the window a viewer or an editor was
//! closed in and how it was left -- the position, the mode, the switches --
//! and put it all back the next time that file was opened, from F3/F4 or from
//! the *File View History* (Alt+PgDn) and *File Edit History* (Alt+PgUp)
//! lists (`HISTRIES.PAS`, `TDNApplication.ViewFile`/`EditFile` in
//! `DNUTIL.PAS`).  The records are the `ViewRecord` and `EditRecord` models;
//! the windows say what goes in one and what comes out
//! (`FileWindow::remember_history`, `recall_history`, and `EditWindow`'s),
//! and this module holds what the two have in common: the window's
//! rectangle, and opening one.
//!
//! Both are gated, as they were, on Options > Configuration > Interface's
//! *Track viewing history* and *Track editing history* (`ouiTrackViewers`,
//! `ouiTrackEditors`): off, nothing is written, nothing is restored, and the
//! lists say to turn the option on.
//!
//! A record is written when a window opens on a file that has none -- so the
//! file is listed straight away, as `StoreViewInfo(W)` did after `Init` --
//! and again when it closes, by any route: Esc, the close icon, Close all,
//! and Alt+X, whose `cmQuit` went through every window's `Valid` the way
//! `cmClose` did.  Python overrides each window's `close`; every Rust route
//! ends in the desktop removing the window, so the windows record from
//! `unmounting`, and Alt+X from `Navigator::on_stop`, since stopping
//! unmounts nothing.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use navkit::database::{DatabaseError, Value};
use navkit::{Frame, Tree, Waker, WidgetId};
use navml::widgets::desktop::Desktop;
use navml::widgets::window::Window;

use crate::job::FileJob;
use crate::progress::run_with_progress;
use crate::viewer::opener;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::loading::{load_document, slow_delay};
use crate::widgets::file_ops::write_win::WriteWin;
use crate::widgets::viewer::file_viewer::ViewMode;
use crate::widgets::viewer::file_window::FileWindow;

/// `MinWinSize`: a rectangle smaller than this, once scaled, is not used.
pub const MIN_WIDTH: i64 = 16;
pub const MIN_HEIGHT: i64 = 6;

/// A record's window columns: `fOrigin`, `fSize` and `fDeskSize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Placement {
    pub zoomed: bool,
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    pub desk_width: i64,
    pub desk_height: i64,
}

impl Placement {
    /// The columns to store.
    pub fn values(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("zoomed", self.zoomed.into()),
            ("x", self.x.into()),
            ("y", self.y.into()),
            ("width", self.width.into()),
            ("height", self.height.into()),
            ("desk_width", self.desk_width.into()),
            ("desk_height", self.desk_height.into()),
        ]
    }
}

/// What a database error does here: Python's exception propagates, so the
/// program stops, saying which.
pub fn recorded<T>(result: Result<T, DatabaseError>) -> T {
    result.unwrap_or_else(|error| panic!("the file history: {error}"))
}

/// The record's window columns for `window`, as it is now.
///
/// A zoomed window is recorded as zoomed with the rectangle a zoom set
/// aside, so that coming back zoomed still has somewhere to unzoom to.
/// Read from the window itself, which may be out of the tree.
pub fn window_values(window: &Window) -> Placement {
    let geometry = window.geometry;
    let (x, y, width, height) = if window.zoomed.get_untracked() {
        window.restore().unwrap_or((0, 0, 0, 0))
    } else {
        (
            geometry.x.get_untracked(),
            geometry.y.get_untracked(),
            geometry.width.get_untracked(),
            geometry.height.get_untracked(),
        )
    };
    let (desk_width, desk_height) = match geometry.parent.get_untracked() {
        Some(desktop) => (
            desktop.width.get_untracked(),
            desktop.height.get_untracked(),
        ),
        None => (0, 0),
    };
    Placement {
        zoomed: window.zoomed.get_untracked(),
        x: x.into(),
        y: y.into(),
        width: width.into(),
        height: height.into(),
        desk_width: desk_width.into(),
        desk_height: desk_height.into(),
    }
}

/// `AdjustToDesktopSize`: the recorded rectangle on a desktop `width` x
/// `height`.
///
/// Scaled by how the desktop has changed size since, or None where what is
/// left would be off the desktop or smaller than a window may be -- for which
/// DN took the whole desktop.
pub fn scaled(record: &Placement, width: i64, height: i64) -> Option<(i32, i32, i32, i32)> {
    if record.width <= 0 || record.height <= 0 {
        return None;
    }
    let (mut ax, mut ay) = (record.x, record.y);
    let (mut bx, mut by) = (record.x + record.width, record.y + record.height);
    let old_width = if record.desk_width != 0 {
        record.desk_width
    } else {
        width
    };
    let old_height = if record.desk_height != 0 {
        record.desk_height
    } else {
        height
    };
    if (old_width, old_height) != (width, height) {
        // Python's `int()`, toward nought, which `as` is too.
        let kx = width as f64 / old_width as f64;
        let ky = height as f64 / old_height as f64;
        (ax, bx) = ((ax as f64 * kx) as i64, (bx as f64 * kx) as i64);
        (ay, by) = ((ay as f64 * ky) as i64, (by as f64 * ky) as i64);
    }
    if ax >= width
        || bx < 0
        || ay >= height
        || by < 0
        || bx - ax < MIN_WIDTH
        || by - ay < MIN_HEIGHT
    {
        return None;
    }
    Some((ax as i32, ay as i32, (bx - ax) as i32, (by - ay) as i32))
}

/// Put `window`, already on its desktop, where `record` says it was.
pub fn place_window(tree: &mut Tree, window: WidgetId, record: &Placement) {
    let Some(desktop) = tree.parent(window) else {
        return;
    };
    let desktop = tree.geometry(desktop);
    let rectangle = scaled(
        record,
        desktop.width.get_untracked().into(),
        desktop.height.get_untracked().into(),
    );
    Window::with(tree, window, |window, _| {
        if record.zoomed {
            window.set_restore(rectangle);
            if !window.zoomed.get_untracked() {
                window.toggle_zoom();
            }
            return;
        }
        match rectangle {
            None => {
                if !window.zoomed.get_untracked() {
                    window.toggle_zoom();
                }
            }
            Some((x, y, width, height)) => {
                window.locate(x, y, width, height);
                window.refit();
            }
        }
    });
}

/// A viewer on `path`, opened on `desktop` and put back as it was left.
///
/// `mode` is File > View > As Text / As Hex's: asked for, it wins over the
/// record's.  The file is opened on a thread -- a file on a dead mount, or
/// one of `/proc`'s read whole, does not stop the screen -- under *Reading
/// file* if it takes a while.  None if that was cancelled, or the desktop
/// went meanwhile.  An error before anything is opened.
pub async fn open_viewer(
    waker: &Waker,
    desktop: WidgetId,
    path: &Path,
    mode: Option<ViewMode>,
) -> io::Result<Option<WidgetId>> {
    let job = FileJob::new();
    let box_job = job.clone();
    let source = run_with_progress(
        waker,
        opener(path),
        || job.stop(),
        move |tree| WriteWin::insert_for(tree, Frame::default(), "Reading file", box_job),
        slow_delay(),
    )
    .await?;
    if job.is_stopped() {
        source.close();
        return Ok(None);
    }
    Ok(waker
        .ask(move |context| {
            let tree = &mut context.tree;
            if !tree.contains(desktop) {
                return None;
            }
            let window = FileWindow::insert_on(tree, Frame::default(), source, mode);
            Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, window));
            FileWindow::recall_history(tree, window, mode.is_some());
            Some(window)
        })
        .await
        .flatten())
}

thread_local! {
    /// The files an editor is being opened on, per desktop: pressed twice
    /// while a large file is still being read, F4 opens it once.
    static OPENING: RefCell<HashSet<(WidgetId, PathBuf)>> = RefCell::default();
}

/// Takes a file off [`OPENING`] however the read ends, the task aborted
/// included.
struct Opening((WidgetId, PathBuf));

impl Drop for Opening {
    fn drop(&mut self) {
        OPENING.with(|opening| opening.borrow_mut().remove(&self.0));
    }
}

/// An editor on `path`, opened on `desktop` and put back as it was left.
///
/// The file is read on a thread, under *Reading file* if it takes a while
/// (`widgets::editor::loading`).  The window, or None if the read was
/// cancelled, the file would not fit in memory -- said already -- or the
/// same file is already being opened.  An error before anything is opened.
pub async fn open_editor(
    waker: &Waker,
    desktop: WidgetId,
    path: &Path,
    new: bool,
) -> io::Result<Option<WidgetId>> {
    let key = (desktop, path.to_path_buf());
    if !OPENING.with(|opening| opening.borrow_mut().insert(key.clone())) {
        return Ok(None);
    }
    let opening = Opening(key);
    let document = load_document(waker, path, new).await;
    drop(opening);
    let Some(document) = document? else {
        return Ok(None);
    };
    let path = path.to_path_buf();
    // Opened and focused in the same step that follows the read: nothing the
    // user did meanwhile is undone by a window jumping up later.
    Ok(waker
        .ask(move |context| {
            let tree = &mut context.tree;
            if !tree.contains(desktop) {
                return None;
            }
            let window = EditWindow::insert_on(tree, Frame::default(), &path, document, false);
            Desktop::with(tree, desktop, |on, tree| on.open(desktop, tree, window));
            EditWindow::recall_history(tree, window);
            Some(window)
        })
        .await
        .flatten())
}

/// Record every viewer and editor still open: Alt+X's `Valid(cmQuit)`.
pub fn remember_windows(tree: &Tree, desktop: WidgetId) {
    for window in Desktop::windows(tree, desktop) {
        if let Some(viewer) = tree.get::<FileWindow>(window) {
            viewer.remember_history(tree);
        } else if let Some(editor) = tree.get::<EditWindow>(window) {
            editor.remember_history(tree);
        }
    }
}
