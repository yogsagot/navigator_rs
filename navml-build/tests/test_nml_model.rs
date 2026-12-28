//! Model documents: a `.nml` whose root is a table.
//!
//! Python's `test_nml_model.py`: the parser's `field`/`index`/`unique`
//! lines and `model`'s checks.  Python's last test builds a model with a
//! hand-written half and imports it; a build script's output cannot be
//! imported by the test that wrote it, so that one is navml's
//! `tests/test_nml_model.rs`, over a fixture its build script generates.

use navml_build::MarkupError;
use navml_build::model::{ResolvedModel, Stored, generate_model, resolve_model};
use navml_build::parser::{Directive, FieldDecl, FieldLiteral, IndexDecl, parse, read_literal};

const HEAD: &str = "use navkit::database::Model;\nuse std::time::SystemTime;\n\n";

fn resolved(body: &str) -> Result<ResolvedModel, MarkupError> {
    let document = parse(&format!("{HEAD}Note(Model):\n{body}"), "note.nml")?;
    resolve_model(&document)
}

fn refused(body: &str) -> String {
    match resolved(body) {
        Ok(_) => panic!("accepted: {body}"),
        Err(error) => error.message,
    }
}

#[test]
fn field_and_index_lines_are_read() {
    let root = parse(
        &format!(
            "{HEAD}Note(Model):\n    field title: String = \"x\"\n    field at: \
             Option<SystemTime>\n    unique by_title: title\n"
        ),
        "note.nml",
    )
    .unwrap()
    .root;
    let [
        Directive::Field(field),
        Directive::Field(nullable),
        Directive::Index(index),
    ] = root.declarations.as_slice()
    else {
        panic!("{:?}", root.declarations);
    };
    assert_eq!(
        *field,
        FieldDecl {
            name: "title".to_string(),
            type_name: "String".to_string(),
            null: false,
            default: Some("\"x\"".to_string()),
            line: 5,
            doc: vec![],
        }
    );
    assert_eq!(
        (
            nullable.type_name.as_str(),
            nullable.null,
            &nullable.default
        ),
        ("SystemTime", true, &None)
    );
    assert_eq!(
        *index,
        IndexDecl {
            name: "by_title".to_string(),
            columns: vec!["title".to_string()],
            unique: true,
            line: 7,
            doc: vec![],
        }
    );
}

#[test]
fn a_line_the_parser_refuses() {
    for line in [
        "    field x: list[int]",
        "    field x: Vec<Vec<u8>>",
        "    field x: String = name",
        "    field x: String =",
        "    index i: a, a",
        "    index i: a, ",
        "    unique u",
    ] {
        let text = format!("{HEAD}Note(Model):\n{line}\n");
        assert!(parse(&text, "note.nml").is_err(), "{line}");
    }
    // A child's model lines belong to no table.
    let text = format!("{HEAD}Note(Model):\n    Child:\n        field x: i64\n");
    let error = parse(&text, "note.nml").unwrap_err();
    assert!(
        error.message.contains("root block only"),
        "{}",
        error.message
    );
}

#[test]
fn two_indexes_of_one_name_are_refused() {
    let text = format!("{HEAD}Note(Model):\n    field n: i64\n    index i: n\n    unique i: n\n");
    let error = parse(&text, "note.nml").unwrap_err();
    assert_eq!(error.line, 7);
    assert!(error.message.contains("already declared on line 6"));
}

#[test]
fn literals_are_read_as_rust_writes_them() {
    for (source, literal) in [
        ("None", FieldLiteral::None),
        ("true", FieldLiteral::Bool(true)),
        ("-12", FieldLiteral::Integer(-12)),
        ("1_000", FieldLiteral::Integer(1000)),
        ("1.5", FieldLiteral::Float(1.5)),
        ("2e3", FieldLiteral::Float(2000.0)),
        (
            "\"a\\\"b\\n\\u{e9}\"",
            FieldLiteral::Text("a\"b\né".to_string()),
        ),
        ("b\"\\x00\\xff\"", FieldLiteral::Bytes(vec![0, 255])),
        (
            "Some(5)",
            FieldLiteral::Some(Box::new(FieldLiteral::Integer(5))),
        ),
    ] {
        assert_eq!(read_literal(source), Some(literal), "{source}");
    }
    for source in ["name", "\"open", "\"\\xff\"", "Some(None)", "1.2.3x", "[1]"] {
        assert_eq!(read_literal(source), None, "{source}");
    }
}

