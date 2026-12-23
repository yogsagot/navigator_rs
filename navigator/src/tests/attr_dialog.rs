//! Alt+E: the File Attributes dialog, its tri-state grid, its drop-downs,
//! and the command end to end.  Python's `tests/test_attr_dialog.py`.
//!
//! Python calls the dialog's parts directly, mounting it with a bare
//! `mounted()`; here a dialog that needs its effects is made the root of a
//! tree of its own, and a part whose method Python assigned over is reached
//! through its instance handler with `Tree::deliver`.  Python's
//! monkeypatched `fileattr.assignable_groups` is
//! `fileattr::hooks::ASSIGNABLE_GROUPS`.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::events::{MouseAction, MouseButton, MouseClickEvent, PasteEvent};
use navkit::style::DEFAULT_STYLE;
use navkit::testing::{Action, awaited, run_app_settling, settle};
use navkit::{Container, Frame, KeyEvent, ScreenBuffer, Surface, Tree, Widget, WidgetId};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::choice_field::ChoiceField;
use navml::widgets::dialog::choice_line::ChoiceLine;
use navml::widgets::dialog::cluster::Cluster;
use navml::widgets::dialog::date_field::DateField;
use navml::widgets::dialog::history::{History, HistoryList};
use navml::widgets::dialog::input_line::InputLine;
use navml::widgets::dialog::masked_field::MaskedField;
use navml::widgets::dialog::masked_line::MaskedLine;
use navml::widgets::dialog::static_text::StaticText;
use navml::widgets::dialog::time_field::TimeField;
use tempfile::TempDir;

use super::copy_dialog::{
    SETTLE, cursor_on, entry, file, left_of, manager_of, modal_is, navigator_on, record,
};
use crate::fileattr::{self, RECURSE, Recurse};
use crate::widgets::Shell;
use crate::widgets::file_ops::attr_dialog::AttrDialog;
use crate::widgets::file_ops::attr_dialog::attr_dialog::{info_for, name_for};
use crate::widgets::manager::commands::ChangeAttributes;
use crate::widgets::shell::main_menu::MainMenu;

fn make(path: &Path, mode: u32) -> PathBuf {
    fs::write(path, "x").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    path.to_path_buf()
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).unwrap().mode() & 0o7777
}

fn set_mtime(path: &Path, mtime: i64) {
    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: mtime,
            tv_nsec: 0,
        },
    ];
    // SAFETY: a NUL-terminated path and two timespecs, all ours.
    let result = unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), times.as_ptr(), 0) };
    assert_eq!(result, 0);
}

fn key(name: &str) -> KeyEvent {
    KeyEvent::new(name)
}

fn typed(char: char) -> KeyEvent {
    KeyEvent {
        char: Some(char),
        ..KeyEvent::new(char.to_string())
    }
}

fn alt(name: &str) -> KeyEvent {
    KeyEvent {
        alt: true,
        ..KeyEvent::new(name)
    }
}

fn space() -> KeyEvent {
    KeyEvent {
        char: Some(' '),
        ..KeyEvent::new(" ")
    }
}

/// A dialog over `entries` in `here`; `mounted` makes it the root of its
/// tree, so its effects run -- Python's `dialog.mounted()`.
fn dialog(
    entries: &[crate::widgets::manager::panel::DirEntry],
    here: &Path,
    mounted: bool,
) -> (Tree, WidgetId) {
    let mut tree = Tree::new();
    let id = AttrDialog::insert_for(&mut tree, Frame::default(), entries, here);
    if mounted {
        tree.set_root(Some(id));
    }
    settle();
    (tree, id)
}

struct Parts {
    bits: WidgetId,
    octal: WidgetId,
    octal_line: WidgetId,
    symbolic: WidgetId,
    user: WidgetId,
    group: WidgetId,
    date: WidgetId,
    clock: WidgetId,
    recurse: WidgetId,
}

fn parts(tree: &Tree, id: WidgetId) -> Parts {
    let found = tree.get::<AttrDialog>(id).unwrap();
    Parts {
        bits: found.bits,
        octal: found.octal,
        octal_line: tree.get::<MaskedField>(found.octal).unwrap().entry,
        symbolic: found.symbolic,
        user: found.user,
        group: found.group,
        date: found.date,
        clock: found.clock,
        recurse: found.recurse,
    }
}

fn grid(tree: &Tree, bits: WidgetId) -> &Cluster {
    tree.find::<Cluster>(bits).unwrap()
}

fn mixed(tree: &Tree, bits: WidgetId) -> i64 {
    tree.get::<CheckBoxes>(bits).unwrap().mixed.get()
}

fn octal(tree: &Tree, field: WidgetId) -> String {
    tree.get::<MaskedField>(field).unwrap().value.get()
}

fn text(tree: &Tree, id: WidgetId) -> String {
    tree.get::<StaticText>(id).unwrap().text.get()
}

fn accept(tree: &Tree, id: WidgetId) -> Option<fileattr::AttrRequest> {
    tree.get::<AttrDialog>(id).unwrap().accept()
}

