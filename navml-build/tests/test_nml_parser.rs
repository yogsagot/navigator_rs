//! Reading a `.nml` document, and refusing one that cannot be read.
//!
//! Python's `tests/test_nml_parser.py`.  The parser is the half of the
//! toolchain that resolves nothing: it answers what a document says about
//! itself and leaves every question needing a live type to the code
//! generator.  So these tests need no widget tree, no application and no
//! components -- a string in, a node graph or a `MarkupError` out.
//!
//! Two things are pinned harder than the rest, because they are the ones a
//! later change could break silently.  The shipped documents under
//! `navml/src/widgets` must parse into exactly the structure the generator
//! is handed, and **every `// button.nml:12` comment it writes must name a
//! line the parser actually found a node at**.  The refusals each assert a line number as
//! well as a message, because a message with the wrong line sends its reader
//! to the wrong place.
//!
//! A Rust `.nml` is written in Rust syntax, so the documents here are: `use`
//! lines where Python's are `from ... import`, and Rust expressions.  Where a
//! Python test asks something only Python's grammar can be wrong about -- a
//! `__future__` import, `class` as a keyword -- it asks the Rust counterpart.

use std::collections::BTreeMap;
use std::path::PathBuf;

use navkit::stylesheet::Value;
use navml_build::MarkupError;
use navml_build::build::compile_document;
use navml_build::parser::{Directive, imports_of, parse, parse_file};
use navml_build::resolve::{Resolver, Root};

const SHIPPED: [&str; 6] = [
    "static_text",
    "label",
    "button",
    "modal",
    "window",
    "dialog",
];

/// One file of a shipped component, `button.nml` being
/// `navml/src/widgets/dialog/button/button.nml`.
///
/// A component is a directory whose files repeat its name, so the paths in
/// here go through this rather than being spelled out.
fn widget(name: &str) -> PathBuf {
    let stem = name.split('.').next().unwrap();
    let widgets = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../navml/src/widgets")
        .canonicalize()
        .unwrap();
    component_directory(&widgets, stem)
        .unwrap_or_else(|| panic!("no component {stem}"))
        .join(name)
}

/// The error `text` raises, for a test that wants to read it.
fn fails(text: &str) -> MarkupError {
    match parse(text, "t.nml") {
        Ok(document) => panic!("parsed when it should not have: {document:?}"),
        Err(error) => error,
    }
}

/// Assert `text` fails at `line` with a message containing `says`.
fn refused(text: &str, line: usize, says: &str) {
    let error = fails(text);
    assert!(
        error.message.contains(says),
        "{error} does not say {says:?}"
    );
    assert_eq!(error.line, line, "{error}");
}

fn read(text: &str) -> navml_build::parser::Document {
    parse(text, "t.nml").unwrap_or_else(|error| panic!("{error}"))
}

// -- the documents the repository ships ---------------------------------------

#[test]
fn every_shipped_document_parses() {
    for component in SHIPPED {
        let document = parse_file(&widget(&format!("{component}.nml")))
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(document.filename, format!("{component}.nml"));
        assert!(!document.root.type_name.is_empty());
    }
}

/// A bare head extends `Widget`; a parenthesised one names what it extends.
#[test]
fn the_root_block_declares_a_component() {
    let static_text = parse_file(&widget("static_text.nml")).unwrap();
    let button = parse_file(&widget("button.nml")).unwrap();
    let dialog = parse_file(&widget("dialog.nml")).unwrap();
    assert_eq!(static_text.root.base, None);
    assert_eq!(button.root.base.as_deref(), Some("Control"));
    assert_eq!(dialog.root.base.as_deref(), Some("Modal"));
}

