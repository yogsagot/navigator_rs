//! The handlers behind `manager.nml`.
//!
//! The file manager window.  What the document says is the two panels, their
//! geometry and the keys; what is left here is the logic -- what the commands
//! do, which panel is active, and where the panels open.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use navkit::application::Waker;
use navkit::commands::{Binding, Command};
use navkit::events::{CustomEvent, DoubleClickEvent, EventType, MouseClickEvent};
use navkit::reactive::{Computed, Reactive, untracked};
use navkit::timers::Repeat;
use navkit::widget::Geometry;
use navkit::{Frame, Handled, KeyEvent, Surface, Tree, Widget, WidgetId, handled};
use navml::widgets::desktop::Desktop;
use navml::widgets::dialog::button::Button;
use navml::widgets::dialog::control::escape_caption;
use navml::widgets::dialog::dialog::{Answer, Dialog, DialogError};
use navml::widgets::dialog::field::Field;
use navml::widgets::dialog::input_line::InputLine;
use navml::widgets::dialog::list_viewer::Item;
use navml::widgets::dialog::tree_view::ChosenEvent;
use navml::widgets::menu::menu_item::MenuCommand;
use navml::widgets::menu::popup_menu::PopupMenu;
use navml::widgets::menu::sub_menu::{self, Place, SubMenu, add_item, add_line};
use navml::widgets::window::Window;
use tokio::sync::oneshot;

use crate::bookmarks;
use crate::commands::ToggleConsole;
use crate::file_history::{open_editor, open_viewer};
use crate::fileattr::{self, AttrJob, AttrRequest};
use crate::filecopy::{self, CopyJob, CopyRequest, OverwriteAnswer, Question, Reply};
use crate::fileerase::{self, EraseJob, EraseQuestion, EraseReply, EraseRequest};
use crate::filefind::{self, FindJob, FindListing, FindRequest, Found};
use crate::filelink::{self, LinkRequest};
use crate::job::FileJob;
use crate::job::Job;
use crate::makelist::make_lines;
use crate::models::bookmark::Bookmark;
use crate::printing::Spooler;
use crate::progress::{PROGRESS_DELAY, PROGRESS_TICK, close_box, run_with_progress};
use crate::settings;
use crate::subshell::shell_quote;
use crate::widgets::editor::edit_file_dialog::EditFileDialog;
use crate::widgets::editor::edit_window::FileSaved;
use crate::widgets::editor::edit_window::edit_window::{ask, say};
use crate::widgets::editor::loading::slow_delay;
use crate::widgets::file_ops::attr_dialog::AttrDialog;
use crate::widgets::file_ops::attr_dialog::attr_dialog::gatherer;
use crate::widgets::file_ops::copy_dialog::CopyDialog;
use crate::widgets::file_ops::copy_progress::CopyProgress;
use crate::widgets::file_ops::delete_dialog::DeleteDialog;
use crate::widgets::file_ops::delete_progress::DeleteProgress;
use crate::widgets::file_ops::erase_query::EraseQuery;
use crate::widgets::file_ops::link_dialog::LinkDialog;
use crate::widgets::file_ops::mkdir_dialog::MkdirDialog;
use crate::widgets::file_ops::overwrite_query::OverwriteQuery;
use crate::widgets::file_ops::write_win::WriteWin;
use crate::widgets::manager::bookmark_label_dialog::BookmarkLabelDialog;
use crate::widgets::manager::commands::{
    ChangeAttributes, ChangeDirectory, Copy, Delete, DeleteSingle, DiskInfo, Edit, EditNamed,
    GoParent, InvertSelection, MakeDirectory, MakeLink, PrintFile, QuickView, RenameMove, Rescan,
    ScrollNames, SelectGroup, SortBy, SwitchPanel, ToggleHidden, ToggleMark, ToggleShowMode,
    ToggleTree, UnselectGroup, View, ViewAsHex, ViewAsText,
};
use crate::widgets::manager::commands::{ChangeDrive, ChangeLeft, ChangeRight};
use crate::widgets::manager::commands::{
    ChangeInactive, CompareDir, CountLength, FastRename, FindFile, HideInactive, HideLeft,
    HideRight, MakeList, PanelSetup, ReadFileList, SwapPanels,
};
use crate::widgets::manager::fast_rename::FastRenameLine;
use crate::widgets::manager::find_file_dialog::FindFileDialog;
use crate::widgets::manager::find_progress::FindProgress;
use crate::widgets::manager::info_panel::InfoPanel;
use crate::widgets::manager::make_list_dialog::{MakeList as MakeListAnswer, MakeListDialog};
use crate::widgets::manager::panel::panel::{SORT_MODES, error_text, make_entry};
use crate::widgets::manager::panel::{DirEntry, Panel};
use crate::widgets::manager::select_dialog::SelectDialog;
use crate::widgets::shell::command_line::CommandLine;
use crate::widgets::shell::shell::Shell;
use crate::widgets::tree::change_dir_dialog::ChangeDirDialog;
use crate::widgets::tree::directory_tree::DirectoryTree;
use crate::widgets::tree::directory_tree::directory_tree::{path_of, show_path};
use crate::widgets::viewer::file_viewer::ViewMode;
use crate::widgets::viewer::quick_viewer::QuickViewer;
use navml::widgets::dialog::commands::QuickSearch;

/// The markup half, generated from `manager.nml` into `OUT_DIR`, in its own
/// module so the document's `use` lines cannot collide with this file's.
///
/// `dead_code` is allowed because the generated half declares every id for
/// whoever reads it, which in a binary may be nobody -- no mistake in either
/// half.
#[allow(dead_code)]
mod manager_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/manager/manager/manager_nml.rs"
    ));
}

pub use manager_nml::{ManagerEvents, ManagerMarkup};

/// A panel's `path` and `selected`, as `Copy` handles.
type PanelCells = (Reactive<PathBuf>, Computed<Option<Item>>);

/// Run a command line as though it had been typed: F3 and F4 with the
/// internal viewer or editor turned off.
///
/// Raised by the manager, which knows the file and not the shell, and taken
/// by whoever runs commands -- `Shell`, in Navigator -- as `ExecuteFile` is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunExternal {
    pub command: String,
}

impl CustomEvent for RunExternal {}

/// One of the file manager's two sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    /// The side across from this one.
    pub fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

/// A rectangle: `x`, `y`, `width`, `height`.
type Rect = (i32, i32, i32, i32);

/// What hiding a side set aside, for growing back: the rectangle and
/// `zoomed` before, the rectangle after, and the two sides' widths.
#[derive(Debug, Clone, Copy)]
struct Collapse {
    before: Rect,
    zoomed: bool,
    hidden_width: i32,
    kept_width: i32,
    after: Rect,
}

/// The file manager: two panels, in a window on the desktop.
pub struct Manager {
    pub markup: ManagerMarkup,
    /// Whichever panel has the keyboard, or had it last.
    ///
    /// **Last, not "the left one"**, while the focus is somewhere else --
    /// the console after Ctrl+O, a dialog.  DOS Navigator's active panel
    /// stayed active while its user screen was up, and a command typed then
    /// ran in *its* directory; answering "left" whenever neither panel held
    /// the keyboard sent the shell back to the left panel's directory the
    /// moment the console was shown.  While the tree stands in for one
    /// panel, the other is the active one whether or not it holds the
    /// keyboard: it is the one the tree steers.
    pub active_panel: Computed<WidgetId>,
    /// The panel that is not the active one, showing or not.
    ///
    /// While the tree or the quick view stands in for it, it is the panel
    /// they stand in for: its directory is still where DN's
    /// `cmPushFirstName` would have pointed a copy.
    pub passive_panel: Computed<WidgetId>,
    /// The two panels' `path` cells and `selected` computeds, kept so a
    /// panel's directory and entry can be read while the panel is out of the
    /// tree running its own key or click -- Enter on an executable runs it in
    /// that directory, a Ctrl+double click types the entry's name.
    panel_cells: [PanelCells; 2],
    /// The quick view's `FileViewer`: what Tab gives the keyboard to.
    quick_viewer: WidgetId,
    /// The panel that last held the keyboard: what `active_panel` answers
    /// while neither does.  Kept by an effect registered in `mounted`.
    last_panel: Reactive<Option<WidgetId>>,
    /// The panel something else stands in for -- the directory tree
    /// (Ctrl+T) or the quick view (Ctrl+Q) -- and that something, or `None`
    /// for both while the two panels are showing.  DOS Navigator's
    /// `LType`/`RType`: one side at a time is ever not a panel.  Reactive, so
    /// `active_panel` and the follow effects move with them.
    pub replaced: Reactive<Option<WidgetId>>,
    pub replacement: Reactive<Option<WidgetId>>,
    /// The panel the directory tree stands in for, or `None` while there is
    /// none.
    pub tree_replaces: Computed<Option<WidgetId>>,
    /// How long the tree's cursor has to rest before the panel follows it:
    /// [`Manager::LOCATE_DELAY`] unless a test shortens it, as Python's
    /// monkeypatches the class attribute.
    pub locate_delay: Reactive<Duration>,
    /// The side Ctrl+F1 or Ctrl+F2 has hidden, or `None` while both are
    /// showing.  DOS Navigator's `LVisible` and `RVisible`, of which at most
    /// one was ever false.
    pub hidden_side: Reactive<Option<Side>>,
    /// What hiding a side set aside; see [`Collapse`].
    collapse: Cell<Option<Collapse>>,
}

impl std::ops::Deref for Manager {
    type Target = ManagerMarkup;

    fn deref(&self) -> &ManagerMarkup {
        &self.markup
    }
}

