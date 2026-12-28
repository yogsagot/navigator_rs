//! The handlers behind `file_window.nml`: the viewer's commands.
//!
//! The keys that *move* are `FileViewer`'s own and reach it first along the
//! focus path; what is here is what the key bar names -- the switches, and
//! the two dialogs.  Both dialogs are started, never awaited, for the reason
//! `make_directory` gives: a handler that waits on a dialog holds the only
//! consumer of the queue the dialog's keys arrive on.

use std::io;
use std::path::Path;
use std::time::Duration;

use navkit::application::Waker;
use navkit::commands::{Binding, Command};
use navkit::events::{CustomEvent, DoubleClickEvent, EventType, MouseClickEvent};
use navkit::widget::{Geometry, find_mut};
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::scroll_bar::ScrollEvent;
use navml::widgets::window::Window;
use tokio::sync::oneshot;

use crate::file_history::{place_window, recorded, window_values};
use crate::models::file_record::FileRecord;
use crate::models::view_record::ViewRecord;
use crate::viewer::{
    FILTER_TAGS, Finder, SearchJob, ViewSearch, ViewSource, last_search, set_last_search,
};
use crate::widgets::viewer::commands::{
    AddFilter, CloseViewer, ContinueSearch, GotoAddress, HexMode, ReverseSearch, SearchAgain,
    SearchFor, SetViewFilter, SetViewMode, Unwrap,
};
use crate::widgets::viewer::file_viewer::ViewMode;
use crate::widgets::viewer::file_viewer::file_viewer::{FileViewer, bar_offset};
use crate::widgets::viewer::goto_dialog::GotoDialog;
use crate::widgets::viewer::search_progress::SearchProgress;
use crate::widgets::viewer::viewer_find_dialog::ViewerFindDialog;

#[allow(dead_code)]
mod file_window_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/viewer/file_window/file_window_nml.rs"
    ));
}

pub use file_window_nml::{FileWindowEvents, FileWindowMarkup};

/// How long a search runs before it shows its progress: DN's two timer
/// ticks (`NewTimer(Tmr, 2)`) at 18.2 Hz.
pub const PROGRESS_DELAY: Duration = Duration::from_micros(109_890);

/// How often the gauge is brought up to date.
pub const PROGRESS_TICK: Duration = Duration::from_millis(100);

/// A file in a viewer window: F3, and File > View > As Text / As Hex.
pub struct FileWindow {
    pub markup: FileWindowMarkup,
}

impl std::ops::Deref for FileWindow {
    type Target = FileWindowMarkup;

    fn deref(&self) -> &FileWindowMarkup {
        &self.markup
    }
}