#[test]
fn a_field_without_a_default_takes_its_types_empty_value() {
    let model = resolved(
        "    field title: String\n    field n: i64\n    field at: Option<SystemTime>\n    field \
         blob: Vec<u8>\n    field ratio: f64\n    field done: bool\n",
    )
    .unwrap();
    let defaults: Vec<&Stored> = model.fields.iter().map(|field| &field.default).collect();
    assert_eq!(
        defaults,
        [
            &Stored::Text(String::new()),
            &Stored::Integer(0),
            &Stored::Null,
            &Stored::Blob(vec![]),
            &Stored::Real(0.0),
            &Stored::Integer(0),
        ]
    );
    assert_eq!(model.table, "note");
}

#[test]
fn a_default_is_stored_as_its_column_keeps_it() {
    let model = resolved(
        "    field done: bool = true\n    field ratio: f64 = 2\n    field n: Option<i64> = \
         Some(3)\n    field gone: Option<String> = None\n",
    )
    .unwrap();
    let defaults: Vec<&Stored> = model.fields.iter().map(|field| &field.default).collect();
    assert_eq!(
        defaults,
        [
            &Stored::Integer(1),
            &Stored::Real(2.0),
            &Stored::Integer(3),
            &Stored::Null
        ]
    );
    let generated = generate_model(&model);
    for line in [
        "done: true, // note.nml:5",
        "ratio: 2.0, // note.nml:6",
        "n: Some(3), // note.nml:7",
        "gone: None, // note.nml:8",
        "pub n: Option<i64>, // note.nml:7",
    ] {
        assert!(generated.contains(line), "{line}\n{generated}");
    }
}

#[test]
fn what_a_model_document_cannot_say() {
    for (body, says) in [
        ("    field at: SystemTime\n", "needs a default"),
        ("    field n: i64 = \"x\"\n", "is not a i64"),
        ("    field n: i64 = None\n", "Option<i64>"),
        ("    field n: Option<i64> = 5\n", "write Some(5)"),
        ("    field n: i64 = Some(5)\n", "is not a i64"),
        ("    field d: HashMap\n", "a field holds one of"),
        ("    field p: PathBuf = \"x\"\n", "PathBuf is not imported"),
        ("    field n: i64\n    index i: m\n", "not a field"),
        (
            "    field n: i64\n    property p: 1\n",
            "fields and indexes",
        ),
        ("    field n: i64\n    title: 1\n", "not 'title'"),
        (
            "    field n: i64\n    dropped: \"n\"\n",
            "dropped and declared",
        ),
        (
            "    field n: i64\n    dropped: old\n",
            "dropped names columns",
        ),
        ("    field id: i64\n", "'id' key already"),
        ("    field n: i64\n    table: \"_navml_x\"\n", "navml's own"),
        (
            "    field n: i64\n    table: \"two words\"\n",
            "a string naming",
        ),
        ("    field n: i64\n    Child:\n", "not children"),
        ("    field n: i64\n    on_key: true\n", "no handlers"),
        (
            "    field n: i64\n    style:\n        width: 1\n",
            "no style",
        ),
        (
            "    field n: i64\n    keys:\n        f1: Help\n",
            "binds no keys",
        ),
    ] {
        let message = refused(body);
        assert!(message.contains(says), "{body}: {message}");
    }
}

#[test]
fn a_document_with_fields_has_to_extend_model() {
    let error = resolve_model(
        &parse(
            "use navkit::widget::Widget;\n\nNote(Widget):\n    field n: i64\n",
            "note.nml",
        )
        .unwrap(),
    )
    .unwrap_err();
    assert!(error.message.contains("not a navkit::database::Model"));
    let error =
        resolve_model(&parse("Note:\n    field n: i64\n", "note.nml").unwrap()).unwrap_err();
    assert!(error.message.contains("write 'Note(Model):'"));
    let error =
        resolve_model(&parse("Note(Model):\n    field n: i64\n", "note.nml").unwrap()).unwrap_err();
    assert!(error.message.contains("Model is not imported"));
}

#[test]
fn the_fingerprint_follows_the_schema_and_nothing_else() {
    let one = resolved("    field n: i64\n").unwrap();
    let documented = resolved("    #: A number.\n    field n: i64\n").unwrap();
    let wider = resolved("    field n: i64\n    field m: i64\n").unwrap();
    let dropping = resolved("    field n: i64\n    dropped: \"m\"\n").unwrap();
    assert_eq!(one.schema, documented.schema);
    assert_ne!(one.schema, wider.schema);
    assert_ne!(one.schema, dropping.schema);
    assert_eq!(one.ddl, dropping.ddl);
}

#[test]
fn a_table_is_named_for_its_model() {
    let document = parse(
        "use navkit::database::Model;\n\nHistoryEntry(Model):\n    field n: i64\n",
        "history_entry.nml",
    )
    .unwrap();
    assert_eq!(resolve_model(&document).unwrap().table, "history_entry");
}
