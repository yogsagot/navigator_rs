//! What a document can only get wrong against the components it names.
//!
//! Python's `tests/test_nml_checks.py`: `resolve.rs` and `checks.rs`.  Every
//! case here parses cleanly and fails only once the types the document names
//! have been read, or the hand-written half beside it.  Each refusal asserts
//! the line as well as the message, the discipline `test_nml_parser.rs` sets.
//!
//! Python imports a throwaway module for a widget the library does not have;
//! here a throwaway *crate directory* holds the document, its `.rs` and any
//! helper module, and the real `navml/src` is the `navml` crate it imports.

use std::path::{Path, PathBuf};

use navml_build::MarkupError;
use navml_build::checks::check;
use navml_build::parser::parse_file;
use navml_build::resolve::{Resolved, Resolver, Root};

const PRELUDE: &str =
    "use navml::widgets::dialog::button::Button;\nuse navml::widgets::dialog::label::Label;\n\n";

/// A crate directory to write documents into.
struct Crate {
    directory: tempfile::TempDir,
}

impl Crate {
    fn new() -> Crate {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("src")).unwrap();
        Crate { directory }
    }

    fn source(&self) -> PathBuf {
        self.directory.path().join("src")
    }

    /// Write `src/<name>`.
    fn write(&self, name: &str, text: &str) -> &Crate {
        std::fs::write(self.source().join(name), text).unwrap();
        self
    }

    fn resolver(&self) -> Resolver {
        let navml = Path::new(env!("CARGO_MANIFEST_DIR")).join("../navml/src");
        Resolver::new(vec![
            Root::new(&["navml"], navml, "::navml"),
            Root::new(&["crate"], self.source(), "crate"),
        ])
    }

    /// Parse, resolve and check `src/panel.nml`.
    fn check(&self, text: &str) -> Result<Resolved, MarkupError> {
        self.write("panel.nml", text);
        let path = self.source().join("panel.nml");
        let resolver = self.resolver();
        let document = parse_file(&path)?;
        let resolved = resolver.resolve(&document, &path)?;
        check(&resolved, &resolver.live())?;
        Ok(resolved)
    }
}

fn checked(text: &str) {
    if let Err(error) = Crate::new().check(text) {
        panic!("{error}");
    }
}

fn refused(text: &str) -> MarkupError {
    refused_with(&Crate::new(), text)
}

fn refused_with(krate: &Crate, text: &str) -> MarkupError {
    match krate.check(text) {
        Ok(_) => panic!("accepted:\n{text}"),
        Err(error) => error,
    }
}

/// `text` beside a hand-written `panel.rs`.
fn with_sibling(text: &str, sibling: &str) -> Result<Resolved, MarkupError> {
    let krate = Crate::new();
    krate.write("panel.rs", sibling);
    krate.check(text)
}

fn refused_beside(text: &str, sibling: &str) -> MarkupError {
    match with_sibling(text, sibling) {
        Ok(_) => panic!("accepted:\n{text}"),
        Err(error) => error,
    }
}

// -- resolving what the document names ---------------------------------------

#[test]
fn a_type_the_document_did_not_import_is_refused() {
    let error = refused("Panel:\n    Label:\n        id: a\n");
    assert_eq!(error.line, 2);
    assert!(error.message.contains("Label is not imported"), "{error}");
    assert!(
        error.message.ends_with("this document imports nothing"),
        "{error}"
    );
}

#[test]
fn something_that_is_not_a_widget_is_refused() {
    let krate = Crate::new();
    krate.write("path.rs", "pub struct Path;\n");
    let error = refused_with(
        &krate,
        "use crate::path::Path;\n\nPanel:\n    Path:\n        id: p\n",
    );
    assert_eq!(error.line, 4);
    assert!(
        error.message.contains("Path is not a widget type"),
        "{error}"
    );
}

/// Every generated component already is one; naming it twice is a mistake
/// about what the base is for.
#[test]
fn the_shared_base_may_not_be_named_as_a_base() {
    let error = refused("use navml::component::Component;\n\nPanel(Component):\n");
    assert!(
        error.message.contains("write a bare Panel: instead"),
        "{error}"
    );
}