impl FileWindow {
    /// An empty viewer.  Every component offers one; Navigator opens the
    /// window on a file with [`FileWindow::insert_for`].
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, FileWindow::build)
    }

    /// `path` in a viewer window, in `mode`; none asked for is the
    /// Editor/Viewer setup's *Hex mode*.
    ///
    /// An error if `path` cannot be read, before anything is built, so the
    /// caller can say so rather than open a window that shows nothing --
    /// Python's constructor raising `OSError`.
    pub fn insert_for(
        tree: &mut Tree,
        frame: Frame,
        path: &Path,
        mode: Option<ViewMode>,
    ) -> io::Result<WidgetId> {
        let source = ViewSource::new(path)?;
        let settings = crate::settings::shared();
        let mode = mode.unwrap_or(if settings.viewer.hex_mode.get_untracked() {
            ViewMode::Hex
        } else {
            ViewMode::Text
        });
        let id = tree.insert_building(frame, FileWindow::build);
        let window = tree.get::<FileWindow>(id).expect("a FileWindow");
        let (viewer, title) = (window.viewer, window.base.title);
        let viewer = tree.get::<FileViewer>(viewer).expect("a FileViewer");
        // Seeded, never bound: the viewer navigates both.
        viewer.show(source);
        viewer.mode.set(mode);
        viewer.wrap.set(settings.viewer.wrap_lines.get_untracked());
        if mode == ViewMode::Hex {
            viewer.cursor.set(0);
        }
        // `TWindow.Init(R, FileName, 0)`: the title is the whole name.
        let shown = viewer.path.get_untracked().unwrap_or_default();
        title.set(shown.display().to_string());
        Ok(id)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FileWindow {
        let base = Window::build(tree, id, geometry);
        let mut markup = FileWindowMarkup::build(tree, id, base);
        let path = tree
            .get::<FileViewer>(markup.viewer)
            .expect("a FileViewer")
            .path;
        // Window > List's line: DN's `dlViewFile`, `View - ` and the name.
        markup.base.set_list_name(move |_, _| {
            let path = path.get_untracked().unwrap_or_default();
            format!("View - {}", path.display())
        });
        let viewer = markup.viewer;
        // The keyboard is handed in when the desktop activates the window,
        // not from `mounted`: that runs inside `Desktop::open`'s `add`, before
        // the desktop has saved which panel the window below had, so closing
        // this one would hand the keyboard to the left panel.
        markup.base.set_take_keyboard(move |tree, _| {
            tree.focus(viewer);
        });
        FileWindow { markup }
    }

    // -- the File View History ------------------------------------------------

    /// `StoreViewInfo`: this file's record, as the viewer is now.
    ///
    /// `&self`, so it can run while the window is out of the tree, as it is
    /// while it unmounts.
    pub fn remember_history(&self, tree: &Tree) {
        let Some(viewer) = tree.get::<FileViewer>(self.viewer) else {
            return;
        };
        let Some(path) = viewer.path.get_untracked() else {
            return;
        };
        if !crate::settings::shared()
            .interface
            .track_viewing
            .get_untracked()
        {
            return;
        }
        let mut values = window_values(&self.markup.base).values();
        values.extend([
            ("mode", viewer.mode.get_untracked().name().into()),
            ("wrap", viewer.wrap.get_untracked().into()),
            ("filter", i64::from(viewer.filter.get_untracked()).into()),
            ("top", viewer.top.get_untracked().into()),
            ("x_delta", i64::from(viewer.x_delta.get_untracked()).into()),
            ("cursor", viewer.cursor.get_untracked().into()),
        ]);
        recorded(ViewRecord::store(&path, &values));
    }

    /// `ViewFile`: put window `id` and its viewer back as the record says.
    ///
    /// Called once the window is on its desktop, whose size the rectangle is
    /// scaled to.  A file with no record gets one now.  The rectangle, scroll
    /// and cursor come back only under *Store viewer position*.  A position
    /// past the end of a file that has since shrunk starts it from the top, as DN's
    /// `fPos+fBufPos > FileSize` did.  With `keep_mode` -- As Text / As Hex
    /// asked for one -- the record's mode gives way.
    pub fn recall_history(tree: &mut Tree, id: WidgetId, keep_mode: bool) {
        let Some(window) = tree.get::<FileWindow>(id) else {
            return;
        };
        let Some(viewer) = tree.get::<FileViewer>(window.viewer) else {
            return;
        };
        let Some(path) = viewer.path.get_untracked() else {
            return;
        };
        if !crate::settings::shared()
            .interface
            .track_viewing
            .get_untracked()
        {
            return;
        }
        let Some(record) = recorded(ViewRecord::find(&path)) else {
            window.remember_history(tree);
            return;
        };
        let viewer = viewer.clone();
        if !keep_mode && let Some(mode) = ViewMode::named(&record.mode) {
            viewer.mode.set(mode);
        }
        viewer.wrap.set(record.wrap);
        if (0..FILTER_TAGS.len() as i64).contains(&record.filter) {
            viewer.filter.set(record.filter as u8);
        }
        // *Store viewer position*: without it the file opens from the top, in
        // the window it was given.
        if !crate::settings::shared()
            .interface
            .store_viewer_position
            .get_untracked()
        {
            return;
        }
        place_window(tree, id, &record.placement());
        let size = viewer.size.get_untracked();
        let fits = record.top <= size;
        let x_delta = if fits && viewer.mode.get_untracked() == ViewMode::Text {
            record.x_delta
        } else {
            0
        };
        viewer.x_delta.set(i32::try_from(x_delta).unwrap_or(0));
        viewer.cursor.set(if fits {
            record.cursor.min((size - 1).max(0))
        } else {
            0
        });
        viewer.seek(if fits { record.top } else { 0 });
    }

    fn viewer<'a>(&self, tree: &'a Tree) -> &'a FileViewer {
        tree.get::<FileViewer>(self.viewer).expect("a FileViewer")
    }

    /// Run one of the viewer's commands; false for anything else.
    fn command(&self, id: WidgetId, tree: &mut Tree, event: &dyn CustomEvent) -> bool {
        let viewer = self.viewer;
        if event.is::<CloseViewer>() {
            // F3 again: Midnight Commander's way out, beside DN's Esc.
            Window::close(tree, id);
        } else if event.is::<Unwrap>() {
            self.viewer(tree).toggle_wrap();
        } else if event.is::<HexMode>() {
            self.viewer(tree).cycle_mode();
        } else if event.is::<AddFilter>() {
            self.viewer(tree).cycle_filter();
        } else if let Some(SetViewMode(mode)) = event.downcast_ref::<SetViewMode>() {
            self.viewer(tree).set_mode(*mode);
        } else if let Some(SetViewFilter(filter)) = event.downcast_ref::<SetViewFilter>() {
            self.viewer(tree).set_filter(*filter);
        } else if event.is::<GotoAddress>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(goto_address(waker, viewer));
            }
        } else if event.is::<SearchFor>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(search_for(waker, viewer));
            }
        } else if event.is::<ContinueSearch>() || event.is::<SearchAgain>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(search_again(waker, viewer, false));
            }
        } else if event.is::<ReverseSearch>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(search_again(waker, viewer, true));
            }
        } else {
            return false;
        }
        true
    }
}