/// The richest document, against the file hand-written from it: the agreed
/// output, so matching it is the strongest regression available before the
/// generator exists.
#[test]
fn the_dialog_is_read_the_way_its_generated_half_was_written() {
    let document = parse_file(&widget("dialog.nml")).unwrap();
    let names: Vec<&[String]> = document.imports.iter().map(|i| &i.names[..]).collect();
    assert_eq!(
        names,
        [
            &["Cancel", "Default", "SelectNext", "SelectPrevious"][..],
            &["Button"],
            &["HorizontalLayout"],
            &["StaticText"],
            &["Modal"]
        ]
    );
    let keys: Vec<(&str, &str)> = document
        .root
        .keys
        .as_ref()
        .unwrap()
        .bindings
        .iter()
        .map(|binding| (binding.key.as_str(), binding.command.as_str()))
        .collect();
    assert_eq!(
        keys,
        [
            ("escape", "Cancel"),
            ("enter", "Default"),
            ("tab", "SelectNext"),
            ("shift+tab", "SelectPrevious")
        ]
    );
    let declared: Vec<&str> = document
        .root
        .declarations
        .iter()
        .map(|d| d.name())
        .collect();
    assert_eq!(declared, ["buttons", "prompt", "close_on_outside_click"]);
    let ids: Vec<&str> = document.ids().into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, ["message", "row", "ok", "no", "cancel", "info"]);

    let types: Vec<&str> = document
        .root
        .children
        .iter()
        .map(|child| child.type_name.as_str())
        .collect();
    assert_eq!(types, ["StaticText", "HorizontalLayout"]);
    let blocks: BTreeMap<&str, &navml_build::parser::Block> = document.ids().into_iter().collect();
    let row: Vec<&str> = blocks["row"]
        .children
        .iter()
        .map(|child| child.type_name.as_str())
        .collect();
    assert_eq!(row, ["Button"; 4]);
    let message: Vec<(&str, &str)> = blocks["message"]
        .properties
        .iter()
        .map(|p| (p.name.as_str(), p.expression.as_str()))
        .collect();
    assert_eq!(
        message,
        [
            ("x", "2"),
            ("y", "2"),
            ("width", "(parent.width - 4).max(0)"),
            ("height", "(parent.height - 6).max(1)"),
            ("text", "parent.prompt"),
            ("wrap", "true"),
        ]
    );
    // Only `info` carries a handler: the other three reach the hand-written
    // half through the `on_<id>_<event>` convention, which is the
    // generator's to emit and says nothing in the markup.
    let info = &blocks["info"].handlers;
    assert_eq!(info.len(), 1);
    assert_eq!(info[0].name, "on_click");
    assert_eq!(info[0].body, "root.show_info(event).await");
    assert!(
        ["ok", "no", "cancel"]
            .iter()
            .all(|id| blocks[id].handlers.is_empty())
    );
}

/// Every `// x.nml:N` in a generated file names a node, not a blank line.
///
/// The stand-ins were written by hand against the markup, so this is where
/// the parser and the file it will one day replace have to agree.  A block
/// head, a property, a handler, a declaration and an `id:` line are what a
/// reference can point at -- the `id:` line is what a child's wired-up
/// handler is named after, which is why the block carries its own.
#[test]
fn the_generated_half_cites_lines_the_parser_found() {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../navml/src")
        .canonicalize()
        .unwrap();
    let resolver = Resolver::new(vec![Root::new(&["crate", "navml"], &source, "crate")]);
    for component in [
        "field",
        "static_text",
        "label",
        "button",
        "modal",
        "window",
        "dialog",
        "input_line",
        "list_viewer",
        "scroll_bar",
    ] {
        let document = parse_file(&widget(&format!("{component}.nml"))).unwrap();
        let mut found: Vec<usize> = document.imports.iter().map(|i| i.line).collect();
        for block in document.root.walk() {
            found.push(block.line);
            found.extend(block.id_line);
            found.extend(block.properties.iter().map(|p| p.line));
            found.extend(block.handlers.iter().map(|h| h.line));
            found.extend(block.declarations.iter().map(Directive::line));
            if let Some(style) = &block.style {
                found.push(style.line);
                found.extend(style.declarations.iter().map(|d| d.line));
            }
            if let Some(keys) = &block.keys {
                found.push(keys.line);
                found.extend(keys.bindings.iter().map(|b| b.line));
            }
        }

        let generated = compile_document(&widget(&format!("{component}.nml")), &resolver)
            .unwrap_or_else(|error| panic!("{error}"));
        let marker = format!("// {component}.nml:");
        let cited: Vec<usize> = generated
            .split(&marker)
            .skip(1)
            .map(|rest| {
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                digits.parse().unwrap()
            })
            .collect();
        assert!(
            !cited.is_empty(),
            "{component}: the generated half cites no markup at all"
        );
        for line in cited {
            assert!(found.contains(&line), "{component}.nml:{line} is no node");
        }
    }
}