/// What `id` answers to `event` through its handler, or its own method.
fn deliver(tree: &mut Tree, id: WidgetId, event: &KeyEvent) -> bool {
    let taken = awaited(tree.deliver(id, event));
    settle();
    taken
}

/// What the widget's own `on_key` answers, the widget out of the tree.
fn on_key(tree: &mut Tree, id: WidgetId, event: &KeyEvent) -> bool {
    let mut widget = tree.lift_widget(id).unwrap();
    let taken = awaited(widget.on_key(id, tree, event));
    tree.restore_widget(id, widget);
    settle();
    taken
}

// -- the tri-state check box ---------------------------------------------------

fn two_boxes(tree: &mut Tree) -> WidgetId {
    let id = CheckBoxes::insert(tree, Frame::default());
    tree.find::<Cluster>(id)
        .unwrap()
        .items
        .set(vec!["a".to_string(), "b".to_string()]);
    id
}

#[test]
fn a_tristate_bit_cycles_mixed_on_off_and_back() {
    let mut tree = Tree::new();
    let id = two_boxes(&mut tree);
    let boxes = tree.get::<CheckBoxes>(id).unwrap();
    boxes.mixed.set(0b01);
    boxes.tristate.set(0b01);
    let mut seen = Vec::new();
    for _ in 0..4 {
        seen.push((boxes.is_mixed(0), boxes.chosen(0)));
        boxes.toggle(0);
    }
    assert_eq!(
        seen,
        [(true, false), (false, true), (false, false), (true, false)]
    );
}

#[test]
fn a_bit_that_is_not_tristate_stays_two_state() {
    let mut tree = Tree::new();
    let id = two_boxes(&mut tree);
    let boxes = tree.get::<CheckBoxes>(id).unwrap();
    for _ in 0..3 {
        boxes.toggle(1);
    }
    assert_eq!((boxes.value.get(), boxes.mixed.get()), (0b10, 0));
}

#[test]
fn a_mixed_bit_is_painted_with_a_question_mark() {
    let mut tree = Tree::new();
    let id = two_boxes(&mut tree);
    tree.geometry(id).place(0, 0, 10, 2);
    let boxes = tree.get::<CheckBoxes>(id).unwrap();
    boxes.value.set(0b10);
    boxes.mixed.set(0b01);
    settle();
    let mut buffer = ScreenBuffer::new(10, 2, DEFAULT_STYLE);
    tree.render_tree(id, &mut buffer);
    let rows: Vec<String> = (0..2)
        .map(|y| {
            (0..10)
                .map(|x| {
                    let text = buffer.get(x, y).text.to_string();
                    if text.is_empty() {
                        " ".to_string()
                    } else {
                        text
                    }
                })
                .collect()
        })
        .collect();
    assert!(rows[0].starts_with("[?] a"), "{rows:?}");
    assert!(rows[1].starts_with("[X] b"), "{rows:?}");
}

// -- the dialog alone ----------------------------------------------------------

#[test]
fn the_name_row_says_what_was_selected() {
    assert_eq!(name_for(&[file("f.txt")]), "File ~f.txt~");
    assert_eq!(name_for(&[entry("src", true)]), "Directory ~src~");
    assert_eq!(
        name_for(&[file("a"), file("b"), entry("d", true)]),
        "~2 files, 1 directory~"
    );
    assert_eq!(name_for(&[file("a~b")]), "File ~a~~b~");
}

#[test]
fn one_file_opens_on_its_own_mode_owner_and_time() {
    let directory = TempDir::new().unwrap();
    let f = make(&directory.path().join("f"), 0o640);
    set_mtime(&f, 1_700_000_000);
    let (tree, id) = dialog(&[file("f")], directory.path(), false);
    let found = tree.get::<AttrDialog>(id).unwrap();
    let parts = parts(&tree, id);
    assert_eq!(found.markup.base.modal().title.get(), "File Attributes");
    assert_eq!(
        grid(&tree, parts.bits).value.get(),
        fileattr::to_items(0o640)
    );
    assert_eq!(mixed(&tree, parts.bits), 0);
    assert_eq!(
        (octal(&tree, parts.octal), text(&tree, parts.symbolic)),
        ("0640".to_string(), "rw-r-----".to_string())
    );
    let user = tree.get::<ChoiceField>(parts.user).unwrap();
    // SAFETY: `getuid` cannot fail.
    assert_eq!(
        user.value.get(),
        fileattr::user_name(unsafe { libc::getuid() })
    );
    assert_eq!(
        tree.get::<DateField>(parts.date).unwrap().value.get(),
        fileattr::date_text(Some(1_700_000_000))
    );
    assert_eq!(text(&tree, found.info_row), "1 bytes");
    assert!(tree.geometry(parts.recurse).disabled.get());
    assert_eq!(user.choices.get(), fileattr::users());
    assert_eq!(
        tree.get::<ChoiceField>(parts.group).unwrap().choices.get(),
        fileattr::assignable_groups()
    );
}

