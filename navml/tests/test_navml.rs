//! The two halves of a component, and how they are joined.
//!
//! Python's `tests/test_navml.py`.  Its guards -- a hand-written base that
//! contradicts the markup's, a half missing its component, a class that
//! cannot be spliced, a by-path load that skips the hook -- and its checks of
//! `__file__`, loaders and the finder test the import machinery, which Rust
//! does not have: there each of those failures is a compile error.  What
//! remains is what the join has to produce, and that is pinned here.
//!
//! Python's tests that the package re-exports lazily have no counterpart: a
//! `pub use` costs nothing at run time and nothing loads a component but the
//! code that uses it.
//!
//! The components under `navml::widgets` are one per shape: `Spacer` is Rust
//! alone, `Field` is markup alone, `Label` and `Button` are both, and
//! `Dialog` is both *and* derived from `Modal`, which is itself both.  `Dialog` is a fifth
//! on a different axis too: it is the one whose *children* raise the
//! events its hand-written half handles, and it pins the `on_<id>_<event>`
//! convention the generator has to emit for them.

use std::cell::RefCell;
use std::rc::Rc;

use navkit::events::{
    EventType, KeyReleaseEvent, MouseAction, MouseButton, MouseClickEvent, emitted,
};
use navkit::style::{BLUE, DEFAULT_STYLE};
use navkit::stylesheet::parse;
use navkit::testing::awaited;
use navkit::{Container, Frame, KeyEvent, ScreenBuffer, Surface, Tree, WidgetId, handled};
use navml::component::Component;
use navml::parser::imports_of;
use navml::widgets::dialog::button::ButtonMarkup;
use navml::widgets::dialog::button::ClickEvent;
use navml::widgets::dialog::dialog::{DialogEvents, DialogMarkup};
use navml::widgets::dialog::field::FieldMarkup;
use navml::widgets::dialog::label::LabelMarkup;
use navml::widgets::dialog::modal::ModalMarkup;
use navml::widgets::window::WindowMarkup;
use navml::widgets::{
    Button, Control, Dialog, Field, InputLine, Label, Modal, Spacer, StaticText, Window,
};

fn sized(width: i32, height: i32) -> Frame {
    Frame {
        width,
        height,
        ..Frame::default()
    }
}

fn label(tree: &Tree, id: WidgetId) -> &Label {
    tree.get::<Label>(id).expect("a Label")
}

/// The plain caption a `Button`, a `Dialog` and a `Field` compose.
fn static_text(tree: &Tree, id: WidgetId) -> &StaticText {
    tree.get::<StaticText>(id).expect("a StaticText")
}

// -- the three shapes are one shape from outside -----------------------------

/// The consumer's line does not know which shape it is looking at.
#[test]
fn every_shape_is_built_the_same_way() {
    type Insert = fn(&mut Tree, Frame) -> WidgetId;
    let shapes: [(&str, Insert); 7] = [
        ("Spacer", Spacer::insert),         // Rust alone
        ("Control", Control::insert),       // Rust alone, and a base
        ("Field", Field::insert),           // markup alone
        ("StaticText", StaticText::insert), // both
        ("Label", Label::insert),           // both, derived from the Rust-only one
        ("Button", Button::insert),         // both
        ("Window", Window::insert),         // both, and a base
    ];
    for (name, insert) in shapes {
        let mut tree = Tree::new();
        let id = insert(&mut tree, sized(10, 3));
        let geometry = tree.geometry(id);
        assert_eq!(geometry.width.get(), 10, "{name}");
        assert_eq!(geometry.type_names()[0], name);
    }
}

/// An ordinary widget already is a component: navml adds nothing to it.
#[test]
fn a_rust_only_component_is_not_navml_s_at_all() {
    let mut tree = Tree::new();
    let plain = tree.insert(Spacer, sized(4, 1));
    assert_eq!(tree.geometry(plain).type_names(), ["Spacer"]);
    assert!(tree.get::<Spacer>(plain).is_some());
}

// -- what the join produces ------------------------------------------------

/// Both halves answer to `Button`, so a sheet's `Button { }` reads the same
/// whether or not a component has a hand-written half.
#[test]
fn the_component_answers_by_its_own_name() {
    let mut tree = Tree::new();
    let id = Button::insert(&mut tree, sized(10, 3));
    assert_eq!(
        tree.geometry(id).type_names(),
        ["Button", "Control", "Component"]
    );
}