impl FileWindowEvents for FileWindow {
    /// The scroll bar was worked: its value is a byte offset, snapped to a
    /// row.
    async fn on_bar_scroll(&mut self, _id: WidgetId, tree: &mut Tree, event: &ScrollEvent) -> bool {
        let viewer = self.viewer(tree);
        viewer.seek(bar_offset(event.value, viewer.size.get_untracked()));
        true
    }
}

// -- goto ---------------------------------------------------------------------

/// F5: ask for an address, and put the hex cursor on it.
async fn goto_address(waker: Waker, viewer: WidgetId) {
    let Ok(answer) =
        Dialog::execute(&waker, |tree| GotoDialog::insert(tree, Frame::default())).await
    else {
        return;
    };
    let Some(&address) = answer.get::<i64>() else {
        return;
    };
    waker.call(move |context| {
        let Some(viewer) = context.tree.get::<FileViewer>(viewer) else {
            return;
        };
        let address = address.max(0).min((viewer.size.get_untracked() - 1).max(0));
        viewer.cursor.set(address);
        viewer.seek(address);
        viewer.cursor.set(address);
        viewer.follow_cursor();
    });
}

// -- searching ----------------------------------------------------------------

/// F7: ask, remember the answer for every viewer, and look.
async fn search_for(waker: Waker, viewer: WidgetId) {
    let last = last_search();
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        ViewerFindDialog::insert_with(tree, Frame::default(), last.as_ref())
    })
    .await
    else {
        return;
    };
    let Some(search) = answer.get::<ViewSearch>().cloned() else {
        return;
    };
    let backward = search.backward;
    let (sender, receiver) = oneshot::channel();
    waker.call(move |context| {
        set_last_search(Some(search.clone()));
        // A new search starts from the view rather than from the last hit.
        if let Some(viewer) = context.tree.get::<FileViewer>(viewer) {
            viewer.hit.set(None);
        }
        let _ = sender.send(search);
    });
    if let Ok(search) = receiver.await {
        search_file(&waker, viewer, search, backward).await;
    }
}