/// What a build orders a cold build by: the edges of the import graph have
/// to be readable before anything has been generated, so this stops at the
/// root block and never looks further.
#[test]
fn imports_of_reads_the_block_without_reading_the_document() {
    let lines = imports_of(&widget("dialog.nml")).unwrap();
    let modules: Vec<&[String]> = lines.iter().map(|line| &line.modules[..]).collect();
    assert_eq!(
        modules,
        [
            ["crate::widgets::dialog::commands"],
            ["crate::widgets::dialog::button"],
            ["crate::widgets::layout::horizontal_layout"],
            ["crate::widgets::dialog::static_text"],
            ["crate::widgets::dialog::modal"]
        ]
    );
    let sources: Vec<&str> = lines.iter().map(|line| line.source.as_str()).collect();
    assert_eq!(
        sources,
        [
            "use crate::widgets::dialog::commands::{Cancel, Default, SelectNext, SelectPrevious};",
            "use crate::widgets::dialog::button::Button;",
            "use crate::widgets::layout::horizontal_layout::HorizontalLayout;",
            "use crate::widgets::dialog::static_text::StaticText;",
            "use crate::widgets::dialog::modal::Modal;"
        ]
    );
}

// -- the import block ---------------------------------------------------------

/// Every form round-trips, because navml invents no grammar here.
#[test]
fn an_import_is_read_with_rusts_own_grammar() {
    let document = read(
        "use navkit;\n\
         use std::path::Path as P;\n\
         use crate::widgets::{self, label};\n\
         use crate::widgets::dialog::label::{Label, Spacer};\n\
         use navkit::reactive::Reactive as _;\n\
         \n\
         Panel:\n",
    );
    let bound: Vec<(String, String)> = document.bound().into_iter().collect();
    let expected: Vec<(String, String)> = [
        ("Label", "crate::widgets::dialog::label"),
        ("P", "std::path"),
        ("Spacer", "crate::widgets::dialog::label"),
        ("label", "crate::widgets"),
        ("navkit", ""),
        ("widgets", "crate::widgets"),
    ]
    .into_iter()
    .map(|(name, module)| (name.to_string(), module.to_string()))
    .collect();
    assert_eq!(bound, expected);
    assert_eq!(
        document.imports[3].modules,
        ["crate::widgets::dialog::label"]
    );
    assert_eq!(document.imports[2].modules, ["crate", "crate::widgets"]);
    assert_eq!(document.imports[0].modules, ["navkit"]);
    assert!(document.imports[4].names.is_empty());
}

/// Each naming its line: a glob makes the bound names unknowable, and the
/// rest would shadow a handler's one argument.  Python's `__future__` refusal
/// has no counterpart; a missing `;` does.
#[test]
fn an_import_that_cannot_be_allowed() {
    for (line, says) in [
        ("use x::*;", "a glob import is refused"),
        ("use x::{y, z::*};", "a glob import is refused"),
        ("use x::event;", "reserved"),
        ("use x::y as event;", "reserved"),
        ("use x::{y, event};", "reserved"),
        ("use x::y", "ends with ';'"),
    ] {
        refused(&format!("{line}\n\nPanel:\n"), 1, says);
    }
}

/// Blocks are made by indentation, so an import inside one means nothing.
#[test]
fn an_import_after_the_root_block() {
    refused(
        "Panel:\n    width: 1\nuse x::y;\n",
        3,
        "before the root block",
    );
}

#[test]
fn an_indented_import() {
    refused("Panel:\n    use x::y;\n", 2, "left margin");
}

// -- lexical rules ------------------------------------------------------------

/// And a value is not, which is what `#rrggbb` costs: a `style:` block is
/// written in the `.nss` value grammar, where a hex colour is a literal.
#[test]
fn a_comment_is_a_hash_and_a_space() {
    let document = read(
        "Panel:\n\
         \x20   # a whole line\n\
         \x20   width: 1  # and a trailing one\n\
         \x20   title: \"# 1\"\n\
         \x20   style:\n\
         \x20       bg: #1e1e2e  # the base\n",
    );
    let values: Vec<(&str, &str)> = document
        .root
        .properties
        .iter()
        .map(|p| (p.name.as_str(), p.expression.as_str()))
        .collect();
    assert_eq!(values, [("width", "1"), ("title", "\"# 1\"")]);
    assert_eq!(document.root.style.unwrap().text(), "bg: #1e1e2e");
}

