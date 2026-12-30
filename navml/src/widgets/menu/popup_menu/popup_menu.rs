//! A menu box opened on its own, anywhere, answering with the entry chosen.
//!
//! Turbo Vision's `TMenuPopup`: what DOS Navigator's `SelectDrive` ran to
//! offer the drive letters over a panel.  It is one [`MenuBox`], without the
//! bar, on a modal layer that covers the screen and takes every key and
//! click, and it is run the way a dialog is -- [`PopupMenu::execute`]
//! returns once it closes, with the [`MenuItem`] chosen or `None` -- so the
//! same rule holds: **spawn it, never await it inside a handler.**
//!
//! The keys are `TMenuView.Execute`'s for a box: Up and Down move, skipping
//! lines and wrapping round, Home and End go to the ends, Enter or the marked
//! letter chooses, Esc closes.  A click chooses what it is released on, and a
//! press outside the box closes it.
//!
//! **A box taller than the screen is cut to it and scrolls** ([`MenuBox`] has
//! how); PgUp and PgDn then move a box's height, and the wheel moves the
//! selection one entry, without wrapping round.
//!
//! **A submenu opens beside its entry**, as a [`MenuSession`]'s does: Enter,
//! Right or a click on a [`SubMenu`] entry opens its box two columns in and
//! one row under the entry, Esc or Left closes the top box, and the answer is
//! the [`MenuItem`] chosen at whatever depth.  [`PopupMenu::menu_box`] stays
//! the first box; [`PopupMenu::boxes`] is the open stack.
//!
//! [`MenuSession`]: crate::widgets::menu::menu_bar::menu_session::MenuSession
//!
//! **A caller can add keys** ([`PopupMenu::keys`]): one of them closes the
//! box answering with the entry selected in the top box, enabled or not, and the answer's
//! [`PopupAnswer::pressed`] names the key -- so the caller can act on that
//! entry and open the box again, as the bookmarks' box does to move one.
//!
//! **An entry need not ask for a command.**  A bar's item without one is
//! greyed until its feature exists; a popup's entries are usually choices its
//! caller reads off the answer, so here an item is enabled unless it is
//! `disabled`, and only one that does name a command is asked whether it
//! would run ([`PopupBox::enabled`]).
//!
//! **The popup owns its menu.**  Python's menu is an object nobody else
//! holds once the popup is gone; here its entries are nodes in the arena, so
//! `execute` discards the menu with the popup.  The answer is the chosen
//! item's id, which the caller compares with the ids it noted while building
//! the menu.  Python reads `pressed` and `selected` off the popup after
//! `execute`; here they come back in the [`PopupAnswer`].

use navkit::application::{Waker, is_dispatching};
use navkit::events::{KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Surface, Tree, Widget, WidgetId, handled};
use tokio::sync::oneshot;

use crate::widgets::dialog::dialog::DialogError;
use crate::widgets::menu::menu_bar::menu_session::letter;
use crate::widgets::menu::menu_box::MenuBox;
use crate::widgets::menu::menu_item::MenuItem;
use crate::widgets::menu::sub_menu::SubMenu;

/// A [`MenuBox`] whose command-less items are choices, not stubs.
pub struct PopupBox {
    pub menu_box: MenuBox,
}

impl PopupBox {
    /// A box for `menu` at `frame`, judged from `behind`.
    pub fn with(
        tree: &mut Tree,
        frame: Frame,
        menu: Option<WidgetId>,
        behind: Option<WidgetId>,
    ) -> WidgetId {
        tree.insert_with(frame, |geometry| PopupBox {
            menu_box: MenuBox::new(geometry, menu, behind),
        })
    }

    /// Whether choosing `entry` would do anything: an item without a command
    /// unless it is `disabled`, anything else as [`MenuBox::enabled`] says.
    pub fn enabled(tree: &Tree, entry: WidgetId, behind: Option<WidgetId>) -> bool {
        if let Some(item) = tree.get::<MenuItem>(entry)
            && item.command.get().is_none()
        {
            return !tree.geometry(entry).disabled.get();
        }
        MenuBox::enabled(tree, entry, behind)
    }
}

impl Widget for PopupBox {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    fn type_names(&self) -> Vec<&'static str> {
        vec!["PopupBox", "MenuBox"]
    }

    fn render_in_tree(&self, _id: WidgetId, tree: &Tree, frame: &Frame, surface: &mut dyn Surface) {
        self.menu_box.paint(tree, frame, surface, PopupBox::enabled);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.menu_box)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.menu_box)
    }
}