impl Manager {
    /// DOS Navigator's thirty ticks of the 18.2 Hz timer (`NeedLocated`).
    pub const LOCATE_DELAY: Duration = Duration::from_millis(1648);

    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Manager::build)
    }

    /// The file manager on `left` and `right`, not yet on a desktop.
    ///
    /// **Where the panels open is seeded rather than bound.**  A markup
    /// property line compiles to a binding, and [`Panel::enter`] assigns
    /// `path` every time the user descends a directory.  So a property a
    /// widget *navigates* can be given a starting value by its parent and
    /// cannot be bound to one.
    pub fn on(tree: &mut Tree, left: PathBuf, right: PathBuf) -> WidgetId {
        let id = Manager::insert(tree, Frame::default());
        let manager = tree.get::<Manager>(id).expect("a Manager");
        let (left_panel, right_panel) = (manager.left, manager.right);
        tree.get::<Panel>(left_panel)
            .expect("a Panel")
            .path
            .set(left);
        tree.get::<Panel>(right_panel)
            .expect("a Panel")
            .path
            .set(right);
        id
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Manager {
        let mut base = Window::build(tree, id, geometry);
        // The panels' frames are this window's frame.
        base.framed = false;
        let markup = ManagerMarkup::build(tree, id, base);
        let (left, right) = (markup.left, markup.right);
        let (left_geometry, right_geometry) = (tree.geometry(left), tree.geometry(right));
        let replaced = Reactive::new(None).named("Manager.replaced");
        let replacement = Reactive::new(None).named("Manager.replacement");
        let directory = markup.directory_tree;
        let tree_replaces = Computed::new(move || {
            if replacement.get() == Some(directory) {
                replaced.get()
            } else {
                None
            }
        })
        .named("Manager.tree_replaces");
        let last_panel = Reactive::new(None).named("Manager.last_panel");
        let active_panel = Computed::new(move || match replaced.get() {
            Some(replaced) if replaced == left => right,
            Some(_) => left,
            None if right_geometry.is_focused() => right,
            None if left_geometry.is_focused() => left,
            None => last_panel.get().unwrap_or(left),
        })
        .named("Manager.active_panel");
        let passive_panel = Computed::new(move || {
            if active_panel.get() == left {
                right
            } else {
                left
            }
        })
        .named("Manager.passive_panel");
        tree.geometry(markup.directory_tree).visible.set(false);
        tree.geometry(markup.quick).visible.set(false);
        tree.geometry(markup.info).visible.set(false);
        let cells = |panel: WidgetId| {
            let panel = tree.get::<Panel>(panel).expect("a Panel");
            (panel.path, panel.selected)
        };
        let panel_cells = [cells(left), cells(right)];
        let quick_viewer = tree
            .get::<QuickViewer>(markup.quick)
            .expect("a QuickViewer")
            .viewer;
        let mut markup = markup;
        markup.base.set_list_name(move |tree, id| {
            Manager::list_name(tree, id, left, right, replaced, active_panel)
        });
        Manager {
            markup,
            active_panel,
            passive_panel,
            last_panel,
            panel_cells,
            quick_viewer,
            replaced,
            replacement,
            tree_replaces,
            locate_delay: Reactive::new(Manager::LOCATE_DELAY).named("Manager.locate_delay"),
            hidden_side: Reactive::new(None).named("Manager.hidden_side"),
            collapse: Cell::new(None),
        }
    }

    /// The active panel's directory: what the window list shows for the
    /// manager `id`.
    ///
    /// DOS Navigator's double window passed `cmGetName` on to its panel.  A
    /// window in the background has lost the keyboard, so which panel was
    /// active is read off what it will get back -- the desktop's saved focus
    /// -- not off the focus.
    fn list_name(
        tree: &Tree,
        id: WidgetId,
        left: WidgetId,
        right: WidgetId,
        replaced: Reactive<Option<WidgetId>>,
        active_panel: Computed<WidgetId>,
    ) -> String {
        let saved = Window::desktop_of(tree, id)
            .and_then(|desktop| tree.get::<Desktop>(desktop))
            .and_then(|desktop| desktop.saved_focus(id));
        let panel = match saved {
            Some(saved)
                if replaced.get_untracked().is_none()
                    && !tree.holds(id, tree.focused())
                    && (saved == left || saved == right) =>
            {
                saved
            }
            _ => active_panel.get_untracked(),
        };
        Manager::path_of(tree, panel)
            .get_untracked()
            .display()
            .to_string()
    }

    /// The entry under `panel`'s cursor, unless it is `..`: what
    /// `cmSingleDel` takes, whatever is tagged.
    pub fn cursor_entry(tree: &Tree, panel: WidgetId) -> Option<DirEntry> {
        tree.get::<Panel>(panel)?
            .selected_entry()
            .filter(|entry| entry.name != "..")
    }

    /// DN's `GetSelection`: the tagged entries of `panel`, or else the one
    /// under its cursor.
    ///
    /// Empty when nothing is tagged and the cursor is on `..`, which is never
    /// a thing to copy.
    pub fn selection(tree: &Tree, panel: WidgetId) -> Vec<DirEntry> {
        let Some(panel) = tree.get::<Panel>(panel) else {
            return Vec::new();
        };
        let marked = panel.marked_entries();
        if !marked.is_empty() {
            return marked;
        }
        match panel.selected_entry() {
            Some(entry) if entry.name != ".." => vec![entry],
            _ => Vec::new(),
        }
    }

    /// The directory the active panel shows: read through the panel's cell,
    /// so it answers while the panel itself is out of the tree.
    pub fn active_path(&self) -> PathBuf {
        self.active_cells().0.get()
    }

    /// The active panel's directory and the entry under its cursor, if any;
    /// read as [`Manager::active_path`] is.
    pub fn active_entry(&self) -> Option<(PathBuf, DirEntry)> {
        let (path, selected) = self.active_cells();
        let entry = selected.get()?.get::<DirEntry>().cloned()?;
        Some((path.get(), entry))
    }

    fn active_cells(&self) -> PanelCells {
        let [left, right] = self.panel_cells;
        if self.active_panel.get() == self.left {
            left
        } else {
            right
        }
    }

    /// The path cell of panel `panel`.
    fn path_of(tree: &Tree, panel: WidgetId) -> Reactive<PathBuf> {
        tree.get::<Panel>(panel).expect("a Panel").path
    }

    /// Move the keyboard to the other panel, or between the panel and what
    /// stands in for the other one.
    pub fn switch_panel(&self, tree: &Tree) {
        if let Some(replacement) = self.replacement.get_untracked() {
            let target = if tree.geometry(replacement).focus_within.get_untracked() {
                self.active_panel.get_untracked()
            } else {
                self.focus_target(replacement)
            };
            tree.focus(target);
            return;
        }
        tree.focus(self.passive_panel.get());
    }

    // -- commands -----------------------------------------------------------
    //
    // The keys are the markup's `keys:` block.  Alt+X is not among them: a
    // way out of Navigator cannot live on a window the user can close, so it
    // is the application's.

    /// Run one of the panel commands; false for anything else.
    fn command(&mut self, id: WidgetId, tree: &mut Tree, event: &dyn CustomEvent) -> bool {
        let panel = self.active_panel.get();
        if event.downcast_ref::<SwitchPanel>().is_some() {
            self.switch_panel(tree);
        } else if event.downcast_ref::<Rescan>().is_some() {
            if tree.geometry(self.directory_tree).is_focused() {
                if let Some(directory) = tree.get::<DirectoryTree>(self.directory_tree) {
                    directory.reload();
                }
            } else if let Some(panel) = tree.get::<Panel>(panel) {
                panel.reload();
            }
        } else if event.downcast_ref::<ToggleTree>().is_some() {
            self.toggle_tree(tree);
        } else if event.downcast_ref::<ToggleShowMode>().is_some() {
            // Ctrl+Y: the active panel's next show mode -- simple, detailed,
            // list.
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.cycle_view_mode();
            }
        } else if event.downcast_ref::<SortBy>().is_some() {
            // Alt+B: the active panel's order, chosen from a box
            // (`CM_SortBy`).
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(choose_sort(waker, id, panel));
            }
        } else if event.downcast_ref::<ToggleHidden>().is_some() {
            // Ctrl+H: the active panel's dot-files, hidden or shown.
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.toggle_hidden();
            }
        } else if let Some(scroll) = event.downcast_ref::<ScrollNames>() {
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.scroll_names(scroll.step);
            }
        } else if event.downcast_ref::<QuickSearch>().is_some() {
            // Ctrl+S: the active panel starts its quick search.
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.start_quick_search();
            }
        } else if event.downcast_ref::<GoParent>().is_some() {
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.go_up();
            }
        } else if event.downcast_ref::<ToggleMark>().is_some() {
            // Insert: tag the active panel's entry and step down.
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.toggle_mark();
            }
        } else if let Some(invert) = event.downcast_ref::<InvertSelection>() {
            if let Some(panel) = tree.get::<Panel>(panel) {
                panel.invert_marks(invert.directories);
            }
        } else if let Some(select) = event.downcast_ref::<SelectGroup>() {
            // Started, not awaited, for the reason `MakeDirectory` gives.
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(select_group(waker, panel, true, select.invert));
            }
        } else if let Some(unselect) = event.downcast_ref::<UnselectGroup>() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(select_group(waker, panel, false, unselect.invert));
            }
        } else if event.downcast_ref::<QuickView>().is_some() {
            self.toggle_quick_view(tree);
        } else if event.downcast_ref::<DiskInfo>().is_some() {
            // Ctrl+L: `cmDiskInfo`, `SwitchView(dtInfo)`.
            self.switch_view(tree, self.info);
        } else if event.downcast_ref::<HideInactive>().is_some() {
            self.toggle_inactive_side(tree);
        } else if event.downcast_ref::<CountLength>().is_some() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(count_length(waker, panel));
            }
        } else if event.downcast_ref::<CompareDir>().is_some() {
            if let Some(waker) = tree.waker() {
                let other = self.passive_panel.get_untracked();
                let _ = tree.spawn(compare_directories(waker, panel, other));
            }
        } else if event.downcast_ref::<PanelSetup>().is_some() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(panel_setup(waker, panel));
            }
        } else if event.downcast_ref::<FindFile>().is_some() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(find_file(waker, panel));
            }
        } else if event.downcast_ref::<FastRename>().is_some() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(fast_rename(waker, panel));
            }
        } else if event.downcast_ref::<MakeList>().is_some() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(make_list(waker, panel));
            }
        } else if event.downcast_ref::<ChangeInactive>().is_some() {
            self.change_inactive(tree);
        } else if event.downcast_ref::<ReadFileList>().is_some() {
            if let Some(waker) = tree.waker() {
                let _ = tree.spawn(read_file_list(waker, panel));
            }
        } else if event.downcast_ref::<SwapPanels>().is_some() {
            self.swap_panels(tree);
        } else if event.downcast_ref::<View>().is_some() {
            // F3: or `$PAGER` on the console, with *Internal viewer* off in
            // System Setup.  No mode asked for: the record's, else the
            // viewer's *Hex mode*.
            if !settings::shared().system.internal_viewer.get_untracked() {
                self.run_external(id, tree, "PAGER", "less");
            } else {
                self.view(id, tree, None);
            }
        } else if event.downcast_ref::<ViewAsText>().is_some() {
            self.view(id, tree, Some(ViewMode::Text));
        } else if event.downcast_ref::<ViewAsHex>().is_some() {
            self.view(id, tree, Some(ViewMode::Hex));
        } else if event.downcast_ref::<Edit>().is_some() {
            // F4: or `$EDITOR` on the console, with *Internal editor* off in
            // System Setup -- where DN ran the editor its Options > Editors
            // named.
            if settings::shared().system.internal_editor.get_untracked() {
                self.edit(id, tree);
            } else {
                self.run_external(id, tree, "EDITOR", "vi");
            }
        } else if event.downcast_ref::<EditNamed>().is_some() {
            // Shift+F4: `cmXEditFile`, a file named in a dialog, new or not.
            // Started, not awaited, for the dialog's sake.
            let directory =
                Manager::path_of(tree, self.active_panel.get_untracked()).get_untracked();
            if let Some(waker) = tree.waker() {
                let desktop = Window::desktop_of(tree, id);
                let _ = tree.spawn(edit_named(waker, id, desktop, directory));
            }
        } else if event.downcast_ref::<ChangeLeft>().is_some() {
            let panel = self.bring_side(tree, Side::Left);
            Manager::spawn_bookmarks(id, tree, panel);
        } else if event.downcast_ref::<ChangeRight>().is_some() {
            let panel = self.bring_side(tree, Side::Right);
            Manager::spawn_bookmarks(id, tree, panel);
        } else if event.downcast_ref::<ChangeDrive>().is_some() {
            Manager::spawn_bookmarks(id, tree, panel);
        } else if event.downcast_ref::<ChangeDirectory>().is_some() {
            // Started, not awaited, for the reason `MakeDirectory` gives.
            if let Some(waker) = tree.waker() {
                let found = tree.get::<Panel>(panel).expect("a Panel");
                let (path, hidden) = (found.path.get(), found.show_hidden.get());
                let _ = tree.spawn(change_directory(waker, panel, path, hidden));
            }
        } else if event.downcast_ref::<PrintFile>().is_some() {
            // Ctrl+F9 `cmPrintFile`, DN's `CM_Print` -> `PrintFiles`
            // (`GAUGES.PAS`).  Started, for the reason `MakeDirectory` gives.
            let entries = Manager::selection(tree, panel);
            if let Some(waker) = tree.waker() {
                let here = tree.get::<Panel>(panel).expect("a Panel").path.get();
                let _ = tree.spawn(print_files(waker, panel, entries, here));
            }
        } else if event.downcast_ref::<ChangeAttributes>().is_some() {
            // Alt+E `cmSetFAttr`: the File Attributes dialog over the
            // selection.  Started, for the reason `MakeDirectory` gives.
            let entries = Manager::selection(tree, panel);
            if let (Some(waker), false) = (tree.waker(), entries.is_empty()) {
                let here = tree.get::<Panel>(panel).expect("a Panel").path.get();
                let change = DeleteFiles {
                    panel,
                    other: self.passive_panel.get(),
                    entries,
                    here,
                };
                let _ = tree.spawn(change_attributes(waker, change));
            }
        } else if event.downcast_ref::<Delete>().is_some()
            || event.downcast_ref::<DeleteSingle>().is_some()
        {
            // F8 and Del `cmPanelErase`; Shift+F8 and Shift+Del `cmSingleDel`,
            // the cursor's entry whatever is tagged.  Started, for the reason
            // `MakeDirectory` gives.
            let entries = if event.downcast_ref::<DeleteSingle>().is_some() {
                Manager::cursor_entry(tree, panel).into_iter().collect()
            } else {
                Manager::selection(tree, panel)
            };
            if let (Some(waker), false) = (tree.waker(), entries.is_empty()) {
                let here = tree.get::<Panel>(panel).expect("a Panel").path.get();
                let delete = DeleteFiles {
                    panel,
                    other: self.passive_panel.get(),
                    entries,
                    here,
                };
                let _ = tree.spawn(delete_files(waker, delete));
            }
        } else if event.downcast_ref::<Copy>().is_some()
            || event.downcast_ref::<RenameMove>().is_some()
            || event.downcast_ref::<MakeLink>().is_some()
        {
            // F5 `cmCopyFiles`, F6 `cmMoveFiles`: the same dialog, F6's with
            // *Remove source* ticked; Shift+F5 its own, cut down from it.
            // Started, for the reason `MakeDirectory` gives.
            let is_link = event.downcast_ref::<MakeLink>().is_some();
            let is_move = event.downcast_ref::<RenameMove>().is_some();
            let entries = Manager::selection(tree, panel);
            if let (Some(waker), false) = (tree.waker(), entries.is_empty()) {
                let other = self.passive_panel.get();
                let found = tree.get::<Panel>(panel).expect("a Panel");
                let (here, hidden) = (found.path.get(), found.show_hidden.get());
                let there = tree.get::<Panel>(other).expect("a Panel").path.get();
                let copy = CopyFiles {
                    panel,
                    other,
                    entries,
                    here,
                    there,
                    hidden,
                    is_move,
                };
                if is_link {
                    let _ = tree.spawn(make_links(waker, copy));
                } else {
                    let _ = tree.spawn(copy_files(waker, copy));
                }
            }
        } else if event.downcast_ref::<MakeDirectory>().is_some() {
            // **Started, not awaited.**  A handler that waits for a dialog
            // holds the event queue's only consumer, so the dialog is never
            // painted and the key that would dismiss it is never dispatched.
            // `spawn` lets this handler return, the batch finish and the
            // frame appear -- see `Dialog::execute`, which refuses the
            // mistake.
            if let Some(waker) = tree.waker() {
                let path = tree.get::<Panel>(panel).expect("a Panel").path.get();
                let _ = tree.spawn(make_directory(waker, panel, path));
            }
        } else {
            return false;
        }
        true
    }
}

impl Manager {
    /// The Gray keys, merged with the markup's `keys:` block, which names a
    /// command and cannot construct one with its fields.  Each says
    /// `by_key`, so it steps aside while the command line has text;
    /// Shift+Gray `+`/`-` open the dialog with *Except mask* ticked, as DN's
    /// `ShiftState and 3 <> 0` did, and Ctrl+Gray `*` inverts the
    /// directories too (`kbCtrlGAst`).
    ///
    /// **And the plain `+`, `-` and `*`**, Midnight Commander's rule.  Only
    /// a terminal that reports the keypad on its own -- the kitty protocol
    /// -- can tell Gray `+` from the other one, and VTE (xfce4-terminal,
    /// GNOME Terminal) and PyCharm's JediTerm send a bare `+` for both.
    /// Binding the character too makes the keys work everywhere; what it
    /// costs is starting a command with one of the three from the panel,
    /// and after any other character they type as usual.
    ///
    /// Backspace is here too, as DN's `fmoBackGoesBack` had it: `GoParent`
    /// with `by_key` while the line is empty, and Shift+Backspace and
    /// Ctrl+PgUp, which go up whatever it holds.
    pub fn gray_keys() -> Vec<(&'static str, Binding)> {
        let select = |invert| {
            Rc::new(SelectGroup {
                invert,
                by_key: true,
            }) as Binding
        };
        let unselect = |invert| {
            Rc::new(UnselectGroup {
                invert,
                by_key: true,
            }) as Binding
        };
        let flip = |directories| {
            Rc::new(InvertSelection {
                directories,
                by_key: true,
            }) as Binding
        };
        vec![
            ("plus", select(false)),
            ("-", unselect(false)),
            ("*", flip(false)),
            ("kp_plus", select(false)),
            ("kp_minus", unselect(false)),
            ("kp_multiply", flip(false)),
            ("shift+kp_plus", select(true)),
            ("shift+kp_minus", unselect(true)),
            ("ctrl+kp_multiply", flip(true)),
            // DN's `fmoBackGoesBack`: Backspace goes up while the command
            // line is empty, and Shift+Backspace and Ctrl+PgUp whatever it
            // holds.
            ("backspace", Rc::new(GoParent { by_key: true }) as Binding),
            ("shift+backspace", Rc::new(GoParent::default()) as Binding),
            ("ctrl+pageup", Rc::new(GoParent::default()) as Binding),
            // DN's `fmoDelErase`: Del deletes while the command line is
            // empty, and edits the line otherwise; Shift+Del is the menu's
            // single delete.
            ("delete", Rc::new(Delete { by_key: true }) as Binding),
            (
                "shift+delete",
                Rc::new(DeleteSingle { by_key: true }) as Binding,
            ),
            // Scrolling a name too long for its column; the list mode's
            // panel takes these first and moves a column instead.
            ("left", Rc::new(ScrollNames { step: -1 }) as Binding),
            ("right", Rc::new(ScrollNames { step: 1 }) as Binding),
        ]
    }

    /// Whether `panel` lists its dot-files; true for one out of the tree.
    fn shows_hidden(tree: &Tree, panel: WidgetId) -> bool {
        tree.get::<Panel>(panel)
            .is_none_or(|panel| panel.show_hidden.get())
    }