/// Including a character, a raw string, and a raw string whose body holds a
/// quote.  Python's f-string case is Rust's `format!`.
#[test]
fn a_hash_inside_a_string_is_not_a_comment() {
    for expression in [
        "format!(\"{}#\", d['#'])",
        "r\"# 1\"",
        "r##\"say \"# 1\"##",
        "'#'",
    ] {
        let document = read(&format!("Panel:\n    title: {expression}\n"));
        assert_eq!(document.root.properties[0].expression, expression);
    }
}

/// `#:` above a declaration is the reason it exists, and it is worth carrying
/// over as the generated field's doc comment.
#[test]
fn doc_comments_are_captured_for_the_generator() {
    let document = read(
        "Panel:\n\
         \x20   #: Whether a listing shows a Nerd Font glyph.\n\
         \x20   #: `auto` means whenever the terminal can draw one.\n\
         \x20   style_property icons: auto | none\n\
         \n\
         \x20   #: dropped: a blank line ends the run\n\
         \n\
         \x20   property count: 0\n",
    );
    let [icons, count] = &document.root.declarations[..] else {
        panic!("two declarations");
    };
    assert_eq!(
        icons.doc(),
        [
            "Whether a listing shows a Nerd Font glyph.",
            "`auto` means whenever the terminal can draw one.",
        ]
    );
    assert!(count.doc().is_empty());
}

#[test]
fn a_tab_in_the_indentation() {
    refused("Panel:\n\twidth: 1\n", 2, "tab");
}

/// Continuation inside brackets, and nothing else -- so an indent goes on
/// meaning exactly one thing.
#[test]
fn an_expression_continues_inside_brackets() {
    let document = read(
        "Panel:\n\
         \x20   footer_text: names.join(\n\
         \x20       \", \",\n\
         \x20   )\n\
         \x20   width: 2\n",
    );
    let names: Vec<&str> = document
        .root
        .properties
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["footer_text", "width"]);
    assert_eq!(
        document.root.properties[0].expression,
        "names.join( \", \", )"
    );
    assert_eq!(document.root.properties[0].line, 2);
}

#[test]
fn a_bracket_that_never_closes() {
    refused("Panel:\n    width: max(1,\n", 2, "never ends");
}

/// A Rust string may span lines; a navml line may not, so the generator never
/// has to carry a newline inside a value it cites one line for.
#[test]
fn a_string_that_never_closes() {
    refused("Panel:\n    title: \"open\n", 2, "never closes");
}

// -- blocks -------------------------------------------------------------------

/// A child block constructs a type; the root declares one.
#[test]
fn only_the_root_block_names_a_base() {
    refused(
        "Panel:\n    Label(Widget):\n        x: 1\n",
        2,
        "only the root block",
    );
}

/// `use navml::widgets;` binds `widgets`, so a path head is no use.
#[test]
fn a_base_is_a_single_name() {
    refused(
        "Panel(navml::widgets::Button):\n    x: 1\n",
        1,
        "single name",
    );
}

#[test]
fn a_document_declares_one_component() {
    refused("Panel:\n    x: 1\nOther:\n    x: 1\n", 3, "one component");
}

#[test]
fn a_document_with_no_component() {
    assert!(fails("use x::y;\n").message.contains("declares none"));
}

#[test]
fn an_indent_that_matches_nothing() {
    refused(
        "Panel:\n    Label:\n        x: 1\n  y: 2\n",
        4,
        "unexpected indent",
    );
}

/// A spacer declares no property and is not thereby an error.
#[test]
fn a_widget_with_nothing_to_say_is_legal() {
    let document = read("Panel:\n    Spacer:\n");
    assert_eq!(document.root.children[0].type_name, "Spacer");
}

// -- ids ----------------------------------------------------------------------

#[test]
fn an_id_is_a_name_generated_code_can_carry() {
    let document = read("Panel:\n    Label:\n        id: header\n");
    let ids = document.ids();
    assert_eq!(ids[0].0, "header");
    assert_eq!(ids[0].1.type_name, "Label");
    assert_eq!(document.root.children[0].id_line, Some(3));
}

/// The reserved rows are the ones both of navml's ancestors got wrong, in
/// the same direction.  `class` is Python's keyword; Rust's is `match`.
#[test]
fn an_id_that_cannot_be_one() {
    for (id, says) in [
        ("2left", "Rust identifier"),
        ("match", "keyword"),
        ("parent", "reserved"),
        ("event", "reserved"),
    ] {
        refused(&format!("Panel:\n    Label:\n        id: {id}\n"), 3, says);
    }
}