#[test]
fn untouched_ok_changes_nothing() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("f"), 0o640);
    let (tree, id) = dialog(&[file("f")], directory.path(), true);
    assert_eq!(accept(&tree, id), None);
}

#[test]
fn files_that_disagree_open_mixed_and_blank() {
    let directory = TempDir::new().unwrap();
    let a = make(&directory.path().join("a"), 0o644);
    make(&directory.path().join("b"), 0o755);
    set_mtime(&a, 1);
    let (tree, id) = dialog(&[file("a"), file("b")], directory.path(), false);
    let parts = parts(&tree, id);
    let expected = fileattr::to_items(0o111);
    let boxes = tree.get::<CheckBoxes>(parts.bits).unwrap();
    assert_eq!(
        (boxes.mixed.get(), boxes.tristate.get()),
        (expected, expected)
    );
    assert_eq!(octal(&tree, parts.octal), "0???");
    assert_eq!(text(&tree, parts.symbolic), "rw?r-?r-?");
    assert_eq!(
        (
            tree.get::<DateField>(parts.date).unwrap().value.get(),
            tree.get::<TimeField>(parts.clock).unwrap().value.get()
        ),
        (String::new(), String::new())
    );
}

#[test]
fn only_the_bits_pressed_go_in_the_request() {
    let directory = TempDir::new().unwrap();
    let d = directory.path().join("d");
    fs::create_dir(&d).unwrap();
    fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
    let (tree, id) = dialog(&[entry("d", true)], directory.path(), true);
    let parts = parts(&tree, id);
    let group_write = 4;
    grid(&tree, parts.bits).toggle(group_write);
    settle();
    assert_eq!(octal(&tree, parts.octal), "0775");
    let files = RECURSE
        .iter()
        .position(|&kind| kind == Recurse::Files)
        .unwrap();
    grid(&tree, parts.recurse).value.set(files as i64);
    let request = accept(&tree, id).unwrap();
    // The directory's own execute bits are shown ticked and were not pressed,
    // so the files under it are not given them.
    assert_eq!((request.set_bits, request.clear_bits), (0o020, 0));
    assert_eq!(request.recurse, Recurse::Files);
    assert_eq!(request.sources, [d]);
}

#[test]
fn a_mixed_bit_moved_is_applied_and_one_left_mixed_is_not() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("a"), 0o644);
    make(&directory.path().join("b"), 0o755);
    let (tree, id) = dialog(&[file("a"), file("b")], directory.path(), true);
    let bits = parts(&tree, id).bits;
    let (owner_exec, group_exec) = (2, 5);
    grid(&tree, bits).toggle(owner_exec); // ? -> X
    settle();
    grid(&tree, bits).toggle(group_exec); // ? -> X
    settle();
    grid(&tree, bits).toggle(group_exec); // X -> blank
    settle();
    let request = accept(&tree, id).unwrap();
    assert_eq!((request.set_bits, request.clear_bits), (0o100, 0o010));
}

#[test]
fn r_w_and_x_press_a_box_in_the_cursors_column() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("f"), 0o644);
    let (mut tree, id) = dialog(&[file("f")], directory.path(), true);
    let parts = parts(&tree, id);
    let bits = parts.bits;
    let press = |tree: &mut Tree, events: &[KeyEvent]| {
        for event in events {
            assert!(deliver(tree, bits, event), "{event:?}");
        }
    };
    press(&mut tree, &[key("right"), typed('x')]); // group, exec
    assert!(grid(&tree, bits).sel.get() == 5 && grid(&tree, bits).chosen(5));
    press(&mut tree, &[typed('w')]); // group, write
    assert!(grid(&tree, bits).sel.get() == 4 && grid(&tree, bits).chosen(4));
    press(&mut tree, &[typed('r')]); // group, read: off
    assert!(grid(&tree, bits).sel.get() == 3 && !grid(&tree, bits).chosen(3));
    press(&mut tree, &[key("right"), typed('x')]); // others, exec
    assert!(grid(&tree, bits).sel.get() == 8 && grid(&tree, bits).chosen(8));
    assert_eq!(octal(&tree, parts.octal), "0635");
    // The special column has no read, write or execute: nothing moves.
    press(&mut tree, &[key("right"), typed('r')]);
    assert_eq!(grid(&tree, bits).sel.get(), 11);
    assert_eq!(grid(&tree, bits).value.get(), fileattr::to_items(0o635));
    // Shifted letters count; Alt+R is still the dialog's shortcut.
    let shifted = KeyEvent {
        char: Some('R'),
        shift: true,
        ..key("r")
    };
    press(&mut tree, &[key("left"), shifted]);
    assert!(!grid(&tree, bits).chosen(6));
    assert!(!deliver(&mut tree, bits, &alt("r")));
}

