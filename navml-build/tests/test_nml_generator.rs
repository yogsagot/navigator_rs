//! Emitting the Rust a document becomes: what the text says.
//!
//! Python's `tests/test_nml_generator.py` runs what it generates; Rust's
//! generated code is compiled, so that half lives in navml's
//! `tests/test_nml_generated.rs`, against documents its build script
//! generated.  What is left here is what only the text can show: the order of
//! the statements, which stubs exist, how a value is spelled, and that it is
//! stable.

use std::path::{Path, PathBuf};

use navml_build::build::compile_document;
use navml_build::generator::MARKER;
use navml_build::resolve::{Resolver, Root};

const SHIPPED: [&str; 6] = [
    "static_text",
    "label",
    "button",
    "modal",
    "window",
    "dialog",
];

fn navml_source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../navml/src")
}

/// One file of a shipped component.
///
/// A component is a directory whose files repeat its name, so every path in
/// here goes through this rather than being spelled out.  A component may sit
/// in a group directory, so it is found by name rather than by a fixed depth.
fn shipped(stem: &str, suffix: &str) -> PathBuf {
    component_directory(&navml_source().join("widgets"), stem)
        .unwrap_or_else(|| panic!("no component {stem}"))
        .join(format!("{stem}{suffix}"))
}

/// Generate one of the documents the repository ships.
fn build(stem: &str) -> String {
    let source = navml_source();
    let resolver = Resolver::new(vec![Root::new(&["crate", "navml"], &source, "crate")]);
    compile_document(&shipped(stem, ".nml"), &resolver).unwrap_or_else(|error| panic!("{error}"))
}

/// Generate one document written inline, in a crate that uses navml.
fn generated(text: &str) -> String {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("panel.nml");
    std::fs::write(&path, text).unwrap();
    let resolver = Resolver::new(vec![
        Root::new(&["navml"], navml_source(), "::navml"),
        Root::new(&["crate"], directory.path(), "crate"),
    ]);
    compile_document(&path, &resolver).unwrap_or_else(|error| panic!("{error}"))
}

/// The lines of `build`'s body, from its signature to its result.
fn body(source: &str) -> Vec<&str> {
    let start = source.find("pub fn build(").unwrap();
    source[start..]
        .lines()
        .take_while(|line| *line != "    }")
        .collect()
}

// -- the documents the repository ships --------------------------------------

#[test]
fn every_shipped_document_generates() {
    for stem in SHIPPED {
        assert!(build(stem).starts_with(&format!("{MARKER}\n")), "{stem}");
    }
}

/// A file rewritten with the same text is a file cargo need not recompile.
#[test]
fn generation_is_stable() {
    assert_eq!(build("dialog"), build("dialog"));
}

#[test]
fn the_generated_half_says_where_it_came_from() {
    for stem in SHIPPED {
        assert!(
            build(stem).contains(&format!("const SOURCE: &'static str = \"{stem}.nml\";")),
            "{stem}"
        );
    }
}

/// `StaticText:` names no base, so only the shared one is listed.  `Label`
/// used to be this example and is now `Label(Control):`, the *other* case.
#[test]
fn a_bare_head_names_only_the_shared_base() {
    assert!(
        build("static_text")
            .contains("TYPE_NAMES: &[&str] = &[\"StaticText\", ::navml::component::TYPE_NAME];")
    );
    assert!(build("label").contains(
        "TYPE_NAMES: &[&str] = &[\"Label\", \"Control\", ::navml::component::TYPE_NAME];"
    ));
}

#[test]
fn a_named_base_is_embedded_and_listed() {
    let source = build("dialog");
    assert!(source.contains("pub base: Modal,"));
    assert!(source.contains("&[\"Dialog\", \"Modal\", ::navml::component::TYPE_NAME]"));
}

/// Only a component with no hand-written half gets the component itself.
#[test]
fn a_markup_only_document_generates_its_component() {
    assert!(build("field").contains("pub struct Field {"));
    assert!(!build("label").contains("pub struct Label {"));
}

