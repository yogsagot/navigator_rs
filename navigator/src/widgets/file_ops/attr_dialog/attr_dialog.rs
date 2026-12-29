//! The handlers behind `attr_dialog.nml`: what it opens on, and what OK
//! means.
//!
//! The dialog opens on [`fileattr::survey`] of the selection: the bits every
//! file has ticked, the bits they disagree on `[?]`, and the owner, group and
//! time where they all agree -- blank where they do not.  Blank, and a `[?]`
//! nobody moved, are *leave it as it is*.
//!
//! **Only what the user touched is applied.**  A bit counts once it is
//! pressed, even pressed back, and an octal digit that changes anything
//! claims all three of its bits, so that `0644` typed means 644 on every file
//! it reaches; a bit nobody moved goes in neither of the request's masks.  It
//! matters under a recursed directory -- the directory's own `755` must not
//! give every file in it an execute bit because the grid happened to show
//! one.
//!
//! **The octal line and the grid follow each other, a digit at a time.**  The
//! line is a `MaskedLine` of four places in base eight, so it takes the
//! digits 0 to 7 and nothing else, and Up and Down step the mode as an octal
//! number.  Each of its digits that is one sets the three boxes it stands for
//! and clears their `[?]`; a `?` or a blank place leaves them as they are.
//! Pressing a box rewrites the line, unless the line has the keyboard -- then
//! it is tidied when the keyboard leaves it, so a blanked place is not filled
//! back in under the user's fingers.
//!
//! **A click on the `rwxr-xr-x` beside the octal line presses that box**: its
//! nine letters are the grid's first nine items in the same order, so a click
//! does what Space on the box would, a `?` cycling as it does there.  The
//! special bits show in the execute letters (`s`, `t`) but are pressed in the
//! grid; a click there presses the execute bit.
//!
//! **R, W and X press a box in the grid's current column** -- Read, Write or
//! Exec of whichever of owner, group and others the cursor is in, and the
//! cursor goes to it -- as `r`/`w`/`x` did in Midnight Commander's *Advanced
//! chown*.  In the special column, which has none of the three, they do
//! nothing.
//!
//! **Dismissing it with something changed asks first** -- Esc, the close
//! icon or a click outside -- *Changes will be lost. Are you sure?*, and only
//! *Yes* lets it go.  The Cancel button does not ask: pressing it is already
//! the answer.  Changed means differing from what it opened on, so a box
//! pressed and pressed back, or a line typed into and restored, asks
//! nothing.  The question is navml's [`Dialog::set_close_question`].
//!
//! **Up and Down move between the lines** -- Octal, User, Group, Date, Time,
//! in that order, passing over one that is disabled -- since the grid and the
//! radio buttons each keep their arrows for themselves and the lines had no
//! use for them.  At either end they stay where they are.  Octal, Date and
//! Time keep them: there they step the mode, the date or the time.
//!
//! Python assigns the grid's and the symbolic text's handlers over their
//! methods; here they are instance handlers set when the dialog is made, and
//! the grid's calls the grid's own `on_key` for any key not its.  Up and Down
//! are an instance handler too, over the one `Modal` sets on this node.  What the
//! two effects and OK share is an [`AttrState`] of cell handles, since the
//! effects cannot hold the tree and the dialog is out of it while OK runs.

use std::cell::{Cell, RefCell};
use std::fs::Metadata;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::events::{CustomEvent, KeyEvent, MouseAction, MouseButton, MouseClickEvent};
use navkit::reactive::{Reactive, untracked};
use navkit::screen::Surface;
use navkit::widget::Geometry;
use navkit::{DoubleClickEvent, Frame, Handled, Tree, Widget, WidgetId, handled};
use navml::component::Component;
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::choice_field::ChoiceField;
use navml::widgets::dialog::cluster::Cluster;
use navml::widgets::dialog::control::escape_caption;
use navml::widgets::dialog::date_field::DateField;
use navml::widgets::dialog::dialog::{Answer, Dialog};
use navml::widgets::dialog::masked_field::MaskedField;
use navml::widgets::dialog::modal::Modal;
use navml::widgets::dialog::static_text::StaticText;
use navml::widgets::dialog::time_field::TimeField;

use crate::fileattr::{self, AttrRequest, RECURSE, Recurse, Survey};
use crate::viewer::group_digits;
use crate::widgets::manager::manager::manager::ask_yes_no;
use crate::widgets::manager::panel::DirEntry;