#[test]
fn typing_an_octal_mode_sets_the_whole_grid() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("a"), 0o644);
    make(&directory.path().join("b"), 0o755);
    let (mut tree, id) = dialog(&[file("a"), file("b")], directory.path(), true);
    let parts = parts(&tree, id);
    assert_eq!(octal(&tree, parts.octal), "0???");
    for char in "0600".chars() {
        on_key(&mut tree, parts.octal_line, &typed(char));
    }
    assert_eq!(mixed(&tree, parts.bits), 0);
    assert_eq!(
        grid(&tree, parts.bits).value.get(),
        fileattr::to_items(0o600)
    );
    assert_eq!(text(&tree, parts.symbolic), "rw-------");
    let request = accept(&tree, id).unwrap();
    // Each digit that changed something claims its three bits; the special
    // digit typed as it was claims none, and stays the files' own.
    assert_eq!((request.set_bits, request.clear_bits), (0o600, 0o177));
}

#[test]
fn the_octal_line_takes_only_octal_digits_and_a_digit_at_a_time_reaches_the_grid() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("a"), 0o644);
    make(&directory.path().join("b"), 0o755);
    let (mut tree, id) = dialog(&[file("a"), file("b")], directory.path(), true);
    let parts = parts(&tree, id);
    let line = parts.octal_line;
    tree.get::<MaskedLine>(line).unwrap().select_all();
    let press = |tree: &mut Tree, event: KeyEvent| {
        assert!(on_key(tree, line, &event), "{event:?}");
    };
    press(&mut tree, typed('8'));
    press(&mut tree, typed('9'));
    assert_eq!(octal(&tree, parts.octal), "0???");
    press(&mut tree, key("right"));
    press(&mut tree, typed('7'));
    // Only the owner's three boxes left `[?]`: the others are still unknown.
    assert_eq!(octal(&tree, parts.octal), "07??");
    assert_eq!(mixed(&tree, parts.bits), fileattr::to_items(0o011));
    let owner = fileattr::to_items(0o700);
    assert_eq!(grid(&tree, parts.bits).value.get() & owner, owner);
    // Up steps the mode as an octal number, carrying in eights: the owner's 7
    // and one is 0, carried into the special digit -- the sticky bit.  An
    // unknown place counts as 0 in the arithmetic, and is known afterwards.
    press(&mut tree, key("left"));
    press(&mut tree, key("up"));
    assert_eq!(octal(&tree, parts.octal), "1000");
    assert_eq!(mixed(&tree, parts.bits), 0);
    assert_eq!(
        grid(&tree, parts.bits).value.get(),
        fileattr::to_items(0o1000)
    );
}

#[test]
fn an_unreadable_value_keeps_the_dialog_up() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("f"), 0o644);
    let (mut tree, id) = dialog(&[file("f")], directory.path(), false);
    let parts = parts(&tree, id);
    let group = tree.get::<ChoiceField>(parts.group).unwrap().value;
    group.set("no-such-group-here".to_string());
    let mut found = tree.lift_widget(id).unwrap();
    let dialog = navkit::widget::find::<AttrDialog>(found.as_ref()).unwrap();
    assert!(!dialog.valid(&mut tree));
    group.set(String::new());
    tree.get::<DateField>(parts.date)
        .unwrap()
        .value
        .set("31-02-2024".to_string());
    assert!(!dialog.valid(&mut tree));
    let _ = &mut found;
}

// -- the command ---------------------------------------------------------------

/// `a` holding `one.txt` (644) and `two.txt` (755); `b` empty.
fn two() -> (TempDir, PathBuf, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    make(&a.join("one.txt"), 0o644);
    make(&a.join("two.txt"), 0o755);
    (directory, a, b)
}

fn alt_e() -> Action {
    KeyEvent {
        char: Some('e'),
        ..alt("e")
    }
    .into()
}

fn pause() -> Action {
    Action::call(|_| {})
}

/// The dialog in front, and its parts.
fn front(tree: &Tree) -> (WidgetId, Parts) {
    let id = tree.modal().unwrap();
    (id, parts(tree, id))
}

/// The open File Attributes dialog, whatever it has dropped over it.
fn attr_dialog(tree: &Tree) -> (WidgetId, Parts) {
    let root = tree.root().unwrap();
    let id = *tree
        .children(root)
        .iter()
        .find(|&&child| tree.get::<AttrDialog>(child).is_some())
        .expect("an AttrDialog");
    (id, parts(tree, id))
}

/// The open dialog's `field`'s line, focused.
fn focus_line(pick: fn(&Parts) -> WidgetId) -> Action {
    Action::call(move |context| {
        let tree = &mut context.tree;
        let (_, parts) = front(tree);
        let line = tree.get::<ChoiceField>(pick(&parts)).unwrap().entry;
        assert!(tree.focus(line));
    })
}

#[test]
fn alt_e_changes_the_tagged_files_and_untags_them() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        Action::call(|context| {
            left_of(&context.tree).marked.set(
                ["one.txt", "two.txt"]
                    .map(String::from)
                    .into_iter()
                    .collect(),
            );
        }),
        alt_e(),
        pause(),
        record(&asked, |context| modal_is::<AttrDialog>(context)),
        // The grid has the keyboard: across to Group, down to Write, press.
        key("right").into(),
        key("down").into(),
        space().into(),
        pause(),
        key("enter").into(),
        pause(),
        pause(),
        record(&after, |context| {
            (
                context.tree.modal().is_none(),
                left_of(&context.tree).marked.get().is_empty(),
            )
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*asked.lock().unwrap(), [true]);
    assert_eq!(*after.lock().unwrap(), [(true, true)]);
    assert_eq!(
        (mode_of(&a.join("one.txt")), mode_of(&a.join("two.txt"))),
        (0o664, 0o775)
    );
}