#[test]
fn two_ids_of_one_name() {
    refused(
        "Panel:\n    Label:\n        id: left\n    Label:\n        id: left\n",
        4,
        "already",
    );
}

#[test]
fn two_ids_on_one_widget() {
    refused(
        "Panel:\n    Label:\n        id: a\n        id: b\n",
        4,
        "second id",
    );
}

/// It is named `root` in every expression in the document already, and a
/// second name for it would be a second way to say the same thing.
#[test]
fn the_root_block_takes_no_id() {
    refused("Panel:\n    id: desktop\n", 2, "root");
}

/// Both become a field of the generated markup struct.  Python's tie is
/// silent -- the declaration wins and the widget is written into a cell --
/// where Rust's would be a duplicate field; either way the line to blame is
/// the markup's.
#[test]
fn an_id_colliding_with_a_declared_property() {
    refused(
        "Panel:\n    property left: 0\n    Label:\n        id: left\n",
        3,
        "field 'left'",
    );
}

// -- declarations -------------------------------------------------------------

#[test]
fn the_four_directives() {
    let document = read(
        "Panel:\n\
         \x20   property console_visible: false\n\
         \x20   style_property icons: auto | none\n\
         \x20   alias title: header.text\n\
         \x20   event SelectionChanged\n\
         \n\
         \x20   Label:\n\
         \x20       id: header\n",
    );
    let declared = &document.root.declarations;
    let Directive::Property(property) = &declared[0] else {
        panic!("a property");
    };
    assert_eq!(property.expression, "false");
    let Directive::StyleProperty(icons) = &declared[1] else {
        panic!("a style property");
    };
    let keyword = |word: &str| Value::Keyword(word.to_string());
    assert_eq!(icons.default, keyword("auto"));
    assert_eq!(icons.values, Some(vec![keyword("auto"), keyword("none")]));
    let Directive::Alias(alias) = &declared[2] else {
        panic!("an alias");
    };
    assert_eq!(
        (alias.target.as_str(), alias.attribute.as_str()),
        ("header", "text")
    );
    let Directive::Event(event) = &declared[3] else {
        panic!("an event");
    };
    assert_eq!(event.name, "SelectionChanged");
}

/// Each becomes a field of the component the root block declares, and every
/// other block is an instance of a type that already exists.
#[test]
fn a_directive_under_a_child_block() {
    for directive in [
        "property x: 1",
        "style_property x: auto",
        "alias x: header.text",
        "event Clicked",
    ] {
        refused(
            &format!("Panel:\n    Label:\n        id: header\n        {directive}\n"),
            4,
            "root block only",
        );
    }
}

/// Never quietly a default: a value is required.
#[test]
fn a_declaration_with_no_value() {
    for line in [
        "property console_visible",
        "alias title",
        "style_property icons",
    ] {
        refused(&format!("Panel:\n    {line}\n"), 2, "value is required");
    }
}