#[allow(dead_code)]
mod attr_dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/file_ops/attr_dialog/attr_dialog_nml.rs"
    ));
}

pub use attr_dialog_nml::AttrDialogMarkup;

/// The grid's twelve items.
pub const ALL_ITEMS: i64 = (1 << fileattr::BITS.len()) - 1;

/// The grid's columns of read/write/execute: owner, group, others.
pub const RWX_COLUMNS: i32 = 3;

/// The row in the cursor's column that `key` presses: `r`, `w` or `x`.
fn row_key(key: &str) -> Option<i32> {
    match key {
        "r" => Some(0),
        "w" => Some(1),
        "x" => Some(2),
        _ => None,
    }
}

/// `File notes.txt`, `Directory src`, `3 files, 1 directory`.
pub fn name_for(entries: &[DirEntry]) -> String {
    if let [entry] = entries {
        let kind = if entry.is_dir { "Directory" } else { "File" };
        return format!("{kind} ~{}~", escape_caption(&entry.name));
    }
    let dirs = entries.iter().filter(|entry| entry.is_dir).count();
    let files = entries.len() - dirs;
    let mut parts = Vec::new();
    if files > 0 {
        parts.push(format!("{files} file{}", if files != 1 { "s" } else { "" }));
    }
    if dirs > 0 {
        parts.push(format!(
            "{dirs} director{}",
            if dirs != 1 { "ies" } else { "y" }
        ));
    }
    format!("~{}~", parts.join(", "))
}

/// A lone entry's kind and size, and where a link points; nothing for
/// several.
pub fn info_for(survey: &Survey) -> String {
    let Some(metadata) = &survey.single else {
        return String::new();
    };
    let mut text = describe(metadata);
    if let Some(target) = &survey.link_target {
        text = format!("link to {target}, {text}");
    }
    let mut chars = text.chars();
    let text = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    };
    escape_caption(&text)
}

fn describe(metadata: &Metadata) -> String {
    let kind = metadata.file_type();
    if kind.is_dir() {
        "directory".to_string()
    } else if kind.is_file() {
        format!("{} bytes", group_digits(metadata.size() as i64))
    } else if kind.is_symlink() {
        "broken link".to_string()
    } else if kind.is_fifo() {
        "named pipe".to_string()
    } else if kind.is_socket() {
        "socket".to_string()
    } else if kind.is_char_device() || kind.is_block_device() {
        "device".to_string()
    } else {
        "special file".to_string()
    }
}

/// `choices`, with `current` among them, so the list opens on it.
///
/// A file's group need not be one of the user's, and an owner or group may
/// have no name -- but keeping what a file has is always allowed, so it is
/// always offered, and the list is never opened on an entry that is not it.
pub fn with_current(mut choices: Vec<String>, current: &str) -> Vec<String> {
    if current.is_empty() || choices.iter().any(|choice| choice == current) {
        return choices;
    }
    choices.push(current.to_string());
    choices.sort();
    choices
}

/// What the effects, the grid's keys and OK share: the cells of the
/// controls they read, and the dialog's own bookkeeping.
#[derive(Clone)]
pub struct AttrState {
    survey: Rc<Survey>,
    paths: Rc<Vec<PathBuf>>,
    /// The bits the user has pressed, as grid items.
    touched: Rc<Cell<i64>>,
    /// The grid as the last run of the grid's effect saw it.
    seen: Rc<Cell<(i64, i64)>>,
    /// What `valid` built, for `accept`.
    request: Rc<RefCell<Option<AttrRequest>>>,
    value: Reactive<i64>,
    mixed: Reactive<i64>,
    octal: Reactive<String>,
    octal_line: Geometry,
    symbolic: Reactive<String>,
    user: Reactive<String>,
    user_field: Geometry,
    group: Reactive<String>,
    date: Reactive<String>,
    clock: Reactive<String>,
    recurse: Reactive<i64>,
    /// What the dialog opened on, which dismissing it compares against.
    opened_on: Rc<RefCell<Option<Snapshot>>>,
}

/// Every value the user can change: the grid's value and `[?]`s, the octal
/// line, user, group, date, time, and the recursion.
type Snapshot = (i64, i64, String, String, String, String, String, i64);