    /// Whether the command line of the screen this window is on holds
    /// anything -- a blank included, as for Space.  False with none.
    fn command_line_has_text(id: WidgetId, tree: &Tree) -> bool {
        let mut current = tree.parent(id);
        while let Some(widget) = current {
            if let Some(shell) = tree.get::<Shell>(widget) {
                return tree
                    .get::<CommandLine>(shell.command_line)
                    .is_some_and(|line| !line.value().is_empty());
            }
            current = tree.parent(widget);
        }
        false
    }

    // -- the directory tree -------------------------------------------------

    // -- hiding a side -------------------------------------------------------

    /// What stands on `side`: its panel, or the tree or quick view in its
    /// place.  DOS Navigator's `LeftView`/`RightView`.
    pub fn side_view(&self, side: Side) -> WidgetId {
        let panel = match side {
            Side::Left => self.left,
            Side::Right => self.right,
        };
        match (
            self.replaced.get_untracked(),
            self.replacement.get_untracked(),
        ) {
            (Some(replaced), Some(replacement)) if replaced == panel => replacement,
            _ => panel,
        }
    }

    /// Ctrl+F1 / Ctrl+F2: `cmHideLeft` / `cmHideRight`.
    ///
    /// A hidden side is shown again.  Hiding the one side still showing would
    /// leave nothing, so it shows the console instead, as DN's
    /// `cmShowOutput` did -- and the same key from there brings this side
    /// back alone ([`Shell::show_manager_side`]).  The manager `id` is out
    /// of the tree while it runs this, so the console is asked for above it.
    pub async fn toggle_side(&self, id: WidgetId, tree: &mut Tree, side: Side) {
        match self.hidden_side.get_untracked() {
            Some(hidden) if hidden == side => self.show_side(tree, side),
            Some(_) => {
                tree.emit_above(id, ToggleConsole).await;
            }
            None => self.hide_side(tree, side),
        }
    }

    /// Ctrl+P: `cmSwitchOther`, the side without the keyboard hidden or
    /// shown.
    ///
    /// `if LSelected then SwitchRight else SwitchLeft`: with one side hidden,
    /// the one showing is the selected one, so this shows the other.  Unlike
    /// Ctrl+F1/Ctrl+F2 it never falls back to the console.
    /// Ctrl+U: `cmSwapPanels`, the two sides change places.
    ///
    /// Each panel goes over whole -- directory, cursor, tags, view mode,
    /// order -- and so does a tree or quick view standing in for one, beside
    /// the panel it stands in for.  The keyboard stays with the panel it was
    /// with, now on the other side, as DN's `LeftView` and `RightView`
    /// changed places and the selected view stayed selected.  `left` and
    /// `right` are names for the sides, so they change places too; every
    /// effect and computed that caught the two ids names a panel, not a side,
    /// and needs nothing.
    ///
    /// A hidden side is shown first, as DN's `cmHideRight`/`cmHideLeft`
    /// before the swap showed it; the two after it, meant to hide a side
    /// again, found both showing by then and did nothing.
    pub fn swap_panels(&mut self, tree: &mut Tree) {
        if let Some(side) = self.hidden_side.get_untracked() {
            self.show_side(tree, side);
        }
        let (left, right) = (self.markup.left, self.markup.right);
        let row = self.markup.panels;
        let place = |tree: &Tree, child: WidgetId| {
            tree.children(row)
                .iter()
                .position(|&known| known == child)
                .expect("a panel is in the row")
        };
        // The right panel to where the left one is: every other child of the
        // row is hidden but a replacement, which is placed next, so the two
        // showing are then in their new order.
        let at_left = place(tree, left);
        tree.place_child(row, right, at_left);
        if let (Some(replacement), Some(replaced)) = (
            self.replacement.get_untracked(),
            self.replaced.get_untracked(),
        ) {
            let index = tree
                .children(row)
                .iter()
                .filter(|&&child| child != replacement)
                .position(|&child| child == replaced)
                .expect("the replaced panel is in the row");
            tree.place_child(row, replacement, index);
        }
        self.markup.left = right;
        self.markup.right = left;
        tree.invalidate();
    }

    pub fn toggle_inactive_side(&self, tree: &Tree) {
        let within = |side| {
            tree.geometry(self.side_view(side))
                .focus_within
                .get_untracked()
        };
        let selected = if within(Side::Right) {
            Side::Right
        } else if within(Side::Left) || self.active_panel.get_untracked() == self.left {
            Side::Left
        } else {
            Side::Right
        };
        let other = selected.other();
        match self.hidden_side.get_untracked() {
            Some(hidden) if hidden == other => self.show_side(tree, other),
            None => self.hide_side(tree, other),
            Some(_) => {}
        }
    }

    /// `side` showing and the other hidden: DN's
    /// `cmPostHideLeft`/`cmPostHideRight`.
    pub fn show_only(&self, tree: &Tree, side: Side) {
        if self.hidden_side.get_untracked() == Some(side) {
            self.show_side(tree, side);
        }
        if self.hidden_side.get_untracked().is_none() {
            self.hide_side(tree, side.other());
        }
    }

    /// This window's rectangle.
    fn rect(&self) -> Rect {
        let geometry = self.markup.base.geometry;
        (
            geometry.x.get_untracked(),
            geometry.y.get_untracked(),
            geometry.width.get_untracked(),
            geometry.height.get_untracked(),
        )
    }

    fn set_rect(&self, (x, y, width, height): Rect) {
        let geometry = self.markup.base.geometry;
        geometry.x.set(x);
        geometry.y.set(y);
        geometry.width.set(width);
        geometry.height.set(height);
    }

    /// Hide `side`, and shrink the window to what is left: `SwitchLeft`.
    ///
    /// **The window shrinks; the other side does not stretch.**  The window
    /// takes the rectangle the other side had, so the console shows through
    /// where the hidden side stood, as DN's user screen did.  The other side
    /// takes the keyboard if the hidden one had it.
    pub fn hide_side(&self, tree: &Tree, side: Side) {
        let (hidden, kept) = (self.side_view(side), self.side_view(side.other()));
        let (hidden_geometry, kept_geometry) = (tree.geometry(hidden), tree.geometry(kept));
        let before = self.rect();
        let window = &self.markup.base;
        let zoomed = window.zoomed.get_untracked();
        if hidden_geometry.focus_within.get_untracked() {
            if Some(kept) == self.replacement.get_untracked() {
                tree.focus(self.focus_target(kept));
            } else {
                tree.focus(kept);
            }
        }
        let (x, width) = (
            before.0 + kept_geometry.x.get_untracked(),
            kept_geometry.width.get_untracked(),
        );
        window.zoomed.set(false);
        window.geometry.x.set(x);
        window.geometry.width.set(width);
        hidden_geometry.visible.set(false);
        self.hidden_side.set(Some(side));
        self.collapse.set(Some(Collapse {
            before,
            zoomed,
            hidden_width: hidden_geometry.width.get_untracked(),
            kept_width: kept_geometry.width.get_untracked(),
            after: self.rect(),
        }));
    }

    /// Show the hidden `side` again, and grow the window back to hold it.
    ///
    /// Untouched since it was hidden, the window gets back exactly the
    /// rectangle it had, zoomed if it was.  Moved or resized in between, it
    /// grows by the share the hidden side had, as DN's `SwitchRight` grew by
    /// `OldX`/`OldW`, and is clamped to the desktop.
    pub fn show_side(&self, tree: &Tree, side: Side) {
        if self.hidden_side.get_untracked() != Some(side) {
            return;
        }
        let state = self.collapse.take();
        tree.geometry(self.side_view(side)).visible.set(true);
        self.hidden_side.set(None);
        let window = &self.markup.base;
        let rect = self.rect();
        match state {
            Some(state) if rect == state.after => {
                if state.zoomed {
                    window.zoomed.set(true);
                } else {
                    self.set_rect(state.before);
                }
                window.refit();
            }
            _ => {
                let (x, y, width, height) = rect;
                let kept = state.map_or(1, |state| state.kept_width).max(1);
                let grow = width * state.map_or(width, |state| state.hidden_width) / kept;
                let (desktop_width, _) = window.bounds();
                match side {
                    Side::Left => {
                        // The right edge stays where it is; the left one
                        // stops at the desktop's.
                        let right = x + width;
                        let x = (x - grow).max(0);
                        self.set_rect((x, y, right - x, height));
                    }
                    Side::Right => {
                        let width = (width + grow).min(width.max(desktop_width - x));
                        self.set_rect((x, y, width, height));
                    }
                }
                window.refit();
            }
        }
    }

    // -- bookmarks -----------------------------------------------------------

    /// Shift+Enter in a *Find:* listing: `cmChangeInactive`, the passive
    /// panel on the found file's directory, its cursor on the file -- shown,
    /// if it was hidden or stood behind the tree or the quick view.
    fn change_inactive(&self, tree: &mut Tree) {
        let active = self.active_panel.get_untracked();
        let Some(entry) = tree
            .get::<Panel>(active)
            .and_then(Panel::selected_entry)
            .filter(|entry| entry.directory.is_some())
        else {
            return;
        };
        let side = if active == self.left {
            Side::Right
        } else {
            Side::Left
        };
        let other = self.bring_side(tree, side);
        if let Some(other) = tree.get::<Panel>(other) {
            other.go_to_entry(&entry);
        }
    }

    /// `side`'s panel, showing: Alt+F1 and Alt+F2 change a panel, so one
    /// hidden by Ctrl+F1/F2 comes back, and the tree or quick view standing
    /// in its place gives way, as DN's `_ChangeDrive` replaced a drive that
    /// was not a disk.
    pub fn bring_side(&self, tree: &mut Tree, side: Side) -> WidgetId {
        let panel = match side {
            Side::Left => self.left,
            Side::Right => self.right,
        };
        if self.hidden_side.get_untracked() == Some(side) {
            self.show_side(tree, side);
        }
        if self.replaced.get_untracked() == Some(panel)
            && let Some(replacement) = self.replacement.get_untracked()
        {
            self.switch_view(tree, replacement);
        }
        panel
    }

    /// Start [`choose_bookmark`] for `panel`, for the reason `MakeDirectory`
    /// gives.
    fn spawn_bookmarks(id: WidgetId, tree: &mut Tree, panel: WidgetId) {
        if let Some(waker) = tree.waker() {
            let _ = tree.spawn(choose_bookmark(waker, id, panel));
        }
    }

    /// Ctrl+T: `SwitchView(dtTree)`.
    pub fn toggle_tree(&self, tree: &mut Tree) {
        self.switch_view(tree, self.directory_tree);
    }

    /// Ctrl+Q: `SwitchView(dtView)`, and the view loads the file under the
    /// cursor.
    pub fn toggle_quick_view(&self, tree: &mut Tree) {
        self.switch_view(tree, self.quick);
    }

    /// What takes the keyboard when Tab goes to `replacement`: the quick
    /// view's viewer, or the tree itself.
    fn focus_target(&self, replacement: WidgetId) -> WidgetId {
        if replacement == self.quick {
            self.quick_viewer
        } else {
            replacement
        }
    }

    /// DOS Navigator's `SwitchView`: `view` in the passive panel's place, or
    /// out of it.
    ///
    /// The **passive** panel gives way to `view`, in its place, and the
    /// keyboard stays with the active one.  Asking again for the view that is
    /// showing puts the panel back -- and gives it the keyboard if the view
    /// had it, as the original re-selected the panel it restored.  Asking for
    /// the *other* view swaps it in where the first one stood, and the
    /// keyboard goes back to the active panel, as `SwitchView` selected it.
    pub fn switch_view(&self, tree: &mut Tree, view: WidgetId) {
        if let Some(hidden) = self.hidden_side.get_untracked() {
            // The view takes the passive side's place, which may be the
            // hidden one: both sides come back first.
            self.show_side(tree, hidden);
        }
        let (current, replaced) = (
            self.replacement.get_untracked(),
            self.replaced.get_untracked(),
        );
        if current == Some(view) {
            let had_keys = tree.geometry(view).focus_within.get_untracked();
            tree.geometry(view).visible.set(false);
            if let Some(replaced) = replaced {
                tree.geometry(replaced).visible.set(true);
            }
            self.replacement.set(None);
            self.replaced.set(None);
            if had_keys && let Some(replaced) = replaced {
                tree.focus(replaced);
            }
            tree.invalidate();
            return;
        }
        let active = self.active_panel.get_untracked();
        let mut had_keys = false;
        let passive = match (current, replaced) {
            (Some(current), Some(replaced)) => {
                had_keys = tree.geometry(current).focus_within.get_untracked();
                tree.geometry(current).visible.set(false);
                replaced
            }
            _ => self.passive_panel.get_untracked(),
        };
        let index = tree
            .children(self.panels)
            .iter()
            .filter(|&&child| child != view)
            .position(|&child| child == passive)
            .expect("the passive panel is in the row");
        tree.place_child(self.panels, view, index);
        if view == self.directory_tree {
            let path = Manager::path_of(tree, active).get_untracked();
            let hidden = Manager::shows_hidden(tree, active);
            if let Some(directory) = tree.get::<DirectoryTree>(view) {
                directory.set_show_hidden(hidden);
                directory.show(&path);
            }
        }
        tree.geometry(passive).visible.set(false);
        tree.geometry(view).visible.set(true);
        self.replaced.set(Some(passive));
        self.replacement.set(Some(view));
        if had_keys {
            tree.focus(active);
        }
        tree.invalidate();
    }

    /// The quick view shows whatever the active panel's cursor is on:
    /// `SendLocated`, as an effect.
    fn quick_view_follows_panel(&self, id: WidgetId, tree: &mut Tree) {
        let (replacement, quick, active, left) =
            (self.replacement, self.quick, self.active_panel, self.left);
        let [left_cells, right_cells] = self.panel_cells;
        let opener = tree
            .get::<QuickViewer>(quick)
            .expect("a QuickViewer")
            .opener(tree);
        tree.effect(id, move || {
            if replacement.get() != Some(quick) {
                return;
            }
            let (path, selected) = if active.get() == left {
                left_cells
            } else {
                right_cells
            };
            let entry = selected
                .get()
                .and_then(|item| item.get::<DirEntry>().cloned());
            let directory = path.get();
            let shown = entry
                .filter(|entry| !entry.is_dir)
                .map(|entry| entry.path_in(&directory));
            untracked(|| opener.show(shown.as_deref()));
        })
        .named("Manager.quick_view_follows_panel");
    }

