//! The frame and the following behind `quick_viewer.nml`.
//!
//! **It follows the active panel**, as `SendLocated` made DOS Navigator's do:
//! every move of the panel's cursor sends the file under it here, and a file
//! already showing is left where it was scrolled to (`cmLoadViewFile`
//! compared the names).  A directory, `..` or a file that will not open shows
//! nothing, which is what `ReadFile` failing left on DN's screen.
//!
//! **The file is opened on a thread**, since the cursor moves on every key
//! and a file on a dead mount, or one of `/proc`'s that is read whole, would
//! stop the panel with it.  Only the file the cursor is on when an opening
//! lands is shown.
//!
//! **The keys that move are the viewer's**; F3, F4 and the rest stay the
//! file panel's, whose status line DN kept showing while the quick view was
//! up.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::timers::Repeats;
use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};
use navml::background::Background;
use navml::component::Component;
use navml::widgets::dialog::scroll_bar::ScrollEvent;

use crate::viewer::opener;
use crate::widgets::char_count;
use crate::widgets::viewer::file_viewer::FileViewer;
use crate::widgets::viewer::file_viewer::file_viewer::bar_offset;

#[allow(dead_code)]
mod quick_viewer_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/viewer/quick_viewer/quick_viewer_nml.rs"
    ));
}

pub use quick_viewer_nml::{QuickViewerEvents, QuickViewerMarkup};

/// Ctrl+Q: a panel-shaped view of the file under the other panel's cursor.
pub struct QuickViewer {
    pub markup: QuickViewerMarkup,
    geometry: Geometry,
    /// The file asked for last; an opening of any other lands on nothing.
    wanted: Rc<RefCell<Option<PathBuf>>>,
}

impl std::ops::Deref for QuickViewer {
    type Target = QuickViewerMarkup;

    fn deref(&self) -> &QuickViewerMarkup {
        &self.markup
    }
}

impl QuickViewer {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, QuickViewer::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> QuickViewer {
        let markup = QuickViewerMarkup::build(tree, id, geometry);
        // The bar shows while the viewer has the keyboard.
        let viewer = tree.geometry(markup.viewer);
        tree.geometry(markup.bar)
            .visible
            .bind(move || viewer.is_focused());
        QuickViewer {
            markup,
            geometry,
            wanted: Rc::default(),
        }
    }

    /// What shows a file in this quick view, for an effect to hold: the
    /// viewer and the file it was asked for last, shared with this widget.
    pub fn opener(&self, tree: &Tree) -> QuickOpener {
        QuickOpener {
            viewer: tree
                .get::<FileViewer>(self.viewer)
                .expect("a FileViewer")
                .clone(),
            wanted: self.wanted.clone(),
            repeats: tree.repeats(),
        }
    }

    /// The file's name across the top frame.
    fn title_text(&self, viewer: &FileViewer) -> String {
        let Some(path) = viewer.path.get() else {
            return String::new();
        };
        let room = (self.geometry.width.get() - 4 - 2 * self.title_margin.get()).max(4);
        let mut name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if char_count(&name) > room {
            name = name.chars().take((room - 3) as usize).collect::<String>() + "...";
        }
        format!(" {name} ")
    }
}

/// Where the quick view opens its files.
static OPENER: Background = Background::new("nav-quick", 2);

/// The quick view's viewer and the file it was asked for last, as handles an
/// effect can hold: the manager's effect shows files through one, since it
/// cannot hold the tree.
#[derive(Clone)]
pub struct QuickOpener {
    pub viewer: FileViewer,
    wanted: Rc<RefCell<Option<PathBuf>>>,
    repeats: Repeats,
}

impl QuickOpener {
    /// Show `path`, unless it is already showing; nothing for anything but a
    /// file.  Python's `QuickViewer.show`: the file is opened on a thread,
    /// and shown only if it is still the one asked for when it lands.
    pub fn show(&self, path: Option<&Path>) {
        let viewer = &self.viewer;
        if let Some(path) = path
            && viewer.path.get_untracked().as_deref() == Some(path)
            && viewer.has_source()
        {
            *self.wanted.borrow_mut() = Some(path.to_path_buf());
            return;
        }
        *self.wanted.borrow_mut() = path.map(Path::to_path_buf);
        let Some(path) = path else {
            viewer.close_file();
            return;
        };
        let (viewer, wanted, path) = (viewer.clone(), self.wanted.clone(), path.to_path_buf());
        OPENER.run(&self.repeats, opener(&path), move |opened| {
            let is_wanted = wanted.borrow().as_deref() == Some(path.as_path());
            match opened {
                // Not a file -- a directory, a device -- or not readable.
                Err(_) => {
                    if is_wanted {
                        viewer.close_file();
                    }
                }
                // The cursor has moved on.
                Ok(source) if !is_wanted => source.close(),
                Ok(source) => viewer.show(source),
            }
        });
    }
}

impl QuickViewerEvents for QuickViewer {
    async fn on_bar_scroll(&mut self, _id: WidgetId, tree: &mut Tree, event: &ScrollEvent) -> bool {
        let viewer = tree.get::<FileViewer>(self.viewer).expect("a FileViewer");
        viewer.seek(bar_offset(event.value, viewer.size.get_untracked()));
        true
    }
}

impl Widget for QuickViewer {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// The file's name across the top frame.
    fn parts(&self) -> &'static [&'static str] {
        &["title"]
    }

    fn render_in_tree(&self, _id: WidgetId, tree: &Tree, frame: &Frame, surface: &mut dyn Surface) {
        if frame.width < 2 || frame.height < 2 {
            return;
        }
        surface.draw_box(
            0,
            0,
            frame.width,
            frame.height,
            frame.style,
            self.geometry.box_charset(),
            Some(' '),
        );
        let Some(viewer) = tree.get::<FileViewer>(self.viewer) else {
            return;
        };
        let title = self.title_text(viewer);
        if !title.is_empty() {
            surface.draw_text(
                ((frame.width - char_count(&title)) / 2).max(1),
                0,
                &title,
                self.geometry.part_style("title", &[], &[]),
                None,
            );
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        QuickViewerMarkup::TYPE_NAMES.to_vec()
    }
}