impl AttrState {
    /// Every value the user can change, to compare with what it opened on.
    fn snapshot(&self) -> Snapshot {
        (
            self.value.get_untracked(),
            self.mixed.get_untracked(),
            self.octal.get_untracked(),
            self.user.get_untracked(),
            self.group.get_untracked(),
            self.date.get_untracked(),
            self.clock.get_untracked(),
            self.recurse.get_untracked(),
        )
    }

    /// Changed from what it opened on -- a box pressed back is no change.
    pub fn must_ask(&self) -> bool {
        self.opened_on.borrow().as_ref() != Some(&self.snapshot())
    }

    /// The grid moved: count what moved as touched, and show it.
    fn grid_changed(&self) {
        let (value, mixed) = (self.value.get(), self.mixed.get());
        let editing = self.octal_line.is_focused();
        untracked(|| {
            let (old_value, old_mixed) = self.seen.get();
            self.touched
                .set(self.touched.get() | (value ^ old_value) | (mixed ^ old_mixed));
            self.seen.set((value, mixed));
            let mode = fileattr::from_items(value);
            let unknown = fileattr::from_items(mixed);
            self.symbolic.set(fileattr::symbolic(mode, unknown));
            let text = fileattr::octal(mode, unknown);
            if !editing && self.octal.get() != text {
                self.octal.set(text);
            }
        });
    }

    /// The octal line changed: each digit that is one sets its three boxes.
    fn octal_changed(&self) {
        let text = self.octal.get();
        untracked(|| {
            if text.chars().count() != 4 {
                return;
            }
            let (mut value, mut mixed) = (self.value.get(), self.mixed.get());
            let mut claimed = 0;
            for (char, shift) in text.chars().zip([9, 6, 3, 0]) {
                let Some(digit) = char.to_digit(8) else {
                    continue;
                };
                // The three boxes this digit stands for, and what it says of them.
                let boxes = fileattr::to_items(0o7 << shift);
                let want = fileattr::to_items(digit << shift);
                if (value & boxes, mixed & boxes) != (want, 0) {
                    claimed |= boxes;
                }
                value = (value & !boxes) | want;
                mixed &= !boxes;
            }
            self.touched.set(self.touched.get() | claimed);
            if (value, mixed) != (self.value.get(), self.mixed.get()) {
                // Mixed first, so a box leaving `[?]` is never painted off.
                self.mixed.set(mixed);
                self.value.set(value);
            }
        });
    }

    /// The request the dialog says, or an error naming what is wrong.
    pub fn build(&self) -> Result<AttrRequest, String> {
        let survey = &self.survey;
        let (value, mixed) = (self.value.get(), self.mixed.get());
        let changed = self.touched.get() & !mixed & ALL_ITEMS;
        let set_bits = fileattr::from_items(changed & value);
        let clear_bits = fileattr::from_items(changed & !value);
        let uid = if self.user_field.disabled.get() {
            None
        } else {
            fileattr::parse_user(&self.user.get())?
        };
        let gid = fileattr::parse_group(&self.group.get())?;
        let mtime = fileattr::parse_mtime(&self.date.get(), &self.clock.get(), survey.mtime)?;
        let recurse = if survey.dirs > 0 {
            RECURSE
                .get(self.recurse.get() as usize)
                .copied()
                .unwrap_or_default()
        } else {
            Recurse::None
        };
        Ok(AttrRequest {
            sources: self.paths.to_vec(),
            set_bits,
            clear_bits,
            uid: uid.filter(|&uid| Some(uid) != survey.uid),
            gid: gid.filter(|&gid| Some(gid) != survey.gid),
            mtime,
            recurse,
        })
    }

    /// `Valid(cmOK)`: a mode, owner, group or time that cannot be read keeps
    /// the dialog up, and says why in a box of its own.
    fn valid(&self, tree: &mut Tree) -> bool {
        match self.build() {
            Ok(request) => {
                *self.request.borrow_mut() = Some(request);
                true
            }
            Err(error) => {
                *self.request.borrow_mut() = None;
                // With no application running there is nobody to tell.
                let Some(waker) = tree.waker() else {
                    return false;
                };
                let prompt = escape_caption(&error);
                let _ = tree.spawn(async move {
                    let _ = Dialog::execute(&waker, move |tree| {
                        let id = Dialog::insert(tree, Frame::default());
                        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
                        dialog.modal().title.set("Error".to_string());
                        dialog.prompt.set(prompt);
                        dialog.buttons.set("ok".to_string());
                        id
                    })
                    .await;
                });
                false
            }
        }
    }