/// `build` makes the tree before the hand-written half's next line runs.
#[test]
fn ids_are_live_before_any_hand_written_line_runs() {
    let mut tree = Tree::new();
    let id = Button::with_text(&mut tree, "OK", sized(20, 3));
    let button = tree.get::<Button>(id).unwrap();
    let caption = static_text(&tree, button.caption);
    assert_eq!(caption.text.get(), "OK"); // the hand-written half set it
    assert_eq!(tree.geometry(button.caption).width.get(), 17); // and the markup's binding followed
}

#[test]
fn a_binding_written_in_markup_keeps_following() {
    let mut tree = Tree::new();
    let id = Button::with_text(&mut tree, "OK", sized(20, 3));
    let button = tree.get::<Button>(id).unwrap();
    button.text.set("Cancel".to_string());
    assert_eq!(static_text(&tree, button.caption).text.get(), "Cancel");
    button.geometry.width.set(40);
    assert_eq!(tree.geometry(button.caption).width.get(), 37);
}

/// Python's `declarations(Button)` spans both halves; here the component
/// reaches both halves' state, and navkit's, by name.
#[test]
fn both_halves_state_is_the_component_s() {
    let mut tree = Tree::new();
    let id = Button::insert(&mut tree, sized(10, 3));
    let button = tree.get::<Button>(id).unwrap();
    button.text.set("x".to_string()); // declared by the markup half
    assert_eq!(button.shortcut_text.get(), "x"); // declared by the base, Control
    assert_eq!(button.geometry.width.get(), 10); // navkit's
    assert!(!button.geometry.disabled.get()); // navkit's too, since `026ab9eac`
}

// -- derivation -------------------------------------------------------------

/// And `Component` appears once, however deep the chain gets, below the
/// whole chain -- as C3 places Python's shared base above `Widget`.
#[test]
fn a_component_may_derive_from_a_component() {
    let mut tree = Tree::new();
    let id = Dialog::insert(&mut tree, sized(10, 4));
    assert_eq!(
        tree.geometry(id).type_names(),
        ["Dialog", "Modal", "Component"]
    );
}

/// Each level's tree is built once, the base's first.
#[test]
fn each_half_of_each_level_builds_its_tree_exactly_once() {
    let mut tree = Tree::new();
    let id = Dialog::insert(&mut tree, Frame::default());
    let dialog = tree.get::<Dialog>(id).unwrap();
    dialog.prompt.set("Save?".to_string());
    dialog.modal_width.set(40);
    // The derived document's own: the message, and the row of buttons.
    assert_eq!(tree.children(id), [dialog.message, dialog.row]);
    assert_eq!(
        tree.children(dialog.row),
        [dialog.ok, dialog.no, dialog.cancel, dialog.info]
    );
    assert_eq!(static_text(&tree, dialog.message).text.get(), "Save?");
    // Modal declares no children at all, so this is also the proof that a
    // base with an empty tree costs the derived one nothing.
    assert_eq!(dialog.modal().title.get(), "");
}

/// A rule written for the base component still reaches the derived one.
#[test]
fn a_type_selector_reaches_through_the_derivation() {
    let mut tree = Tree::new();
    tree.set_stylesheet(parse("Modal { bg: blue }").unwrap());
    let id = Dialog::insert(&mut tree, sized(20, 8));
    assert_eq!(tree.geometry(id).style.get().bg, Some(BLUE));
}

// -- painting -------------------------------------------------------------

/// The tree under `id`, painted into a 20x4 buffer, one string per row.
fn painted(tree: &Tree, id: WidgetId) -> Vec<String> {
    let mut buffer = ScreenBuffer::new(20, 4, DEFAULT_STYLE);
    tree.render_tree(id, &mut buffer);
    (0..4)
        .map(|y| (0..20).map(|x| buffer.get(x, y).text.to_string()).collect())
        .collect()
}