/// Alt and a letter, as a terminal sends it.
fn alt_letter(letter: char) -> Action {
    KeyEvent {
        char: Some(letter),
        ..alt(&letter.to_string())
    }
    .into()
}

/// What the top modal is: no modal, the attributes dialog, or a plain
/// `Dialog` with its prompt and the captions of its buttons on show.
fn top_modal(context: &mut navkit::application::AppContext) -> String {
    let tree = &context.tree;
    let Some(modal) = tree.modal() else {
        return "none".to_string();
    };
    if tree.get::<AttrDialog>(modal).is_some() {
        return "attributes".to_string();
    }
    let dialog = tree.get::<navml::widgets::Dialog>(modal).unwrap();
    let captions: Vec<String> = dialog
        .buttons_row()
        .into_iter()
        .filter(|&button| tree.geometry(button).visible.get())
        .map(|button| {
            tree.find::<navml::widgets::dialog::button::Button>(button)
                .unwrap()
                .text
                .get()
        })
        .collect();
    format!("{} {:?}", dialog.prompt.get(), captions)
}

#[test]
fn dismissing_unchanged_closes_at_once_and_changed_asks_first() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let question = "Changes will be lost. Are you sure? [\"~Y~es\", \"~N~o\"]";
    let actions = vec![
        cursor_on("one.txt"),
        // Unchanged -- and a box pressed back is no change: Esc closes it.
        alt_e(),
        pause(),
        space().into(),
        space().into(),
        key("escape").into(),
        pause(),
        record(&seen, top_modal),
        // Changed: Esc asks, and No keeps the dialog up as it was.
        alt_e(),
        pause(),
        space().into(),
        key("escape").into(),
        pause(),
        pause(),
        record(&seen, top_modal),
        alt_letter('n'),
        pause(),
        record(&seen, top_modal),
        // Esc on the question is no answer either: the dialog stays.
        key("escape").into(),
        pause(),
        pause(),
        key("escape").into(),
        pause(),
        record(&seen, top_modal),
        // The close icon asks as Esc does, and Yes lets it go.
        Action::call(|context| {
            let tree = &context.tree;
            let (id, _) = attr_dialog(tree);
            let (x, y) = tree.offset(id);
            let frame = tree.frame(id);
            context
                .waker()
                .post(navkit::Event::MouseClick(MouseClickEvent {
                    x: x + frame.x + frame.width - 4,
                    y: y + frame.y,
                    button: MouseButton::Left,
                    action: MouseAction::Press,
                    ctrl: false,
                    alt: false,
                    shift: false,
                }));
        }),
        pause(),
        pause(),
        record(&seen, top_modal),
        alt_letter('y'),
        pause(),
        record(&seen, top_modal),
        // The Cancel button is the answer: changed, it closes without asking.
        alt_e(),
        pause(),
        space().into(),
        pause(),
        record(&seen, |context| {
            let (id, _) = attr_dialog(&context.tree);
            let dialog = context.tree.get::<AttrDialog>(id).unwrap();
            format!("must ask {}", dialog.state.must_ask())
        }),
        alt_letter('c'),
        pause(),
        record(&seen, top_modal),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "none",
            question,
            "attributes",
            "attributes",
            question,
            "none",
            "must ask true",
            "none"
        ]
    );
    assert_eq!(mode_of(&a.join("one.txt")), 0o644);
}

#[test]
fn the_group_drop_down_offers_the_groups_on_the_current_one() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = vec![
        cursor_on("one.txt"),
        alt_e(),
        pause(),
        focus_line(|parts| parts.group),
        key("enter").into(),
        pause(),
        record(&seen, |context| {
            let tree = &context.tree;
            let list = tree.get::<HistoryList>(tree.modal().unwrap()).unwrap();
            let items: Vec<String> = list
                .list
                .items
                .get()
                .iter()
                .map(|item| item.to_string())
                .collect();
            let (_, parts) = attr_dialog(tree);
            let current = tree.get::<ChoiceField>(parts.group).unwrap().value.get();
            (items, list.selected(), Some(current))
        }),
        key("escape").into(),
        key("escape").into(),
        pause(),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    let seen = seen.lock().unwrap();
    let (items, selected, current) = &seen[0];
    assert_eq!(*items, fileattr::assignable_groups());
    assert_eq!(selected, current);
    // A list of choices is not a history: nothing was recorded.
    assert!(navml::history::shared().borrow().entries("").is_empty());
}