    /// The request, or Cancel's answer when it would change nothing.
    fn accept(&self) -> Answer {
        let request = self.request.borrow().clone().or_else(|| self.build().ok());
        match request {
            Some(request) if !request.changes_nothing() => Answer::of(request),
            _ => Answer::CANCEL,
        }
    }
}

/// *File Attributes* (Alt+E): the mode, owner, group and time of the
/// selection.
pub struct AttrDialog {
    pub markup: AttrDialogMarkup,
    pub state: AttrState,
    /// The lines Up and Down step through, top to bottom.
    lines: [WidgetId; 5],
}

impl std::ops::Deref for AttrDialog {
    type Target = AttrDialogMarkup;

    fn deref(&self) -> &AttrDialogMarkup {
        &self.markup
    }
}

/// Everything the dialog shows that has to be asked of the system: every
/// file's `stat`, and the user and group names and lists -- which NSS may
/// fetch from a directory server.  Python's `gather` answers a dict.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub survey: Survey,
    pub user: String,
    pub users: Vec<String>,
    pub can_chown_user: bool,
    pub group: String,
    pub groups: Vec<String>,
}

/// [`Facts`] of `paths`, in one call a thread can make
/// (`manager::change_attributes`), so the screen does not wait for them.
pub fn gather(paths: &[PathBuf]) -> Facts {
    let survey = fileattr::survey(paths);
    Facts {
        user: survey.uid.map(fileattr::user_name).unwrap_or_default(),
        users: fileattr::users(),
        can_chown_user: fileattr::can_chown_user(),
        group: survey.gid.map(fileattr::group_name).unwrap_or_default(),
        groups: fileattr::assignable_groups(),
        survey,
    }
}

/// What gathers [`Facts`] of `paths` on another thread: made on the loop's,
/// where a test's stand-ins are (`fileattr::hooks::ASSIGNABLE_GROUPS`, and
/// [`hooks::BEFORE_GATHER`] for a slow survey), and run on the worker.
pub fn gatherer(paths: Vec<PathBuf>) -> impl FnOnce() -> Facts + Send + 'static {
    #[cfg(test)]
    let groups = fileattr::hooks::ASSIGNABLE_GROUPS.with(|slot| slot.borrow().clone());
    #[cfg(test)]
    let before = hooks::BEFORE_GATHER.with(|slot| slot.borrow().clone());
    move || {
        #[cfg(test)]
        if let Some(before) = before {
            before();
        }
        #[allow(unused_mut)]
        let mut facts = gather(&paths);
        #[cfg(test)]
        if let Some(groups) = groups {
            facts.groups = groups;
        }
        facts
    }
}