// -- the tree it builds ------------------------------------------------------

/// Python's reason holds -- a value may be asked of a sibling named further
/// down -- and Rust adds its own: every binding is a `move` closure over a
/// handle, so every handle exists before the first closure.
#[test]
fn every_widget_is_constructed_before_any_property_is_installed() {
    let source = build("dialog");
    let lines = body(&source);
    let constructions: Vec<usize> = (0..lines.len())
        .filter(|i| lines[*i].contains("::insert(tree"))
        .collect();
    let installs: Vec<usize> = (0..lines.len())
        .filter(|i| lines[*i].contains(".x.set("))
        .collect();
    assert_eq!(constructions.len(), 6); // the message, the row and its four buttons
    assert!(constructions.iter().max() < installs.iter().min());
}

#[test]
fn a_literal_is_set_and_an_expression_bound() {
    let source = build("button");
    assert!(source.contains("_caption_geometry.height.set(1); // button.nml:"));
    assert!(
        source.contains("_caption_geometry.width.bind(move || (geometry.width.get() - 3).max(0));")
    );
    assert!(source.contains("_caption_text.bind(move || text.get());"));
}

/// `parent` in a child block is resolved statically to the component.
#[test]
fn parent_in_a_child_block_is_the_component() {
    assert!(build("field").contains("_caption_text.bind(move || label_text.get());"));
}

// -- what a child's event reaches --------------------------------------------

#[test]
fn a_stub_is_written_for_every_id_and_event() {
    let source = build("dialog");
    assert!(source.contains("pub trait DialogEvents {"));
    assert!(source.contains("async fn on_ok_click("));
    assert!(source.contains("async fn on_cancel_click("));
}

#[test]
fn an_explicit_markup_line_suppresses_the_stub() {
    assert!(!build("dialog").contains("fn on_info_click"));
}

#[test]
fn a_stub_declines() {
    let source = build("dialog");
    let stub = source.split("async fn on_ok_click(").nth(1).unwrap();
    assert!(
        stub.split('}')
            .next()
            .unwrap()
            .contains("false // dialog.nml:")
    );
}

#[test]
fn the_stub_is_wired_to_the_child() {
    assert!(
        build("dialog")
            .contains("<super::Dialog as DialogEvents>::on_ok_click(root, id, tree, event).await")
    );
}

/// A component with no children to handle has no trait at all.
#[test]
fn a_component_with_no_stubs_has_no_trait() {
    assert!(!build("button").contains("trait ButtonEvents"));
}

// -- the declarations --------------------------------------------------------

#[test]
fn a_property_becomes_a_reactive_field() {
    let source = generated("Panel:\n    property text: \"\"\n");
    assert!(source.contains("pub text: ::navkit::reactive::Reactive<::std::string::String>,"));
    assert!(source.contains("Reactive::<::std::string::String>::new(::std::string::String::from(\"\")).named(\"Panel.text\")"));
}

#[test]
fn a_literal_implies_its_type() {
    let source = generated(
        "Panel:\n    property a: 12\n    property b: 1.5\n    property c: true\n    property d: 'x'\n    property e: 7u8\n",
    );
    for (name, type_name) in [
        ("a", "i32"),
        ("b", "f64"),
        ("c", "bool"),
        ("d", "char"),
        ("e", "u8"),
    ] {
        assert!(
            source.contains(&format!(
                "pub {name}: ::navkit::reactive::Reactive<{type_name}>,"
            )),
            "{name}"
        );
    }
}

#[test]
fn a_spelled_type_is_the_field_s() {
    let source = generated("Panel:\n    property entries: Vec<String> = Vec::new()\n");
    assert!(source.contains("pub entries: ::navkit::reactive::Reactive<Vec<String>>,"));
    assert!(source.contains("Reactive::<Vec<String>>::new(Vec::new())"));
}

