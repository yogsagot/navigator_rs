//! The frame and the following behind `quick_viewer.nml`.
//!
//! **It follows the active panel**, as `SendLocated` made DOS Navigator's do:
//! every move of the panel's cursor sends the file under it here, and a file
//! already showing is left where it was scrolled to (`cmLoadViewFile`
//! compared the names).  A directory, `..` or a file that will not open shows
//! nothing, which is what `ReadFile` failing left on DN's screen.
//!
//! **The keys that move are the viewer's**; F3, F4 and the rest stay the
//! file panel's, whose status line DN kept showing while the quick view was
//! up.

use std::path::Path;

use navkit::widget::Geometry;
use navkit::{Frame, Surface, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::scroll_bar::ScrollEvent;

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
        QuickViewer { markup, geometry }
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

/// Show `path` in the quick view's `viewer`, unless it is already showing;
/// nothing for anything but a file.  Python's `QuickViewer.show`, over the
/// viewer: the manager's effect calls it holding a clone of the viewer,
/// since it cannot hold the tree.
pub fn show_in(viewer: &FileViewer, path: Option<&Path>) {
    if let Some(path) = path
        && viewer.path.get_untracked().as_deref() == Some(path)
        && viewer.has_source()
    {
        return;
    }
    match path {
        Some(path) if path.is_file() => {
            if viewer.open(path).is_err() {
                viewer.close_file();
            }
        }
        _ => viewer.close_file(),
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