    /// The information panel describes the active panel's directory, read
    /// again whenever the panel is (`cmRereadInfo`): an effect.  A *Find:*
    /// listing is not described.
    fn info_follows_panel(&self, id: WidgetId, tree: &mut Tree) {
        let (replacement, info, active, left) =
            (self.replacement, self.info, self.active_panel, self.left);
        let cells = |panel: WidgetId| {
            let panel = tree.get::<Panel>(panel).expect("a Panel");
            (panel.path, panel.items, panel.reload_token, panel.found)
        };
        let (left_cells, right_cells) = (cells(self.left), cells(self.right));
        let handle = tree.get::<InfoPanel>(info).expect("an InfoPanel").handle();
        tree.effect(id, move || {
            if replacement.get() != Some(info) {
                return;
            }
            let (path, items, reload_token, found) = if active.get() == left {
                left_cells
            } else {
                right_cells
            };
            let directory = path.get();
            let entries: Vec<DirEntry> = items.with(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get::<DirEntry>().cloned())
                    .collect()
            });
            reload_token.get();
            if found.with(Option::is_some) {
                return;
            }
            untracked(|| handle.show(&directory, entries, true));
        })
        .named("Manager.info_follows_panel");
    }

    /// F3: `cmFileView`, the selected file in a viewer window on this
    /// window's desktop.
    ///
    /// A directory is passed over: DN counted its size (`CountLen`), which
    /// is not written yet, and `..` has nothing to show.  A file that will
    /// not open is said so, as a directory that will not be made is.
    /// Started, not awaited, for that dialog's sake.
    fn view(&self, id: WidgetId, tree: &mut Tree, mode: Option<ViewMode>) {
        let Some((directory, entry)) = self.active_entry() else {
            return;
        };
        let Some(desktop) = Window::desktop_of(tree, id) else {
            return;
        };
        if entry.is_dir {
            return;
        }
        if let Some(waker) = tree.waker() {
            let _ = tree.spawn(view_file(waker, desktop, directory, entry.name, mode));
        }
    }

    /// Run the program `$variable` names (or `fallback`) on the selected
    /// file, as though it had been typed on the command line: on the console
    /// with the keyboard, and the panels look again when it is done.
    fn run_external(&self, id: WidgetId, tree: &mut Tree, variable: &str, fallback: &str) {
        let Some((directory, entry)) = self.active_entry() else {
            return;
        };
        if entry.is_dir {
            return;
        }
        run_external_on(tree, id, variable, fallback, &entry.path_in(&directory));
    }

    /// F4: `cmEditFile`, the selected file in an editor window on this
    /// window's desktop.
    ///
    /// A directory and `..` are passed over, as DN's `cmEditFile` passed
    /// them; a file that will not open is said so.  Started, not awaited, for
    /// that dialog's sake.
    fn edit(&self, id: WidgetId, tree: &mut Tree) {
        let Some((directory, entry)) = self.active_entry() else {
            return;
        };
        let Some(desktop) = Window::desktop_of(tree, id) else {
            return;
        };
        if entry.is_dir {
            return;
        }
        if let Some(waker) = tree.waker() {
            let _ = tree.spawn(edit_file(waker, desktop, directory, entry.name));
        }
    }

    /// The tree's two follow rules, as effects: Python's `_tree_follows_panel`
    /// and `_panel_follows_tree`.
    /// Keep [`Manager::last_panel`]: whichever panel takes the keyboard.
    fn remember_panel(&self, id: WidgetId, tree: &mut Tree) {
        let (left, right) = (self.left, self.right);
        let (left_geometry, right_geometry) = (tree.geometry(left), tree.geometry(right));
        let last_panel = self.last_panel;
        tree.effect(id, move || {
            if right_geometry.is_focused() {
                last_panel.set(Some(right));
            } else if left_geometry.is_focused() {
                last_panel.set(Some(left));
            }
        });
    }

    fn follow_effects(&self, id: WidgetId, tree: &mut Tree) {
        let (left, directory) = (self.left, self.directory_tree);
        let (left_path, right_path) = (
            Manager::path_of(tree, self.left),
            Manager::path_of(tree, self.right),
        );
        let path_of = move |panel: WidgetId| if panel == left { left_path } else { right_path };
        let view = tree
            .get::<DirectoryTree>(directory)
            .expect("a DirectoryTree");
        let (cells, selected_path) = (view.view.cells(), view.selected_path);
        let switch = view.hidden_switch();
        let hidden_of = |panel: WidgetId| tree.get::<Panel>(panel).expect("a Panel").show_hidden;
        let (left_hidden, right_hidden) = (hidden_of(self.left), hidden_of(self.right));
        let tree_geometry = tree.geometry(directory);
        let (replaces, active, delay) = (self.tree_replaces, self.active_panel, self.locate_delay);

        // The tree's cursor goes wherever the active panel goes: `cmChangeTree`.
        tree.effect(id, move || {
            if replaces.get().is_none() {
                return;
            }
            let panel = active.get();
            let path = path_of(panel).get();
            let hidden = if panel == left {
                left_hidden
            } else {
                right_hidden
            }
            .get();
            untracked(|| {
                switch.set(hidden);
                if !DirectoryTree::shows(selected_path.get(), &path) {
                    show_path(cells, &path);
                }
            });
        })
        .named("Manager.tree_follows_panel");

        // A cursor at rest in a focused tree takes the panel with it: DOS
        // Navigator's `NeedLocated`.  Every move restarts the wait, and the
        // panel moves only once the cursor has stayed put for the delay.
        // The wait is a repeat that cancels itself on its first tick, since
        // an effect holds no tree to spawn a task from, and a repeat
        // registry is a handle it can hold.
        let repeats = tree.repeats();
        let pending: Rc<RefCell<Option<Repeat>>> = Rc::new(RefCell::new(None));
        tree.effect(id, move || {
            let (path, focused) = (selected_path.get(), tree_geometry.is_focused());
            untracked(|| {
                if let Some(waiting) = pending.borrow_mut().take() {
                    waiting.cancel();
                }
                let Some(path) = path else { return };
                if replaces.get().is_none() || !focused || !repeats.is_running() {
                    return;
                }
                let slot = pending.clone();
                let repeat = repeats.call_every(delay.get(), move |_tree| {
                    if let Some(me) = slot.borrow_mut().take() {
                        me.cancel();
                    }
                    if tree_geometry.is_focused()
                        && selected_path.get_untracked().as_ref() == Some(&path)
                    {
                        path_of(active.get_untracked()).set(path.clone());
                    }
                    Box::pin(async {})
                });
                *pending.borrow_mut() = Some(repeat);
            });
        })
        .named("Manager.panel_follows_tree");
    }
}

/// Open `name` in `directory` in a viewer on `desktop`, or say why not.
async fn view_file(
    waker: Waker,
    desktop: WidgetId,
    directory: PathBuf,
    name: String,
    mode: Option<ViewMode>,
) {
    let path = directory.join(&name);
    let Err(error) = open_viewer(&waker, desktop, &path, mode).await else {
        return;
    };
    let reason = error_text(&error);
    let _ = Dialog::execute(&waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set("Cannot view file".to_string());
        dialog.prompt.set(format!("{name}: {reason}"));
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
}

/// Run the program `$variable` names (or `fallback`) on `path`, as though
/// it had been typed on the command line; raised from `manager`.
fn run_external_on(
    tree: &mut Tree,
    manager: WidgetId,
    variable: &str,
    fallback: &str,
    path: &Path,
) {
    let program = std::env::var(variable).unwrap_or_default();
    let program = match program.trim() {
        "" => fallback.to_string(),
        program => program.to_string(),
    };
    let command = format!("{program} {}", shell_quote(&path.to_string_lossy()));
    tree.emit_soon(manager, RunExternal { command });
}

/// Shift+F4: ask for a name and edit that file, which saving creates if it
/// is new.
///
/// A relative name is `directory`'s (the active panel's); `~` is the home
/// directory.  A directory, or a name whose directory does not exist, is
/// said so rather than left for the save to fail on.  With *Internal
/// editor* off the name goes to `$EDITOR`, as F4's file does.
pub async fn edit_named(
    waker: Waker,
    manager: WidgetId,
    desktop: Option<WidgetId>,
    directory: PathBuf,
) {
    let Ok(answer) = Dialog::execute(&waker, |tree| {
        EditFileDialog::insert(tree, Frame::default())
    })
    .await
    else {
        return;
    };
    let Some(name) = answer
        .get::<String>()
        .filter(|name| !name.is_empty())
        .cloned()
    else {
        return;
    };
    // As Python's `Path` reads it: no trailing `/`, no `.` component.
    let path: PathBuf = directory
        .join(filecopy::expand_user(&name))
        .components()
        .collect();
    let mut problem = if path.is_dir() {
        Some("Is a directory".to_string())
    } else if !path.parent().is_none_or(Path::is_dir) {
        Some("No such directory".to_string())
    } else {
        None
    };
    if problem.is_none() && !settings::shared().system.internal_editor.get_untracked() {
        waker.call(move |context| {
            run_external_on(&mut context.tree, manager, "EDITOR", "vi", &path);
        });
        return;
    }
    if problem.is_none()
        && let Some(desktop) = desktop
    {
        problem = open_editor(&waker, desktop, &path, true)
            .await
            .err()
            .map(|error| error_text(&error));
    }
    let Some(reason) = problem else {
        return;
    };
    let _ = Dialog::execute(&waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set("Cannot edit file".to_string());
        dialog.prompt.set(format!("{name}: {reason}"));
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
}

/// Open `name` in `directory` in an editor on `desktop`, or say why not.
async fn edit_file(waker: Waker, desktop: WidgetId, directory: PathBuf, name: String) {
    let path = directory.join(&name);
    let Err(error) = open_editor(&waker, desktop, &path, false).await else {
        return;
    };
    let reason = error_text(&error);
    let _ = Dialog::execute(&waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set("Cannot edit file".to_string());
        dialog.prompt.set(format!("{name}: {reason}"));
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
}

impl ManagerEvents for Manager {
    /// Enter in the tree: the panel goes there now, not after the pause.
    ///
    /// Named by the generator's `on_<id>_<event>` convention.
    async fn on_directory_tree_chosen(
        &mut self,
        _id: WidgetId,
        tree: &mut Tree,
        event: &ChosenEvent,
    ) -> bool {
        if let Some(path) = path_of(&event.node) {
            Manager::path_of(tree, self.active_panel.get_untracked()).set(path);
        }
        true
    }
}

/// F7: ask for a name, and make it in the active panel.
///
/// The shape every file operation will take: start a dialog, wait for its
/// answer in a task, act, and tell the panel to look again.  The rescan is a
/// token rather than a call because the panel's listing follows its path and
/// its token -- which is what makes "the directory changed" and "the user
/// pressed Ctrl+R" the same code path.
///
/// The task holds no tree, so what it needs of one comes with it: the
/// panel, and its path as F7 found it -- which is still its path when the
/// dialog answers, since nothing outside a modal dialog takes input.  The
/// dialogs are built on the loop ([`Dialog::execute`]) and the rescan is
/// asked of it ([`navkit::Waker::call`]).
pub async fn make_directory(waker: Waker, panel: WidgetId, path: PathBuf) {
    let Ok(answer) =
        Dialog::execute(&waker, |tree| MkdirDialog::insert(tree, Frame::default())).await
    else {
        return;
    };
    let Some(name) = answer.get::<String>().filter(|name| !name.is_empty()) else {
        return;
    };
    if let Err(error) = std::fs::create_dir(path.join(name)) {
        cannot_make_directory(&waker, &error).await;
    }
    waker.call(move |context| {
        if let Some(panel) = context.tree.get::<Panel>(panel) {
            panel.reload();
        }
    });
}

/// Gray `+`/`-`: ask for a mask, then tag or untag what it matches.
///
/// `panel` is taken before the dialog is, for the reason
/// [`change_directory`] gives.
pub async fn select_group(waker: Waker, panel: WidgetId, select: bool, invert: bool) {
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        SelectDialog::insert_with(tree, Frame::default(), select, invert)
    })
    .await
    else {
        return;
    };
    let Some((mask, except_mask)) = answer.get::<(String, bool)>().cloned() else {
        return;
    };
    waker.call(move |context| {
        if let Some(found) = context.tree.get::<Panel>(panel) {
            found.select_group(&mask, select, except_mask);
        }
    });
}

// -- bookmarks ---------------------------------------------------------------

/// The marked keys the bookmarks are chosen by, in order: the digits as DN's
/// box had its drive letters, then the letters *Add* and *Remove* leave free.
pub const BOOKMARK_KEYS: &str = "1234567890bcdefghijklmnopqstuvwxyz";

/// The keys that move the selected bookmark up and down in the box.
pub const MOVE_BOOKMARK_KEYS: [&str; 2] = ["ctrl+up", "ctrl+down"];

/// The key that asks for the selected bookmark's label.
pub const LABEL_BOOKMARK_KEY: &str = "f2";

/// Alt+S: `cmPanelSetup`, DN's `Setup` -- *Panel Options* for `panel`, and
/// its answer becomes that panel's own ([`Panel::set_options`]).
pub async fn panel_setup(waker: Waker, panel: WidgetId) {
    use crate::widgets::manager::panel_setup_dialog::PanelSetupDialog;

    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        PanelSetupDialog::insert_for(tree, Frame::default(), panel)
    })
    .await
    else {
        return;
    };
    let Some((sort, display, mask)) = answer
        .get::<(
            String,
            crate::widgets::manager::panel::panel::Marked,
            String,
        )>()
        .cloned()
    else {
        return;
    };
    waker.call(move |context| {
        if let Some(panel) = context.tree.get::<Panel>(panel) {
            panel.set_options(&sort, display, &mask);
        }
    });
}

/// Panel > Compare directories: `CM_CompareDirs`, `panel` against `other`
/// and back.
///
/// *Compare directories* asks what to compare and whether to select or
/// unselect; then each panel's files are compared with the other's
/// ([`crate::dircompare`]) and its tags set from what differs.  Reading the
/// files' contents goes on a thread, under *Comparing files* if it takes a
/// while (DN's `dlComparing`), and Esc there leaves the tags as they were;
/// the rest is the listings alone.  A panel that has moved on to another
/// directory by the time it is done is left alone.
pub async fn compare_directories(waker: Waker, panel: WidgetId, other: WidgetId) {
    use crate::dircompare::{CompareRequest, differing, tagged};
    use crate::job::FileJob;
    use crate::widgets::editor::loading::slow_delay;
    use crate::widgets::file_ops::write_win::WriteWin;
    use crate::widgets::manager::compare_dialog::CompareDialog;
    let Ok(answer) =
        Dialog::execute(&waker, |tree| CompareDialog::insert(tree, Frame::default())).await
    else {
        return;
    };
    let Some(request) = answer.get::<CompareRequest>().copied() else {
        return;
    };
    let listings = waker
        .ask(move |context| {
            let read = |id: WidgetId| {
                let found = context.tree.get::<Panel>(id)?;
                Some((found.path.get_untracked(), found.entries()))
            };
            Some((read(panel)?, read(other)?))
        })
        .await
        .flatten();
    let Some(((here, mine), (there, theirs))) = listings else {
        return;
    };
    let compare = {
        let (here, there) = (here.clone(), there.clone());
        move |job: Option<&FileJob>| {
            let first = differing(&mine, &theirs, request, Some((&here, &there)), job)?;
            let second = differing(&theirs, &mine, request, Some((&there, &here)), job)?;
            Some((first, second))
        }
    };
    let found = if request.contents {
        let job = FileJob::new();
        let (work_job, box_job) = (job.clone(), job.clone());
        let before = crate::dircompare::hooks::before_compare();
        run_with_progress(
            &waker,
            move || {
                if let Some(before) = before {
                    before();
                }
                compare(Some(&work_job))
            },
            || job.stop(),
            move |tree| WriteWin::insert_for(tree, Frame::default(), "Comparing files", box_job),
            slow_delay(),
        )
        .await
    } else {
        compare(None)
    };
    let Some((first, second)) = found else {
        return;
    };
    waker.call(move |context| {
        for (side, place, names) in [(panel, here, first), (other, there, second)] {
            if let Some(found) = context.tree.get::<Panel>(side)
                && found.path.get_untracked() == place
            {
                let marked = found.marked.get_untracked();
                found.marked.set(tagged(&marked, &names, request));
            }
        }
    });
}

