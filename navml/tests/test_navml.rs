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
//! The four components under `navml::widgets` are one per shape: `Spacer` is
//! Rust alone, `Label` is markup alone, `Button` is both, and `FramedButton`
//! is both *and* derived from a component that is itself both.

use navkit::style::{BLUE, DEFAULT_STYLE};
use navkit::stylesheet::parse;
use navkit::{Frame, ScreenBuffer, Surface, Tree, WidgetId};
use navml::widgets::{Button, FramedButton, Label, Spacer};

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

// -- the three shapes are one shape from outside -----------------------------

/// The consumer's line does not know which shape it is looking at.
#[test]
fn every_shape_is_built_the_same_way() {
    type Insert = fn(&mut Tree, Frame) -> WidgetId;
    let shapes: [(&str, Insert); 4] = [
        ("Spacer", Spacer::insert), // Rust alone
        ("Label", Label::insert),   // markup alone
        ("Button", Button::insert), // both
        ("FramedButton", FramedButton::insert),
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
    assert_eq!(tree.geometry(id).type_names(), ["Button"]);
}

/// `build` makes the tree before the hand-written half's next line runs.
#[test]
fn ids_are_live_before_any_hand_written_line_runs() {
    let mut tree = Tree::new();
    let id = Button::with_text(&mut tree, "OK", sized(20, 3));
    let button = tree.get::<Button>(id).unwrap();
    let caption = label(&tree, button.caption);
    assert_eq!(caption.text.get(), "OK"); // the hand-written half set it
    assert_eq!(tree.geometry(button.caption).width.get(), 18); // and the markup's binding followed
}

#[test]
fn a_binding_written_in_markup_keeps_following() {
    let mut tree = Tree::new();
    let id = Button::with_text(&mut tree, "OK", sized(20, 3));
    let button = tree.get::<Button>(id).unwrap();
    button.text.set("Cancel".to_string());
    assert_eq!(label(&tree, button.caption).text.get(), "Cancel");
    button.geometry.width.set(40);
    assert_eq!(tree.geometry(button.caption).width.get(), 38);
}

/// Python's `declarations(Button)` spans both halves; here the component
/// reaches both halves' state, and navkit's, by name.
#[test]
fn both_halves_state_is_the_component_s() {
    let mut tree = Tree::new();
    let id = Button::insert(&mut tree, sized(10, 3));
    let button = tree.get::<Button>(id).unwrap();
    button.text.set("x".to_string()); // declared by the markup half
    button.press(); // declared by the hand-written half
    assert!(button.pressed.get());
    assert_eq!(button.geometry.width.get(), 10); // navkit's
}

// -- derivation -------------------------------------------------------------

#[test]
fn a_component_may_derive_from_a_component() {
    let mut tree = Tree::new();
    let id = FramedButton::insert(&mut tree, sized(10, 4));
    assert_eq!(tree.geometry(id).type_names(), ["FramedButton", "Button"]);
}

/// Each level's tree is built once, the base's first.
#[test]
fn each_half_of_each_level_builds_its_tree_exactly_once() {
    let mut tree = Tree::new();
    let id = FramedButton::with_text(&mut tree, "Save", sized(30, 4));
    let framed = tree.get::<FramedButton>(id).unwrap();
    assert_eq!(tree.children(id), [framed.caption, framed.hint]);
    assert_eq!(label(&tree, framed.caption).text.get(), "Save");
    assert_eq!(label(&tree, framed.hint).text.get(), "[enter]");
}

/// A rule written for the base component still reaches the derived one.
#[test]
fn a_type_selector_reaches_through_the_derivation() {
    let mut tree = Tree::new();
    tree.set_stylesheet(parse("Button { bg: blue }").unwrap());
    let id = FramedButton::insert(&mut tree, sized(10, 4));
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
/// markup's binding, a right-aligned label flush against its edge.
#[test]
fn the_markup_s_tree_is_what_paints() {
    let mut tree = Tree::new();
    let button = Button::with_text(&mut tree, "OK", sized(20, 4));
    assert_eq!(painted(&tree, button)[0], "         OK         ");
    let right = Label::insert(&mut tree, sized(20, 1));
    let widget = tree.get::<Label>(right).unwrap();
    widget.text.set("right".to_string());
    widget.align.set("right".to_string());
    assert_eq!(painted(&tree, right)[0], "               right");
}

/// The frame first, then the base's caption and this level's hint over it,
/// children painting after their parent.  (Python's `FramedButton.render`
/// passes the six frame characters to `draw_box` one by one, which raises at
/// this commit; nothing there painted one.)
#[test]
fn a_framed_button_paints_its_frame_under_both_levels_children() {
    let mut tree = Tree::new();
    let id = FramedButton::with_text(&mut tree, "Save", sized(20, 4));
    assert_eq!(
        painted(&tree, id),
        [
            "┌───────Save───────┐",
            "│           [enter]│",
            "│                  │",
            "└──────────────────┘",
        ]
    );
}

// -- what a document imports, and what the generator supplies ---------------

const MARKUP_HALVES: [&str; 3] = ["label", "button", "framed_button"];

fn widget_file(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/widgets")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The `use` statements a document opens with, which end at its root block.
fn imports_of_markup(source: &str) -> Vec<String> {
    source
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take_while(|line| line.starts_with("use "))
        .map(|line| line.trim().to_string())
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

/// The two halves must not drift while the generator is a stand-in: a
/// document's `use` lines are copied into the generated half verbatim, and
/// those are all the generated half has.
#[test]
fn the_markup_imports_what_its_generated_half_imports() {
    for component in MARKUP_HALVES {
        let markup = imports_of_markup(&widget_file(&format!("{component}.nml")));
        let generated = imports_of_generated(&widget_file(&format!("{component}_nml.rs")));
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
        let generated = widget_file(&format!("{component}_nml.rs"));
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
        let markup = widget_file(&format!("{component}.nml"));
        let lines: Vec<&str> = markup.lines().collect();
        let generated = widget_file(&format!("{component}_nml.rs"));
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

// -- shipping ---------------------------------------------------------------

/// Every generated half ships beside the markup it was generated from.
///
/// Python's `build.sh` checks the staged tree for this.  Here the crate is
/// what ships, and a `.nml` nothing reads at run time is the one file a
/// mistake could drop unnoticed: losing it costs a reader the source of the
/// generated half rather than costing anyone a build.
#[test]
fn every_generated_half_has_its_markup_beside_it() {
    let widgets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/widgets");
    let mut generated = 0;
    for entry in std::fs::read_dir(&widgets).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if let Some(component) = name.strip_suffix("_nml.rs") {
            generated += 1;
            let markup = widgets.join(format!("{component}.nml"));
            assert!(markup.is_file(), "{component} has no {}", markup.display());
        }
    }
    assert_eq!(generated, 3);
}
