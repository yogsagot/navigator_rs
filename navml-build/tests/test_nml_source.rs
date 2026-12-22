//! Reading the hand-written half without compiling it.
//!
//! Python's `tests/test_nml_sibling.py`: `source.rs` alone.  Everything here
//! is about *spelling* -- the module resolves nothing and compiles nothing,
//! which is what lets a build script learn a component's fields, methods and
//! events before rustc has seen any of it.

use std::path::PathBuf;

use navml_build::source::{FieldKind, SourceFile};

/// One file of a shipped component, `button.rs` being
/// `navml/src/widgets/dialog/button/button.rs`: a component is a directory whose
/// files repeat its name.
fn widget(name: &str) -> PathBuf {
    let stem = name.split('.').next().unwrap();
    let widgets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../navml/src/widgets");
    component_directory(&widgets, stem)
        .unwrap_or_else(|| panic!("no component {stem}"))
        .join(name)
}

fn shipped(name: &str) -> SourceFile {
    SourceFile::read(&widget(name)).unwrap().unwrap()
}

fn written(source: &str) -> SourceFile {
    SourceFile::parse(source).unwrap_or_else(|(message, line)| panic!("{line}: {message}"))
}

// -- the shipped components --------------------------------------------------

#[test]
fn the_component_type_is_found_by_name() {
    let source = shipped("button.rs");
    let button = source.component("Button").unwrap();
    assert!(button.is_widget);
    assert_eq!(button.emits, ["ClickEvent"]);
}

/// Which is how `event` declared in both halves is caught.
#[test]
fn an_event_beside_the_component_is_read_too() {
    let source = shipped("button.rs");
    assert!(source.events.contains_key("ClickEvent"));
}

#[test]
fn a_method_says_whether_it_is_async() {
    let source = shipped("dialog.rs");
    let dialog = source.component("Dialog").unwrap();
    assert!(dialog.methods["execute"].is_async);
    assert!(!dialog.methods["close"].is_async);
    assert!(dialog.methods["show_info"].is_async);
    assert!(!dialog.methods["render"].is_async);
    assert!(dialog.methods["on_ok_click"].is_async);
    assert_eq!(
        dialog.methods["on_ok_click"].of_trait.as_deref(),
        Some("DialogEvents")
    );
}

/// The markup cannot see these, so a collision has to be reported.
#[test]
fn a_reactive_declared_in_the_hand_written_half_is_reported() {
    let source = shipped("dialog.rs");
    let dialog = source.component("Dialog").unwrap();
    assert_eq!(dialog.fields["result"].kind, FieldKind::Reactive);
    // The value's type: what a binding reads, and what an alias needs.
    assert_eq!(dialog.fields["result"].type_text, "Answer");
}

#[test]
fn insert_reports_what_it_needs() {
    let button = shipped("button.rs");
    assert_eq!(
        button.component("Button").unwrap().insert.as_deref(),
        Some(&["tree".to_string(), "frame".to_string()][..])
    );
}

#[test]
fn a_component_with_no_hand_written_half_reads_as_nothing() {
    assert!(SourceFile::read(&widget("field.rs")).unwrap().is_none());
}

// -- the shapes it has to get right ------------------------------------------

#[test]
fn the_import_block_is_reported_by_bound_name() {
    let source = written("use std::path;\nuse navkit::widget::{Widget as W, Geometry};\n");
    let names: Vec<&String> = source.imports.keys().collect();
    assert_eq!(names, ["Geometry", "W", "path"]);
    assert_eq!(source.imports["W"].0, "navkit::widget::Widget");
}

#[test]
fn emits_is_read_off_the_widget_impl() {
    let source = written(
        "struct A;\n\
         impl Widget for A {\n\
             fn emits(&self) -> Vec<EventType> {\n\
                 vec![EventType::of::<ClickEvent>(), EventType::of::<events::KeyEvent>()]\n\
             }\n\
         }\n",
    );
    let a = source.component("A").unwrap();
    assert!(a.is_widget);
    assert_eq!(a.emits, ["ClickEvent", "events::KeyEvent"]);
}

#[test]
fn a_reactive_field_is_read_with_its_line() {
    let source = written("pub struct A {\n    pub enabled: Reactive<bool>,\n}\n");
    let field = &source.component("A").unwrap().fields["enabled"];
    assert_eq!((field.kind.clone(), field.line), (FieldKind::Reactive, 2));
}

#[test]
fn a_qualified_reactive_is_read() {
    let source = written("struct A { enabled: navkit::reactive::Computed<bool> }\n");
    assert_eq!(
        source.component("A").unwrap().fields["enabled"].kind,
        FieldKind::Computed
    );
}

#[test]
fn something_that_is_not_a_reactive_is_plain() {
    let source = written("struct A { enabled: Rc<Reactive<bool>> }\n");
    assert_eq!(
        source.component("A").unwrap().fields["enabled"].kind,
        FieldKind::Plain
    );
}

#[test]
fn a_style_property_constant_is_read() {
    let source = written(
        "struct A;\n\
         impl A {\n\
             pub const ICONS: StyleProperty = StyleProperty::keyword(\"icons\", \"auto\", &[\"auto\", \"none\"]);\n\
         }\n",
    );
    let property = &source.component("A").unwrap().style_properties[0];
    assert_eq!(
        (property.key.as_str(), property.constant.as_str()),
        ("icons", "ICONS")
    );
}

/// Only what is declared at the top level is a component.
#[test]
fn a_type_inside_a_function_is_not_a_module_level_one() {
    let source = written("struct A;\nfn f() { struct Inner; }\n");
    let names: Vec<&String> = source.types.keys().collect();
    assert_eq!(names, ["A"]);
}

#[test]
fn a_missing_file_is_one_of_the_three_shapes() {
    let directory = tempfile::tempdir().unwrap();
    assert!(
        SourceFile::read(&directory.path().join("absent.rs"))
            .unwrap()
            .is_none()
    );
}

/// Rust's own complaint is rustc's to make; this one says where reading
/// stopped.
#[test]
fn a_broken_file_is_refused_with_its_line() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("widget.rs");
    std::fs::write(&path, "struct A {\n    x: \"unterminated\n").unwrap();
    let error = SourceFile::read(&path).unwrap_err();
    assert_eq!(error.to_string(), "widget.rs:2: a string that never closes");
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

/// What a Rust-only widget embeds and reads through: its base, to markup.
#[test]
fn a_deref_target_is_read_as_written() {
    let source = shipped("tree_view.rs");
    let view = source.component("TreeView").unwrap();
    assert_eq!(view.deref_target.as_deref(), Some("ListViewer"));
    let plain = written("struct Plain;\nimpl Widget for Plain {}\n");
    assert_eq!(plain.component("Plain").unwrap().deref_target, None);
}