/// Alt+G: `CountLen`, each directory's bytes into its size column.
///
/// The directory at the cursor -- `..` standing for the one listed -- and
/// every tagged one, counted on a thread ([`crate::dirlength`]) under
/// *Counting directory length* if it takes a while.  Nothing is done with the
/// cursor on a file and nothing tagged.  Esc there stops it: what was counted
/// before keeps its count, and the rest stays `DIR`, as DN's `Abort` left
/// them.
///
/// A row is an `Item` shared by identity, so a counted entry is a new row in
/// its place, and only while the panel still shows the read it was counted
/// from ([`Panel::listing`]): a re-read meanwhile made new rows, which the
/// count does not belong to.
pub async fn count_length(waker: Waker, panel: WidgetId) {
    use crate::dirlength::count_dir_length;
    use crate::job::FileJob;
    use crate::widgets::editor::loading::slow_delay;
    use crate::widgets::file_ops::write_win::WriteWin;
    let wanted = waker
        .ask(move |context| {
            let found = context.tree.get::<Panel>(panel)?;
            let here = found.path.get_untracked();
            let marked = found.marked.get_untracked();
            let entries = found.entries();
            // `..` leads back out of a *Find:* listing; it has no length.
            let finding = found.found.get_untracked().is_some();
            let mut rows: Vec<(usize, DirEntry)> = entries
                .iter()
                .cloned()
                .enumerate()
                .filter(|(_, entry)| entry.is_dir && marked.contains(&entry.key()))
                .collect();
            let cursor = found.cursor.get_untracked();
            if let Ok(at) = usize::try_from(cursor)
                && let Some(entry) = entries.get(at)
                && entry.is_dir
                && !(finding && entry.name == "..")
                && !rows.iter().any(|(index, _)| *index == at)
            {
                rows.insert(0, (at, entry.clone()));
            }
            Some((here, found.listing(), rows))
        })
        .await
        .flatten();
    let Some((here, listing, rows)) = wanted else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    let targets: Vec<PathBuf> = rows
        .iter()
        .map(|(_, entry)| {
            if entry.name == ".." {
                here.clone()
            } else {
                entry.path_in(&here)
            }
        })
        .collect();
    let job = FileJob::new();
    let (work_job, box_job) = (job.clone(), job.clone());
    let before = crate::dirlength::hooks::before_count();
    let counted: Vec<u64> = run_with_progress(
        &waker,
        move || {
            let mut done = Vec::new();
            for path in &targets {
                if let Some(before) = &before {
                    before(path);
                }
                let Some(size) = count_dir_length(path, Some(&work_job)) else {
                    break;
                };
                done.push(size);
            }
            done
        },
        || job.stop(),
        move |tree| {
            WriteWin::insert_for(tree, Frame::default(), "Counting directory length", box_job)
        },
        slow_delay(),
    )
    .await;
    if counted.is_empty() {
        return;
    }
    waker.call(move |context| {
        let Some(found) = context.tree.get::<Panel>(panel) else {
            return;
        };
        if found.listing() != listing {
            return;
        }
        let mut items = found.items.get_untracked();
        for ((index, entry), size) in rows.into_iter().zip(counted) {
            let Some(row) = items.get_mut(index) else {
                continue;
            };
            if row
                .get::<DirEntry>()
                .is_some_and(|shown| shown.name == entry.name)
            {
                *row = Item::new(DirEntry {
                    size,
                    counted: true,
                    ..entry
                });
            }
        }
        found.items.set(items);
    });
}

// -- find, rename, list ------------------------------------------------------

thread_local! {
    /// The *Find:* listings searches are filling, by id.  A listing is an
    /// `Rc`, which a closure sent to the loop cannot carry, so a search's
    /// task names its listing by id and the loop keeps it here until the
    /// search ends -- the thread's, as everything on the loop is.
    static SEARCHES: RefCell<HashMap<usize, Found>> = RefCell::default();
}

/// Alt+V: `cmPanelMakeList` -- the list file at `panel`'s cursor read on a
/// thread ([`filefind::read_list`]) into a listing titled with its path
/// (`TFindDrive.InitList`), `..` leading back to it.  A list naming nothing
/// there says *No files found*, as `ReadList` did; one that will not read
/// says why.
pub async fn read_file_list(waker: Waker, panel: WidgetId) {
    let asked = waker
        .ask(move |context| {
            let panel = context.tree.get::<Panel>(panel)?;
            let entry = panel.selected_entry().filter(|entry| !entry.is_dir)?;
            let here = panel.path.get_untracked();
            Some((entry.path_in(&here), here, entry.name))
        })
        .await
        .flatten();
    let Some((source, here, name)) = asked else {
        return;
    };
    let (sent, read) = oneshot::channel();
    let (list, directory) = (source.clone(), here.clone());
    std::thread::spawn(move || {
        let entries = filefind::read_list(&list, &directory, |path| {
            crate::widgets::manager::panel::panel::entry_at(
                path,
                path.parent().map(Path::to_path_buf),
            )
        });
        let _ = sent.send(entries);
    });
    let Ok(entries) = read.await else {
        return;
    };
    let entries = match entries {
        Ok(entries) => entries,
        Err(error) => {
            let reason = crate::widgets::manager::panel::panel::error_text(&error);
            say(
                &waker,
                format!("Cannot read {}: {reason}", source.display()),
            )
            .await;
            return;
        }
    };
    if entries.is_empty() {
        say(&waker, "No files found".to_string()).await;
        return;
    }
    let _ = waker
        .ask(move |context| {
            let panel = context.tree.get::<Panel>(panel)?;
            panel.show_found(Found::new(FindListing {
                title: source.display().to_string(),
                origin: here,
                entries,
                live: false,
                return_to: Some(name),
            }));
            Some(())
        })
        .await;
}

/// Alt+F7: `FindFile`, what *Find File* asks for found into `panel`.
///
/// The search runs on a thread ([`filefind::search`]) under *Search* -- the
/// directory it is in and the count -- whose Cancel asks DN's *Cancel
/// search?*.  The panel becomes a *Find:* listing with the first file found
/// and fills as the rest are (`cmInsertFile`); nothing found leaves it as
/// it was and says *No files found*.
pub async fn find_file(waker: Waker, panel: WidgetId) {
    let Ok(answer) = Dialog::execute(&waker, |tree| {
        FindFileDialog::insert(tree, Frame::default())
    })
    .await
    else {
        return;
    };
    let Some(request) = answer.get::<FindRequest>().cloned() else {
        return;
    };
    let (title, drives) = (format!("Find: {}", request.mask), request.scope == "drives");
    let started = waker
        .ask(move |context| {
            let found = context.tree.get::<Panel>(panel)?;
            let start = found.path.get_untracked();
            let listing = Found::new(FindListing {
                title,
                origin: start.clone(),
                entries: Vec::new(),
                live: true,
                return_to: found.selected_entry().map(|entry| entry.name),
            });
            let id = listing.id();
            SEARCHES.with(|searches| searches.borrow_mut().insert(id, listing));
            // What a test says is mounted, read here where it was said.
            let stand_in = bookmarks::hooks::MOUNTED.with(|mounted| mounted.borrow().clone());
            Some((start, found.show_hidden.get_untracked(), id, stand_in))
        })
        .await
        .flatten();
    let Some((start, hidden, listing, stand_in)) = started else {
        return;
    };
    let job = FindJob::new();
    let _stop = StopOnDrop((*job).clone());
    let (finished, work) = oneshot::channel();
    let (worker_job, worker_start) = (job.clone(), start.clone());
    let before = filefind::hooks::before_search();
    std::thread::spawn(move || {
        if let Some(before) = before {
            before();
        }
        let mounts = if drives {
            stand_in.unwrap_or_else(bookmarks::mounted_places_here)
        } else {
            Vec::new()
        };
        let found = filefind::search(
            &request,
            &worker_start,
            |directory, item| make_entry(item, Some(directory.to_path_buf())),
            &worker_job,
            hidden,
            &mounts,
        );
        let _ = finished.send(found);
    });
    let (box_job, tick_job, tick_waker, tick_start) =
        (job.clone(), job.clone(), waker.clone(), start.clone());
    watch_job(
        &waker,
        work,
        &job,
        move |tree| FindProgress::insert_for(tree, Frame::default(), box_job.clone()),
        async |_question| {},
        "Cancel search?",
        move || {
            let (job, start) = (tick_job.clone(), tick_start.clone());
            tick_waker.call(move |context| {
                refresh_found(&context.tree, panel, listing, &job, &start);
            });
        },
    )
    .await;
    let ended = waker
        .ask(move |context| {
            let tree = &mut context.tree;
            refresh_found(tree, panel, listing, &job, &start);
            let found = SEARCHES.with(|searches| searches.borrow_mut().remove(&listing))?;
            found.0.borrow_mut().live = false;
            let empty = found.0.borrow().entries.is_empty();
            let shown = tree.get::<Panel>(panel)?;
            if !empty && shown.found.get_untracked().as_ref() == Some(&found) {
                shown.reload();
                tree.focus(panel);
            }
            Some(empty)
        })
        .await
        .flatten();
    if ended == Some(true) {
        say(&waker, "No files found".to_string()).await;
    }
}

/// What the search has found, into its listing and onto `panel` while the
/// panel is still where the search began: the listing shown the first time,
/// re-read after.
fn refresh_found(tree: &Tree, panel: WidgetId, listing: usize, job: &FindJob, start: &Path) {
    let Some(found) = SEARCHES.with(|searches| searches.borrow().get(&listing).cloned()) else {
        return;
    };
    let Some(shown) = tree.get::<Panel>(panel) else {
        return;
    };
    if job.found_count() == found.0.borrow().entries.len() || shown.path.get_untracked() != start {
        return;
    }
    found.0.borrow_mut().entries = job.found();
    if shown.found.get_untracked().as_ref() == Some(&found) {
        shown.reload();
    } else {
        shown.show_found(found);
    }
}

/// Alt+F6: `cmFastRename` -> `CM_RenameSingle`, the name edited in place.
///
/// [`FastRenameLine`] over the name at the cursor -- never `..` -- and the
/// file renamed when it ends with another name; a name already taken is
/// refused, as DOS's rename refused it where POSIX's would replace it.  The
/// cursor stays on the file under its new name, a tag goes with it, and Up
/// or Down ending the line is then the panel's (`PutEvent`).
pub async fn fast_rename(waker: Waker, panel: WidgetId) {
    let wanted = waker
        .ask(move |context| {
            let tree = &context.tree;
            let found = tree.get::<Panel>(panel)?;
            let entry = found.selected_entry().filter(|entry| entry.name != "..")?;
            let (x, y, width) = found.name_cell()?;
            let (ox, oy) = tree.offset(panel);
            let frame = tree.frame(panel);
            let here = entry
                .directory
                .clone()
                .unwrap_or_else(|| found.path.get_untracked());
            Some((entry, here, ox + frame.x + x, oy + frame.y + y, width))
        })
        .await
        .flatten();
    let Some((entry, here, x, y, width)) = wanted else {
        return;
    };
    let old = entry.name.clone();
    let line_name = old.clone();
    let Ok((new, key)) = FastRenameLine::execute(&waker, move |tree| {
        FastRenameLine::insert_over(tree, &line_name, x, y, width)
    })
    .await
    else {
        return;
    };
    if let Some(new) = new.filter(|new| !new.is_empty() && *new != old) {
        let (source, target) = (here.join(&old), here.join(&new));
        let (sender, renamed) = oneshot::channel();
        let (from, to) = (source.clone(), target.clone());
        std::thread::spawn(move || {
            let _ = sender.send(rename_unless_taken(&from, &to));
        });
        match renamed
            .await
            .unwrap_or_else(|_| Err(std::io::Error::other("stopped")))
        {
            Err(error) => {
                let reason = error_text(&error);
                say(
                    &waker,
                    format!("Could not rename {old}\nto {new}: {reason}"),
                )
                .await;
            }
            Ok(()) => {
                let old_key = entry.key();
                let renamed = DirEntry {
                    name: new.clone(),
                    ..entry
                };
                let new_key = renamed.key();
                waker.call(move |context| {
                    let tree = &mut context.tree;
                    let Some(found) = tree.get::<Panel>(panel) else {
                        return;
                    };
                    if let Some(listing) = found.found.get_untracked() {
                        // The listing knows its files by name: tell it the new one.
                        for item in &mut listing.0.borrow_mut().entries {
                            if item.key() == old_key {
                                item.name = new.clone();
                            }
                        }
                    }
                    let mut marked = found.marked.get_untracked();
                    if marked.remove(&old_key) {
                        marked.insert(new_key.clone());
                        found.marked.set(marked);
                    }
                    found.reload_at(Some(new_key));
                    tree.emit_soon(panel, FileSaved { path: target });
                });
            }
        }
    }
    if let Some(key) = key {
        waker.post(navkit::Event::Key(key));
    }
}

/// Rename `source` to `target`, refusing a `target` that is another file
/// already there: POSIX's `rename` would replace it.
pub(crate) fn rename_unless_taken(source: &Path, target: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(target).is_ok() && !same_file(source, target) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "a file of that name is already there",
        ));
    }
    std::fs::rename(source, target)
}

/// Whether two paths name one file (`os.path.samefile`): a case-only
/// rename on a file system that folds case, say.
fn same_file(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(one), std::fs::metadata(other)) {
        (Ok(one), Ok(other)) => one.dev() == other.dev() && one.ino() == other.ino(),
        _ => false,
    }
}

thread_local! {
    /// *Make List File*'s boxes as last left, for the session (DN kept
    /// `MakeListFileOptions` in its configuration): Python's class
    /// attribute, the thread's.
    static MAKE_LIST_OPTIONS: Cell<i64> = const { Cell::new(0) };
}