/// The same rows Python's components paint: the caption centred by the
/// markup's binding on the button's face, the last column and the bottom row
/// left to the half-block shadow, and a right-aligned label flush against its
/// edge.
#[test]
fn the_markup_s_tree_is_what_paints() {
    let mut tree = Tree::new();
    let button = Button::with_text(&mut tree, "OK", sized(20, 4));
    assert_eq!(
        painted(&tree, button),
        [
            "        OK         ▄",
            "                   █",
            "                   █",
            " ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀",
        ]
    );
    let right = Label::insert(&mut tree, sized(20, 1));
    let widget = tree.get::<Label>(right).unwrap();
    widget.text.set("right".to_string());
    widget.align.set("right".to_string());
    assert_eq!(painted(&tree, right)[0], "               right");
}

// -- what a document imports, and what the generator supplies ---------------

const MARKUP_HALVES: [&str; 16] = [
    "field",
    "choice_field",
    "date_field",
    "masked_field",
    "time_field",
    "static_text",
    "label",
    "button",
    "modal",
    "window",
    "dialog",
    "input_line",
    "list_viewer",
    "scroll_bar",
    "window_manager",
    "file_dialog",
];

/// One file of a shipped component: `src/widgets/<stem>/<stem><suffix>`, or
/// -- for `_nml.rs` -- what the build script generated from one into
/// `OUT_DIR`, at the same relative path.
///
/// A component is a directory whose files repeat its name, so every path in
/// here goes through this rather than being spelled out.  A component may sit
/// in a group directory, so it is found by name rather than by a fixed depth;
/// the generated half lands at the same relative path in `OUT_DIR`.
fn shipped(stem: &str, suffix: &str) -> std::path::PathBuf {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let directory = component_directory(&source.join("widgets"), stem)
        .unwrap_or_else(|| panic!("no component {stem}"));
    let directory = if suffix == "_nml.rs" {
        std::path::Path::new(env!("OUT_DIR")).join(directory.strip_prefix(&source).unwrap())
    } else {
        directory
    };
    directory.join(format!("{stem}{suffix}"))
}

/// The text of [`shipped`]`(stem, suffix)`.
fn widget_file(stem: &str, suffix: &str) -> String {
    let path = shipped(stem, suffix);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The `use` lines a document opens with, which end at its root block.
///
/// Through the parser rather than a miniature of it kept here: `imports_of`
/// exists because a build has to order a cold build by the import graph
/// without compiling anything, and a document's lines are what that reads.
fn imports_of_markup(component: &str) -> Vec<String> {
    imports_of(&shipped(component, ".nml"))
        .unwrap_or_else(|error| panic!("{error}"))
        .into_iter()
        .map(|line| line.source)
        .collect()
}

/// Every `use` statement of a generated half, its trailing `// x.nml:N`
/// reference dropped.
fn imports_of_generated(source: &str) -> Vec<String> {
    source
        .lines()
        .filter(|line| line.starts_with("use "))
        .map(|line| line.split(" //").next().unwrap().trim().to_string())
        .collect()
}

/// A document's `use` lines are copied into the generated half verbatim, and
/// those are all the generated half has.
#[test]
fn the_markup_imports_what_its_generated_half_imports() {
    for component in MARKUP_HALVES {
        let markup = imports_of_markup(component);
        let generated = imports_of_generated(&widget_file(component, "_nml.rs"));
        assert_eq!(markup, generated, "{component}");
    }
}

/// So that a document may import any name at all -- there is no reserved
/// word.  Python underscores what its generator imports for itself; here the
/// generator imports nothing, spelling `::navkit::` paths in full, and a bare
/// `Label:` head is what asks for `Widget` -- markup never names it.
#[test]
fn the_generator_s_machinery_binds_no_names() {
    for component in MARKUP_HALVES {
        let generated = widget_file(component, "_nml.rs");
        assert!(generated.contains("::navkit::"), "{component}");
        for line in imports_of_generated(&generated) {
            assert!(!line.contains("navkit"), "{component}: {line}");
        }
    }
}

/// The trailing `// button.nml:12` is how a reader gets back to the markup.
/// It is also the thing an edit to the markup silently invalidates, which is
/// why it is checked rather than trusted.
#[test]
fn every_markup_line_reference_points_at_a_real_line() {
    for component in MARKUP_HALVES {
        let markup = widget_file(component, ".nml");
        let lines: Vec<&str> = markup.lines().collect();
        let generated = widget_file(component, "_nml.rs");
        let marker = format!("// {component}.nml:");
        let mut found = 0;
        for reference in generated.split(&marker).skip(1) {
            let digits: String = reference.chars().take_while(char::is_ascii_digit).collect();
            let number: usize = digits.parse().unwrap();
            assert!(
                (1..=lines.len()).contains(&number),
                "{component}.nml:{number} does not exist"
            );
            assert!(
                !lines[number - 1].trim().is_empty(),
                "{component}.nml:{number} is blank"
            );
            found += 1;
        }
        assert!(found > 0, "{component}: no markup references at all");
    }
}

// -- building ---------------------------------------------------------------

/// Every document is generated, and nothing else is: the build script turns
/// each `.nml` under `src` into a `*_nml.rs` in `OUT_DIR`, so the generated
/// half cannot drift from its markup and nothing generated is checked in.
#[test]
fn every_document_is_generated_at_build_time() {
    let widgets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/widgets");
    let out = std::path::Path::new(env!("OUT_DIR")).join("widgets");
    // Any depth: a component is a directory, and it may sit in a group.
    fn walk(directory: &std::path::Path, suffix: &str, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, suffix, found);
            } else if let Some(stem) = path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .strip_suffix(suffix)
            {
                found.push(stem.to_string());
            }
        }
    }
    let stems = |directory: &std::path::Path, suffix: &str| {
        let mut found: Vec<String> = Vec::new();
        walk(directory, suffix, &mut found);
        found.sort();
        found
    };
    let mut expected: Vec<String> = MARKUP_HALVES.iter().map(|s| s.to_string()).collect();
    expected.sort();
    assert_eq!(stems(&widgets, ".nml"), expected);
    assert_eq!(stems(&out, "_nml.rs"), expected);
    assert!(
        stems(&widgets, "_nml.rs").is_empty(),
        "a generated half is checked in"
    );
    for component in MARKUP_HALVES {
        let generated = widget_file(component, "_nml.rs");
        assert!(
            generated.starts_with("// navml: generated\n"),
            "{component}"
        );
    }
}