/// What [`PopupMenu::execute`] answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PopupAnswer {
    /// The item chosen, or `None` for Esc -- or, after one of the caller's
    /// keys, the entry selected, whatever it is.
    pub chosen: Option<WidgetId>,
    /// Which of [`PopupMenu::keys`] closed the box, by its canonical name,
    /// or `None` if it was not one of them.
    pub pressed: Option<String>,
    /// The index of the entry selected when the box closed.
    pub selected: i32,
}

/// What `execute` waits for: the popup, and its answer.
type Closed = Result<(WidgetId, PopupAnswer), DialogError>;

/// `menu`'s entries in a box at `at`, the entry `start` selected.
pub struct PopupMenu {
    pub geometry: Geometry,
    /// The submenu whose entries the box shows; discarded with the popup.
    pub menu: WidgetId,
    /// Where the box's top left corner goes, in screen coordinates; it is
    /// moved back onto the screen if it would not fit.
    pub at: (i32, i32),
    /// The entry selected when the box opens; -1 for the first one.
    pub start: i32,
    /// The widget whose point of view decides whether an entry that names a
    /// command is enabled.
    pub behind: Option<WidgetId>,
    /// Keys that close the box on the entry selected; see the module.
    pub keys: Vec<String>,
    /// The first box, once open.
    pub menu_box: Option<WidgetId>,
    pending: Option<oneshot::Sender<Closed>>,
}

impl PopupMenu {
    /// A popup of an empty menu at the corner, as Python's defaults make.
    pub fn insert(tree: &mut Tree, _frame: Frame) -> WidgetId {
        let menu = SubMenu::insert(tree, Frame::default());
        PopupMenu::with(tree, menu, (0, 0), -1, None)
    }

    /// A layer over the whole of whatever it is overlaid on, not yet open:
    /// `menu`'s box goes at `x`, `y` with entry `current` selected.
    pub fn with(
        tree: &mut Tree,
        menu: WidgetId,
        (x, y): (i32, i32),
        current: i32,
        behind: Option<WidgetId>,
    ) -> WidgetId {
        tree.insert_with(Frame::default(), |geometry| {
            geometry.modal.set(true);
            geometry.can_focus.set(true);
            // The layer covers its parent, all four sides bound, as a menu's
            // does.
            geometry.x.bind(|| 0);
            geometry.y.bind(|| 0);
            geometry
                .width
                .bind(move || geometry.parent.get().map_or(0, |parent| parent.width.get()));
            geometry.height.bind(move || {
                geometry
                    .parent
                    .get()
                    .map_or(0, |parent| parent.height.get())
            });
            PopupMenu {
                geometry,
                menu,
                at: (x, y),
                start: current,
                behind,
                keys: Vec::new(),
                menu_box: None,
                pending: None,
            }
        })
    }

    /// The `(width, height)` the box for `menu` takes.
    pub fn measure(tree: &Tree, menu: WidgetId, behind: Option<WidgetId>) -> (i32, i32) {
        MenuBox::measure(tree, menu, behind)
    }

    // -- running -----------------------------------------------------------

    /// Show the popup `make` builds and answer with the item chosen, or
    /// `None` for Esc, and which of its keys closed it.
    pub async fn execute(
        waker: &Waker,
        make: impl FnOnce(&mut Tree) -> WidgetId + Send + 'static,
    ) -> Result<PopupAnswer, DialogError> {
        if is_dispatching() {
            return Err(DialogError::AwaitedFromHandler);
        }
        let (sender, receiver) = oneshot::channel::<Closed>();
        waker.call(move |context| {
            let tree = &mut context.tree;
            let id = make(tree);
            if tree.root().is_none() {
                let _ = sender.send(Err(DialogError::NoApplication));
                return;
            }
            let popup = tree.get_mut::<PopupMenu>(id).expect("a PopupMenu");
            if popup.pending.is_some() {
                let _ = sender.send(Err(DialogError::AlreadyShowing("PopupMenu".into())));
                return;
            }
            popup.pending = Some(sender);
            tree.overlay(id);
            PopupMenu::open(id, tree);
        });
        let (id, chosen) = receiver.await.map_err(|_| DialogError::NoApplication)??;
        waker.call(move |context| {
            let tree = &mut context.tree;
            let menu = tree.get::<PopupMenu>(id).map(|popup| popup.menu);
            tree.discard(id);
            if let Some(menu) = menu {
                tree.discard(menu);
            }
        });
        Ok(chosen)
    }