/// Alt+L: `CM_MakeList` -> `MakeListFile`, the tagged files in a list file.
///
/// Nothing tagged, *Select* comes first, and nothing tagged after it is
/// nothing to do.  Then *Make List File*; a file already there is asked
/// about -- *Yes* replaces it, *Append* adds to it -- and what is written
/// is untagged, file by file as DN's `cmCopyUnselect` did, and every panel
/// showing the list's directory re-reads (`RereadDirectory`).  The relative
/// name is the active panel's directory's, DN's current one.
pub async fn make_list(waker: Waker, panel: WidgetId) {
    let state = waker
        .ask(move |context| {
            let found = context.tree.get::<Panel>(panel)?;
            Some((
                found.items.with(Vec::is_empty),
                found.marked_entries().is_empty(),
            ))
        })
        .await
        .flatten();
    let Some((false, untagged)) = state else {
        return;
    };
    if untagged {
        let Ok(answer) = Dialog::execute(&waker, |tree| {
            SelectDialog::insert_with(tree, Frame::default(), true, false)
        })
        .await
        else {
            return;
        };
        let Some((mask, except_mask)) = answer.get::<(String, bool)>().cloned() else {
            return;
        };
        let selected = waker
            .ask(move |context| {
                let found = context.tree.get::<Panel>(panel)?;
                found.select_group(&mask, true, except_mask);
                Some(())
            })
            .await
            .flatten();
        if selected.is_none() {
            return;
        }
    }
    let marked = waker
        .ask(move |context| {
            let found = context.tree.get::<Panel>(panel)?;
            Some((found.marked_entries(), found.path.get_untracked()))
        })
        .await
        .flatten();
    let Some((entries, here)) = marked.filter(|(entries, _)| !entries.is_empty()) else {
        return;
    };
    let options = MAKE_LIST_OPTIONS.with(Cell::get);
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        MakeListDialog::insert_with(tree, Frame::default(), options)
    })
    .await
    else {
        return;
    };
    let Some((name, action, options)) = answer.get::<MakeListAnswer>().cloned() else {
        return;
    };
    MAKE_LIST_OPTIONS.with(|kept| kept.set(options));
    let target = std::path::absolute(here.join(filecopy::expand_user(&name)))
        .unwrap_or_else(|_| here.join(&name));
    let mut appending = false;
    if target.exists() {
        let file = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let prompt = format!("File {file}\nalready exists.\nOK to overwrite it?");
        let reply = ask(&waker, "Warning", prompt, "yes-no-cancel", Some("A~p~pend")).await;
        let Some(&replace) = reply.get::<bool>() else {
            return;
        };
        appending = !replace;
    }
    let files: Vec<PathBuf> = entries.iter().map(|entry| entry.path_in(&here)).collect();
    let list_dir = target.parent().map(Path::to_path_buf).unwrap_or_default();
    let lines = make_lines(&files, &action, &list_dir, options);
    let (sender, written) = oneshot::channel();
    let path = target.clone();
    std::thread::spawn(move || {
        let _ = sender.send(write_list(&path, &lines, appending));
    });
    if let Err(error) = written
        .await
        .unwrap_or_else(|_| Err(std::io::Error::other("stopped")))
    {
        let reason = error_text(&error);
        say(
            &waker,
            format!("Cannot open {}: {reason}", target.display()),
        )
        .await;
        return;
    }
    waker.call(move |context| {
        if let Some(found) = context.tree.get::<Panel>(panel) {
            found.untag(&entries);
        }
        context.tree.emit_soon(panel, FileSaved { path: target });
    });
}

/// `lines` into `path`, each with a line feed, its directory made first;
/// added to its end if `appending`.
fn write_list(path: &Path, lines: &[String], appending: bool) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(appending)
        .truncate(!appending)
        .open(path)?;
    let mut text = String::new();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    file.write_all(text.as_bytes())
}

/// `dlSortName` .. `dlSortUnsorted`, in [`SORT_MODES`]' order -- DN's menu
/// order, *Group* named *Type*.
pub const SORT_CAPTIONS: [&str; 6] = [
    "~N~ame",
    "~E~xtension",
    "~S~ize",
    "~T~ime",
    "T~y~pe",
    "~U~nsorted",
];

/// `CM_SortBy`'s box over `panel`, on the mode it has (`Menu^.Default`); a
/// choice re-sorts it.
///
/// Centred on the panel, a departure: DN put it at the panel's top left
/// corner, over the first names rather than the middle of the listing the
/// eye is on.  DN's *Group* is *Type* here, as in the *New Manager
/// defaults*, and so its hot key is Y.
pub async fn choose_sort(waker: Waker, manager: WidgetId, panel: WidgetId) {
    let shown = waker
        .ask(move |context| {
            let tree = &mut context.tree;
            let mode = tree.get::<Panel>(panel)?.sort_mode.get_untracked();
            let menu = SubMenu::insert(tree, Frame::default());
            let items: Vec<WidgetId> = SORT_CAPTIONS
                .iter()
                .map(|caption| {
                    add_item(tree, menu, caption, MenuCommand::default(), "", Place::End)
                        .expect("the end is always there")
                })
                .collect();
            let (width, height) = PopupMenu::measure(tree, menu, Some(manager));
            let (dx, dy) = tree.offset(panel);
            let frame = tree.frame(panel);
            let at = (
                dx + frame.x + (frame.width - width) / 2,
                dy + frame.y + (frame.height - height) / 2,
            );
            let current = SORT_MODES
                .iter()
                .position(|&known| known == mode)
                .unwrap_or(0);
            let popup = PopupMenu::with(tree, menu, at, current as i32, Some(manager));
            Some((popup, items))
        })
        .await
        .flatten();
    let Some((popup, items)) = shown else {
        return;
    };
    let Ok(answer) = PopupMenu::execute(&waker, move |_| popup).await else {
        return;
    };
    let Some(index) = answer
        .chosen
        .and_then(|chosen| items.iter().position(|&item| item == chosen))
    else {
        return;
    };
    waker.call(move |context| {
        if let Some(found) = context.tree.get::<Panel>(panel) {
            found.sort_by(SORT_MODES[index]);
        }
    });
}

/// The key that removes the selected bookmark.
pub const DELETE_BOOKMARK_KEY: &str = "delete";

/// The box's entries for `rows`, then `mounts`, in a new submenu, and the
/// item that adds or removes: `(menu, toggle)`.
///
/// The home directory `home` is spelled `~`, as a shell would; a file name's
/// tildes are doubled so the caption shows them rather than marking a key.
/// A labelled bookmark shows its label, and its path where a menu shows an
/// entry's key.  An entry whose directory is gone -- a drive no longer
/// mounted -- is greyed: one not in `present`, or, without it, one that is
/// not a directory now.  A line parts the bookmarks from the mounts, and
/// both from the toggle.
pub fn bookmark_menu(
    tree: &mut Tree,
    rows: &[Bookmark],
    bookmarked: bool,
    mounts: &[PathBuf],
    home: &str,
    present: Option<&HashSet<String>>,
) -> (WidgetId, WidgetId) {
    let menu = SubMenu::insert(tree, Frame::default());
    let home = home.trim_end_matches('/');
    let entries: Vec<(String, String)> = rows
        .iter()
        .map(|row| (row.path.clone(), row.label.clone()))
        .chain(
            mounts
                .iter()
                .map(|path| (path.to_string_lossy().into_owned(), String::new())),
        )
        .collect();
    for (index, (path, label)) in entries.iter().enumerate() {
        if index == rows.len() && !rows.is_empty() {
            add_line(tree, menu, Place::End).expect("the end is always there");
        }
        let mut shown = path.clone();
        if let Some(rest) = shown.strip_prefix(home)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            shown = format!("~{rest}");
        }
        let caption = escape_caption(if label.is_empty() { &shown } else { label });
        let caption = match BOOKMARK_KEYS.chars().nth(index) {
            Some(key) => format!("~{key}~ {caption}"),
            None => format!("  {caption}"),
        };
        let key = if label.is_empty() { "" } else { shown.as_str() };
        let item = add_item(
            tree,
            menu,
            &caption,
            MenuCommand::default(),
            key,
            Place::End,
        )
        .expect("the end is always there");
        let there = present.map_or_else(
            || Path::new(path).is_dir(),
            |present| present.contains(path),
        );
        tree.geometry(item).disabled.set(!there);
    }
    if !entries.is_empty() {
        add_line(tree, menu, Place::End).expect("the end is always there");
    }
    let caption = if bookmarked {
        "~R~emove this folder"
    } else {
        "~A~dd this folder"
    };
    let toggle = add_item(tree, menu, caption, MenuCommand::default(), "", Place::End)
        .expect("the end is always there");
    (menu, toggle)
}

/// What one round of [`choose_bookmark`] showed.
struct BookmarkBox {
    popup: WidgetId,
    /// Every entry of the menu, in order.
    items: Vec<WidgetId>,
    /// Entry by entry, where each one goes; `None` for a line and the toggle.
    places: Vec<Option<String>>,
    toggle: WidgetId,
    rows: Vec<Bookmark>,
    path: PathBuf,
    bookmarked: bool,
    current: i32,
}

/// The bookmarks in a box over `panel`, and `panel` goes where it says.
///
/// DOS Navigator's `SelectDrive`, placed as `_ChangeDrive` placed it:
/// centred on the panel, one row under its top edge, with the panel's own
/// entry selected.  The last entry adds the panel's directory, or removes it
/// if it is bookmarked already; removing one opens the box again, without
/// it, so several can go in a row.  `manager` is whose point of view an
/// entry is judged from.  A database error panics, as the histories' do.
///
/// Ctrl+Up and Ctrl+Down move the selected bookmark one place, and the box
/// opens again with it still selected (DN's drive letters had an order of
/// their own; this list has only the one its user gives it).  F2 asks for
/// the selected one's label, shown in place of its path, and Del removes it,
/// unasked, as *Remove this folder* does the panel's own.
///
/// Below the bookmarks, what is mounted now and not bookmarked
/// ([`bookmarks::mounted_now`]), read each time the box opens; those entries
/// are only places to go, and the three keys pass them by.
pub async fn choose_bookmark(waker: Waker, manager: WidgetId, panel: WidgetId) {
    let mut keep: Option<i32> = None;
    loop {
        // The mounts, and which places are there to go to, on a thread: a
        // dead network mount answers `is_dir` in minutes.  The bookmarks are
        // the database's, read on the loop, as is a test's stand-in for the
        // mount table.
        let Some((marked_paths, mounted)) = waker
            .ask(|_context| {
                let rows = bookmarks::bookmarks().expect("the bookmarks");
                let paths: Vec<String> = rows.into_iter().map(|row| row.path).collect();
                (
                    paths,
                    bookmarks::hooks::MOUNTED.with(|mounted| mounted.borrow().clone()),
                )
            })
            .await
        else {
            return;
        };
        let (sender, receiver) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let mounts = mounted.unwrap_or_else(bookmarks::mounted_places_here);
            let present: HashSet<String> = marked_paths
                .into_iter()
                .chain(
                    mounts
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned()),
                )
                .filter(|place| Path::new(place).is_dir())
                .collect();
            let _ = sender.send((mounts, present));
        });
        let Ok((found, present)) = receiver.await else {
            return;
        };
        let shown = waker
            .ask(move |context| {
                let tree = &mut context.tree;
                // The layout settles in effects; a side just brought back
                // has to be where it will be before the box is placed by it.
                navkit::reactive::flush_effects();
                let path = tree.get::<Panel>(panel)?.path.get_untracked();
                let rows = bookmarks::bookmarks().expect("the bookmarks");
                let marked: HashSet<&str> = rows.iter().map(|row| row.path.as_str()).collect();
                let mounts: Vec<PathBuf> = found
                    .into_iter()
                    .filter(|mount| !marked.contains(bookmarks::key_of(mount).as_str()))
                    .collect();
                let here = bookmarks::find_bookmark(&path).expect("the bookmarks");
                let home = std::env::home_dir().unwrap_or_default();
                let (menu, toggle) = bookmark_menu(
                    tree,
                    &rows,
                    here.is_some(),
                    &mounts,
                    &home.to_string_lossy(),
                    Some(&present),
                );
                let items = sub_menu::entries(tree, menu);
                let mut places: Vec<Option<String>> =
                    rows.iter().map(|row| Some(row.path.clone())).collect();
                if !rows.is_empty() && !mounts.is_empty() {
                    places.push(None);
                }
                places.extend(mounts.iter().map(|mount| Some(bookmarks::key_of(mount))));
                let own = bookmarks::key_of(&path);
                let current = keep.unwrap_or_else(|| {
                    places
                        .iter()
                        .position(|place| place.as_deref() == Some(own.as_str()))
                        .map_or(0, |index| index as i32)
                });
                let (width, _) = PopupMenu::measure(tree, menu, Some(manager));
                let (dx, dy) = tree.offset(panel);
                let frame = tree.frame(panel);
                let at = (dx + frame.x + (frame.width - width) / 2, dy + frame.y + 1);
                let popup = PopupMenu::with(tree, menu, at, current, Some(manager));
                let keys = MOVE_BOOKMARK_KEYS
                    .iter()
                    .chain([&LABEL_BOOKMARK_KEY, &DELETE_BOOKMARK_KEY]);
                tree.get_mut::<PopupMenu>(popup).expect("a PopupMenu").keys =
                    keys.map(|key| key.to_string()).collect();
                Some(BookmarkBox {
                    popup,
                    items,
                    places,
                    toggle,
                    rows,
                    path,
                    bookmarked: here.is_some(),
                    current,
                })
            })
            .await
            .flatten();
        let Some(shown) = shown else {
            return;
        };
        let popup = shown.popup;
        let Ok(answer) = PopupMenu::execute(&waker, move |_| popup).await else {
            return;
        };
        // The bookmark the key was pressed on; none for a mount, a line or
        // the toggle.
        let selected = usize::try_from(answer.selected)
            .ok()
            .and_then(|index| shown.rows.get(index));
        match answer.pressed.as_deref() {
            Some(DELETE_BOOKMARK_KEY) => {
                keep = Some(answer.selected);
                if let Some(row) = selected {
                    bookmarks::remove_bookmark(Path::new(&row.path)).expect("the bookmarks");
                    let last = (shown.rows.len() as i32 - 2).max(0);
                    keep = Some(answer.selected.min(last));
                }
                continue;
            }
            Some(LABEL_BOOKMARK_KEY) => {
                keep = Some(answer.selected);
                if let Some(row) = selected {
                    let label = row.label.clone();
                    let made = Dialog::execute(&waker, move |tree| {
                        let id = BookmarkLabelDialog::insert(tree, Frame::default());
                        let field = tree.get::<BookmarkLabelDialog>(id).expect("a dialog").entry;
                        let field = tree.get::<Field>(field).expect("a Field");
                        field.value.set(label);
                        let line = field.entry;
                        tree.get::<InputLine>(line)
                            .expect("an InputLine")
                            .select_all();
                        id
                    })
                    .await;
                    if let Ok(answer) = made
                        && let Some(label) = answer.get::<String>()
                    {
                        bookmarks::label_bookmark(Path::new(&row.path), label)
                            .expect("the bookmarks");
                    }
                }
                continue;
            }
            Some(pressed) => {
                keep = Some(answer.selected);
                if let Some(row) = selected {
                    let by = if pressed == MOVE_BOOKMARK_KEYS[0] {
                        -1
                    } else {
                        1
                    };
                    if bookmarks::move_bookmark(Path::new(&row.path), by).expect("the bookmarks") {
                        keep = Some(answer.selected + by);
                    }
                }
                continue;
            }
            None => {}
        }
        let Some(chosen) = answer.chosen else {
            return;
        };
        if chosen == shown.toggle {
            if !shown.bookmarked {
                bookmarks::add_bookmark(&shown.path).expect("the bookmarks");
                return;
            }
            bookmarks::remove_bookmark(&shown.path).expect("the bookmarks");
            keep = Some(shown.current.min((shown.rows.len() as i32 - 2).max(0)));
            continue;
        }
        let Some(Some(place)) = shown
            .items
            .iter()
            .position(|&item| item == chosen)
            .and_then(|index| shown.places.get(index))
        else {
            return;
        };
        let path = PathBuf::from(place);
        waker.call(move |context| {
            if let Some(found) = context.tree.get::<Panel>(panel) {
                found.path.set(path);
                context.tree.focus(panel);
            }
        });
        return;
    }
}