#[test]
fn a_derived_property_is_a_binding_installed_in_build() {
    let source = generated("Panel:\n    property half: i32 = self.width / 2\n");
    assert!(source.contains("Reactive::<i32>::new(::std::default::Default::default())"));
    assert!(source.contains("half.bind(move || geometry.width.get() / 2);"));
}

/// One attribute read and nothing else is typed by what it reads.
#[test]
fn a_single_read_takes_the_type_it_reads() {
    let source = generated("Panel:\n    property columns: self.width\n");
    assert!(source.contains("pub columns: ::navkit::reactive::Reactive<i32>,"));
}

#[test]
fn a_doc_comment_survives_the_move_into_markup() {
    let source =
        generated("Panel:\n    #: Whether the console is up.\n    property shown: false\n");
    assert!(source.contains("    /// Whether the console is up.\n    pub shown:"));
}

/// A blank line above, so the comment reads as the next field's and not as a
/// trailer on the one before.
#[test]
fn a_doc_comment_is_set_apart_from_the_line_before() {
    let source = generated(
        "Panel:\n    property width_hint: 0\n    #: Whether the console is up.\n    property shown: false\n",
    );
    assert!(source.contains(
        "    pub width_hint: ::navkit::reactive::Reactive<i32>, // panel.nml:2\n\n    /// Whether the console is up.\n"
    ));
}

/// Each doc lands on the item its line becomes, not on the struct's fields.
#[test]
fn a_doc_comment_lands_on_the_item_its_line_becomes() {
    let source = generated(
        "Panel:\n    #: The user said yes.\n    event Accepted\n    #: How listings are drawn.\n    style_property icons: auto | none\n",
    );
    assert!(source.contains("/// The user said yes.\n#[derive("));
    assert!(source.contains("    /// How listings are drawn.\n    pub const ICONS:"));
    let fields = source
        .split("pub struct PanelMarkup")
        .nth(1)
        .unwrap()
        .split('}')
        .next()
        .unwrap();
    assert!(
        !fields.contains("The user said") && !fields.contains("How listings"),
        "{fields}"
    );
}

#[test]
fn a_style_property_is_declared_as_one() {
    let source = generated("Panel:\n    style_property icons: auto | none\n");
    assert!(source.contains(
        "pub const ICONS: ::navkit::stylesheet::StyleProperty = ::navkit::stylesheet::StyleProperty { \
         name: \"icons\", default: ::navkit::stylesheet::PropertyDefault::Keyword(\"auto\"), \
         values: ::std::option::Option::Some(&[\"auto\", \"none\"]) };"
    ));
    assert!(source.contains("PanelMarkup::ICONS.register();"));
}

#[test]
fn a_style_property_read_goes_through_the_geometry() {
    let source = generated(
        "use navml::widgets::dialog::label::Label;\n\n\
         Panel:\n    style_property icons: auto | none\n\n    Label:\n        text: format!(\"{:?}\", parent.icons)\n",
    );
    assert!(
        source.contains("geometry.property(&::navkit::stylesheet::StyleProperty { name: \"icons\"")
    );
}

/// An alias is the target's own cell handle: one cell, so nothing forwards.
#[test]
fn an_alias_is_the_target_s_cell() {
    let source = generated(
        "use navml::widgets::dialog::label::Label;\n\n\
         Panel:\n    alias title: cap.text\n\n    Label:\n        id: cap\n",
    );
    assert!(source.contains("pub title: ::navkit::reactive::Reactive<::std::string::String>,"));
    assert!(source.contains("let title = _cap_text;"));
}

#[test]
fn an_event_declared_in_markup_lands_beside_the_component() {
    let source = generated("Panel:\n    event Accepted\n");
    assert!(source.contains("pub struct Accepted;"));
    assert!(source.contains("impl ::navkit::events::CustomEvent for Accepted {}"));
    assert!(source.contains("::navkit::events::EventType::of::<Accepted>()"));
    assert!(source.contains("fn emits(&self)"));
}