#[test]
fn the_command_is_bound_on_the_menu_and_off_on_dotdot() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let enables = |context: &mut navkit::application::AppContext| {
        let tree = &context.tree;
        let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
        manager_of(tree).enables(shell.manager, tree, &ChangeAttributes)
    };
    let actions = vec![
        cursor_on("one.txt"),
        record(&seen, move |context| (enables(context), None)),
        cursor_on(".."),
        record(&seen, move |context| {
            use navml::widgets::menu::menu_item::MenuItem;
            use navml::widgets::menu::sub_menu::{Anchor, item_for};
            let on_parent = enables(context);
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            let file = tree.get::<MainMenu>(shell.menu).unwrap().file;
            let item = item_for(tree, file, &Anchor::kind::<ChangeAttributes>()).unwrap();
            let item = tree.find::<MenuItem>(item).unwrap();
            let bound = tree
                .bindings_from(Some(manager_of(tree).left))
                .get("alt+e")
                .is_some_and(|binding| {
                    navkit::commands::same_command(binding.as_ref(), &ChangeAttributes)
                });
            (on_parent, Some((item.text.get(), item.key.get(), bound)))
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], (true, None));
    assert_eq!(
        seen[1],
        (
            false,
            Some((
                "File ~A~ttributes...".to_string(),
                "Alt-E".to_string(),
                true
            ))
        )
    );
}

// -- the user and group lines: chosen, never typed ---------------------------------

#[test]
fn any_key_on_the_group_line_drops_its_list_and_typing_searches_it() {
    let groups = fileattr::assignable_groups();
    let target = groups.last().unwrap().clone();
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let after_tab = Arc::new(Mutex::new(Vec::new()));
    let after_enter = Arc::new(Mutex::new(Vec::new()));
    let searched = Arc::new(Mutex::new(Vec::new()));
    let chosen = Arc::new(Mutex::new(Vec::new()));
    let line_focused = |tree: &Tree| {
        let (_, parts) = attr_dialog(tree);
        let line = tree.get::<ChoiceField>(parts.group).unwrap().entry;
        tree.focused() == Some(line)
    };
    let mut actions = vec![
        cursor_on("one.txt"),
        alt_e(),
        pause(),
        focus_line(|parts| parts.group),
        // Tab is the dialog's: it moves on and drops nothing.
        key("tab").into(),
        record(&after_tab, move |context| {
            (modal_is::<AttrDialog>(context), line_focused(&context.tree))
        }),
        focus_line(|parts| parts.group),
        key("enter").into(),
        record(&after_enter, |context| modal_is::<HistoryList>(context)),
        key("escape").into(),
    ];
    // A letter drops the list and searches it for itself.
    actions.extend(target.chars().map(|char| Action::from(typed(char))));
    actions.push(record(&searched, |context| {
        let tree = &context.tree;
        let list = tree.get::<HistoryList>(tree.modal().unwrap()).unwrap();
        (list.search.get(), list.selected(), list.footer())
    }));
    actions.push(key("enter").into());
    actions.push(record(&chosen, move |context| {
        let tree = &context.tree;
        let (_, parts) = attr_dialog(tree);
        (
            modal_is::<AttrDialog>(context),
            tree.get::<ChoiceField>(parts.group).unwrap().value.get(),
            line_focused(tree),
        )
    }));
    actions.push(key("escape").into());
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*after_tab.lock().unwrap(), [(true, false)]);
    assert_eq!(*after_enter.lock().unwrap(), [true]);
    assert_eq!(
        *searched.lock().unwrap(),
        [(
            Some(target.clone()),
            Some(target.clone()),
            format!(" Search: {target} ")
        )]
    );
    assert_eq!(*chosen.lock().unwrap(), [(true, target, true)]);
}

#[test]
fn the_search_refuses_what_names_nothing_and_backspace_takes_one_back() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, Frame::default());
    tree.set_root(Some(root));
    let line = InputLine::insert(&mut tree, Frame::default());
    tree.add(root, line);
    let button = History::insert(&mut tree, Frame::default());
    tree.add(root, button);
    tree.get::<History>(button).unwrap().link.set(Some(line));
    tree.get::<History>(button)
        .unwrap()
        .choices
        .set(["adm", "audio", "sudo", "users"].map(String::from).to_vec());
    settle();
    let handle = History::handle_of(&tree, button).unwrap();
    let window = handle.open(&mut tree, None).unwrap();
    settle();
    let state = |tree: &Tree| {
        let list = tree.get::<HistoryList>(window).unwrap();
        (list.search.get(), list.selected())
    };
    let some = |text: &str| Some(text.to_string());
    on_key(&mut tree, window, &typed('u'));
    assert_eq!(state(&tree), (some("u"), some("users")));
    on_key(&mut tree, window, &typed('q'));
    assert_eq!(state(&tree), (some("u"), some("users")));
    on_key(&mut tree, window, &key("backspace"));
    assert_eq!(state(&tree).0, None);
    on_key(&mut tree, window, &typed('a'));
    on_key(&mut tree, window, &typed('u'));
    assert_eq!(state(&tree), (some("au"), some("audio")));
    on_key(&mut tree, window, &typed('*'));
    on_key(&mut tree, window, &typed('o'));
    assert_eq!(state(&tree).1, some("audio"));
    on_key(&mut tree, window, &key("down"));
    assert_eq!(state(&tree), (None, some("sudo")));
}

