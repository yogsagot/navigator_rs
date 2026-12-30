//! Menus: the bar, the boxes it opens, and Turbo Vision's rules for driving
//! them.
//!
//! Python's `tests/test_menus.py`.  Python's `ValueError` for an entry placed
//! both before and after an anchor is the type's here: a `Place` is one or
//! the other, so that test keeps only its `LookupError` half.

use std::sync::{Arc, Mutex};

use navkit::commands::{Binding, Command, binding};
use navkit::events::{CustomEvent, EventType, MouseAction, MouseButton, MouseClickEvent};
use navkit::style::DEFAULT_STYLE;
use navkit::testing::{Action, FakeTerminal, NoHooks, key, run_app, settle};
use navkit::{
    Application, Container, Frame, Handled, KeyEvent, ScreenBuffer, Surface, Tree, Widget,
    WidgetId, handled,
};
use navml::widgets::dialog::control::parse_shortcut;
use navml::widgets::menu::menu_bar::{MenuBar, MenuSession};
use navml::widgets::menu::menu_box::MenuBox;
use navml::widgets::menu::menu_item::{MenuCommand, MenuItem, MenuNode};
use navml::widgets::menu::sub_menu::{self, Anchor, MenuError, Place, SubMenu};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Save;

impl CustomEvent for Save {}

impl Command for Save {
    fn title(&self) -> &'static str {
        "Save"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Burn;

impl CustomEvent for Burn {}

impl Command for Burn {
    fn title(&self) -> &'static str {
        "Burn"
    }
}

/// Focusable, handles Save but never Burn, and binds Save to F2.
#[derive(Default)]
struct Editor {
    saved: i32,
    keys_seen: Vec<String>,
    /// What [`Widget::checks`] answers for `Save`: Python's test assigns
    /// the editor a `checks`.
    save_checked: Option<bool>,
}

impl Widget for Editor {
    fn keys(&self) -> Vec<(&'static str, Binding)> {
        vec![("f2", binding(Save))]
    }

    fn handles(&self) -> Vec<EventType> {
        vec![EventType::of::<Save>()]
    }

    fn checks(&self, _id: WidgetId, _tree: &Tree, command: &dyn Command) -> Option<bool> {
        (command as &dyn std::any::Any)
            .is::<Save>()
            .then_some(self.save_checked)
            .flatten()
    }

    fn on_custom_event<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.downcast_ref::<Save>().is_none() {
            return handled(false);
        }
        self.saved += 1;
        handled(true)
    }

    fn on_key<'a>(
        &'a mut self,
        _id: WidgetId,
        _tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        self.keys_seen.push(event.name());
        handled(true)
    }
}

struct Menus {
    app: Application<NoHooks>,
    bar: WidgetId,
    editor: WidgetId,
    /// What the application painted.
    terminal: FakeTerminal,
}

impl Menus {
    fn tree(&self) -> &Tree {
        &self.app.context.tree
    }

    fn editor(&self) -> &Editor {
        self.tree().get::<Editor>(self.editor).unwrap()
    }

    fn current(&self) -> i32 {
        self.tree().get::<MenuBar>(self.bar).unwrap().current.get()
    }

    /// An entry of the bar, by caption.
    fn entry(&self, caption: &str) -> WidgetId {
        sub_menu::entry(self.tree(), self.bar, &Anchor::Caption(caption)).unwrap()
    }
}

/// A bar with File (Save, a line, Burn, a submenu) and Edit, over an editor.
fn build() -> Menus {
    let terminal = FakeTerminal::new(40, 12);
    let mut app = Application::new(NoHooks).with_terminal(terminal.clone());
    let tree = &mut app.context.tree;
    let root = tree.insert(Container, Frame::default());
    let bar = MenuBar::insert(tree, Frame::default());
    tree.add(root, bar);
    let geometry = tree.geometry(bar);
    let parent = tree.geometry(root);
    geometry.x.bind(|| 0);
    geometry.y.bind(|| 0);
    geometry.width.bind(move || parent.width.get());
    geometry.height.bind(|| 1);
    let file = sub_menu::add_submenu(tree, bar, "~F~ile", Place::End).unwrap();
    sub_menu::add_item(tree, file, "~S~ave", Save.into(), "", Place::End).unwrap();
    sub_menu::add_line(tree, file, Place::End).unwrap();
    sub_menu::add_item(tree, file, "~B~urn", Burn.into(), "Alt-B", Place::End).unwrap();
    let more = sub_menu::add_submenu(tree, file, "~M~ore", Place::End).unwrap();
    sub_menu::add_item(tree, more, "~A~gain", Save.into(), "", Place::End).unwrap();
    let edit = sub_menu::add_submenu(tree, bar, "~E~dit", Place::End).unwrap();
    sub_menu::add_item(tree, edit, "~U~ndo", MenuCommand::default(), "", Place::End).unwrap();
    let editor = tree.insert(Editor::default(), Frame::default());
    tree.add(root, editor);
    let geometry = tree.geometry(editor);
    geometry.x.bind(|| 0);
    geometry.y.bind(|| 1);
    geometry.can_focus.set(true);
    app.set_root(Some(root));
    app.context.tree.focus(editor);
    settle();
    Menus {
        app,
        bar,
        editor,
        terminal,
    }
}

/// The open boxes, in the order they opened.
fn boxes(tree: &Tree) -> Vec<WidgetId> {
    tree.modal()
        .filter(|&modal| tree.get::<MenuSession>(modal).is_some())
        .map_or_else(Vec::new, |session| MenuSession::boxes(tree, session))
}

fn open(bar: WidgetId, index: i32, drop: bool) -> Action {
    Action::call(move |context| MenuBar::open(&mut context.tree, bar, index, drop))
}