impl AttrDialog {
    /// Nothing selected, in the working directory.  Every component offers
    /// one; nav opens the dialog with [`AttrDialog::insert_for`].
    #[allow(dead_code)]
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        AttrDialog::insert_for(tree, frame, &[], &here)
    }

    /// `entries` are the panel's selection in `here`, asked of the system
    /// here and now.
    pub fn insert_for(
        tree: &mut Tree,
        frame: Frame,
        entries: &[DirEntry],
        here: &Path,
    ) -> WidgetId {
        let paths: Vec<PathBuf> = entries.iter().map(|entry| here.join(&entry.name)).collect();
        AttrDialog::insert_with(tree, frame, entries, here, gather(&paths))
    }

    /// [`AttrDialog::insert_for`] with the `facts` [`gather`] found of them,
    /// on a thread.
    pub fn insert_with(
        tree: &mut Tree,
        frame: Frame,
        entries: &[DirEntry],
        here: &Path,
        facts: Facts,
    ) -> WidgetId {
        tree.insert_building(frame, |tree, id, geometry| {
            AttrDialog::build_for(tree, id, geometry, entries, here, facts)
        })
    }

    /// Nothing selected, in the working directory: every component offers a
    /// `build`.
    #[allow(dead_code)]
    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> AttrDialog {
        let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        AttrDialog::build_for(tree, id, geometry, &[], &here, gather(&[]))
    }

    /// The dialog over `entries` in `here`, opened on what they are now.
    pub fn build_for(
        tree: &mut Tree,
        id: WidgetId,
        geometry: Geometry,
        entries: &[DirEntry],
        here: &Path,
        facts: Facts,
    ) -> AttrDialog {
        let base = Dialog::build(tree, id, geometry);
        let mut markup = AttrDialogMarkup::build(tree, id, base);
        tree.geometry(markup.base.message).visible.set(false);
        let paths: Vec<PathBuf> = entries.iter().map(|entry| here.join(&entry.name)).collect();
        let survey = facts.survey;

        let text_of =
            |tree: &Tree, id: WidgetId| tree.get::<StaticText>(id).expect("a StaticText").text;
        text_of(tree, markup.name_row).set(name_for(entries));
        text_of(tree, markup.info_row).set(info_for(&survey));
        let symbolic = text_of(tree, markup.symbolic);

        let initial = fileattr::to_items(survey.mode);
        let initial_mixed = fileattr::to_items(survey.mixed);
        let bits = tree.get::<CheckBoxes>(markup.bits).expect("CheckBoxes");
        let (value, mixed) = (bits.value, bits.mixed);
        value.set(initial);
        mixed.set(initial_mixed);
        bits.tristate.set(initial_mixed);
        symbolic.set(fileattr::symbolic(survey.mode, survey.mixed));

        let octal_field = tree
            .get::<MaskedField>(markup.octal)
            .expect("a MaskedField");
        let (octal, octal_entry) = (octal_field.value, octal_field.entry);
        octal.set(fileattr::octal(survey.mode, survey.mixed));

        let user_field = tree.get::<ChoiceField>(markup.user).expect("a ChoiceField");
        let (user, user_entry) = (user_field.value, user_field.entry);
        user.set(facts.user);
        user_field
            .choices
            .set(with_current(facts.users, &user.get_untracked()));
        tree.geometry(markup.user)
            .disabled
            .set(!facts.can_chown_user);

        let group_field = tree
            .get::<ChoiceField>(markup.group)
            .expect("a ChoiceField");
        let (group, group_entry) = (group_field.value, group_field.entry);
        group.set(facts.group);
        group_field
            .choices
            .set(with_current(facts.groups, &group.get_untracked()));

        let date_field = tree.get::<DateField>(markup.date).expect("a DateField");
        let (date, date_entry) = (date_field.value, date_field.entry);
        date.set(fileattr::date_text(survey.mtime));
        let clock_field = tree.get::<TimeField>(markup.clock).expect("a TimeField");
        let (clock, clock_entry) = (clock_field.value, clock_field.entry);
        clock.set(fileattr::time_text(survey.mtime));

        let recurse = tree
            .find::<Cluster>(markup.recurse)
            .expect("RadioButtons")
            .value;
        for control in [markup.recurse, markup.recurse_caption] {
            tree.geometry(control).disabled.set(survey.dirs == 0);
        }

        let state = AttrState {
            survey: Rc::new(survey),
            paths: Rc::new(paths),
            touched: Rc::new(Cell::new(0)),
            seen: Rc::new(Cell::new((initial, initial_mixed))),
            request: Rc::new(RefCell::new(None)),
            value,
            mixed,
            octal,
            octal_line: tree.geometry(octal_entry),
            symbolic,
            user,
            user_field: tree.geometry(markup.user),
            group,
            date,
            clock,
            recurse,
            opened_on: Rc::new(RefCell::new(None)),
        };
        *state.opened_on.borrow_mut() = Some(state.snapshot());
        let lines = [
            octal_entry,
            user_entry,
            group_entry,
            date_entry,
            clock_entry,
        ];
        AttrDialog::symbolic_clicks(tree, markup.symbolic, markup.bits);
        AttrDialog::grid_letters(tree, markup.bits);
        AttrDialog::line_steps(tree, id, lines);
        let accepting = state.clone();
        markup.base.set_accept(move || accepting.accept());
        let validating = state.clone();
        markup.base.set_valid(move |tree| validating.valid(tree));
        let asking = state.clone();
        markup.base.set_close_question(
            move |_| asking.must_ask(),
            |waker| {
                Box::pin(async move {
                    ask_yes_no(
                        &waker,
                        "Changes will be lost. Are you sure?".to_string(),
                        "Warning",
                    )
                    .await
                })
            },
        );
        AttrDialog {
            markup,
            state,
            lines,
        }
    }

    /// Up and Down between the lines, in front of the modal's own key.
    ///
    /// `Modal` answers Alt+letter with an instance handler on this node,
    /// which a method here could not get in front of -- Python's override
    /// calls `super().on_key` after its own -- so this replaces it and calls
    /// [`Modal::shortcut_key`] itself.
    fn line_steps(tree: &mut Tree, id: WidgetId, lines: [WidgetId; 5]) {
        tree.set_handler::<KeyEvent, _>(id, move |tree, event| {
            Box::pin(async move {
                if AttrDialog::step_line(tree, &lines, event) {
                    return true;
                }
                Modal::shortcut_key(tree, id, event).await
            })
        });
    }

    /// Up or Down from one of `lines` to the next that takes the focus,
    /// staying at either end; false for any other key, or from elsewhere.
    fn step_line(tree: &mut Tree, lines: &[WidgetId], event: &KeyEvent) -> bool {
        if !event.matches(&["up", "down"]) {
            return false;
        }
        let Some(index) = tree
            .focused()
            .and_then(|focused| lines.iter().position(|&line| line == focused))
        else {
            return false;
        };
        let step = if event.matches(&["up"]) { -1 } else { 1 };
        let mut index = index as i32 + step;
        while (0..lines.len() as i32).contains(&index) {
            if tree.focus(lines[index as usize]) {
                break;
            }
            index += step;
        }
        true
    }

    /// A press on one of `rwxr-xr-x`'s letters presses its box.
    fn symbolic_clicks(tree: &mut Tree, symbolic: WidgetId, bits: WidgetId) {
        tree.set_handler::<MouseClickEvent, _>(symbolic, move |tree, event| {
            if event.action != MouseAction::Press
                || event.button != MouseButton::Left
                || tree.geometry(bits).inert.get()
            {
                return handled(false);
            }
            if event.y == 0 && (0..9).contains(&event.x) {
                let grid = tree.find::<Cluster>(bits).expect("CheckBoxes");
                grid.sel.set(event.x);
                grid.toggle(event.x as usize);
                return handled(true);
            }
            handled(false)
        });
    }

    /// R, W or X: that box in the cursor's column, pressed.  In front of
    /// the grid's own keys, which still has the arrows and Space.
    fn grid_letters(tree: &mut Tree, bits: WidgetId) {
        tree.set_handler::<KeyEvent, _>(bits, move |tree, event| {
            Box::pin(async move {
                let row = row_key(&event.key);
                let Some(row) =
                    row.filter(|_| !(event.ctrl || event.alt || tree.geometry(bits).inert.get()))
                else {
                    let Some(mut grid) = tree.lift_widget(bits) else {
                        return false;
                    };
                    let taken = grid.on_key(bits, tree, event).await;
                    tree.restore_widget(bits, grid);
                    return taken;
                };
                let grid = tree.find::<Cluster>(bits).expect("CheckBoxes");
                let column = grid.sel.get() / 3;
                if column < RWX_COLUMNS {
                    let index = column * 3 + row;
                    grid.sel.set(index);
                    grid.toggle(index as usize);
                }
                true
            })
        });
    }

    /// The lines Up and Down step through, top to bottom.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn lines(&self) -> [WidgetId; 5] {
        self.lines
    }

    /// The request OK answers, or `None` when it would change nothing.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn accept(&self) -> Option<AttrRequest> {
        self.markup.base.accept().get::<AttrRequest>().cloned()
    }

    /// Whether OK may close the dialog, and the error box if not.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn valid(&self, tree: &mut Tree) -> bool {
        self.state.valid(tree)
    }
}

impl Widget for AttrDialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        self.markup.base.focus_order(order)
    }

    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.mounted(id, tree);
        let state = self.state.clone();
        tree.effect(id, move || state.grid_changed());
        let state = self.state.clone();
        tree.effect(id, move || state.octal_changed());
    }

    fn unmounting(&mut self, id: WidgetId, tree: &mut Tree) {
        self.markup.base.unmounting(id, tree);
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.markup.base.on_key(id, tree, event)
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

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.markup.base.on_custom_event(id, tree, event)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.markup.base.render(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        AttrDialogMarkup::TYPE_NAMES.to_vec()
    }
}

/// A test's slow system, where Python's monkeypatches `fileattr.survey`.
#[cfg(test)]
pub mod hooks {
    use std::cell::RefCell;
    use std::sync::Arc;

    thread_local! {
        pub static BEFORE_GATHER: RefCell<Option<Arc<dyn Fn() + Send + Sync>>> =
            const { RefCell::new(None) };
    }
}