#[test]
fn a_choice_line_refuses_a_paste_and_shows_no_caret() {
    let mut tree = Tree::new();
    let id = ChoiceLine::insert(&mut tree, Frame::default());
    let value = tree.find::<InputLine>(id).unwrap().value;
    value.set("root".to_string());
    let mut line = tree.lift_widget(id).unwrap();
    let event = PasteEvent {
        text: "evil".to_string(),
    };
    assert!(!awaited(line.on_paste(id, &mut tree, &event)));
    assert_eq!(line.cursor_position(), None);
    tree.restore_widget(id, line);
    assert_eq!(value.get(), "root");
}

#[test]
fn a_group_that_is_not_the_users_own_is_still_offered() {
    let directory = TempDir::new().unwrap();
    let f = make(&directory.path().join("f"), 0o644);
    let current = fileattr::group_name(fs::metadata(&f).unwrap().gid());
    fileattr::hooks::ASSIGNABLE_GROUPS
        .with(|groups| *groups.borrow_mut() = Some(vec!["aaa".to_string(), "zzz".to_string()]));
    let (tree, id) = dialog(&[file("f")], directory.path(), false);
    fileattr::hooks::ASSIGNABLE_GROUPS.with(|groups| *groups.borrow_mut() = None);
    let group = tree.get::<ChoiceField>(parts(&tree, id).group).unwrap();
    assert_eq!(group.value.get(), current);
    let mut expected = vec!["aaa".to_string(), "zzz".to_string(), current];
    expected.sort();
    assert_eq!(group.choices.get(), expected);
}

#[test]
fn up_and_down_move_between_the_lines_and_step_on_octal_date_and_time() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let values = Arc::new(Mutex::new(Vec::new()));
    let name = |context: &mut navkit::application::AppContext| {
        let tree = &context.tree;
        let (id, _) = attr_dialog(tree);
        let lines = tree.get::<AttrDialog>(id).unwrap().lines();
        let names = ["octal", "user", "group", "date", "time"];
        match tree
            .focused()
            .and_then(|focused| lines.iter().position(|&line| line == focused))
        {
            Some(index) => names[index].to_string(),
            None => "?".to_string(),
        }
    };
    let actions = vec![
        cursor_on("one.txt"),
        alt_e(),
        pause(),
        Action::call(|context| {
            let (_, parts) = attr_dialog(&context.tree);
            context.tree.geometry(parts.user).disabled.set(true);
        }),
        focus_line(|parts| parts.group),
        key("up").into(), // past the disabled user line, onto octal
        record(&seen, name),
        key("up").into(), // octal keeps it: a step
        record(&seen, name),
        focus_line(|parts| parts.group),
        key("down").into(), // onto date
        record(&seen, name),
        Action::call(|context| {
            let tree = &context.tree;
            let (_, parts) = attr_dialog(tree);
            let date = tree.get::<DateField>(parts.date).unwrap();
            date.value.set("01-10-2026".to_string());
            tree.get::<MaskedLine>(date.entry).unwrap().select_all();
        }),
        key("up").into(), // date keeps it: a step
        record(&seen, name),
        record(&values, |context| {
            let tree = &context.tree;
            let (_, parts) = attr_dialog(tree);
            (
                octal(tree, parts.octal),
                tree.get::<DateField>(parts.date).unwrap().value.get(),
            )
        }),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    assert_eq!(*seen.lock().unwrap(), ["octal", "octal", "date", "date"]);
    assert_eq!(
        *values.lock().unwrap(),
        [("1644".to_string(), "11-10-2026".to_string())]
    );
}

#[test]
fn home_and_end_in_the_group_list_go_to_its_ends() {
    let (_directory, a, b) = two();
    let mut app = navigator_on(&a, &b);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let selected = |context: &mut navkit::application::AppContext| {
        let tree = &context.tree;
        let list = tree.get::<HistoryList>(tree.modal().unwrap()).unwrap();
        let items: Vec<String> = list
            .list
            .items
            .get()
            .iter()
            .map(|item| item.to_string())
            .collect();
        (list.selected(), items)
    };
    let actions = vec![
        cursor_on("one.txt"),
        alt_e(),
        pause(),
        focus_line(|parts| parts.group),
        key("enter").into(),
        key("end").into(),
        record(&seen, selected),
        key("home").into(),
        record(&seen, selected),
        key("escape").into(),
        key("escape").into(),
    ];
    run_app_settling(&mut app, actions, SETTLE).unwrap();
    let seen = seen.lock().unwrap();
    let items = &seen[0].1;
    assert_eq!(seen[0].0.as_ref(), items.last());
    assert_eq!(seen[1].0.as_ref(), items.first());
}