/// Alt+T: *Choose Directory*, and the active panel goes where it says.
///
/// `panel` is the panel that asked, remembered before the dialog takes the
/// keyboard: while it is up the focus is in the dialog, and which panel was
/// active is no longer something the focus can say.
pub async fn change_directory(waker: Waker, panel: WidgetId, path: PathBuf, hidden: bool) {
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        ChangeDirDialog::insert_at(tree, Frame::default(), &path, hidden)
    })
    .await
    else {
        return;
    };
    let Some(chosen) = answer.get::<PathBuf>().cloned() else {
        return;
    };
    waker.call(move |context| {
        if let Some(found) = context.tree.get::<Panel>(panel) {
            found.path.set(chosen);
            context.tree.focus(panel);
        }
    });
}

// -- copying and moving -------------------------------------------------------

/// What F5 or F6 found when it was pressed: the panel that asked and the
/// other one, what was selected, and where each panel is.
pub struct CopyFiles {
    pub panel: WidgetId,
    pub other: WidgetId,
    pub entries: Vec<DirEntry>,
    pub here: PathBuf,
    pub there: PathBuf,
    /// The panel's `show_hidden`, for the dialog's directory tree.
    pub hidden: bool,
    pub is_move: bool,
}

/// Tells the worker to stop when the task is dropped -- Navigator going --
/// rather than leave it copying, or asking, behind it.
struct StopOnDrop<Q, R>(Job<Q, R>);

impl<Q, R> Drop for StopOnDrop<Q, R> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Ask where, copy on a thread, and let both panels look again.
///
/// `make_directory`'s shape with a worker in the middle: the copy runs on a
/// thread so the loop keeps painting, and [`watch_copy`] stands between the
/// two -- the progress box once the copy has taken a moment, and every
/// question the worker puts, one at a time.  What was copied in full is
/// untagged, as DN deselected each file as it went; what was skipped keeps
/// its tag.
pub async fn copy_files(waker: Waker, copy: CopyFiles) {
    // Read on the loop's thread, before any worker could race it.
    filecopy::umask();
    let CopyFiles {
        panel,
        other,
        entries,
        here,
        there,
        hidden,
        is_move,
    } = copy;
    let dialog_here = here.clone();
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        CopyDialog::insert_for(
            tree,
            Frame::default(),
            &entries,
            &dialog_here,
            Some(&there),
            hidden,
            is_move,
        )
    })
    .await
    else {
        return;
    };
    let Some(request) = answer.get::<CopyRequest>().cloned() else {
        return;
    };
    let job = CopyJob::new();
    let _stop = StopOnDrop((*job).clone());
    let (finished, work) = oneshot::channel();
    let (worker_job, worker_here) = (job.clone(), here);
    std::thread::spawn(move || {
        let _ = finished.send(filecopy::run(&request, &worker_job, &worker_here));
    });
    let done = watch_copy(&waker, work, &job, is_move).await;
    forget_done(&waker, panel, other, &done);
}

/// After a copy, a move or a delete: untag in `panel` what was `done` in
/// full, and let both panels look again.  What was kept keeps its tag.
fn forget_done(waker: &Waker, panel: WidgetId, other: WidgetId, done: &[PathBuf]) {
    let done = done.to_vec();
    waker.call(move |context| {
        let tree = &context.tree;
        if let Some(found) = tree.get::<Panel>(panel) {
            found.untag_paths(&done);
            found.reload();
        }
        if let Some(found) = tree.get::<Panel>(other) {
            found.reload();
        }
    });
}

/// The progress box: its `execute`, and its id once the loop has built it.
struct ProgressBox {
    answer: std::pin::Pin<Box<dyn std::future::Future<Output = Result<Answer, DialogError>>>>,
    id: oneshot::Receiver<WidgetId>,
}

impl ProgressBox {
    /// Put up the box `make` builds.
    fn show(
        waker: &Waker,
        make: impl FnOnce(&mut Tree) -> WidgetId + Send + 'static,
    ) -> ProgressBox {
        let (shown, id) = oneshot::channel();
        let waker = waker.clone();
        let answer = Box::pin(async move {
            Dialog::execute(&waker, move |tree| {
                let id = make(tree);
                let _ = shown.send(id);
                id
            })
            .await
        });
        ProgressBox { answer, id }
    }

    /// Take the box down, answering nothing.  It may not be up yet -- the
    /// loop builds it when `answer` is first polled -- so its id is waited
    /// for while it is driven.
    async fn close(self, waker: &Waker) {
        let ProgressBox { answer, id } = self;
        let close = async {
            if let Ok(id) = id.await {
                waker.call(move |context| close_box(&mut context.tree, id));
            }
        };
        let _ = tokio::join!(close, answer);
    }
}

/// What woke the watcher.
enum Woke<T> {
    Finished(T),
    BoxClosed,
    Tick,
}

/// The progress box, *Stop*, and the worker's questions, until `work` ends;
/// answer what it copied in full.
async fn watch_copy(
    waker: &Waker,
    work: oneshot::Receiver<Vec<PathBuf>>,
    job: &CopyJob,
    is_move: bool,
) -> Vec<PathBuf> {
    let box_job = job.clone();
    watch_job(
        waker,
        work,
        job,
        move |tree| CopyProgress::insert_for(tree, Frame::default(), is_move, box_job.clone()),
        async |question| answer_copy_question(waker, question).await,
        ABORT_OPERATION,
        || {},
    )
    .await
}

/// What the box's closing asks before a worker stops: `dlQueryAbort`.
const ABORT_OPERATION: &str = "Abort operation?";

/// A worker's progress box, its one button, and its questions, until
/// `work` ends; answer what `work` did.
///
/// The box is `make_box`'s, put up once the work has taken
/// `PROGRESS_DELAY`; it reads the job itself.  `tick` runs every
/// `PROGRESS_TICK` while the work goes on, for what else follows it -- a
/// *Find:* listing filling -- where Python's `refresh` copies the job into
/// the box.  Each question the worker puts goes to `answer`, one at a time.
/// The box closing -- its button, or Esc -- holds the worker and asks
/// `abort` before anything stops.
async fn watch_job<Q, R, T: Default>(
    waker: &Waker,
    mut work: oneshot::Receiver<T>,
    job: &Job<Q, R>,
    make_box: impl Fn(&mut Tree) -> WidgetId + Clone + Send + 'static,
    answer: impl AsyncFn(&Q) -> R,
    abort: &str,
    tick: impl Fn(),
) -> T {
    let started = Instant::now();
    let mut shown: Option<ProgressBox> = None;
    loop {
        let woke = {
            let closed = async {
                match shown.as_mut() {
                    Some(shown) => {
                        let _ = (&mut shown.answer).await;
                    }
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                done = &mut work => Woke::Finished(done.unwrap_or_default()),
                () = closed => Woke::BoxClosed,
                () = tokio::time::sleep(PROGRESS_TICK) => Woke::Tick,
            }
        };
        match woke {
            Woke::Finished(done) => {
                if let Some(shown) = shown.take() {
                    shown.close(waker).await;
                }
                return done;
            }
            Woke::BoxClosed => {
                // *Stop*, or Esc: `dlQueryAbort` before anything stops.
                shown = None;
                job.pause();
                if ask_yes_no(waker, abort.to_string(), "Confirm").await {
                    job.stop();
                }
                job.resume();
                continue;
            }
            Woke::Tick => tick(),
        }
        if let Some(pending) = job.take_question() {
            let reply = answer(&pending.question).await;
            pending.answer(reply);
            continue;
        }
        if shown.is_none() && !job.is_stopped() && started.elapsed() >= PROGRESS_DELAY {
            shown = Some(ProgressBox::show(waker, make_box.clone()));
        }
    }
}

/// A yes-no question (Esc answers neither); true only for Yes.
pub(crate) async fn ask_yes_no(waker: &Waker, prompt: String, title: &'static str) -> bool {
    let answer = Dialog::execute(waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set(title.to_string());
        dialog.prompt.set(prompt);
        dialog.buttons.set("yes-no".to_string());
        id
    })
    .await;
    answer.is_ok_and(|answer| answer.get::<bool>() == Some(&true))
}

/// Put one of the worker's questions to the user, and answer as it expects.
async fn answer_copy_question(waker: &Waker, question: &Question) -> Reply {
    let yes = |yes: bool| if yes { Reply::Yes } else { Reply::Stop };
    match question {
        Question::Overwrite(overwrite) => {
            let overwrite = overwrite.clone();
            let answer = Dialog::execute(waker, move |tree| {
                OverwriteQuery::insert_for(tree, Frame::default(), &overwrite)
            })
            .await;
            match answer
                .ok()
                .and_then(|answer| answer.get::<OverwriteAnswer>().cloned())
            {
                Some(choice) => Reply::Choice(choice),
                None => Reply::Stop,
            }
        }
        // DN's `dlQueryCreateDir`, asked only with *Create non-existing
        // dir* ticked in Confirmations (`cfCreateSubdir`).
        Question::CreateDirectory { path } => {
            if !settings::shared().confirmations.create_dir.get_untracked() {
                return yes(true);
            }
            let prompt = format!(
                "Would you like to create directory {}?",
                escape_caption(&path.display().to_string())
            );
            yes(ask_yes_no(waker, prompt, "Confirm").await)
        }
        // DN's `erNotDiskSpace1`: Yes goes on without this file.
        Question::NoRoom { dest, .. } => {
            let name = dest
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let prompt = format!(
                "There is not enough room to copy file {}. Copy other files?",
                escape_caption(&name)
            );
            yes(ask_yes_no(waker, prompt, "Warning").await)
        }
        Question::Failure { message, .. } => yes(ask_skip(waker, message).await),
    }
}

/// An error with *Skip* and *Cancel*: true to go on without this file.
async fn ask_skip(waker: &Waker, message: &str) -> bool {
    let prompt = escape_caption(message);
    let answer = Dialog::execute(waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set("Error".to_string());
        dialog.prompt.set(prompt);
        dialog.buttons.set("ok-cancel".to_string());
        let ok = dialog.ok;
        let text = tree.get::<Button>(ok).expect("a Button").text;
        text.unbind();
        text.set("~S~kip".to_string());
        id
    })
    .await;
    answer.is_ok_and(|answer| answer.get::<bool>() == Some(&true))
}

// -- deleting -----------------------------------------------------------------

/// What F8 or Shift+F8 found when it was pressed.
pub struct DeleteFiles {
    pub panel: WidgetId,
    pub other: WidgetId,
    pub entries: Vec<DirEntry>,
    pub here: PathBuf,
}

/// Ask, delete on a thread, and let both panels look again.
///
/// [`copy_files`]' shape: the Delete dialog, then the eraser on a thread
/// with [`watch_job`] between the two -- the *Erase* box, and the worker's
/// *not empty*, *read-only* and failure questions.  What went is untagged;
/// what was kept keeps its tag.
pub async fn delete_files(waker: Waker, delete: DeleteFiles) {
    let DeleteFiles {
        panel,
        other,
        entries,
        here,
    } = delete;
    // *Erase single file* and *Erase multiple files* in Confirmations
    // (`cfSingleErase`, `cfMultiErase`): unticked, there is no dialog, and so
    // no *Recursive delete* either -- a non-empty directory is then asked
    // about below, if that is ticked.
    let confirms = settings::shared().confirmations;
    let asks = if entries.len() == 1 {
        confirms.erase_single.get_untracked()
    } else {
        confirms.erase_multiple.get_untracked()
    };
    let request = if asks {
        let Ok(answer) = Dialog::execute(&waker, move |tree| {
            DeleteDialog::insert_for(tree, Frame::default(), &entries, &here)
        })
        .await
        else {
            return;
        };
        let Some(request) = answer.get::<EraseRequest>().cloned() else {
            return;
        };
        request
    } else {
        EraseRequest {
            sources: entries.iter().map(|entry| entry.path_in(&here)).collect(),
            recursive: false,
        }
    };
    let job = EraseJob::new();
    let _stop = StopOnDrop((*job).clone());
    let (finished, work) = oneshot::channel();
    let (worker_job, run) = (job.clone(), fileerase::runner());
    std::thread::spawn(move || {
        let _ = finished.send(run(&request, &worker_job));
    });
    let box_job = job.clone();
    let done = watch_job(
        &waker,
        work,
        &job,
        move |tree| DeleteProgress::insert_for(tree, Frame::default(), box_job.clone()),
        async |question| answer_erase_question(&waker, question).await,
        ABORT_OPERATION,
        || {},
    )
    .await;
    forget_done(&waker, panel, other, &done);
}

/// Put one of the eraser's questions to the user, and answer as it expects.
async fn answer_erase_question(waker: &Waker, question: &EraseQuestion) -> EraseReply {
    // *Erase non-empty sub-dir* and *Erase read-only files* in Confirmations
    // (`cfEraseSubdir`, `cfEraseReadonly`): unticked, the answer is Yes
    // without asking.
    let confirms = settings::shared().confirmations;
    match question {
        EraseQuestion::NotEmpty { .. } if !confirms.erase_non_empty_dir.get_untracked() => {
            return EraseReply::Yes;
        }
        EraseQuestion::ReadOnly { .. } if !confirms.erase_read_only.get_untracked() => {
            return EraseReply::Yes;
        }
        _ => {}
    }
    match question {
        EraseQuestion::Failure { message, .. } => {
            if ask_skip(waker, message).await {
                EraseReply::Yes
            } else {
                EraseReply::Stop
            }
        }
        _ => {
            let question = question.clone();
            let answer = Dialog::execute(waker, move |tree| {
                EraseQuery::insert_for(tree, Frame::default(), &question)
            })
            .await;
            answer
                .ok()
                .and_then(|answer| answer.get::<EraseReply>().copied())
                .unwrap_or(EraseReply::Stop)
        }
    }
}