/// Rust can say so only for a path it can read; an external crate's is
/// rustc's to refuse.
#[test]
fn an_import_that_does_not_import_names_its_line() {
    let error = refused("use crate::nowhere_at_all::Thing;\n\nPanel:\n");
    assert_eq!(error.line, 1);
    assert!(error.message.contains("nowhere_at_all"), "{error}");
}

#[test]
fn a_type_of_another_crate_is_left_to_rustc() {
    checked("use other_crate::Gauge;\n\nPanel:\n    Gauge:\n        id: g\n        x: 1\n");
}

// -- what the root block declares --------------------------------------------

#[test]
fn a_property_may_not_shadow_the_base() {
    let error = refused("Panel:\n    property width: 0\n");
    assert_eq!(error.line, 2);
    assert!(
        error
            .message
            .contains("width is already an attribute of Component"),
        "{error}"
    );
}

#[test]
fn a_property_may_not_shadow_a_derived_base() {
    let error = refused(&format!(
        "{PRELUDE}Panel(Button):\n    property text: \"\"\n"
    ));
    assert_eq!(error.line, 5);
    assert!(
        error
            .message
            .contains("text is already an attribute of Button"),
        "{error}"
    );
}

#[test]
fn an_id_may_not_shadow_the_base() {
    let error = refused(&format!("{PRELUDE}Panel:\n    Label:\n        id: width\n"));
    assert_eq!(error.line, 6);
    assert!(
        error.message.contains("width is already an attribute"),
        "{error}"
    );
}

/// The generated `build` names its own locals; an id is one too.
#[test]
fn an_id_may_not_take_a_name_the_generated_code_uses() {
    let error = refused(&format!("{PRELUDE}Panel:\n    Label:\n        id: tree\n"));
    assert!(
        error
            .message
            .contains("tree is a name the generated code takes"),
        "{error}"
    );
    let error = refused(&format!("{PRELUDE}Panel:\n    Label:\n        id: _w1\n"));
    assert!(error.message.contains("begins with '_'"), "{error}");
}

#[test]
fn a_style_property_that_disagrees_with_an_existing_one() {
    let error = refused("Panel:\n    style_property border: 3 | 4\n");
    assert_eq!(error.line, 2);
    assert!(
        error.message.contains("already declared, and differently"),
        "{error}"
    );
}

#[test]
fn a_style_property_that_agrees_is_fine() {
    checked("Panel:\n    style_property border: single | ascii | double | round\n");
}

/// A Rust field needs a type, which a literal implies and anything else must
/// spell.
#[test]
fn a_property_whose_type_cannot_be_inferred_is_refused() {
    let error = refused("Panel:\n    property entries: Vec::new()\n");
    assert_eq!(error.line, 2);
    assert!(error.message.contains("cannot be inferred"), "{error}");
    checked("Panel:\n    property entries: Vec<String> = Vec::new()\n");
}

// -- aliases -----------------------------------------------------------------

#[test]
fn an_alias_to_a_plain_attribute_is_refused() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    alias t: cap.markup\n\n    Label:\n        id: cap\n"
    ));
    assert_eq!(error.line, 5);
    assert!(
        error.message.contains("not a reactive attribute of Label"),
        "{error}"
    );
}

#[test]
fn an_alias_to_a_computed_is_refused() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    alias t: cap.effective_stylesheet\n\n    Label:\n        id: cap\n"
    ));
    assert!(error.message.contains("is computed"), "{error}");
}

#[test]
fn an_alias_to_a_reactive_attribute_is_fine() {
    checked(&format!(
        "{PRELUDE}Panel:\n    alias t: cap.text\n\n    Label:\n        id: cap\n"
    ));
}

// -- what a child block constructs -------------------------------------------

const NEEDY: &str = "use navkit::{Frame, Tree, Widget, WidgetId};\n\
    pub struct Needy;\n\
    impl Needy {\n\
        pub fn insert(tree: &mut Tree, path: &str, frame: Frame) -> WidgetId { todo!() }\n\
    }\n\
    impl Widget for Needy {}\n";