#[test]
fn home_and_end_choose_the_first_and_last_recurse_and_move_in_the_grid() {
    let directory = TempDir::new().unwrap();
    fs::create_dir(directory.path().join("d")).unwrap();
    let (mut tree, id) = dialog(&[entry("d", true)], directory.path(), true);
    let parts = parts(&tree, id);
    let state = |tree: &Tree, id: WidgetId| (grid(tree, id).sel.get(), grid(tree, id).value.get());
    assert!(on_key(&mut tree, parts.recurse, &key("end")));
    assert_eq!(state(&tree, parts.recurse), (3, 3));
    assert!(on_key(&mut tree, parts.recurse, &key("home")));
    assert_eq!(state(&tree, parts.recurse), (0, 0));
    // In the grid they only move: a check box column does not choose as it moves.
    let before = grid(&tree, parts.bits).value.get();
    assert!(deliver(&mut tree, parts.bits, &key("end")));
    assert_eq!(state(&tree, parts.bits), (11, before));
    assert!(deliver(&mut tree, parts.bits, &key("home")));
    assert_eq!(grid(&tree, parts.bits).sel.get(), 0);
}

#[test]
fn a_click_on_a_letter_of_the_symbolic_mode_presses_its_box() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("a"), 0o644);
    make(&directory.path().join("b"), 0o755);
    let (mut tree, id) = dialog(&[file("a"), file("b")], directory.path(), true);
    let parts = parts(&tree, id);
    let click = |tree: &mut Tree, x: i32, y: i32, action: MouseAction| {
        let event = MouseClickEvent {
            x,
            y,
            button: MouseButton::Left,
            action,
            ctrl: false,
            alt: false,
            shift: false,
        };
        let taken = awaited(tree.deliver(parts.symbolic, &event));
        settle();
        taken
    };
    assert!(click(&mut tree, 4, 0, MouseAction::Press)); // group write: off to on
    assert_eq!(text(&tree, parts.symbolic), "rw?rw?r-?");
    assert_eq!(octal(&tree, parts.octal), "0???");
    assert_eq!(grid(&tree, parts.bits).sel.get(), 4);
    assert!(click(&mut tree, 2, 0, MouseAction::Press)); // owner exec: ? to x
    assert_eq!(text(&tree, parts.symbolic), "rwxrw?r-?");
    // A release, a click past the nine letters or on another row does nothing.
    assert!(!click(&mut tree, 2, 0, MouseAction::Release));
    assert!(!click(&mut tree, 9, 0, MouseAction::Press));
    assert!(!click(&mut tree, 2, 1, MouseAction::Press));
    let request = accept(&tree, id).unwrap();
    assert_eq!((request.set_bits, request.clear_bits), (0o120, 0));
}

#[test]
fn info_for_names_a_link_and_its_target() {
    let directory = TempDir::new().unwrap();
    std::os::unix::fs::symlink("nowhere", directory.path().join("l")).unwrap();
    let found = fileattr::survey(&[directory.path().join("l")]);
    assert_eq!(info_for(&found), "Link to nowhere, broken link");
}

/// Beyond Python's: a box pressed round to `[?]` again is left alone, as
/// one nobody touched is.
#[test]
fn a_box_pressed_back_to_mixed_is_left_alone() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("a"), 0o644);
    make(&directory.path().join("b"), 0o755);
    let (tree, id) = dialog(&[file("a"), file("b")], directory.path(), true);
    let bits = parts(&tree, id).bits;
    let group_exec = 5;
    for _ in 0..3 {
        // ? -> X -> blank -> ?
        grid(&tree, bits).toggle(group_exec);
        settle();
    }
    assert!(grid(&tree, bits).is_mixed(group_exec));
    assert_eq!(accept(&tree, id), None);
}

/// Beyond Python's: a `[?]` pressed round to blank leaves the value where it
/// was, and is a change all the same -- the box no longer leaves the bit
/// alone; pressed on round to `[?]` it is none again.  With the octal line
/// holding the keyboard, as a click on `rwxr-xr-x` leaves it, the line is not
/// rewritten, so only the `[?]` can tell.
#[test]
fn a_mixed_box_cleared_is_a_change_to_ask_about() {
    let directory = TempDir::new().unwrap();
    make(&directory.path().join("a"), 0o644);
    make(&directory.path().join("b"), 0o755);
    let (tree, id) = dialog(&[file("a"), file("b")], directory.path(), true);
    let octal = tree
        .get::<MaskedField>(parts(&tree, id).octal)
        .unwrap()
        .entry;
    assert!(tree.focus(octal));
    settle();
    let bits = parts(&tree, id).bits;
    let group_exec = 5;
    let must_ask = |tree: &Tree| tree.get::<AttrDialog>(id).unwrap().state.must_ask();
    assert!(!must_ask(&tree));
    // ? -> X -> blank: the value is back, the [?] gone.
    for _ in 0..2 {
        grid(&tree, bits).toggle(group_exec);
        settle();
    }
    assert!(!grid(&tree, bits).is_mixed(group_exec));
    assert!(must_ask(&tree));
    grid(&tree, bits).toggle(group_exec);
    settle();
    assert!(!must_ask(&tree));
}