/// Push what `read` sees on the loop into `seen`.
fn probe<T: Send + 'static>(
    seen: &Arc<Mutex<Vec<T>>>,
    read: impl FnOnce(&Tree) -> T + Send + 'static,
) -> Action {
    let seen = seen.clone();
    Action::call(move |context| seen.lock().unwrap().push(read(&context.tree)))
}

fn current_of_top(tree: &Tree) -> i32 {
    tree.get::<MenuBox>(*boxes(tree).last().unwrap())
        .unwrap()
        .current
        .get()
}

fn typed(letter: char) -> KeyEvent {
    KeyEvent {
        char: Some(letter),
        ..key(&letter.to_string())
    }
}

fn alt(letter: char) -> KeyEvent {
    KeyEvent {
        alt: true,
        ..typed(letter)
    }
}

fn click(x: i32, y: i32, action: MouseAction) -> MouseClickEvent {
    MouseClickEvent {
        x,
        y,
        button: MouseButton::Left,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

// -- geometry, from MENUS.PAS ------------------------------------------------

#[test]
fn bar_entries_sit_where_tmenubar_puts_them() {
    let menus = build();
    let (tree, bar) = (menus.tree(), menus.bar);
    // From column 1, each caption with a space either side.
    assert_eq!(
        [
            MenuBar::item_span(tree, bar, 0),
            MenuBar::item_span(tree, bar, 1)
        ],
        [(1, 6), (7, 6)]
    );
    assert_eq!(
        [
            MenuBar::entry_at(tree, bar, 0),
            MenuBar::entry_at(tree, bar, 1),
            MenuBar::entry_at(tree, bar, 7)
        ],
        [-1, 0, 1]
    );
    assert_eq!(
        (
            MenuBar::hotkey(tree, bar, "E"),
            MenuBar::hotkey(tree, bar, "q")
        ),
        (1, -1)
    );
}

#[test]
fn a_box_is_as_wide_as_its_widest_entry_plus_its_key() {
    let menus = build();
    let file = menus.entry("File");
    // "Burn" + 6, plus "Alt-B" and two spaces; five entries and the frame.
    assert_eq!(
        MenuBox::measure(menus.tree(), file, Some(menus.editor)),
        (4 + 6 + 5 + 2, 6)
    );
}

#[test]
fn a_box_paints_frame_captions_keys_and_the_submenu_arrow() {
    let mut menus = build();
    MenuBar::open(&mut menus.app.context.tree, menus.bar, 0, true);
    settle();
    let tree = menus.tree();
    let [opened] = boxes(tree)[..] else {
        panic!("one box");
    };
    let frame = tree.frame(opened);
    let mut buffer = ScreenBuffer::new(40, 12, DEFAULT_STYLE);
    let mut view = buffer.view(0, 0, 40, 12);
    tree.render_tree(opened, &mut view);
    let rows: Vec<String> = (0..frame.height)
        .map(|y| {
            (0..frame.width)
                .map(|x| {
                    let text = buffer.get(frame.x + x, frame.y + y).text.clone();
                    if text.is_empty() {
                        " ".to_string()
                    } else {
                        text.to_string()
                    }
                })
                .collect()
        })
        .collect();
    let rule = "─".repeat(frame.width as usize - 4);
    assert_eq!(rows[0], format!(" ┌{rule}┐ "));
    assert!(
        rows[1].starts_with(" │ Save") && rows[1].ends_with("F2 │ "),
        "{}",
        rows[1]
    );
    assert_eq!(rows[2], format!(" ├{rule}┤ "));
    assert!(rows[3].trim_end().ends_with("Alt-B │"), "{}", rows[3]);
    assert!(rows[4].ends_with("► │ "), "{}", rows[4]);
    assert_eq!(rows[5], format!(" └{rule}┘ "));
}

/// The rows of the one open box, as text.
fn box_rows(tree: &Tree, opened: WidgetId) -> Vec<String> {
    let frame = tree.frame(opened);
    let mut buffer = ScreenBuffer::new(40, 12, DEFAULT_STYLE);
    let mut view = buffer.view(0, 0, 40, 12);
    tree.render_tree(opened, &mut view);
    (0..frame.height)
        .map(|y| {
            (0..frame.width)
                .map(|x| {
                    let text = buffer.get(frame.x + x, frame.y + y).text.clone();
                    if text.is_empty() {
                        " ".to_string()
                    } else {
                        text.to_string()
                    }
                })
                .collect()
        })
        .collect()
}

#[test]
fn a_toggle_that_is_on_is_ticked_left_of_its_caption() {
    let mut menus = build();
    let editor = menus.editor;
    menus
        .app
        .context
        .tree
        .get_mut::<Editor>(editor)
        .unwrap()
        .save_checked = Some(true);
    MenuBar::open(&mut menus.app.context.tree, menus.bar, 0, true);
    settle();
    let tree = menus.tree();
    let [opened] = boxes(tree)[..] else {
        panic!("one box");
    };
    let rows = box_rows(tree, opened);
    assert!(rows[1].starts_with(" │√Save"), "{}", rows[1]);
    // Disabled: neither on nor off.
    assert!(rows[3].starts_with(" │ Burn"), "{}", rows[3]);
    let file = menus.entry("File");
    assert_eq!(
        MenuBox::measure(tree, file, Some(editor)).0,
        tree.frame(opened).width
    );
    menus
        .app
        .context
        .tree
        .get_mut::<Editor>(editor)
        .unwrap()
        .save_checked = Some(false);
    let rows = box_rows(menus.tree(), opened);
    assert!(rows[1].starts_with(" │ Sav"), "{}", rows[1]);
}

#[test]
fn the_box_drops_one_column_left_of_its_caption_at_its_own_size() {
    let mut menus = build();
    MenuBar::open(&mut menus.app.context.tree, menus.bar, 1, true);
    settle();
    let tree = menus.tree();
    let [opened] = boxes(tree)[..] else {
        panic!("one box");
    };
    let frame = tree.frame(opened);
    assert_eq!(
        (frame.x, frame.y),
        (MenuBar::item_span(tree, menus.bar, 1).0 - 1, 1)
    );
    // Measured, not laid out into the screen-sized layer it joined.
    assert_eq!(
        (frame.width, frame.height),
        MenuBox::measure(tree, menus.entry("Edit"), Some(menus.editor))
    );
}

// -- what is enabled, and what a key reads -----------------------------------

#[test]
fn entries_are_judged_from_the_focus_behind_the_menu() {
    let mut menus = build();
    MenuBar::open(&mut menus.app.context.tree, menus.bar, 0, true);
    settle();
    let tree = menus.tree();
    let [opened] = boxes(tree)[..] else {
        panic!("one box");
    };
    let menu_box = tree.get::<MenuBox>(opened).unwrap();
    let [save, _, burn, more] = menu_box.entries(tree)[..] else {
        panic!("four entries");
    };
    assert_ne!(tree.focused(), Some(menus.editor)); // the menu has the keyboard now
    let enabled = |entry| MenuBox::enabled(tree, entry, menu_box.behind);
    assert_eq!(
        (enabled(save), enabled(burn), enabled(more)),
        (true, false, true)
    );
}

#[test]
fn an_entry_with_no_command_is_disabled() {
    let mut menus = build();
    MenuBar::open(&mut menus.app.context.tree, menus.bar, 1, true);
    settle();
    let tree = menus.tree();
    let menu_box = tree.get::<MenuBox>(boxes(tree)[0]).unwrap();
    assert!(!MenuBox::enabled(
        tree,
        menu_box.entries(tree)[0],
        menu_box.behind
    ));
}

// -- the keyboard ------------------------------------------------------------

#[test]
fn f10_style_open_highlights_without_dropping_and_down_drops() {
    let mut menus = build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            open(menus.bar, 0, false),
            probe(&seen, |tree| boxes(tree).len()),
            key("down").into(),
            probe(&seen, |tree| boxes(tree).len()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [0, 1]);
}

#[test]
fn up_and_down_skip_lines_and_wrap() {
    let mut menus = build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            open(menus.bar, 0, true),
            probe(&seen, current_of_top),
            key("down").into(),
            probe(&seen, current_of_top),
            key("down").into(),
            probe(&seen, current_of_top),
            key("down").into(),
            probe(&seen, current_of_top),
            key("up").into(),
            probe(&seen, current_of_top),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [0, 2, 3, 0, 3]);
}

#[test]
fn enter_closes_the_menu_and_runs_the_command_from_the_focus() {
    let mut menus = build();
    run_app(
        &mut menus.app,
        vec![open(menus.bar, 0, true), key("enter").into()],
    )
    .unwrap();
    assert_eq!(menus.editor().saved, 1);
    let tree = menus.tree();
    assert_eq!(
        (tree.modal(), menus.current(), tree.focused()),
        (None, -1, Some(menus.editor))
    );
}

#[test]
fn a_letter_chooses_the_entry_it_marks() {
    let mut menus = build();
    run_app(
        &mut menus.app,
        vec![open(menus.bar, 0, true), typed('s').into()],
    )
    .unwrap();
    assert_eq!(menus.editor().saved, 1);
}

#[test]
fn a_disabled_entry_does_nothing_and_keeps_the_menu_open() {
    let mut menus = build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            open(menus.bar, 0, true),
            typed('b').into(),
            probe(&seen, |tree| tree.modal().is_some()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn right_opens_a_submenu_and_left_closes_it() {
    let mut menus = build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            open(menus.bar, 0, true),
            typed('m').into(),
            probe(&seen, |tree| boxes(tree).len()),
            key("left").into(),
            probe(&seen, |tree| boxes(tree).len()),
            key("end").into(),
            key("right").into(),
            probe(&seen, |tree| boxes(tree).len()),
            key("enter").into(),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [2, 1, 2]);
    assert_eq!(menus.editor().saved, 1); // More > Again
}

#[test]
fn right_on_an_item_moves_along_the_bar_and_drops_the_next_box() {
    let mut menus = build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let bar = menus.bar;
    run_app(
        &mut menus.app,
        vec![
            open(bar, 0, true),
            key("right").into(),
            probe(&seen, move |tree| {
                (
                    tree.get::<MenuBar>(bar).unwrap().current.get(),
                    boxes(tree).len(),
                )
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(1, 1)]);
}

#[test]
fn escape_closes_a_nested_box_then_the_whole_menu() {
    let mut menus = build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let bar = menus.bar;
    run_app(
        &mut menus.app,
        vec![
            open(bar, 0, true),
            typed('m').into(),
            key("escape").into(),
            probe(&seen, |tree| (boxes(tree).len(), true, 0)),
            key("escape").into(),
            probe(&seen, move |tree| {
                (
                    0,
                    tree.modal().is_none(),
                    tree.get::<MenuBar>(bar).unwrap().current.get(),
                )
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(1, true, 0), (0, true, -1)]);
    assert_eq!(menus.tree().focused(), Some(menus.editor));
    assert!(menus.editor().keys_seen.is_empty()); // every key went to the menu
}

#[test]
fn alt_letter_switches_menus_while_one_is_open() {
    let mut menus = build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let bar = menus.bar;
    run_app(
        &mut menus.app,
        vec![
            open(bar, 0, true),
            alt('e').into(),
            probe(&seen, move |tree| {
                tree.get::<MenuBar>(bar).unwrap().current.get()
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [1]);
}

#[test]
fn open_hotkey_answers_only_for_a_letter_on_the_bar() {
    for (letter, expected) in [('e', true), ('x', false)] {
        let mut menus = build();
        let opened = MenuBar::open_hotkey(&mut menus.app.context.tree, menus.bar, &alt(letter));
        assert_eq!(opened, expected, "{letter}");
    }
}

// -- the mouse ---------------------------------------------------------------

#[test]
fn a_press_on_the_bar_drops_and_a_release_on_an_entry_chooses_it() {
    let mut menus = build();
    run_app(
        &mut menus.app,
        vec![
            click(2, 0, MouseAction::Press).into(),
            click(3, 2, MouseAction::Release).into(),
        ],
    )
    .unwrap();
    assert_eq!(menus.editor().saved, 1);
    assert_eq!(menus.tree().modal(), None);
}

#[test]
fn a_press_outside_every_box_closes_the_menu() {
    let mut menus = build();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            click(2, 0, MouseAction::Press).into(),
            click(35, 10, MouseAction::Press).into(),
            probe(&seen, |tree| tree.modal()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [None]);
    assert_eq!(menus.editor().saved, 0);
}

// -- changing a menu from a program ------------------------------------------

fn captions(tree: &Tree, menu: WidgetId) -> Vec<String> {
    sub_menu::entries(tree, menu)
        .into_iter()
        .map(|entry| {
            let caption = parse_shortcut(&sub_menu::text_of(tree, entry)).0;
            if caption.is_empty() {
                "---".to_string()
            } else {
                caption
            }
        })
        .collect()
}

#[test]
fn add_item_appends_or_goes_next_to_an_anchor() {
    let mut menus = build();
    let file = menus.entry("File");
    let tree = &mut menus.app.context.tree;
    sub_menu::add_item(tree, file, "~Z~ip", Burn.into(), "", Place::End).unwrap();
    sub_menu::add_item(
        tree,
        file,
        "~F~irst",
        MenuCommand::default(),
        "",
        Place::Before(Anchor::Caption("Save")),
    )
    .unwrap();
    // A command names its item.
    sub_menu::add_item(
        tree,
        file,
        "~A~fter save",
        MenuCommand::default(),
        "",
        Place::After(Anchor::kind::<Save>()),
    )
    .unwrap();
    let zip = sub_menu::entry(tree, file, &Anchor::Caption("Zip")).unwrap();
    sub_menu::add_line(tree, file, Place::Before(Anchor::Entry(zip))).unwrap();
    assert_eq!(
        captions(tree, file),
        [
            "First",
            "Save",
            "After save",
            "---",
            "Burn",
            "More",
            "---",
            "Zip"
        ]
    );
}

#[test]
fn anchors_ignore_tildes_and_case_and_a_missing_one_raises() {
    let mut menus = build();
    let file = menus.entry("~f~ILE");
    assert_eq!(file, sub_menu::entries(menus.tree(), menus.bar)[0]);
    let tree = &mut menus.app.context.tree;
    let Err(MenuError(message)) = sub_menu::add_item(
        tree,
        file,
        "x",
        MenuCommand::default(),
        "",
        Place::After(Anchor::Caption("Nope")),
    ) else {
        panic!("a missing anchor is refused");
    };
    assert!(
        message.starts_with("no entry 'Nope'") && message.contains("'Save'"),
        "{message}"
    );
    // Nothing was added on the way to the refusal.
    assert_eq!(sub_menu::all_entries(tree, file).len(), 4);
}

#[test]
fn a_plugin_can_put_a_menu_of_its_own_on_the_bar() {
    let mut menus = build();
    let bar = menus.bar;
    let tree = &mut menus.app.context.tree;
    let plugins = sub_menu::add_submenu(
        tree,
        bar,
        "~P~lugins",
        Place::Before(Anchor::Caption("Edit")),
    )
    .unwrap();
    sub_menu::add_item(tree, plugins, "~S~ave twice", Save.into(), "", Place::End).unwrap();
    assert_eq!(captions(tree, bar), ["File", "Plugins", "Edit"]);
    // Alt+P is read off the new caption: its box drops and Enter runs it.
    run_app(
        &mut menus.app,
        vec![open(bar, 0, false), alt('p').into(), key("enter").into()],
    )
    .unwrap();
    assert_eq!(menus.editor().saved, 1);
}

#[test]
fn remove_and_move_entries() {
    let mut menus = build();
    let file = menus.entry("File");
    let tree = &mut menus.app.context.tree;
    let removed = sub_menu::remove_entry(tree, file, &Anchor::kind::<Burn>()).unwrap();
    let command = tree
        .get::<MenuItem>(removed)
        .unwrap()
        .command
        .get()
        .unwrap();
    assert_eq!(
        (command as &dyn CustomEvent).downcast_ref::<Burn>(),
        Some(&Burn)
    );
    assert_eq!(tree.parent(removed), None);
    sub_menu::move_entry(
        tree,
        file,
        &Anchor::Caption("More"),
        Place::Before(Anchor::Caption("Save")),
    )
    .unwrap();
    assert_eq!(captions(tree, file), ["More", "Save", "---"]);
    sub_menu::clear(tree, file);
    assert!(sub_menu::entries(tree, file).is_empty());
}

#[test]
fn item_for_searches_every_submenu() {
    let mut menus = build();
    let (bar, file) = (menus.bar, menus.entry("File"));
    let tree = &mut menus.app.context.tree;
    let again = sub_menu::item_for(tree, bar, &Anchor::kind::<Save>());
    assert_eq!(again, sub_menu::entry(tree, file, &Anchor::Caption("Save")));
    sub_menu::remove_entry(tree, file, &Anchor::Caption("Save")).unwrap();
    // Found in File > More.
    let again = sub_menu::item_for(tree, bar, &Anchor::kind::<Save>()).unwrap();
    assert_eq!(tree.get::<MenuItem>(again).unwrap().text.get(), "~A~gain");
    let burn = sub_menu::item_for(tree, bar, &Anchor::kind::<Burn>()).unwrap();
    assert_eq!(tree.get::<MenuItem>(burn).unwrap().key.get(), "Alt-B");
}

#[test]
fn a_hidden_entry_is_left_out_and_comes_back() {
    let menus = build();
    let file = menus.entry("File");
    let tree = menus.tree();
    let burn = sub_menu::entry(tree, file, &Anchor::Caption("Burn")).unwrap();
    tree.find::<MenuNode>(burn).unwrap().hidden.set(true);
    assert_eq!(captions(tree, file), ["Save", "---", "More"]);
    // Still there, only not shown.
    assert!(sub_menu::entry(tree, file, &Anchor::Caption("Burn")).is_some());
    tree.find::<MenuNode>(burn).unwrap().hidden.set(false);
    assert!(captions(tree, file).contains(&"Burn".to_string()));
}

#[test]
fn a_disabled_entry_is_greyed_and_cannot_be_chosen() {
    let mut menus = build();
    let file = menus.entry("File");
    let save = sub_menu::entry(menus.tree(), file, &Anchor::Caption("Save")).unwrap();
    menus.tree().geometry(save).disabled.set(true);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            open(menus.bar, 0, true),
            probe(&seen, move |tree| {
                let menu_box = tree.get::<MenuBox>(boxes(tree)[0]).unwrap();
                MenuBox::enabled(tree, save, menu_box.behind)
            }),
            key("enter").into(),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [false]);
    assert_eq!(menus.editor().saved, 0);
}

#[test]
fn a_disabled_menu_on_the_bar_does_not_drop() {
    let mut menus = build();
    let edit = menus.entry("Edit");
    menus.tree().geometry(edit).disabled.set(true);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            open(menus.bar, 1, true),
            probe(&seen, |tree| boxes(tree).len()),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [0]);
}

/// An open menu is modal, but leaves what is behind it at full strength even
/// where the application dims behind a modal: Python's session paints its own
/// tree and never reaches the dimming.
#[test]
fn an_open_menu_dims_nothing() {
    let mut menus = build();
    menus.app.context.tree.set_dim_modal(true);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            open(menus.bar, 0, true),
            probe(&seen, |tree| {
                let mut buffer = ScreenBuffer::new(40, 12, DEFAULT_STYLE);
                tree.render_tree(tree.root().unwrap(), &mut buffer);
                let session = tree
                    .modal()
                    .filter(|&modal| tree.get::<MenuSession>(modal).is_some());
                (
                    session.is_some(),
                    (0..40).any(|x| buffer.get(x, 11).style.dim),
                )
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, false)]);
}

// -- a context's menus, contributed to the bar --------------------------------

/// What the bar shows, with a context's menus spliced in.
fn bar_captions(tree: &Tree, bar: WidgetId) -> Vec<String> {
    MenuBar::entries(tree, bar)
        .into_iter()
        .map(|entry| parse_shortcut(&sub_menu::text_of(tree, entry)).0)
        .collect()
}

/// A submenu `text` among `owner`'s children, placed before or after a bar
/// caption.
fn contribute(tree: &mut Tree, owner: WidgetId, text: &str, before: &str, after: &str) -> WidgetId {
    let menu = SubMenu::with(tree, text);
    let sub = tree.get::<SubMenu>(menu).unwrap();
    sub.before.set(before.to_string());
    sub.after.set(after.to_string());
    tree.add(owner, menu);
    menu
}

fn set_context(tree: &Tree, bar: WidgetId, context: Option<WidgetId>) {
    tree.get::<MenuBar>(bar).unwrap().context.set(context);
}

#[test]
fn a_context_s_submenus_join_the_bar_where_their_anchors_say() {
    let mut menus = build();
    let (bar, editor) = (menus.bar, menus.editor);
    let tree = &mut menus.app.context.tree;
    let tools = contribute(tree, editor, "~T~ools", "", "file");
    sub_menu::add_item(tree, tools, "~S~ave", Save.into(), "", Place::End).unwrap();
    contribute(tree, editor, "~H~elp", "", ""); // no anchor: the end
    contribute(tree, editor, "~Z~ero", "~F~ile", "");
    assert_eq!(bar_captions(tree, bar), ["File", "Edit"]);
    set_context(tree, bar, Some(editor));
    assert_eq!(
        bar_captions(tree, bar),
        ["Zero", "File", "Tools", "Edit", "Help"]
    );
    // Only the shown list carries them: the bar's own stay its own.
    let own: Vec<String> = sub_menu::all_entries(tree, bar)
        .into_iter()
        .map(|entry| sub_menu::text_of(tree, entry))
        .collect();
    assert_eq!(own, ["~F~ile", "~E~dit"]);
    assert_eq!(sub_menu::entry(tree, bar, &Anchor::Caption("Tools")), None);
    set_context(tree, bar, None);
    assert_eq!(bar_captions(tree, bar), ["File", "Edit"]);
}

#[test]
fn a_contributed_menu_drops_by_its_letter_and_runs_from_the_focus() {
    let mut menus = build();
    let (bar, editor) = (menus.bar, menus.editor);
    let tree = &mut menus.app.context.tree;
    let tools = contribute(tree, editor, "~T~ools", "", "File");
    sub_menu::add_item(tree, tools, "~S~ave", Save.into(), "", Place::End).unwrap();
    set_context(tree, bar, Some(editor));
    assert_eq!(MenuBar::item_span(tree, bar, 1), (7, 7));
    run_app(
        &mut menus.app,
        vec![open(bar, 0, false), alt('t').into(), key("enter").into()],
    )
    .unwrap();
    assert_eq!(menus.editor().saved, 1);
}

/// Beyond Python's: Enter on a highlighted contributed menu drops it, as it
/// does one of the bar's own -- asked of the entry shown there, not of the
/// bar's own second entry, disabled here so that the two tell apart.
#[test]
fn enter_on_a_highlighted_contributed_menu_drops_it() {
    let mut menus = build();
    let (bar, editor) = (menus.bar, menus.editor);
    let edit = menus.entry("Edit");
    let tree = &mut menus.app.context.tree;
    tree.geometry(edit).disabled.set(true);
    let tools = contribute(tree, editor, "~T~ools", "", "File");
    sub_menu::add_item(tree, tools, "~S~ave", Save.into(), "", Place::End).unwrap();
    set_context(tree, bar, Some(editor));
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut menus.app,
        vec![
            open(bar, 1, false),
            key("enter").into(),
            probe(&seen, |tree| {
                boxes(tree)
                    .iter()
                    .map(|&id| tree.get::<MenuBox>(id).unwrap().menu)
                    .collect::<Vec<_>>()
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [vec![Some(tools)]]);
}

#[test]
fn a_hidden_contributed_menu_is_left_out_and_a_bad_anchor_is_refused() {
    let mut menus = build();
    let (bar, editor) = (menus.bar, menus.editor);
    let tree = &mut menus.app.context.tree;
    let tools = contribute(tree, editor, "~T~ools", "", "File");
    set_context(tree, bar, Some(editor));
    let state = MenuBar::state_of(tree, bar).unwrap();
    let sub = tree.get::<SubMenu>(tools).unwrap();
    sub.node.hidden.set(true);
    assert_eq!(bar_captions(tree, bar), ["File", "Edit"]);
    sub.node.hidden.set(false);
    sub.after.set("Nope".to_string());
    let error = state.try_entries(tree).unwrap_err();
    assert!(error.0.starts_with("no entry 'Nope'"), "{error}");
    sub.before.set("Edit".to_string());
    let error = state.try_entries(tree).unwrap_err();
    assert!(error.0.ends_with("not both"), "{error}");
}

#[test]
#[should_panic(expected = "no entry 'Nope'")]
fn a_bad_anchor_panics_where_the_bar_is_listed() {
    let mut menus = build();
    let (bar, editor) = (menus.bar, menus.editor);
    let tree = &mut menus.app.context.tree;
    contribute(tree, editor, "~T~ools", "", "Nope");
    set_context(tree, bar, Some(editor));
    MenuBar::entries(tree, bar);
}

#[test]
fn the_bar_repaints_when_its_context_changes() {
    let mut menus = build();
    let (bar, editor) = (menus.bar, menus.editor);
    contribute(&mut menus.app.context.tree, editor, "~T~ools", "", "File");
    let terminal = menus.terminal.clone();
    let painted = Arc::new(Mutex::new(Vec::new()));
    let count = terminal.clone();
    run_app(
        &mut menus.app,
        vec![
            probe(&painted, move |_| count.state().frames.len()),
            Action::call(move |context| set_context(&context.tree, bar, Some(editor))),
        ],
    )
    .unwrap();
    let from = painted.lock().unwrap()[0];
    let written = terminal.state().frames[from..].concat();
    // The frame after the assignment is the loop's own, not a forced one.
    assert!(written.contains("Tools"), "{written:?}");
}

// -- a box shorter than its entries scrolls -------------------------------------

/// Ten entries, a line and `~L~ast`, in a submenu of their own; the ids of
/// the submenu and of `Last`.
fn long_menu(tree: &mut Tree, count: usize) -> (WidgetId, WidgetId) {
    let menu = SubMenu::insert(tree, Frame::default());
    for index in 0..count {
        let text = format!("Entry {index}");
        sub_menu::add_item(tree, menu, &text, MenuCommand::default(), "", Place::End).unwrap();
    }
    sub_menu::add_line(tree, menu, Place::End).unwrap();
    let last =
        sub_menu::add_item(tree, menu, "~L~ast", MenuCommand::default(), "", Place::End).unwrap();
    (menu, last)
}

fn box_of(tree: &Tree, opened: WidgetId) -> &MenuBox {
    tree.get::<MenuBox>(opened).unwrap()
}

/// A box for `menu` at the corner, `width` by `height`.
fn sized_box(tree: &mut Tree, menu: WidgetId, width: i32, height: i32) -> WidgetId {
    let frame = Frame {
        width,
        height,
        ..Frame::default()
    };
    MenuBox::with(tree, frame, Some(menu), None)
}

/// The box's rows as text, as Python's `painted`.
fn painted(tree: &Tree, opened: WidgetId) -> Vec<Vec<char>> {
    let frame = tree.frame(opened);
    let mut buffer = ScreenBuffer::new(frame.width, frame.height, DEFAULT_STYLE);
    let menu_box = tree.get::<MenuBox>(opened).unwrap();
    menu_box.render_in_tree(opened, tree, &frame, &mut buffer);
    (0..frame.height)
        .map(|y| {
            (0..frame.width)
                .map(|x| buffer.get(x, y).text.chars().next().unwrap_or(' '))
                .collect()
        })
        .collect()
}

fn text(row: &[char], from: usize, to: usize) -> String {
    row[from..to].iter().collect()
}

#[test]
fn a_short_box_shows_a_window_that_follows_the_selection() {
    let mut tree = Tree::new();
    tree.set_glyphs(navkit::glyphs::GLYPHS_UNICODE);
    let (menu, _) = long_menu(&mut tree, 10);
    let opened = sized_box(&mut tree, menu, 16, 6);
    box_of(&tree, opened).current.set(0);
    let rows = painted(&tree, opened);
    let shown: Vec<String> = rows[1..5].iter().map(|row| text(row, 3, 10)).collect();
    assert_eq!(shown, ["Entry 0", "Entry 1", "Entry 2", "Entry 3"]);
    assert_eq!((rows[0][12], rows[5][12]), ('─', '▼'));
    box_of(&tree, opened).current.set(6);
    let rows = painted(&tree, opened);
    assert_eq!(box_of(&tree, opened).top.get(), 3);
    assert_eq!(text(&rows[4], 3, 10), "Entry 6");
    assert_eq!((rows[0][12], rows[5][12]), ('▲', '▼'));
    let at = |row| box_of(&tree, opened).entry_at(&tree, row);
    assert_eq!((at(1), at(4), at(5)), (3, 6, -1));
    box_of(&tree, opened).current.set(11);
    let rows = painted(&tree, opened);
    assert_eq!(box_of(&tree, opened).top.get(), 8);
    assert_eq!(text(&rows[3], 1, 3), "├─");
    assert_eq!(text(&rows[4], 3, 7), "Last");
    assert_eq!((rows[0][12], rows[5][12]), ('▲', '─'));
    box_of(&tree, opened).current.set(9);
    // Already in view: nothing moves.
    assert_eq!(box_of(&tree, opened).scroll(&tree), 8);
}

#[test]
fn a_box_at_its_measured_height_never_scrolls() {
    let mut tree = Tree::new();
    tree.set_glyphs(navkit::glyphs::GLYPHS_UNICODE);
    let (menu, _) = long_menu(&mut tree, 3);
    let (width, height) = MenuBox::measure(&tree, menu, None);
    let opened = sized_box(&mut tree, menu, width, height);
    tree.get::<MenuBox>(opened).unwrap().current.set(4);
    let rows = painted(&tree, opened);
    assert_eq!(tree.get::<MenuBox>(opened).unwrap().top.get(), 0);
    assert!(!rows[0].contains(&'▲') && !rows.last().unwrap().contains(&'▼'));
}

#[test]
fn page_and_move_stop_at_the_ends_and_skip_the_line() {
    let mut tree = Tree::new();
    let (menu, _) = long_menu(&mut tree, 10);
    let opened = sized_box(&mut tree, menu, 16, 6);
    let menu_box = tree.get::<MenuBox>(opened).unwrap();
    let current = || menu_box.current.get_untracked();
    menu_box.current.set(0);
    menu_box.page(&tree, 1);
    assert_eq!(current(), 3);
    menu_box.move_selection(&tree, 7);
    // Landing on the line at 10 goes on past it.
    assert_eq!(current(), 11);
    menu_box.move_selection(&tree, -1);
    // And back over it the other way.
    assert_eq!(current(), 9);
    menu_box.move_selection(&tree, 5);
    // No wrapping round at the end.
    assert_eq!(current(), 11);
    for _ in 0..4 {
        menu_box.page(&tree, -1);
    }
    assert_eq!(current(), 0);
}

/// The popup's box: its height, top row, selection and first entry shown.
type Look = (i32, i32, i32, i32);

fn look_again(seen: &Arc<Mutex<Vec<Look>>>) -> Action {
    use navml::widgets::menu::popup_menu::PopupMenu;

    let seen = seen.clone();
    Action::call(move |context| {
        let tree = &context.tree;
        let popup = tree
            .children(tree.root().unwrap())
            .iter()
            .copied()
            .find(|&child| tree.get::<PopupMenu>(child).is_some())
            .unwrap();
        let opened = tree.get::<PopupMenu>(popup).unwrap().menu_box.unwrap();
        let menu_box = tree.find::<MenuBox>(opened).unwrap();
        let frame = tree.frame(opened);
        seen.lock().unwrap().push((
            frame.height,
            frame.y,
            menu_box.current.get_untracked(),
            menu_box.top.get(),
        ));
    })
}

#[test]
fn a_popup_taller_than_the_screen_is_cut_to_it_and_scrolls() {
    use navml::widgets::menu::popup_menu::{PopupAnswer, PopupMenu};

    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(40, 8));
    let root = app.context.tree.insert(Container, Frame::default());
    app.set_root(Some(root));
    let answer: Arc<Mutex<Option<(PopupAnswer, WidgetId)>>> = Arc::new(Mutex::new(None));
    let slot = answer.clone();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let start = Action::call(move |context| {
        let waker = context.tree.waker().expect("a running application");
        let last = Arc::new(Mutex::new(None));
        let noted = last.clone();
        let job = async move {
            let answer = PopupMenu::execute(&waker, move |tree| {
                let (menu, last) = long_menu(tree, 10);
                *noted.lock().unwrap() = Some(last);
                PopupMenu::with(tree, menu, (5, 3), -1, None)
            })
            .await
            .expect("shown");
            let last = last.lock().unwrap().unwrap();
            *slot.lock().unwrap() = Some((answer, last));
        };
        context.tree.spawn(job).expect("spawned");
    });
    run_app(
        &mut app,
        vec![
            start,
            Action::call(|_| {}),
            KeyEvent::new("pagedown").into(),
            KeyEvent::new("pagedown").into(),
            MouseClickEvent {
                x: 10,
                y: 2,
                button: MouseButton::WheelDown,
                action: MouseAction::Press,
                ctrl: false,
                alt: false,
                shift: false,
            }
            .into(),
            Action::call(|_| {}),
            look_again(&look),
            // Beyond Python's: PgUp a box's height back, the wheel up one.
            KeyEvent::new("pageup").into(),
            look_again(&seen),
            MouseClickEvent {
                x: 10,
                y: 2,
                button: MouseButton::WheelUp,
                action: MouseAction::Press,
                ctrl: false,
                alt: false,
                shift: false,
            }
            .into(),
            look_again(&seen),
            KeyEvent::new("end").into(),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], (8, 0, 11, 6));
    assert_eq!((seen[1].2, seen[2].2), (6, 5));
    let (answer, last) = answer.lock().unwrap().take().expect("answered");
    assert_eq!(answer.chosen, Some(last));
}

#[test]
fn a_top_past_the_last_full_window_is_drawn_back_and_move_turns_back_from_a_line() {
    let mut tree = Tree::new();
    let (menu, _) = long_menu(&mut tree, 10);
    let opened = sized_box(&mut tree, menu, 16, 6);
    let menu_box = tree.get::<MenuBox>(opened).unwrap();
    // Twelve entries, four rows: no window starts past 8.
    menu_box.current.set(-1);
    menu_box.top.set(10);
    assert_eq!(menu_box.scroll(&tree), 8);

    // A menu ending in a line: moving onto it turns back to the last item.
    let menu = SubMenu::insert(&mut tree, Frame::default());
    for text in ["A", "B"] {
        sub_menu::add_item(
            &mut tree,
            menu,
            text,
            MenuCommand::default(),
            "",
            Place::End,
        )
        .unwrap();
    }
    sub_menu::add_line(&mut tree, menu, Place::End).unwrap();
    let opened = sized_box(&mut tree, menu, 16, 5);
    let menu_box = tree.get::<MenuBox>(opened).unwrap();
    menu_box.current.set(0);
    menu_box.move_selection(&tree, 5);
    assert_eq!(menu_box.current.get_untracked(), 1);
}

// -- a popup's submenus ---------------------------------------------------------

/// A popup over `Alpha`, `Sub` (`One`, `Two`) and `Zed`, at 5, 3 on a 40x12
/// screen, answering into the slot with `One`'s id beside the answer.
type Answered = Arc<Mutex<Option<(navml::widgets::menu::popup_menu::PopupAnswer, WidgetId)>>>;

fn submenu_popup(app: &mut Application<NoHooks>) -> (Action, Answered) {
    use navml::widgets::menu::popup_menu::PopupMenu;

    let root = app.context.tree.insert(Container, Frame::default());
    app.set_root(Some(root));
    let answer: Answered = Arc::new(Mutex::new(None));
    let slot = answer.clone();
    let start = Action::call(move |context| {
        let waker = context.tree.waker().expect("a running application");
        let one = Arc::new(Mutex::new(None));
        let noted = one.clone();
        let job = async move {
            let answer = PopupMenu::execute(&waker, move |tree| {
                let menu = SubMenu::insert(tree, Frame::default());
                let item = |tree: &mut Tree, into, text: &str| {
                    sub_menu::add_item(tree, into, text, MenuCommand::default(), "", Place::End)
                        .unwrap()
                };
                item(tree, menu, "~A~lpha");
                let inner = sub_menu::add_submenu(tree, menu, "~S~ub", Place::End).unwrap();
                *noted.lock().unwrap() = Some(item(tree, inner, "~O~ne"));
                item(tree, inner, "~T~wo");
                item(tree, menu, "~Z~ed");
                PopupMenu::with(tree, menu, (5, 3), -1, None)
            })
            .await
            .expect("shown");
            let one = one.lock().unwrap().unwrap();
            *slot.lock().unwrap() = Some((answer, one));
        };
        context.tree.spawn(job).expect("spawned");
    });
    (start, answer)
}

/// Each look at the popup: its boxes' corners.
type BoxCorners = Arc<Mutex<Vec<Vec<(i32, i32)>>>>;

/// The popup's boxes' frames, or nothing once it is down.
fn popup_boxes(seen: &BoxCorners) -> Action {
    use navml::widgets::menu::popup_menu::PopupMenu;

    let seen = seen.clone();
    Action::call(move |context| {
        let tree = &context.tree;
        let popup = tree
            .children(tree.root().unwrap())
            .iter()
            .copied()
            .find(|&child| tree.get::<PopupMenu>(child).is_some());
        let frames = popup.map_or_else(Vec::new, |popup| {
            PopupMenu::boxes(tree, popup)
                .into_iter()
                .map(|opened| {
                    let frame = tree.frame(opened);
                    (frame.x, frame.y)
                })
                .collect()
        });
        seen.lock().unwrap().push(frames);
    })
}

fn left_at(x: i32, y: i32, action: MouseAction) -> Action {
    MouseClickEvent {
        x,
        y,
        button: MouseButton::Left,
        action,
        ctrl: false,
        alt: false,
        shift: false,
    }
    .into()
}

#[test]
fn a_popup_submenu_opens_beside_its_entry_and_answers_with_its_item() {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(40, 12));
    let (start, answer) = submenu_popup(&mut app);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            start,
            Action::call(|_| {}),
            KeyEvent::new("down").into(),
            KeyEvent::new("right").into(),
            popup_boxes(&seen),
            KeyEvent::new("left").into(),
            popup_boxes(&seen),
            KeyEvent::new("right").into(),
            KeyEvent::new("escape").into(),
            popup_boxes(&seen),
            KeyEvent {
                char: Some('s'),
                ..KeyEvent::new("s")
            }
            .into(),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    // Two columns in and one row under `Sub`, the second entry.
    assert_eq!(seen[0], [(5, 3), (7, 6)]);
    // Left and Esc each close the submenu alone.
    assert_eq!(seen[1], [(5, 3)]);
    assert_eq!(seen[2], [(5, 3)]);
    let (answer, one) = answer.lock().unwrap().take().expect("answered");
    assert_eq!(answer.chosen, Some(one));
}

/// Beyond Python's: mutations showed these uncaught.
#[test]
fn right_on_an_item_opens_and_chooses_nothing() {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(40, 12));
    let (start, answer) = submenu_popup(&mut app);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            start,
            Action::call(|_| {}),
            KeyEvent::new("right").into(),
            popup_boxes(&seen),
            KeyEvent::new("escape").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], [(5, 3)]);
    let (answer, _) = answer.lock().unwrap().take().expect("answered");
    assert_eq!(answer.chosen, None);
}

#[test]
fn a_press_on_the_first_box_closes_the_submenu_and_choosing_it_again_opens_one() {
    let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(40, 12));
    let (start, _answer) = submenu_popup(&mut app);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            start,
            Action::call(|_| {}),
            KeyEvent::new("down").into(),
            KeyEvent::new("right").into(),
            // `Alpha`'s row in the first box: the submenu goes.
            left_at(8, 4, MouseAction::Press),
            popup_boxes(&seen),
            KeyEvent::new("down").into(),
            KeyEvent::new("right").into(),
            // Released on `Sub` without a press there: one submenu, not two.
            left_at(8, 5, MouseAction::Release),
            popup_boxes(&seen),
            KeyEvent::new("escape").into(),
            KeyEvent::new("escape").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], [(5, 3)]);
    assert_eq!(seen[1], [(5, 3), (7, 6)]);
}