// -- attributes ---------------------------------------------------------------

/// Ask what to change, change it on a thread, and let both panels look
/// again.
///
/// [`delete_files`]' shape, over Delete's facts: the dialog, then
/// [`fileattr::run`] on a thread with [`watch_job`] between the two -- the
/// progress box, the *Erase* box titled *Attributes*, shows only for a long
/// recursion -- and each failure put as Copy's *Skip* / *Cancel*.  What was
/// changed without a failure is untagged.
pub async fn change_attributes(waker: Waker, change: DeleteFiles) {
    let DeleteFiles {
        panel,
        other,
        entries,
        here,
    } = change;
    // What the dialog shows is asked of the system on a thread: a stat per
    // entry, and user and group lists a directory server may be slow with.
    let looking = FileJob::new();
    let box_job = looking.clone();
    let paths = entries.iter().map(|entry| entry.path_in(&here)).collect();
    let facts = run_with_progress(
        &waker,
        gatherer(paths),
        || looking.stop(),
        move |tree| {
            WriteWin::insert_for(tree, Frame::default(), "Reading file attributes", box_job)
        },
        slow_delay(),
    )
    .await;
    if looking.is_stopped() {
        return;
    }
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        AttrDialog::insert_with(tree, Frame::default(), &entries, &here, facts)
    })
    .await
    else {
        return;
    };
    let Some(request) = answer.get::<AttrRequest>().cloned() else {
        return;
    };
    let job = AttrJob::new();
    let _stop = StopOnDrop((*job).clone());
    let (finished, work) = oneshot::channel();
    let worker_job = job.clone();
    std::thread::spawn(move || {
        let _ = finished.send(fileattr::run(&request, &worker_job));
    });
    let box_job = job.clone();
    let done = watch_job(
        &waker,
        work,
        &job,
        move |tree| {
            // The *Erase* box's lines and gauge fit as they are; only the
            // title is the document's, and so is assigned after it.
            let id = DeleteProgress::insert_for(tree, Frame::default(), box_job.clone());
            let progress = tree.get::<DeleteProgress>(id).expect("a DeleteProgress");
            progress
                .markup
                .base
                .modal()
                .title
                .set("Attributes".to_string());
            id
        },
        async |question| {
            let failure = EraseQuestion::Failure {
                path: question.path.clone(),
                message: question.message.clone(),
            };
            answer_erase_question(&waker, &failure).await == EraseReply::Yes
        },
        ABORT_OPERATION,
        || {},
    )
    .await;
    forget_done(&waker, panel, other, &done);
}

// -- printing ----------------------------------------------------------------

/// The selection's files to the printer, untagged as each is queued.
///
/// Directories are passed over, and a selection of nothing else prints
/// nothing.  The question is DN's *Print file NAME?* or *Print N files?*, N
/// counting what was selected, directories included, as DN's did.  The
/// spooler ([`crate::printing`]) stands for DN's print manager; one that
/// refuses stops the run and says why.
pub async fn print_files(waker: Waker, panel: WidgetId, entries: Vec<DirEntry>, here: PathBuf) {
    let files: Vec<DirEntry> = entries
        .iter()
        .filter(|entry| !entry.is_dir)
        .cloned()
        .collect();
    if files.is_empty() {
        return;
    }
    let what = if entries.len() == 1 {
        format!("file {}", entries[0].name)
    } else {
        format!("{} files", entries.len())
    };
    if !ask_yes_no(&waker, format!("Print {what}?"), "Confirmation").await {
        return;
    }
    let spooler = Spooler::new();
    for entry in files {
        let path = entry.path_in(&here);
        let name = entry.name.clone();
        let problem = spooler
            .run_off_loop(move |spooler| spooler.spool_file(&path))
            .await
            .flatten();
        if let Some(problem) = problem {
            let prompt = format!("Cannot print {name}: {problem}");
            let _ = Dialog::execute(&waker, move |tree| {
                let id = Dialog::insert(tree, Frame::default());
                let dialog = tree.get::<Dialog>(id).expect("a Dialog");
                dialog.modal().title.set("Error".to_string());
                dialog.prompt.set(prompt);
                dialog.buttons.set("ok".to_string());
                id
            })
            .await;
            return;
        }
        // `cmCopyUnselect`: what has gone to the printer is untagged.
        waker.call(move |context| {
            if let Some(found) = context.tree.get::<Panel>(panel) {
                found.untag(&[entry]);
            }
        });
    }
}

// -- symbolic links -----------------------------------------------------------

/// Ask where, link each entry there, and let both panels look again.
///
/// [`copy_files`]' shape without the worker: the target is read as Copy's
/// is, a directory that is not there yet is offered as Copy offers it, and a
/// link that cannot be made puts Copy's *Skip* / *Cancel*.  What was linked
/// is untagged.  `copy.is_move` is not read.
pub async fn make_links(waker: Waker, copy: CopyFiles) {
    let CopyFiles {
        panel,
        other,
        entries,
        here,
        there,
        hidden,
        ..
    } = copy;
    let dialog_here = here.clone();
    let Ok(answer) = Dialog::execute(&waker, move |tree| {
        LinkDialog::insert_for(
            tree,
            Frame::default(),
            &entries,
            &dialog_here,
            Some(&there),
            hidden,
        )
    })
    .await
    else {
        return;
    };
    let Some(request) = answer.get::<LinkRequest>().cloned() else {
        return;
    };
    let linked = link_each(&waker, &request, &here).await;
    waker.call(move |context| {
        let tree = &context.tree;
        if let Some(found) = tree.get::<Panel>(panel) {
            found.untag_paths(&linked);
            found.reload();
        }
        if let Some(found) = tree.get::<Panel>(other) {
            found.reload();
        }
    });
}

/// Make the links `request` asks for; answer the names of the sources
/// linked.
async fn link_each(waker: &Waker, request: &LinkRequest, here: &std::path::Path) -> Vec<PathBuf> {
    let mut linked = Vec::new();
    let destination = filecopy::resolve_target(&request.target, &request.sources, here);
    if destination.create {
        let prompt = format!(
            "Would you like to create directory {}?",
            escape_caption(&destination.directory.display().to_string())
        );
        if settings::shared().confirmations.create_dir.get_untracked()
            && !ask_yes_no(waker, prompt, "Confirm").await
        {
            return linked;
        }
        if let Err(error) = std::fs::create_dir_all(&destination.directory) {
            ask_skip(
                waker,
                &filecopy::error_message(&destination.directory, &error),
            )
            .await;
            return linked;
        }
    }
    for source in &request.sources {
        let dest = destination.path_for(source);
        if let Err(error) = filelink::make_link(source, &dest, request.relative) {
            if !ask_skip(waker, &filecopy::error_message(&dest, &error)).await {
                break;
            }
            continue;
        }
        linked.push(source.clone());
    }
    linked
}

/// Say that a directory could not be made, and why, and wait for OK.
pub async fn cannot_make_directory(waker: &Waker, error: &std::io::Error) {
    let prompt = error_text(error);
    let _ = Dialog::execute(waker, move |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog
            .modal()
            .title
            .set("Cannot make directory".to_string());
        dialog.prompt.set(prompt);
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
}

impl Widget for Manager {
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.markup.base.layout(id, tree, width, height);
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        self.remember_panel(id, tree);
        self.follow_effects(id, tree);
        self.quick_view_follows_panel(id, tree);
        self.info_follows_panel(id, tree);
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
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

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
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
        let mut keys = ManagerMarkup::keys();
        keys.extend(Manager::gray_keys());
        keys
    }

    /// Ctrl+H is ticked in the menu while the active panel shows its
    /// dot-files.
    fn checks(&self, _id: WidgetId, tree: &Tree, command: &dyn Command) -> Option<bool> {
        (command as &dyn std::any::Any)
            .is::<ToggleHidden>()
            .then(|| Manager::shows_hidden(tree, self.active_panel.get()))
    }

    /// Tagging and the quick search are the active panel's, and not while
    /// the tree or the quick view standing beside it has the keyboard --
    /// those are not a listing.  Asked of a menu too, where neither has it
    /// and the panel is meant.
    fn enables(&self, id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        let command = command as &dyn std::any::Any;
        let by_key = command
            .downcast_ref::<Delete>()
            .map(|delete| delete.by_key)
            .or_else(|| {
                command
                    .downcast_ref::<DeleteSingle>()
                    .map(|delete| delete.by_key)
            });
        if by_key == Some(true) && Manager::command_line_has_text(id, tree) {
            // Disabled, so Del deletes a character and Shift+Del cuts.
            return false;
        }
        if command
            .downcast_ref::<Delete>()
            .is_some_and(|delete| delete.by_key)
            && !crate::settings::shared()
                .file_manager
                .del_erases
                .get_untracked()
        {
            // File Manager Setup's *Del erases* off: F8 still does.
            return false;
        }
        if command.is::<DeleteSingle>() {
            return !(tree.geometry(self.directory_tree).focus_within.get()
                || tree.geometry(self.quick).focus_within.get())
                && Manager::cursor_entry(tree, self.active_panel.get()).is_some();
        }
        if command.is::<Copy>()
            || command.is::<RenameMove>()
            || command.is::<MakeLink>()
            || command.is::<Delete>()
            || command.is::<ChangeAttributes>()
            || command.is::<PrintFile>()
        {
            // DN's `GetSelection` answering nil: nothing tagged and the
            // cursor on `..`, or a listing that is not a panel's.
            return !(tree.geometry(self.directory_tree).focus_within.get()
                || tree.geometry(self.quick).focus_within.get())
                && !Manager::selection(tree, self.active_panel.get()).is_empty();
        }
        let finding = |panel: WidgetId| {
            tree.get::<Panel>(panel)
                .is_some_and(|panel| panel.found.get().is_some())
        };
        if command.is::<MakeDirectory>() {
            // `TFindDrive.MakeDir` made nothing: a *Find:* listing has no
            // directory to make one in.
            return !finding(self.active_panel.get());
        }
        if command.is::<ReadFileList>() {
            return tree
                .get::<Panel>(self.active_panel.get())
                .and_then(Panel::selected_entry)
                .is_some_and(|entry| !entry.is_dir);
        }
        if command.is::<ChangeInactive>() {
            let panel = self.active_panel.get();
            return finding(panel)
                && tree
                    .get::<Panel>(panel)
                    .and_then(Panel::selected_entry)
                    .is_some_and(|entry| entry.name != "..");
        }
        if command.is::<CompareDir>() {
            // Two directories, compared: a *Find:* listing is not one.
            return !finding(self.left) && !finding(self.right);
        }
        if command.is::<SwitchPanel>() {
            // With one side hidden there is no other one for Tab to go to.
            return self.hidden_side.get().is_none();
        }
        if let Some(scroll) = command.downcast_ref::<ScrollNames>() {
            // Disabled with text on the line, or nothing to scroll that way,
            // so the key moves the caret.
            return !(tree.geometry(self.directory_tree).focus_within.get()
                || tree.geometry(self.quick).focus_within.get())
                && !Manager::command_line_has_text(id, tree)
                && tree
                    .get::<Panel>(self.active_panel.get())
                    .is_some_and(|panel| panel.can_scroll_names(scroll.step));
        }
        let by_key = if let Some(select) = command.downcast_ref::<SelectGroup>() {
            select.by_key
        } else if let Some(unselect) = command.downcast_ref::<UnselectGroup>() {
            unselect.by_key
        } else if let Some(invert) = command.downcast_ref::<InvertSelection>() {
            invert.by_key
        } else if let Some(go) = command.downcast_ref::<GoParent>() {
            if go.by_key
                && !crate::settings::shared()
                    .file_manager
                    .bs_upper_dir
                    .get_untracked()
            {
                // File Manager Setup's *BS upper dir* off: Shift+Backspace
                // and Ctrl+PgUp still go up.
                return false;
            }
            // Disabled with text on the line, Backspace edits it.
            go.by_key
        } else if command.is::<ToggleMark>() || command.is::<QuickSearch>() {
            false
        } else {
            return true;
        };
        if by_key && Manager::command_line_has_text(id, tree) {
            // Disabled, so the key falls through and types its character.
            return false;
        }
        !(tree.geometry(self.directory_tree).focus_within.get()
            || tree.geometry(self.quick).focus_within.get())
    }

    fn handles(&self) -> Vec<EventType> {
        vec![
            EventType::of::<SwitchPanel>(),
            EventType::of::<Rescan>(),
            EventType::of::<MakeDirectory>(),
            EventType::of::<Copy>(),
            EventType::of::<RenameMove>(),
            EventType::of::<MakeLink>(),
            EventType::of::<ChangeAttributes>(),
            EventType::of::<PrintFile>(),
            EventType::of::<Delete>(),
            EventType::of::<DeleteSingle>(),
            EventType::of::<ToggleTree>(),
            EventType::of::<ToggleShowMode>(),
            EventType::of::<SortBy>(),
            EventType::of::<ToggleHidden>(),
            EventType::of::<ToggleMark>(),
            EventType::of::<GoParent>(),
            EventType::of::<QuickSearch>(),
            EventType::of::<ScrollNames>(),
            EventType::of::<SelectGroup>(),
            EventType::of::<UnselectGroup>(),
            EventType::of::<InvertSelection>(),
            EventType::of::<ChangeDirectory>(),
            EventType::of::<ChangeDrive>(),
            EventType::of::<ChangeLeft>(),
            EventType::of::<ChangeRight>(),
            EventType::of::<QuickView>(),
            EventType::of::<DiskInfo>(),
            EventType::of::<View>(),
            EventType::of::<ViewAsText>(),
            EventType::of::<ViewAsHex>(),
            EventType::of::<Edit>(),
            EventType::of::<EditNamed>(),
            EventType::of::<HideLeft>(),
            EventType::of::<HideRight>(),
            EventType::of::<HideInactive>(),
            EventType::of::<SwapPanels>(),
            EventType::of::<CountLength>(),
            EventType::of::<CompareDir>(),
            EventType::of::<PanelSetup>(),
            EventType::of::<FindFile>(),
            EventType::of::<FastRename>(),
            EventType::of::<MakeList>(),
            EventType::of::<ChangeInactive>(),
            EventType::of::<ReadFileList>(),
        ]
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
        let side = if event.downcast_ref::<HideLeft>().is_some() {
            Some(Side::Left)
        } else if event.downcast_ref::<HideRight>().is_some() {
            Some(Side::Right)
        } else {
            None
        };
        if let Some(side) = side {
            return Box::pin(async move {
                self.toggle_side(id, tree, side).await;
                true
            });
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
        ManagerMarkup::TYPE_NAMES.to_vec()
    }
}
