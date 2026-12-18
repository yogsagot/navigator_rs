//! Compiling the text right of a `:`.
//!
//! Python's `tests/test_nml_expression.py`: `expression.rs` alone, a string in
//! and a string out.  No document, no widget tree, no imports -- the compiler
//! is told what the widget declares and what ids exist, and is handed a
//! callback that says what each reference becomes.  The callback here spells
//! the references the way Python's emitter does (`_o` the owner, `self` the
//! component), so the expected strings read like Python's.
//!
//! Python's `ast` normalises what it emits (`((e.name for e in ...))`); this
//! compiler splices replacements into the source, so the rest of the text
//! comes back exactly as written.

use std::collections::BTreeSet;

use navml_build::MarkupError;
use navml_build::expression::{
    Compiled, CompiledHandler, Names, Reference, Statement, Subject, compile_expression,
    compile_handler,
};

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// What each reference becomes, in Python's spelling.
fn spell(reference: &Reference) -> Result<String, String> {
    let subject = match &reference.subject {
        Subject::Owner => "_o".to_string(),
        Subject::Root => "self".to_string(),
        Subject::Parent => "_o.parent".to_string(),
        Subject::Id(id) => format!("self.{id}"),
    };
    Ok(match &reference.attribute {
        Some(attribute) => format!("{subject}.{attribute}"),
        None => subject,
    })
}

fn compile(source: &str, own: &[&str], ids: &[&str]) -> Result<Compiled, MarkupError> {
    let (own, ids) = (set(own), set(ids));
    compile_expression(
        source,
        Names {
            own: &own,
            ids: &ids,
        },
        &mut spell,
        1,
        "t.nml",
    )
}

/// The emitted right-hand side of a property line.
fn compiled(source: &str, own: &[&str], ids: &[&str]) -> String {
    compile(source, own, ids).unwrap().expression
}

fn handler(body: &str, own: &[&str], ids: &[&str]) -> CompiledHandler {
    let (own, ids) = (set(own), set(ids));
    compile_handler(
        body,
        Names {
            own: &own,
            ids: &ids,
        },
        &mut spell,
        12,
        "button.nml",
    )
    .unwrap()
}

/// A handler statement, written out the way the emitter's callback spells it.
fn written(compiled: &CompiledHandler) -> String {
    match &compiled.statement {
        Statement::Expression(expression) => expression.expression.clone(),
        Statement::Assign {
            target,
            operator,
            value,
        } => format!("{} {operator} {}", spell(target).unwrap(), value.expression),
    }
}

// -- the resolution table ----------------------------------------------------

#[test]
fn self_is_the_owner() {
    assert_eq!(compiled("self.width / 3", &[], &[]), "_o.width / 3");
}

#[test]
fn root_is_the_component() {
    assert_eq!(compiled("root.left_path", &[], &[]), "self.left_path");
}

#[test]
fn parent_is_resolved_by_the_caller() {
    assert_eq!(
        compiled("parent.width / 2", &[], &[]),
        "_o.parent.width / 2"
    );
}

#[test]
fn a_declared_attribute_is_an_attribute_of_the_owner() {
    assert_eq!(compiled("entries", &["entries"], &[]), "_o.entries");
}

#[test]
fn an_id_is_an_attribute_of_the_component() {
    assert_eq!(compiled("left.width", &[], &["left"]), "self.left.width");
}

#[test]
fn anything_else_is_left_to_the_module() {
    let result = compile("max(0, 3)", &[], &[]).unwrap();
    assert_eq!(result.expression, "max(0, 3)");
    assert!(!result.rewritten);
}

/// So adding an id elsewhere cannot change what an expression already meant.
#[test]
fn the_widget_s_own_property_wins_over_an_id() {
    assert_eq!(compiled("cursor", &["cursor"], &["cursor"]), "_o.cursor");
}

#[test]
fn only_the_leftmost_name_of_a_chain_is_rewritten() {
    assert_eq!(
        compiled("parent.width.count_ones()", &[], &[]),
        "_o.parent.width.count_ones()"
    );
}

/// A name followed by `(` is a function, never an attribute read: Rust has no
/// callable attributes to confuse it with.
#[test]
fn a_call_is_not_an_attribute() {
    assert_eq!(compiled("width(3)", &["width"], &[]), "width(3)");
}

/// A path segment, a field after `.`, a macro and a struct field name are
/// all left alone.
#[test]
fn a_name_in_rust_s_other_positions_is_not_rewritten() {
    assert_eq!(
        compiled(
            "format!(\"{}\", Frame { width: width }.width)",
            &["width"],
            &[]
        ),
        "format!(\"{}\", Frame { width: _o.width }.width)"
    );
    assert_eq!(
        compiled("i32::MAX.min(width)", &["width", "MAX"], &[]),
        "i32::MAX.min(_o.width)"
    );
}

// -- scopes the expression opens itself --------------------------------------

#[test]
fn a_closure_parameter_shadows_a_property() {
    assert_eq!(
        compiled(
            "entries.iter().map(|entries| entries.len()).sum::<usize>()",
            &["entries"],
            &[]
        ),
        "_o.entries.iter().map(|entries| entries.len()).sum::<usize>()"
    );
}