/// A markup-only component's module is its generated half: there is nothing
/// else to put in it.
#[test]
fn a_markup_only_component_is_its_generated_half() {
    let generated = widget_file("field", "_nml.rs");
    assert!(generated.contains("pub struct Field {"));
    assert!(generated.contains("impl ::navkit::Widget for Field {"));
    let mut tree = Tree::new();
    let id = Field::insert(&mut tree, sized(30, 1));
    let field = tree.get::<Field>(id).unwrap();
    field.label_text.set("Name".to_string());
    field.value.set("navigator".to_string()); // the alias: the line's own cell
    let (caption, entry) = (field.caption, field.entry);
    assert_eq!(label(&tree, caption).text.get(), "Name");
    assert_eq!(
        tree.get::<InputLine>(entry).unwrap().value.get(),
        "navigator"
    );
    assert_eq!(label(&tree, caption).link.get(), Some(entry));
    // A row since Python's `bbf6e48d4`: the caption asks for `label_width`
    // columns and the line takes the rest, once the row is mounted.
    tree.set_root(Some(id));
    tree.layout(id, 30, 1);
    navkit::testing::settle();
    assert_eq!(tree.geometry(entry).x.get(), 12);
    assert_eq!(tree.geometry(entry).width.get(), 18);
    tree.get::<Field>(id).unwrap().label_width.set(8);
    navkit::testing::settle();
    assert_eq!(tree.geometry(caption).width.get(), 8);
    assert_eq!(tree.geometry(entry).width.get(), 22);
}

// -- a component with an event of its own ----------------------------------

/// The public surface navml's generator will check an `on_click:` line
/// against, and the one a reader consults instead of hunting for emit calls.
#[test]
fn a_button_declares_the_event_it_emits() {
    let mut tree = Tree::new();
    let id = Button::insert(&mut tree, sized(10, 1));
    let declared = emitted(tree.get::<Button>(id).unwrap());
    assert_eq!(
        declared.into_iter().collect::<Vec<_>>(),
        [EventType::of::<ClickEvent>()]
    );
    assert_eq!(EventType::of::<ClickEvent>().handler, "on_click");
}