    /// Come down, answering `result`.
    pub fn close(&mut self, id: WidgetId, tree: &mut Tree, result: Option<WidgetId>) {
        self.close_with(id, tree, result, None);
    }

    fn close_with(
        &mut self,
        id: WidgetId,
        tree: &mut Tree,
        chosen: Option<WidgetId>,
        pressed: Option<String>,
    ) {
        let selected = self
            .menu_box
            .map_or(-1, |opened| a_box(tree, opened).current.get_untracked());
        match self.pending.take() {
            Some(pending) => {
                let answer = PopupAnswer {
                    chosen,
                    pressed,
                    selected,
                };
                let _ = pending.send(Ok((id, answer)));
            }
            None => {
                if let Some(parent) = tree.parent(id) {
                    tree.remove(parent, id);
                }
            }
        }
    }

    /// The open boxes, the first one first and the one taking keys last.
    pub fn boxes(tree: &Tree, id: WidgetId) -> Vec<WidgetId> {
        tree.children(id)
            .iter()
            .copied()
            .filter(|&child| tree.get::<PopupBox>(child).is_some())
            .collect()
    }

    fn open(id: WidgetId, tree: &mut Tree) {
        let popup = tree.get::<PopupMenu>(id).expect("a PopupMenu");
        let (menu, at, start, behind) = (popup.menu, popup.at, popup.start, popup.behind);
        let layer = popup.geometry;
        let opened = PopupMenu::drop_box(id, tree, layer, menu, at, start, behind);
        tree.get_mut::<PopupMenu>(id).expect("a PopupMenu").menu_box = Some(opened);
    }

    /// A box for `menu` with its corner at `x`, `y`, kept on the screen:
    /// Python's `_drop`.  The popup may be out of the tree (its own key is
    /// running), so what it holds is passed.
    fn drop_box(
        id: WidgetId,
        tree: &mut Tree,
        layer: Geometry,
        menu: WidgetId,
        (x, y): (i32, i32),
        current: i32,
        behind: Option<WidgetId>,
    ) -> WidgetId {
        let (width, height) = PopupMenu::measure(tree, menu, behind);
        let (layer_width, layer_height) = (layer.width.get(), layer.height.get());
        let width = width.min(layer_width.max(10));
        let height = height.min(layer_height.max(3));
        let frame = Frame {
            x: x.min(layer_width - width).max(0),
            y: y.min(layer_height - height).max(0),
            width,
            height,
            ..Frame::default()
        };
        let opened = PopupBox::with(tree, frame, Some(menu), behind);
        tree.add(id, opened);
        let menu_box = a_box(tree, opened);
        if menu_box.selectable(tree, current) {
            menu_box.current.set(current);
        } else {
            menu_box.current.set(-1);
            menu_box.step(tree, 1);
        }
        opened
    }

    /// Close every box opened after `opened`.
    fn close_after(id: WidgetId, tree: &mut Tree, opened: WidgetId) {
        let boxes = PopupMenu::boxes(tree, id);
        let Some(at) = boxes.iter().position(|&each| each == opened) else {
            return;
        };
        for &later in &boxes[at + 1..] {
            tree.discard(later);
        }
    }

    /// Enter on entry `index` of the top box: open a submenu beside it, or
    /// close with an item, if it can be chosen.
    pub fn choose(&mut self, id: WidgetId, tree: &mut Tree, index: i32) {
        if let Some(&top) = PopupMenu::boxes(tree, id).last() {
            self.choose_in(id, tree, top, index);
        }
    }

    /// Enter on entry `index` of `opened`.
    fn choose_in(&mut self, id: WidgetId, tree: &mut Tree, opened: WidgetId, index: i32) {
        let menu_box = a_box(tree, opened);
        let entries = menu_box.entries(tree);
        let Some(&entry) = usize::try_from(index).ok().and_then(|at| entries.get(at)) else {
            return;
        };
        menu_box.current.set(index);
        if !PopupBox::enabled(tree, entry, self.behind) {
            return;
        }
        if tree.get::<SubMenu>(entry).is_some() {
            PopupMenu::close_after(id, tree, opened);
            let frame = tree.frame(opened);
            let top = a_box(tree, opened).top.get();
            let at = (frame.x + 2, frame.y + index - top + 2);
            PopupMenu::drop_box(id, tree, self.geometry, entry, at, -1, self.behind);
        } else if tree.get::<MenuItem>(entry).is_some() {
            self.close(id, tree, Some(entry));
        }
    }