/// Nothing spells a type: the default's own form is it, and `|` narrows.
#[test]
fn a_style_property_narrows_its_default_form() {
    let document = read(
        "Panel:\n\
         \x20   style_property margin: 0\n\
         \x20   style_property indent: 2 | 4 | 8\n\
         \x20   style_property scrollbar: true\n",
    );
    let decoded: Vec<(Value, Option<Vec<Value>>)> = document
        .root
        .declarations
        .iter()
        .map(|declaration| match declaration {
            Directive::StyleProperty(p) => (p.default.clone(), p.values.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        decoded,
        [
            (Value::Number(0), None),
            (
                Value::Number(2),
                Some(vec![Value::Number(2), Value::Number(4), Value::Number(8)])
            ),
            (Value::Flag(true), None),
        ]
    );
}

#[test]
fn a_style_property_whose_alternatives_disagree() {
    refused(
        "Panel:\n    style_property indent: 2 | wide\n",
        2,
        "same kind",
    );
}

/// There is no sheet loaded when a component is compiled, so a default that
/// needed one would be a different mechanism wearing the same syntax.
#[test]
fn a_style_property_cannot_read_a_variable() {
    refused("Panel:\n    style_property icons: $icons\n", 2, "variable");
}

/// Chaining is how reach goes further, and each hop is then a declaration the
/// component in the middle made.
#[test]
fn an_alias_is_one_property_deep() {
    refused(
        "Panel:\n    alias title: header.child.text\n",
        2,
        "one property deep",
    );
}

#[test]
fn an_alias_naming_no_id() {
    refused("Panel:\n    alias title: header.text\n", 2, "not one");
}

#[test]
fn an_alias_naming_a_reserved_word() {
    refused(
        "Panel:\n    alias title: parent.width\n",
        2,
        "declared in this document",
    );
}

/// Markup says what a component emits, Rust says what it emits about.
#[test]
fn an_event_carries_no_value() {
    refused("Panel:\n    event ClickEvent: 1\n", 2, "carries no value");
}

/// A declared event is a name of the generated module, where the document's
/// own imports land too.
#[test]
fn an_event_that_collides_with_an_import() {
    refused(
        "use x::ClickEvent;\n\nPanel:\n    event ClickEvent\n",
        4,
        "already imported",
    );
}

// -- handlers -----------------------------------------------------------------

#[test]
fn a_handler_is_one_line() {
    let document = read("Panel:\n    on_key: root.title.set(event.name())\n");
    let handler = &document.root.handlers[0];
    assert_eq!(
        (handler.name.as_str(), handler.body.as_str()),
        ("on_key", "root.title.set(event.name())")
    );
}

/// Anything longer is a method in the hand-written half, and the message
/// says so rather than leaving the author to find that out.
#[test]
fn a_handler_body_that_is_a_block() {
    refused(
        "Panel:\n    on_key: root.a().await\n        root.b().await\n",
        3,
        ".rs half",
    );
}

#[test]
fn an_indented_line_under_a_property() {
    refused(
        "Panel:\n    width: 1\n        + 2\n",
        3,
        "only inside brackets",
    );
}

#[test]
fn two_handlers_for_one_event_on_one_widget() {
    refused(
        "Panel:\n    on_key: root.a()\n    on_key: root.b()\n",
        3,
        "second 'on_key'",
    );
}

#[test]
fn two_assignments_of_one_property() {
    refused("Panel:\n    width: 1\n    width: 2\n", 3, "second 'width'");
}

// -- the style block ----------------------------------------------------------

/// `$name` is meaningful here and nowhere else in a document: the block is
/// the boundary between two languages, and resolution stays at run time so a
/// theme swap reaches markup-authored styles.
#[test]
fn a_style_block_is_a_stylesheet_fragment() {
    let document = read("Panel:\n    style:\n        bg: $surface\n        fg: white\n");
    let style = document.root.style.unwrap();
    let pairs: Vec<(&str, &str)> = style
        .declarations
        .iter()
        .map(|d| (d.name.as_str(), d.value.as_str()))
        .collect();
    assert_eq!(pairs, [("bg", "$surface"), ("fg", "white")]);
    assert_eq!(style.text(), "bg: $surface; fg: white");
}

#[test]
fn a_style_block_on_a_child() {
    let document = read("Panel:\n    Label:\n        style:\n            bold: true\n");
    let style = document.root.children[0].style.as_ref().unwrap();
    assert_eq!(style.text(), "bold: true");
}

#[test]
fn a_style_block_that_says_nothing() {
    refused("Panel:\n    style:\n    width: 1\n", 2, "says nothing");
}

#[test]
fn a_style_line_that_is_not_a_declaration() {
    refused("Panel:\n    style:\n        bold\n", 3, "not a declaration");
}

#[test]
fn two_style_blocks_on_one_widget() {
    refused(
        "Panel:\n    style:\n        bold: true\n    style:\n        bg: red\n",
        4,
        "second style block",
    );
}

// -- what a document can be syntactically wrong about -------------------------

/// Asked here rather than left to rustc, so the error names the markup line
/// rather than the generated file's.  Python's case is `parent.width //`; in
/// Rust `//` is a comment, refused below.
#[test]
fn a_property_expression_has_to_be_an_expression() {
    refused(
        "Panel:\n    width: parent.width -\n",
        2,
        "cannot read the value of 'width'",
    );
}

/// What the tokenizer catches, each at the markup line.
#[test]
fn what_an_expression_can_get_wrong_on_its_own() {
    for (expression, says) in [
        ("(1]", "where ')' closes"),
        ("a.b(", "never ends"),
        ("1 + ", "ends with '+'"),
        ("= 2", "starts with '='"),
        ("a; b", "a value is one expression"),
        ("a.", "ends with '.'"),
    ] {
        let error = fails(&format!("Panel:\n    width: {expression}\n"));
        assert!(error.message.contains(says), "{expression}: {error}");
        assert_eq!(error.line, 2);
    }
}

/// What every valid expression the shipped documents use, and a few more,
/// must still pass.
#[test]
fn ordinary_rust_expressions_are_read() {
    for expression in [
        "(parent.width - 2).max(0)",
        "parent.prompt",
        "\"left\"",
        "-1",
        "!root.is_active.get()",
        "|entry| entry.name.clone()",
        "1..",
        "x as u16",
        "vec![1, 2, 3]",
        "Some(&root.path)",
        "if a { 1 } else { 2 }",
        "items.iter().map(|item| { let n = item.len(); n * 2 }).sum::<usize>()",
        "path?",
        "'x'",
        "b\"bytes\"",
        "1.5e3",
    ] {
        let document = read(&format!("Panel:\n    width: {expression}\n"));
        assert_eq!(document.root.properties[0].expression, expression);
    }
}

/// `#` without a space is not navml's comment.  Python's reader drops
/// `#comment` from an expression at the generator's `unparse`; Rust has no
/// such comment, so the text is kept and rustc refuses it at the cited line.
/// The rule earns its keep where the right of a `:` is not Rust: a `style:`
/// block, where `#1e1e2e` is a colour.
#[test]
fn where_the_comment_rule_matters_and_where_it_does_not() {
    let document = read("Panel:\n    width: 1 #comment\n    style:\n        bg: #1e1e2e\n");
    assert_eq!(document.root.properties[0].expression, "1 #comment");
    assert_eq!(document.root.style.unwrap().text(), "bg: #1e1e2e");
}

/// A Rust comment inside a value would swallow whatever the generator writes
/// after it on the same line -- the closing `);`, the `// x.nml:N` citation.
#[test]
fn a_rust_comment_inside_a_value() {
    refused(
        "Panel:\n    width: parent.width // half\n",
        2,
        "comment inside a value",
    );
    refused(
        "Panel:\n    width: 1 /* one */\n",
        2,
        "comment inside a value",
    );
}

/// It compiles into an async handler, so `.await` is read as part of it.
#[test]
fn a_handler_body_may_await() {
    let document = read("Panel:\n    on_key: root.quit().await\n");
    assert_eq!(document.root.handlers[0].body, "root.quit().await");
}

/// One line is one statement; semicolons are two wearing one line.
#[test]
fn a_handler_body_joined_by_semicolons() {
    refused(
        "Panel:\n    on_key: a.set(1); b.set(2)\n",
        2,
        "one statement",
    );
}

#[test]
fn a_declared_property_value_has_to_be_an_expression() {
    refused(
        "Panel:\n    property count: 1 +\n",
        2,
        "cannot read the value of 'count'",
    );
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

// -- the keys block -------------------------------------------------------------

#[test]
fn a_keys_block_is_read_in_canonical_spellings() {
    let document =
        read("Editor:\n    keys:\n        Ctrl+S: Save\n        alt+x: Quit { desktop: true }\n");
    let table = document.root.keys.unwrap();
    assert_eq!(table.line, 2);
    let bindings: Vec<(&str, &str, usize)> = table
        .bindings
        .iter()
        .map(|b| (b.key.as_str(), b.command.as_str(), b.line))
        .collect();
    assert_eq!(
        bindings,
        [
            ("ctrl+s", "Save", 3),
            ("alt+x", "Quit { desktop: true }", 4)
        ]
    );
}

#[test]
fn a_keys_block_that_cannot_mean_anything_is_refused() {
    for (body, message) in [
        ("    keys:\n        cmd+s: Save\n", "not a key"),
        (
            "    keys:\n        f2: Save\n        F2: Quit\n",
            "already bound",
        ),
        ("    keys:\n        f2 Save\n", "not a binding"),
        ("    keys:\n        f2: Save +\n", "asks for"),
        ("    keys:\n", "binds nothing"),
        (
            "    keys:\n        f2: Save\n    keys:\n        f3: Save\n",
            "second keys",
        ),
        (
            "    Label:\n        keys:\n            f2: Save\n",
            "root block only",
        ),
    ] {
        let error = fails(&format!("Editor:\n{body}"));
        assert!(error.message.contains(message), "{body:?}: {error}");
    }
}