/// A button under a plain root, a click handler assigned onto it, and the
/// clicks that handler saw.
fn listened_button(tree: &mut Tree) -> (WidgetId, WidgetId, Rc<RefCell<u32>>) {
    let root = tree.insert(Container, sized(40, 10));
    let button = Button::insert(tree, sized(10, 1));
    tree.add(root, button);
    let seen = Rc::new(RefCell::new(0));
    let count = seen.clone();
    tree.set_handler::<ClickEvent, _>(button, move |_tree, _event| {
        *count.borrow_mut() += 1;
        handled(true)
    });
    (root, button, seen)
}

/// Two routes, one thing they mean: a listener never learns which fired.
/// Space clicks on its release, as the mouse does.
#[test]
fn both_keys_reach_the_same_handler() {
    let space = KeyEvent {
        char: Some(' '),
        releases: true,
        ..KeyEvent::new(" ")
    };
    let routes: [(&str, Vec<KeyEvent>); 2] = [
        ("enter", vec![KeyEvent::new("enter")]),
        ("space", vec![space]),
    ];
    for (name, keys) in routes {
        let mut tree = Tree::new();
        let (_, button, seen) = listened_button(&mut tree);
        tree.set_focused(Some(button));
        for key in &keys {
            assert!(awaited(tree.dispatch_key(button, key)), "{name}");
            if key.releases {
                assert!(awaited(
                    tree.dispatch_key_release(&KeyReleaseEvent::of(key))
                ));
            }
        }
        assert_eq!(*seen.borrow(), 1, "{name}");
    }
}

/// On the release, over the button: DOS Navigator's `TButton` clicked when
/// the mouse was let go, not when it went down.
#[test]
fn a_mouse_press_reaches_the_same_handler_as_the_keys() {
    let mut tree = Tree::new();
    let (_, button, seen) = listened_button(&mut tree);
    tree.geometry(button).place(0, 0, 8, 2);
    let mut press = MouseClickEvent {
        x: 0,
        y: 0,
        button: MouseButton::Left,
        action: MouseAction::Press,
        ctrl: false,
        alt: false,
        shift: false,
    };
    assert!(awaited(tree.dispatch_mouse(button, &press)));
    assert_eq!(*seen.borrow(), 0);
    assert!(tree.get::<Button>(button).unwrap().is_down());
    press.action = MouseAction::Release;
    assert!(awaited(tree.dispatch_mouse(button, &press)));
    assert_eq!(*seen.borrow(), 1);
}

/// Why an alias to a widget is not needed: a container catches what its
/// children emit without reaching through them to connect anything.
/// Python calls `press()` directly; a Rust component's methods take its id
/// and the tree, so the press goes in by its key.
#[test]
fn a_click_bubbles_to_an_ancestor_that_never_named_the_button() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, sized(40, 10));
    let boxed = tree.insert_child(root, Container, sized(40, 10));
    let button = Button::insert(&mut tree, sized(10, 1));
    tree.add(boxed, button);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = seen.clone();
    tree.set_handler::<ClickEvent, _>(root, move |_tree, event| {
        record.borrow_mut().push(*event);
        handled(true)
    });
    assert!(awaited(tree.dispatch_key(button, &KeyEvent::new("enter"))));
    assert_eq!(*seen.borrow(), [ClickEvent]);
}

/// State is reactive, what happened is an event -- the division the whole
/// mechanism rests on, with the two meeting in one method.
#[test]
fn a_disabled_button_emits_nothing() {
    let mut tree = Tree::new();
    let (_, button, seen) = listened_button(&mut tree);
    tree.geometry(button).disabled.set(true);
    assert!(!awaited(tree.dispatch_key(button, &KeyEvent::new("enter"))));
    assert_eq!(*seen.borrow(), 0);
}

/// Through the base the derived component embeds -- the case Python's
/// four-deep merged MRO stands for here.
#[test]
fn a_derived_component_keeps_the_event_its_base_emits() {
    let mut tree = Tree::new();
    let button = Button::insert(&mut tree, sized(20, 4));
    let declared = emitted(tree.get::<Button>(button).unwrap());
    assert_eq!(
        declared.into_iter().collect::<Vec<_>>(),
        [EventType::of::<ClickEvent>()]
    );
    let id = Dialog::insert(&mut tree, sized(20, 4));
    assert_eq!(
        tree.geometry(id).type_names(),
        ["Dialog", "Modal", "Component"]
    );
}