#[test]
fn a_widget_with_a_required_argument_cannot_appear() {
    let krate = Crate::new();
    krate.write("needy.rs", NEEDY);
    let error = refused_with(
        &krate,
        "use crate::needy::Needy;\n\nPanel:\n    Needy:\n        id: n\n",
    );
    assert_eq!(error.line, 4);
    assert!(
        error.message.contains("requires path at construction"),
        "{error}"
    );
}

#[test]
fn a_widget_with_no_insert_cannot_appear() {
    let krate = Crate::new();
    krate.write(
        "bare.rs",
        "pub struct Bare;\nimpl navkit::Widget for Bare {}\n",
    );
    let error = refused_with(
        &krate,
        "use crate::bare::Bare;\n\nPanel:\n    Bare:\n        id: n\n",
    );
    assert!(
        error.message.contains("has no insert(tree, frame)"),
        "{error}"
    );
}

// -- what a property line lands on -------------------------------------------

#[test]
fn a_computed_target_is_refused() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    Label:\n        id: a\n        effective_stylesheet: 1\n"
    ));
    assert_eq!(error.line, 7);
    assert!(error.message.contains("is computed"), "{error}");
}

#[test]
fn a_style_property_is_not_assigned() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    Label:\n        id: a\n        border: \"double\"\n"
    ));
    assert!(error.message.contains("authored in a sheet"), "{error}");
}

#[test]
fn a_binding_onto_something_undeclared_is_refused() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    Label:\n        id: a\n        depth: parent.width\n"
    ));
    assert!(error.message.contains("does not declare depth"), "{error}");
}

/// Python stores a literal on any attribute; a Rust struct has the fields it
/// was declared with, so a literal onto nothing is refused too.
#[test]
fn a_literal_onto_nothing_is_refused() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    Label:\n        id: a\n        depth: 3\n"
    ));
    assert!(
        error.message.contains("Label has no attribute depth"),
        "{error}"
    );
}

#[test]
fn a_literal_onto_a_plain_field_is_allowed() {
    let krate = Crate::new();
    krate.write(
        "gauge.rs",
        "use navkit::{Frame, Tree, Widget, WidgetId};\n\
         pub struct Gauge { pub depth: i32 }\n\
         impl Gauge { pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId { todo!() } }\n\
         impl Widget for Gauge {}\n",
    );
    krate
        .check("use crate::gauge::Gauge;\n\nPanel:\n    Gauge:\n        id: a\n        depth: 3\n")
        .unwrap();
    let error = refused_with(
        &krate,
        "use crate::gauge::Gauge;\n\nPanel:\n    Gauge:\n        id: a\n        depth: parent.width\n",
    );
    assert!(
        error.message.contains("does not declare depth reactive"),
        "{error}"
    );
}

// -- the style block ---------------------------------------------------------

#[test]
fn an_unknown_style_property_names_its_line() {
    let error = refused(&format!("{PRELUDE}Panel:\n    style:\n        bgx: red\n"));
    assert_eq!(error.line, 6);
}

#[test]
fn a_variable_survives_to_run_time() {
    checked(&format!(
        "{PRELUDE}Panel:\n    style:\n        bg: $surface\n"
    ));
}

// -- handler lines -----------------------------------------------------------

#[test]
fn a_handler_nothing_raises_is_refused() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    Label:\n        id: a\n        on_bogus: self.text = \"\"\n"
    ));
    assert!(error.message.contains("nothing raises on_bogus"), "{error}");
}

#[test]
fn a_handler_landing_on_a_type_that_implements_it() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    Button:\n        id: b\n        on_key: self.text = \"\"\n"
    ));
    assert!(
        error.message.contains("Button already implements on_key"),
        "{error}"
    );
}

#[test]
fn a_root_handler_landing_on_the_hand_written_half() {
    let error = refused_beside(
        &format!("{PRELUDE}Panel:\n    on_click: root.done()\n"),
        "pub struct Panel;\nimpl Panel {\n    pub async fn on_click(&mut self) {}\n}\n",
    );
    assert!(
        error.message.contains("already implements on_click"),
        "{error}"
    );
}

#[test]
fn a_handler_may_land_on_a_child_that_only_emits() {
    checked(&format!(
        "{PRELUDE}Panel:\n    Button:\n        id: b\n        on_click: self.text = \"\"\n"
    ));
}

