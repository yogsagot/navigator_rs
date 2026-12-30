//! Alt+F6: the name at the cursor edited where it stands -- DN's
//! `CM_RenameSingle`.
//!
//! DOS Navigator laid a `TInputFName` (SWE.PAS) over the name in the panel
//! and renamed the file when it ended.  `TInputString` ended on Enter, Esc,
//! Up, Down, Left at the line's start and Right at its end; whatever ended it
//! other than Enter was handed back to the panel afterwards, so Down renames
//! and moves on.  Here Esc cancels: DN renamed even then, which a key that
//! reads as *never mind* everywhere else should not do.
//!
//! `TInputFName` was laid out as an 8.3 name, its dot fixed in the ninth
//! cell; a POSIX name has no such shape, and the line is as wide as the name
//! column.  DN's filter kept DOS's forbidden characters out; here only `/`
//! cannot be in a name, and is not typed.
//!
//! Rust-only, as Python's is Python only: an [`InputLine`] embedded, run as
//! `Dialog::execute` runs a dialog -- overlaid, awaited through a oneshot
//! that ending it or its unmounting answers, then discarded.

use navkit::application::{Waker, is_dispatching};
use navkit::events::{ClickOutsideEvent, CustomEvent, KeyEvent, MouseAction, MouseClickEvent};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId};
use navml::component::Component;
use navml::widgets::dialog::dialog::DialogError;
use navml::widgets::dialog::input_line::InputLine;
use tokio::sync::oneshot;

/// How it ended: the name, None for Esc, and the key to hand back to the
/// panel, if any.
pub type Ended = (Option<String>, Option<KeyEvent>);

/// An input line over a panel's name, run like a dialog.
pub struct FastRenameLine {
    pub base: InputLine,
    /// Whoever awaits [`FastRenameLine::execute`].
    pending: Option<oneshot::Sender<(WidgetId, Ended)>>,
}

impl FastRenameLine {
    /// The keys that end it and are then the panel's (`TInputString`).
    pub const PASSED_ON: [&'static str; 2] = ["up", "down"];

    /// Over the name whose first cell is `x`, `y`, `width` cells wide: one
    /// cell further left, where the line keeps its scroll arrow, so the text
    /// stays where the name was.
    pub fn insert_over(tree: &mut Tree, name: &str, x: i32, y: i32, width: i32) -> WidgetId {
        let id = tree.insert_building(Frame::default(), FastRenameLine::build);
        // Bound, not set: the screen's layout arranges every child of the
        // root but steps around a side that is bound, as Python's are.
        let geometry = tree.geometry(id);
        let (x, width) = ((x - 1).max(0), width + 1);
        geometry.x.bind(move || x);
        geometry.y.bind(move || y);
        geometry.width.bind(move || width);
        geometry.height.bind(|| 1);
        geometry.modal.set(true);
        let line = tree.get::<FastRenameLine>(id).expect("a FastRenameLine");
        line.base.value.set(name.to_string());
        // `SetData` selected it all, the cursor at the end.
        line.base.select_all();
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> FastRenameLine {
        FastRenameLine {
            base: InputLine::build(tree, id, geometry),
            pending: None,
        }
    }

    /// Show the line `make` builds; how it ended, once it has.
    pub async fn execute(
        waker: &Waker,
        make: impl FnOnce(&mut Tree) -> WidgetId + Send + 'static,
    ) -> Result<Ended, DialogError> {
        if is_dispatching() {
            return Err(DialogError::AwaitedFromHandler);
        }
        let (sender, receiver) = oneshot::channel();
        let (failed, refusal) = oneshot::channel();
        waker.call(move |context| {
            let tree = &mut context.tree;
            let id = make(tree);
            if tree.root().is_none() {
                let _ = failed.send(DialogError::NoApplication);
                return;
            }
            tree.get_mut::<FastRenameLine>(id)
                .expect("a FastRenameLine")
                .pending = Some(sender);
            tree.overlay(id);
            tree.focus(id);
        });
        let (id, ended) = tokio::select! {
            ended = receiver => ended.map_err(|_| DialogError::NoApplication)?,
            Ok(error) = refusal => return Err(error),
        };
        waker.call(move |context| context.tree.discard(id));
        Ok(ended)
    }

    fn end(&mut self, id: WidgetId, name: Option<String>, key: Option<KeyEvent>) {
        if let Some(pending) = self.pending.take() {
            let _ = pending.send((id, (name, key)));
        }
    }
}

impl Widget for FastRenameLine {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.base.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.base)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["FastRenameLine"];
        names.extend(self.base.type_names());
        names
    }

    /// The panel behind stays at full strength, the line being part of it.
    fn dims_beneath(&self) -> bool {
        false
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.base.mounted(id, tree);
    }

    /// Answer anyway, as a cancel, if something else took it away.
    fn unmounting(&mut self, id: WidgetId, _tree: &mut Tree) {
        self.end(id, None, None);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            let (start, end) = self.base.selection();
            let selected = start != end;
            let value = self.base.value.get_untracked();
            let cursor = self.base.cursor.get_untracked();
            if event.matches(&["escape"]) {
                self.end(id, None, None);
            } else if event.matches(&["enter"]) {
                self.end(id, Some(value), None);
            } else if event.matches(&FastRenameLine::PASSED_ON)
                || (event.matches(&["left"]) && cursor == 0 && !selected)
                || (event.matches(&["right"]) && cursor == value.chars().count() && !selected)
            {
                self.end(id, Some(value), Some(event.clone()));
            } else if event.char == Some('/') {
                // Never part of a name.
            } else {
                self.base.on_key(id, tree, event).await;
            }
            true
        })
    }

    /// A press on the line edits it; one anywhere else on its row cancels.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            let width = tree.geometry(id).width.get_untracked();
            if (0..width).contains(&event.x) && event.y == 0 {
                return self.base.on_mouse_click(id, tree, event).await;
            }
            if event.action == MouseAction::Press {
                self.end(id, None, None);
            }
            true
        })
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        self.base.on_double_click(id, tree, event)
    }

    /// A press anywhere off the line cancels.  Python's modal hears it as
    /// any press, outside its rectangle; navkit hands it over as a
    /// [`ClickOutsideEvent`], always a press.
    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.downcast_ref::<ClickOutsideEvent>().is_some() {
            self.end(id, None, None);
            return navkit::handled(true);
        }
        self.base.on_custom_event(id, tree, event)
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.base.cursor_position()
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.base.render(frame, surface);
    }
}