#[test]
fn a_closure_s_scope_ends_with_it() {
    assert_eq!(
        compiled("(|cursor| cursor)(cursor)", &["cursor"], &[]),
        "(|cursor| cursor)(_o.cursor)"
    );
}

/// Python's walrus: a name bound inside the expression is a local.
#[test]
fn a_let_binding_is_a_local() {
    let result = compile("{ let width = 3; width + 1 }", &["width"], &[]).unwrap();
    assert_eq!(result.expression, "{ let width = 3; width + 1 }");
    assert!(!result.rewritten);
}

#[test]
fn a_for_pattern_is_inside_the_loop_s_scope() {
    assert_eq!(
        compiled(
            "{ let mut n = 0; for e in entries { n += e; } n }",
            &["entries", "e"],
            &[]
        ),
        "{ let mut n = 0; for e in _o.entries { n += e; } n }"
    );
}

#[test]
fn a_match_arm_binds_its_pattern() {
    assert_eq!(
        compiled(
            "match cursor { Some(cursor) => cursor, None => 0 }",
            &["cursor"],
            &[]
        ),
        "match _o.cursor { Some(cursor) => cursor, None => 0 }"
    );
}

// -- what the emitter decides by ---------------------------------------------

#[test]
fn a_literal_is_a_literal() {
    let result = compile("0", &[], &[]).unwrap();
    assert_eq!((result.constant, result.rewritten), (true, false));
    assert_eq!(result.expression, "0");
    assert!(compile("-1", &[], &[]).unwrap().constant);
    assert!(compile("\"left\"", &[], &[]).unwrap().constant);
}

/// A value computed once: a declaration stores it, a line sets it.
#[test]
fn an_expression_reading_nothing_is_not_a_binding() {
    let result = compile("Vec::new()", &[], &[]).unwrap();
    assert_eq!((result.constant, result.rewritten), (false, false));
}

#[test]
fn reading_the_component_counts_as_a_read() {
    assert!(compile("root.width", &[], &[]).unwrap().rewritten);
}

// -- handlers ----------------------------------------------------------------

#[test]
fn a_handler_assigns_a_property() {
    let compiled = handler("self.text = event.key.clone()", &["text"], &[]);
    assert_eq!(written(&compiled), "_o.text = event.key.clone()");
}

/// `event` is the one name a handler binds, so it is never an attribute.
#[test]
fn the_event_is_the_one_name_the_handler_binds() {
    let compiled = handler("text = event.key.clone()", &["event", "text"], &[]);
    assert_eq!(written(&compiled), "_o.text = event.key.clone()");
}

#[test]
fn a_handler_body_reaches_the_component_through_root() {
    let compiled = handler("root.show_info(event).await", &[], &[]);
    assert_eq!(written(&compiled), "self.show_info(event).await");
    assert_eq!(
        compiled.calls,
        [(Subject::Root, "show_info".to_string(), true)]
    );
}

#[test]
fn a_call_that_is_not_awaited_says_so() {
    let compiled = handler("root.refresh()", &[], &[]);
    assert_eq!(
        compiled.calls,
        [(Subject::Root, "refresh".to_string(), false)]
    );
}

#[test]
fn a_handler_names_an_id_the_same_way_a_property_does() {
    let compiled = handler("self.text = left.path", &["text"], &["left"]);
    assert_eq!(written(&compiled), "_o.text = self.left.path");
}

#[test]
fn a_compound_assignment_keeps_its_operator() {
    let compiled = handler("cursor += 1", &["cursor"], &[]);
    assert_eq!(written(&compiled), "_o.cursor += 1");
}

#[test]
fn two_statements_are_refused() {
    let (own, ids) = (set(&[]), set(&[]));
    let error = compile_handler(
        "a = 1; b = 2",
        Names {
            own: &own,
            ids: &ids,
        },
        &mut spell,
        12,
        "button.nml",
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "button.nml:12: a handler is one statement"
    );
}

/// A handler has nowhere to keep a variable: the line is installed as a
/// closure, so `let x = ..` would die with it.
#[test]
fn the_left_of_an_assignment_must_be_a_property() {
    let (own, ids) = (set(&[]), set(&[]));
    let error = compile_handler(
        "counter = 1",
        Names {
            own: &own,
            ids: &ids,
        },
        &mut spell,
        3,
        "t.nml",
    )
    .unwrap_err();
    assert!(
        error
            .message
            .starts_with("the left of '=' must be a property"),
        "{error}"
    );
}

// -- failures name the document ----------------------------------------------

#[test]
fn a_refused_reference_names_its_markup_line() {
    let (own, ids) = (set(&[]), set(&[]));
    let mut refuse = |_: &Reference| Err("no such thing".to_string());
    let error = compile_expression(
        "parent.width",
        Names {
            own: &own,
            ids: &ids,
        },
        &mut refuse,
        7,
        "panel.nml",
    )
    .unwrap_err();
    assert_eq!((error.line, error.filename.as_str()), (7, "panel.nml"));
    assert_eq!(error.message, "no such thing");
}