// -- a child's event reaches the hand-written half -------------------------
//
// `Dialog` has four buttons in it and never asks which one spoke: the
// generated half wires each id'd child to an `on_<id>_<event>` method, so the
// question is answered by the time `dialog.rs` runs.  Python calls
// `dialog.ok.press()`; a Rust component's methods take its id and the tree,
// so the press goes in by its key, which calls the same `press`.

fn dialog(tree: &mut Tree) -> WidgetId {
    let id = Dialog::insert(tree, sized(40, 6));
    tree.set_root(Some(id));
    id
}

fn press(tree: &mut Tree, button: WidgetId) -> bool {
    awaited(tree.dispatch_key(button, &KeyEvent::new("enter")))
}

/// `ok` raises a ClickEvent and `on_ok_click` is what runs.
///
/// The name is composed from the `id:` line and the handler navkit derives
/// from the event type -- no registry, and no second naming rule.
#[test]
fn a_child_event_reaches_the_method_its_id_names() {
    let mut tree = Tree::new();
    let id = dialog(&mut tree);
    let ok = tree.get::<Dialog>(id).unwrap().ok;
    assert!(press(&mut tree, ok));
    assert_eq!(
        tree.get::<Dialog>(id).unwrap().result.get().get::<bool>(),
        Some(&true)
    );
}

/// `yes-no-cancel` (`mfYesNoCancel`): OK is captioned *Yes*, and *No* is an
/// answer of its own -- false, where Cancel answers nothing.
#[test]
fn yes_no_cancel_says_yes_and_no_answers_false() {
    let mut tree = Tree::new();
    let id = dialog(&mut tree);
    let (ok, no) = {
        let dialog = tree.get::<Dialog>(id).unwrap();
        assert!(!tree.geometry(dialog.no).visible.get());
        dialog.buttons.set("yes-no-cancel".to_string());
        (dialog.ok, dialog.no)
    };
    assert_eq!(tree.get::<Button>(ok).unwrap().text.get(), "~Y~es");
    assert!(tree.geometry(no).visible.get());
    assert!(press(&mut tree, no));
    assert_eq!(
        tree.get::<Dialog>(id).unwrap().result.get().get::<bool>(),
        Some(&false)
    );
}

/// The property the whole convention rests on.
///
/// `dialog.rs` overrides `on_ok_click` and leaves `on_cancel_click` alone, so
/// the generated stub answers for Cancel, declines, and `emit` walks on to
/// the dialog's own `on_custom_event`.
#[test]
fn an_unoverridden_stub_declines_and_the_click_carries_on() {
    let mut tree = Tree::new();
    let id = dialog(&mut tree);
    let cancel = tree.get::<Dialog>(id).unwrap().cancel;
    assert!(press(&mut tree, cancel));
    assert!(tree.get::<Dialog>(id).unwrap().result.get().is_cancel());
}

/// Implements the generated trait and overrides nothing.
struct Bare;

/// Which is what makes the override work.  Python checks `vars()` of the two
/// classes; here a type that names no method gets the generated stubs, and
/// they decline.
#[test]
fn the_stub_is_on_the_generated_half_and_the_override_on_the_other() {
    let mut tree = Tree::new();
    let id = tree.insert(Container, sized(1, 1));
    let event = ClickEvent;
    assert!(!awaited(Bare.on_ok_click(id, &mut tree, &event)));
    assert!(!awaited(Bare.on_cancel_click(id, &mut tree, &event)));

    let generated = widget_file("dialog", "_nml.rs");
    let handwritten = widget_file("dialog", ".rs");
    assert!(generated.contains("async fn on_cancel_click("));
    assert!(!handwritten.contains("fn on_cancel_click("));
    assert!(generated.contains("async fn on_ok_click("));
    assert!(handwritten.contains("async fn on_ok_click("));
}

impl DialogEvents for Bare {}

/// `info` carries an `on_click:` line, so no stub is generated for it: both
/// would have been assigned onto the same child and one would have won
/// silently.  A missing trait method is a compile error to call, so what is
/// left to check is the source.
#[test]
fn an_explicit_markup_handler_suppresses_the_convention() {
    let generated = widget_file("dialog", "_nml.rs");
    assert!(!generated.contains("fn on_info_"));
    assert!(generated.contains("root.show_info(event).await"));
}