    fn key(&mut self, id: WidgetId, tree: &mut Tree, event: &KeyEvent) {
        let boxes = PopupMenu::boxes(tree, id);
        let Some(&opened) = boxes.last() else {
            return;
        };
        let menu_box = a_box(tree, opened);
        let current = menu_box.current;
        let keys: Vec<&str> = self.keys.iter().map(String::as_str).collect();
        if event.matches(&["escape"]) {
            if boxes.len() > 1 {
                tree.discard(opened);
            } else {
                self.close(id, tree, None);
            }
        } else if event.matches(&["left"]) && boxes.len() > 1 {
            tree.discard(opened);
        } else if event.matches(&["right"]) {
            let entries = menu_box.entries(tree);
            let on_submenu = usize::try_from(current.get_untracked())
                .ok()
                .and_then(|index| entries.get(index))
                .is_some_and(|&entry| tree.get::<SubMenu>(entry).is_some());
            if on_submenu {
                self.choose_in(id, tree, opened, current.get_untracked());
            }
        } else if !keys.is_empty() && event.matches(&keys) {
            let entries = menu_box.entries(tree);
            let selected = usize::try_from(current.get_untracked())
                .ok()
                .and_then(|index| entries.get(index).copied());
            self.close_with(id, tree, selected, Some(event.name()));
        } else if event.matches(&["up"]) {
            menu_box.step(tree, -1);
        } else if event.matches(&["down"]) {
            menu_box.step(tree, 1);
        } else if event.matches(&["pageup"]) {
            menu_box.page(tree, -1);
        } else if event.matches(&["pagedown"]) {
            menu_box.page(tree, 1);
        } else if event.matches(&["home"]) {
            current.set(-1);
            menu_box.step(tree, 1);
        } else if event.matches(&["end"]) {
            current.set(menu_box.entries(tree).len() as i32);
            menu_box.step(tree, -1);
        } else if event.matches(&["enter"]) {
            self.choose(id, tree, current.get_untracked());
        } else if let Some(char) = event.char
            && !event.ctrl
        {
            let index = letter(tree, &menu_box.entries(tree), char);
            if index >= 0 {
                self.choose(id, tree, index);
            }
        }
    }

    fn click(&mut self, id: WidgetId, tree: &mut Tree, event: &MouseClickEvent) {
        let boxes = PopupMenu::boxes(tree, id);
        let Some(&top) = boxes.last() else {
            return;
        };
        if matches!(event.button, MouseButton::WheelUp | MouseButton::WheelDown) {
            let delta = if event.button == MouseButton::WheelUp {
                -1
            } else {
                1
            };
            a_box(tree, top).move_selection(tree, delta);
            return;
        }
        if event.button != MouseButton::Left || event.is_wheel() {
            return;
        }
        let under = boxes
            .iter()
            .rev()
            .copied()
            .find(|&each| tree.frame(each).contains(event.x, event.y));
        if let Some(opened) = under {
            let frame = tree.frame(opened);
            let menu_box = a_box(tree, opened);
            let row = menu_box.entry_at(tree, event.y - frame.y);
            let inside = frame.x + 2 <= event.x && event.x < frame.x + frame.width - 2;
            if row >= 0 && inside && menu_box.selectable(tree, row) {
                if event.action == MouseAction::Release {
                    self.choose_in(id, tree, opened, row);
                } else {
                    menu_box.current.set(row);
                    PopupMenu::close_after(id, tree, opened);
                }
            }
            return;
        }
        if event.action == MouseAction::Press {
            self.close(id, tree, None);
        }
    }
}

fn a_box(tree: &Tree, id: WidgetId) -> &MenuBox {
    tree.find::<MenuBox>(id).expect("a MenuBox")
}

impl Widget for PopupMenu {
    /// The boxes are placed when they open, never by a cascade.
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, _width: i32, _height: i32) {}

    /// The box over its shadow; the layer itself paints and dims nothing.
    fn dims_beneath(&self) -> bool {
        false
    }

    /// Taken down some other way -- the application stopping, say -- it
    /// answers nothing chosen.
    fn unmounting(&mut self, id: WidgetId, _tree: &mut Tree) {
        if let Some(pending) = self.pending.take() {
            let _ = pending.send(Ok((id, PopupAnswer::default())));
        }
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.key(id, tree, event);
        handled(true)
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        self.click(id, tree, event);
        handled(true)
    }
}