/// Shift+F7 and Ctrl+L the same way, Ctrl+F7 the other: DN's
/// `ContinueSearch`.
async fn search_again(waker: Waker, viewer: WidgetId, reverse: bool) {
    let (sender, receiver) = oneshot::channel();
    waker.call(move |_| {
        let _ = sender.send(last_search());
    });
    if let Ok(Some(search)) = receiver.await {
        let backward = search.backward != reverse;
        search_file(&waker, viewer, search, backward).await;
    }
}

/// Look for `search` from the hit, or from the view, and show what is found.
///
/// Run on a thread, because a gigabyte is not searched between two frames;
/// the loop keeps painting -- the clock keeps ticking -- while it looks.  A
/// search still going after [`PROGRESS_DELAY`] puts up *Search Progress*,
/// and *Stop* in it ends the search where it is.
async fn search_file(waker: &Waker, viewer: WidgetId, search: ViewSearch, backward: bool) {
    let (sender, receiver) = oneshot::channel::<Option<(Finder, i64)>>();
    waker.call(move |context| {
        let start = context.tree.get::<FileViewer>(viewer).and_then(|viewer| {
            let finder = viewer.finder()?;
            let start = match viewer.hit.get_untracked() {
                Some((at, _)) => at + i64::from(!backward),
                None if viewer.mode.get_untracked() == ViewMode::Text => viewer.top.get_untracked(),
                None => viewer.cursor.get_untracked(),
            };
            Some((finder, start))
        });
        let _ = sender.send(start);
    });
    let Ok(Some((finder, start))) = receiver.await else {
        return;
    };
    let size = finder.size;
    let (pattern, span) = search.compile();
    let job = SearchJob::new();
    job.set_position(start);
    let (done, mut work) = oneshot::channel();
    let thread_job = job.clone();
    std::thread::spawn(move || {
        let _ = done.send(finder.find(&pattern, start, backward, span, Some(&thread_job)));
    });
    let found = match tokio::time::timeout(PROGRESS_DELAY, &mut work).await {
        Ok(found) => found.ok().flatten(),
        Err(_) => watch(waker, work, &job, size).await,
    };
    if job.is_stopped() {
        // DN's -2: stopped, so nothing is said about finding nothing.
        return;
    }
    let Some((offset, length)) = found else {
        let _ = Dialog::execute(waker, |tree| {
            let id = Dialog::insert(tree, Frame::default());
            let dialog = tree.get::<Dialog>(id).expect("a Dialog");
            dialog.modal().title.set("Search".to_string());
            dialog.prompt.set("Search string not found".to_string());
            dialog.buttons.set("ok".to_string());
            id
        })
        .await;
        return;
    };
    waker.call(move |context| {
        if let Some(viewer) = context.tree.get::<FileViewer>(viewer) {
            viewer.show_hit(offset, length);
        }
    });
}

/// Show *Search Progress* until `work` ends, or stop it if *Stop* comes
/// first; answer what the work found.
///
/// The box reads `job` itself on a repeat it registers when it is mounted
/// (Python's watcher registers the repeat): a repeat holds the tree's
/// handles, which do not cross to this task.
async fn watch(
    waker: &Waker,
    mut work: oneshot::Receiver<Option<(i64, i64)>>,
    job: &SearchJob,
    total: i64,
) -> Option<(i64, i64)> {
    let (shown, showing) = oneshot::channel();
    let box_job = job.clone();
    let mut answer = std::pin::pin!(Dialog::execute(waker, move |tree| {
        let id = SearchProgress::insert_for(tree, Frame::default(), total, box_job);
        let _ = shown.send(id);
        id
    }));
    tokio::select! {
        found = &mut work => {
            // The box may not be up yet -- the loop builds it when `answer`
            // is first polled -- so wait for its id while driving it.
            let close = async {
                if let Ok(id) = showing.await {
                    waker.call(move |context| close_box(&mut context.tree, id));
                }
            };
            let _ = tokio::join!(close, answer);
            found.ok().flatten()
        }
        _ = &mut answer => {
            job.stop();
            work.await.ok().flatten()
        }
    }
}