/// `show_info` returns nothing; the generated handler supplies the `true`.
#[test]
fn a_markup_handler_consumes_whatever_its_body_returns() {
    let mut tree = Tree::new();
    let id = dialog(&mut tree);
    let info = tree.get::<Dialog>(id).unwrap().info;
    assert!(press(&mut tree, info));
    let dialog = tree.get::<Dialog>(id).unwrap();
    assert_eq!(dialog.prompt.get(), "Enter accepts, Escape dismisses.");
    assert!(dialog.result.get().is_cancel());
}

/// Python checks every generated `on_*` is a coroutine function.  Here an
/// override of an `async fn` that is not one fails to compile; what is left
/// is that every stub the generated half declares is one.
#[test]
fn every_generated_handler_is_async() {
    let generated = widget_file("dialog", "_nml.rs");
    let handlers: Vec<&str> = generated
        .lines()
        .map(str::trim)
        .filter(|line| line.contains("fn on_"))
        .collect();
    assert!(!handlers.is_empty());
    for line in handlers {
        assert!(line.starts_with("async fn on_"), "{line}");
    }
}

/// The orphan check, run against the shipped component.
///
/// A renamed `id:` would leave an `on_<id>_<event>` in `dialog.rs` that
/// nothing calls -- the method still there, the button silently dead.  In
/// Rust an override of a method the generated trait no longer has is a
/// compile error already; this asserts the shipped pair is consistent, which
/// is the question the generator is specified to ask.
#[test]
fn the_markup_names_every_composed_handler_the_rust_half_defines() {
    let markup = widget_file("dialog", ".nml");
    let ids: Vec<&str> = markup
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("id: "))
        .collect();
    assert_eq!(ids, ["message", "row", "ok", "no", "cancel", "info"]);

    let source = widget_file("dialog", ".rs");
    let composed: Vec<&str> = source
        .split("async fn on_")
        .skip(1)
        .filter_map(|rest| rest.split_once("_click("))
        .map(|(stem, _)| stem)
        .collect();
    assert!(!composed.is_empty(), "the example is supposed to have one");
    for stem in composed {
        assert!(
            ids.contains(&stem),
            "on_{stem}_click names no id in dialog.nml"
        );
    }
}

// -- the part every generated half shares -----------------------------------
//
// Python's `navml/component.py`, a base class; here `navml::component::
// Component`, a trait every generated `<Name>Markup` implements.

/// Only something generated implements it.
fn generated<M: Component>() -> &'static str {
    M::SOURCE
}

/// And a Rust-only component does not, which is the asymmetry: `Component`
/// answers *built from markup*, never *is a component* -- `Spacer` is a
/// component and is not one.  It matters outside Rust too: a type selector
/// matches by name, so `Component { }` is a live `.nss` selector with exactly
/// this membership.
#[test]
fn every_generated_component_shares_the_base() {
    let mut tree = Tree::new();
    for id in [
        Label::insert(&mut tree, Frame::default()),
        Field::insert(&mut tree, Frame::default()),
        Dialog::insert(&mut tree, Frame::default()),
        Modal::insert(&mut tree, Frame::default()),
        Window::insert(&mut tree, Frame::default()),
    ] {
        let names = tree.geometry(id).type_names();
        assert_eq!(names.last(), Some(&"Component"), "{names:?}");
    }
    let spacer = Spacer::insert(&mut tree, Frame::default());
    assert!(!tree.geometry(spacer).type_names().contains(&"Component"));
    let sheet = parse("Component { bg: blue }").unwrap();
    tree.set_stylesheet(sheet);
    let label = Label::insert(&mut tree, Frame::default());
    assert_eq!(tree.geometry(label).style.get().bg, Some(BLUE));
    assert_eq!(tree.geometry(spacer).style.get().bg, DEFAULT_STYLE.bg);
}