// -- the hand-written half ---------------------------------------------------

#[test]
fn awaiting_something_that_is_not_async() {
    let error = refused_beside(
        &format!(
            "{PRELUDE}Panel:\n    Button:\n        id: b\n        on_click: root.done(event).await\n"
        ),
        "pub struct Panel;\nimpl Panel {\n    pub fn done(&mut self, event: &ClickEvent) {}\n}\n",
    );
    assert!(
        error
            .message
            .contains("is not async, so it cannot be awaited"),
        "{error}"
    );
}

#[test]
fn calling_something_async_without_await() {
    let error = refused_beside(
        &format!(
            "{PRELUDE}Panel:\n    Button:\n        id: b\n        on_click: root.done(event)\n"
        ),
        "pub struct Panel;\nimpl Panel {\n    pub async fn done(&mut self, event: &ClickEvent) {}\n}\n",
    );
    assert!(
        error.message.contains("builds a future and drops it"),
        "{error}"
    );
}

#[test]
fn an_event_declared_in_both_halves() {
    let error = refused_beside(
        "Panel:\n    event Accepted\n",
        "use navkit::events::CustomEvent;\n\
         #[derive(Debug)]\npub struct Accepted;\n\
         impl CustomEvent for Accepted {}\n\
         pub struct Panel;\n",
    );
    assert_eq!(error.line, 2);
    assert!(
        error.message.contains("declared in panel.rs too"),
        "{error}"
    );
}

/// What keeps renaming an `id` from silently orphaning its handler.
#[test]
fn a_composed_name_naming_no_id() {
    let error = refused_beside(
        &format!("{PRELUDE}Panel:\n    Button:\n        id: ok\n"),
        "pub struct Panel;\nimpl PanelEvents for Panel {\n    async fn on_cancel_click(&mut self) -> bool { true }\n}\n",
    );
    assert!(
        error
            .message
            .contains("cancel is not an id in this document"),
        "{error}"
    );
}

#[test]
fn a_composed_name_that_does_name_an_id_is_fine() {
    with_sibling(
        &format!("{PRELUDE}Panel:\n    Button:\n        id: ok\n"),
        "pub struct Panel;\nimpl PanelEvents for Panel {\n    async fn on_ok_click(&mut self) -> bool { true }\n}\n",
    )
    .unwrap();
}

/// `on_mouse_click` is an event's handler, not `mouse` plus a click.
#[test]
fn a_handler_of_navkit_s_own_is_not_read_as_composed() {
    with_sibling(
        &format!("{PRELUDE}Panel:\n    Button:\n        id: ok\n"),
        "pub struct Panel;\nimpl Panel {\n    async fn on_mouse_click(&mut self) -> bool { true }\n}\n",
    )
    .unwrap();
}

#[test]
fn a_reactive_the_markup_cannot_see_is_reported() {
    let error = refused_beside(
        "Panel:\n    property enabled: true\n",
        "use navkit::reactive::Reactive;\npub struct Panel {\n    pub enabled: Reactive<bool>,\n}\n",
    );
    assert!(
        error
            .message
            .contains("declares enabled, which this document declares too"),
        "{error}"
    );
}

// -- the keys block -------------------------------------------------------------

/// Python also refuses a value that is not a command (`f2: Button`); here
/// that is rustc's, at the line the generated table cites.
#[test]
fn a_key_table_may_name_only_what_is_imported() {
    let error = refused(
        "use navml::widgets::dialog::commands::Cancel;\n\nPanel:\n    keys:\n        escape: Cancel\n        f2: root.thing\n",
    );
    assert_eq!(error.line, 6);
    assert!(error.message.contains("'root' is not imported"), "{error}");
}

#[test]
fn a_key_table_may_not_name_an_id() {
    let error = refused(&format!(
        "{PRELUDE}Panel:\n    keys:\n        f2: ok\n    Button:\n        id: ok\n"
    ));
    assert!(error.message.contains("'ok' is not imported"), "{error}");
}

#[test]
fn a_key_table_of_commands_passes() {
    checked(
        "use navml::widgets::dialog::commands::{Cancel, Default};\n\nPanel:\n    keys:\n        escape: Cancel\n        enter: Default\n",
    );
}