/// Take the progress box `id` down, answering nothing: Python's
/// `box.close(None)`.
pub(crate) fn close_box(tree: &mut Tree, id: WidgetId) {
    let Some(mut taken) = tree.lift_widget(id) else {
        return;
    };
    if let Some(dialog) = find_mut::<Dialog>(&mut *taken) {
        dialog.close(id, tree, Answer::CANCEL);
    }
    tree.restore_widget(id, taken);
}

impl Widget for FileWindow {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.markup.base.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
    }

    /// `TFileViewer.Valid(cmClose)`: the record is written on the way out,
    /// whichever way out it is.
    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.remember_history(tree);
        self.markup.base.unmounting(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn render_after(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render_after(frame, surface);
    }

    fn intercept_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.intercept_mouse_click(id, tree, event)
    }

    fn intercept_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.markup.base.intercept_double_click(id, tree, event)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.markup.base.on_mouse_click(id, tree, event)
    }

    /// A double click on the `[<=>]` at the info line's start toggles wrap.
    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        let viewer = self.viewer(tree);
        if event.y == self.markup.base.geometry.height.get() - 1
            && (1..6).contains(&event.x)
            && viewer.mode.get() == ViewMode::Text
        {
            viewer.toggle_wrap();
            return handled(true);
        }
        self.markup.base.on_double_click(id, tree, event)
    }

    /// Window's: the keyboard move mode Ctrl+F5 starts.
    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
    }

    fn keys(&self) -> Vec<(&'static str, Binding)> {
        FileWindowMarkup::keys()
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<CloseViewer>(),
            EventType::of::<Unwrap>(),
            EventType::of::<HexMode>(),
            EventType::of::<AddFilter>(),
            EventType::of::<SetViewMode>(),
            EventType::of::<SetViewFilter>(),
            EventType::of::<GotoAddress>(),
            EventType::of::<SearchFor>(),
            EventType::of::<ContinueSearch>(),
            EventType::of::<SearchAgain>(),
            EventType::of::<ReverseSearch>(),
        ]
    }

    /// The *View* menu ticks the mode, the filter and wrapping in force.
    fn checks(&self, _id: WidgetId, tree: &Tree, command: &dyn Command) -> Option<bool> {
        let viewer = self.viewer(tree);
        let any = command as &dyn std::any::Any;
        if let Some(SetViewMode(mode)) = any.downcast_ref::<SetViewMode>() {
            return Some(viewer.mode.get() == *mode);
        }
        if let Some(SetViewFilter(filter)) = any.downcast_ref::<SetViewFilter>() {
            return Some(viewer.filter.get() == *filter);
        }
        if any.is::<Unwrap>() {
            return Some(viewer.wrap.get());
        }
        None
    }

    /// F5 is hex and dump only, and F2 text only, as `Draw` switched them.
    fn enables(&self, id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        let mode = self.viewer(tree).mode.get();
        let any = command as &dyn std::any::Any;
        if any.is::<GotoAddress>() {
            return mode != ViewMode::Text;
        }
        if any.is::<Unwrap>() {
            return mode == ViewMode::Text;
        }
        if any.is::<ContinueSearch>() || any.is::<ReverseSearch>() || any.is::<SearchAgain>() {
            return last_search().is_some();
        }
        self.markup.base.enables(id, tree, command)
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if self.command(id, tree, event) {
            return handled(true);
        }
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn type_names(&self) -> Vec<&'static str> {
        FileWindowMarkup::TYPE_NAMES.to_vec()
    }
}