/// Provenance had nowhere to live until the base existed.
#[test]
fn the_generated_half_says_which_document_it_came_from() {
    assert_eq!(generated::<DialogMarkup>(), "dialog.nml");
    assert_eq!(generated::<LabelMarkup>(), "label.nml");
    assert_eq!(generated::<FieldMarkup>(), "field.nml");
    assert_eq!(generated::<ButtonMarkup>(), "button.nml");
    assert_eq!(generated::<ModalMarkup>(), "modal.nml");
    assert_eq!(generated::<WindowMarkup>(), "window.nml");
}

/// A component's parameters are the properties it declares.  Python's base
/// peels them out of the constructor's keywords, before `Widget.__init__`
/// joins the tree; here `insert` does not join it, so a property set before
/// `add` is in place before anything mounts -- and the markup's binding
/// follows it.
#[test]
fn a_component_is_handed_what_it_declares_before_it_joins_the_tree() {
    let mut tree = Tree::new();
    let root = tree.insert(Container, sized(40, 10));
    tree.set_root(Some(root));
    let id = Dialog::insert(&mut tree, Frame::default());
    let dialog = tree.get::<Dialog>(id).unwrap();
    dialog.prompt.set("Overwrite?".to_string());
    dialog.modal_width.set(30);
    dialog.modal_height.set(6);
    assert!(!tree.is_mounted(id));
    tree.add(root, id);
    let dialog = tree.get::<Dialog>(id).unwrap();
    assert_eq!(dialog.prompt.get(), "Overwrite?");
    assert_eq!(
        (dialog.geometry.width.get(), dialog.geometry.height.get()),
        (30, 6)
    );
    let message = static_text(&tree, dialog.message);
    assert_eq!(message.text.get(), "Overwrite?"); // the markup binding followed
}

/// The default `Widget::layout` cascades into every child whose size is not
/// bound, which is what a hand-written widget wants and what a generated one
/// must not have -- markup has already said where each child goes.
#[test]
fn the_base_sizes_only_itself() {
    let mut tree = Tree::new();
    let id = Button::insert(&mut tree, Frame::default());
    let button = tree.get::<Button>(id).unwrap();
    Component::layout(&button.markup, 80, 24);
    assert_eq!(
        (button.geometry.width.get(), button.geometry.height.get()),
        (80, 24)
    );
    assert_eq!(tree.geometry(button.caption).height.get(), 1); // its own, from markup

    // And the other half of the rule: a size the markup *bound* is stepped
    // around rather than overwritten, which is what stops a dialog becoming
    // full-screen the moment `overlay` adds it.
    let id = Dialog::insert(&mut tree, Frame::default());
    tree.layout(id, 80, 24);
    let geometry = tree.geometry(id);
    assert_eq!((geometry.width.get(), geometry.height.get()), (50, 10));
}

/// A child block compiles to an `insert(tree, frame)` and nothing else, so a
/// component needing more is what would keep it out of a document.
#[test]
fn a_widget_markup_constructs_needs_nothing_but_the_tree_and_a_frame() {
    let mut tree = Tree::new();
    let ids = [
        Label::insert(&mut tree, Frame::default()),
        Field::insert(&mut tree, Frame::default()),
        Button::insert(&mut tree, Frame::default()),
        Dialog::insert(&mut tree, Frame::default()),
        Modal::insert(&mut tree, Frame::default()),
        Window::insert(&mut tree, Frame::default()),
        StaticText::insert(&mut tree, Frame::default()),
        Spacer::insert(&mut tree, Frame::default()),
    ];
    for id in ids {
        assert!(!tree.geometry(id).type_names().is_empty());
    }
}

/// The directory of the component named `stem` under `widgets`, at any depth:
/// a component may sit in a group directory (`dialog/button`), so it is found
/// by name rather than by a fixed depth -- the directory of that name holding
/// a file of that name, since `dialog/` is a group and `dialog/dialog/` the
/// component.
fn component_directory(widgets: &std::path::Path, stem: &str) -> Option<std::path::PathBuf> {
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(widgets)
        .ok()?
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    entries.sort();
    entries
        .iter()
        .find(|path| {
            path.ends_with(stem)
                && [".rs", ".nml"]
                    .iter()
                    .any(|suffix| path.join(format!("{stem}{suffix}")).exists())
        })
        .cloned()
        .or_else(|| {
            entries
                .iter()
                .find_map(|path| component_directory(path, stem))
        })
}