#[test]
fn a_style_block_becomes_one_inline_style() {
    let source = generated("Panel:\n    style:\n        bg: red\n        fg: white\n");
    assert!(source.contains(
        "geometry.inline_style.set(::navkit::stylesheet::Declarations::parse(\"bg: red; fg: white\")"
    ));
}

// -- what the markup handler compiles to -------------------------------------

#[test]
fn a_markup_handler_is_one_async_closure_that_consumes() {
    let source = generated(
        "use navml::widgets::dialog::label::Label;\n\n\
         Panel:\n    Label:\n        id: cap\n        on_key: self.text = event.key.clone()\n",
    );
    assert!(
        source.contains(
            "tree.set_handler::<::navkit::events::KeyEvent, _>(cap, move |_tree, event| {"
        )
    );
    assert!(source.contains("_cap_text.set(event.key.clone());"));
    assert!(source.contains("                true\n"));
}

#[test]
fn a_handler_calling_root_takes_the_component_out_of_the_tree() {
    let source = build("dialog");
    // Lifted, then found: the component may be a derived one embedding it.
    assert!(
        source.contains("if let ::std::option::Option::Some(mut taken) = tree.lift_widget(id) {")
    );
    assert!(source.contains("::navkit::widget::find_mut::<super::Dialog>(&mut *taken)"));
    assert!(source.contains("root.show_info(event).await;"));
}

#[test]
fn a_compound_assignment_reads_and_writes_the_cell() {
    let source = generated(
        "use navml::widgets::dialog::static_text::StaticText;\n\n\
         Panel:\n    property presses: 0\n\n    StaticText:\n        on_mouse_click: root.presses += 1\n",
    );
    assert!(source.contains("presses.set(presses.get() + (1));"));
}

// -- the source map ----------------------------------------------------------

#[test]
fn every_line_reference_points_at_a_real_line() {
    for stem in SHIPPED {
        let document = std::fs::read_to_string(shipped(stem, ".nml")).unwrap();
        let lines: Vec<&str> = document.lines().collect();
        let marker = format!("// {stem}.nml:");
        let generated = build(stem);
        let cited: Vec<usize> = generated
            .split(&marker)
            .skip(1)
            .map(|rest| {
                rest.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap()
            })
            .collect();
        assert!(!cited.is_empty(), "{stem}");
        for number in cited {
            assert!((1..=lines.len()).contains(&number), "{stem}.nml:{number}");
            assert!(!lines[number - 1].trim().is_empty(), "{stem}.nml:{number}");
        }
    }
}

/// So a document may import any name at all and get what it asked for.
#[test]
fn the_generator_s_machinery_binds_no_names() {
    for stem in SHIPPED {
        let source = build(stem);
        for line in source.lines().filter(|line| line.starts_with("use ")) {
            assert!(!line.contains("navkit"), "{stem}: {line}");
        }
    }
}

#[test]
fn a_keys_block_becomes_the_component_s_key_table() {
    let source = generated(
        "use navml::widgets::dialog::commands::{Cancel, Default};\n\n\
         Panel:\n\
         \x20   #: What the panel binds.\n\
         \x20   keys:\n\
         \x20       Escape: Cancel\n\
         \x20       enter: Default\n",
    );
    assert!(source.contains("/// What the panel binds."), "{source}");
    assert!(
        source.contains(
            "(\"escape\", ::std::rc::Rc::new(Cancel) as ::navkit::commands::Binding), // panel.nml:6"
        ),
        "{source}"
    );
    // A markup-only component hands its table to navkit itself.
    assert!(source.contains("fn keys(&self)"), "{source}");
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

/// A Rust-only widget's `Deref` target is its base to markup: `TreeView`
/// has no `framed` of its own, its `ListViewer` does.
#[test]
fn a_rust_only_widget_offers_what_it_derefs_to() {
    let source = generated(
        "use navml::widgets::dialog::tree_view::TreeView;\n\nPanel:\n    TreeView:\n        id: view\n        framed: false\n",
    );
    assert!(source.contains("_view_framed.set(false);"), "{source}");
    assert!(source.contains("on_view_chosen"), "{source}");
}
