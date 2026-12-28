//! Model documents: a `.nml` whose root is a table rather than a widget.
//! Python's `navml/model.py`.
//!
//! A document whose root block declares `field` lines is a *model*.  Its
//! root extends [`navkit::database::Model`], and instead of children it says
//! what one row of a table holds:
//!
//! ```text
//! use navkit::database::Model;
//!
//! #: One remembered input-line string.
//! HistoryEntry(Model):
//!     table: "history"
//!     field list_id: String
//!     field text: String
//!     field pinned: bool = false
//!     unique entry: list_id, text
//! ```
//!
//! This module is the whole toolchain for one, beside the widget one rather
//! than woven through it, because almost nothing carries over: there is no
//! tree to construct, no expression to bind and no handler to wire.  What
//! does carry over is the import block, copied verbatim, the `// file.nml:12`
//! source map, and the hand-written half beside it, which `include!`s the
//! generated struct and adds methods to it.
//!
//! **The build computes the schema; the run time only compares it.**  The
//! generated `impl Model` carries the fields, the statements that make the
//! table ([`navkit::database::ddl_for`]) and their fingerprint
//! ([`navkit::database::fingerprint`]) as literals, so opening a database
//! never derives anything.
//!
//! A field's type is a Rust type here, where Python's is a Python one:
//! `String`, `i64`, `f64`, `bool`, `Vec<u8>`, `SystemTime` and `PathBuf`
//! ([`navkit::database::KINDS`]), the last two imported, and `Option<..>`
//! around one for Python's `| None`.  Python's check that a base model has no
//! table yet has no counterpart: a Rust model's base is the trait itself.

use navkit::database::{Field, Index, KINDS, Kind, Literal, ddl_for, fingerprint};

use crate::errors::MarkupError;
use crate::generator::{Coder, MARKER};
use crate::parser::{Directive, Document, FieldDecl, FieldLiteral, IndexDecl, read_literal};

/// The root-block properties a model document may set, and nothing else.
const PROPERTIES: [&str; 2] = ["dropped", "table"];

/// The paths a model's base may be imported from.
const MODEL_PATHS: [&str; 2] = ["navkit::database::Model", "::navkit::database::Model"];

/// The kinds a document has to import the type of: the rest are in the
/// prelude or built in.
const IMPORTED: [Kind; 2] = [Kind::DateTime, Kind::Path];

/// Whether `document` declares a table: its root has a `field` line.
pub fn is_model(document: &Document) -> bool {
    document
        .root
        .declarations
        .iter()
        .any(|directive| matches!(directive, Directive::Field(_)))
}

/// A literal as a column stores it, owned.
#[derive(Debug, Clone, PartialEq)]
pub enum Stored {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Stored {
    fn literal(&self) -> Literal<'_> {
        match self {
            Stored::Null => Literal::Null,
            Stored::Integer(number) => Literal::Integer(*number),
            Stored::Real(number) => Literal::Real(*number),
            Stored::Text(text) => Literal::Text(text),
            Stored::Blob(bytes) => Literal::Blob(bytes),
        }
    }
}

/// One `field` line, its type known and its default decided.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelField {
    pub declaration: FieldDecl,
    pub kind: Kind,
    pub default: Stored,
}

/// A model document, everything checked and its DDL computed.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedModel {
    pub document: Document,
    pub table: String,
    pub fields: Vec<ModelField>,
    pub indexes: Vec<IndexDecl>,
    pub dropped: Vec<String>,
    pub ddl: Vec<String>,
    pub schema: String,
}

impl ResolvedModel {
    pub fn filename(&self) -> &str {
        &self.document.filename
    }
}

/// Refuse what `document` gets wrong, compute its DDL.
pub fn resolve_model(document: &Document) -> Result<ResolvedModel, MarkupError> {
    let filename = document.filename.as_str();
    let root = &document.root;
    let refuse = |line: usize, message: String| MarkupError::new(message, line, filename);

    let Some(base) = &root.base else {
        return Err(refuse(
            root.line,
            format!("a model extends Model: write '{}(Model):'", root.type_name),
        ));
    };
    let path = document
        .imports
        .iter()
        .flat_map(|line| line.paths.iter())
        .find(|(name, _)| name == base)
        .map(|(_, path)| path.as_str());
    match path {
        None => return Err(refuse(root.line, format!("{base} is not imported"))),
        Some(path) if !MODEL_PATHS.contains(&path) => {
            return Err(refuse(
                root.line,
                format!(
                    "{base} is not a navkit::database::Model, and a document that declares \
                     fields declares a table"
                ),
            ));
        }
        Some(_) => {}
    }
    if let Some(block) = root.children.first() {
        return Err(refuse(
            block.line,
            "a model has fields, not children".into(),
        ));
    }
    if let Some(handler) = root.handlers.first() {
        return Err(refuse(
            handler.line,
            "a model has no handlers; methods go in its .rs half".into(),
        ));
    }
    if let Some(style) = &root.style {
        return Err(refuse(
            style.line,
            "a model paints nothing, so it has no style".into(),
        ));
    }
    if let Some(keys) = &root.keys {
        return Err(refuse(keys.line, "a model binds no keys".into()));
    }
    for declaration in &root.declarations {
        if !matches!(declaration, Directive::Field(_) | Directive::Index(_)) {
            return Err(refuse(
                declaration.line(),
                "a model declares fields and indexes; anything else belongs to a widget".into(),
            ));
        }
    }

    for property in &root.properties {
        if !PROPERTIES.contains(&property.name.as_str()) {
            return Err(refuse(
                property.line,
                format!(
                    "a model says {}, not '{}'",
                    PROPERTIES.join(", "),
                    property.name
                ),
            ));
        }
    }
    let property = |name: &str| {
        root.properties
            .iter()
            .find(|property| property.name == name)
    };
    let mut table = snake(&root.type_name);
    if let Some(property) = property("table") {
        let named = match read_literal(&property.expression) {
            Some(FieldLiteral::Text(text)) if crate::parser::is_identifier(&text) => text,
            _ => {
                return Err(refuse(
                    property.line,
                    "table is a string naming the table: table: \"history\"".into(),
                ));
            }
        };
        if named.starts_with("_navml") {
            return Err(refuse(
                property.line,
                "a table named _navml... is navml's own".into(),
            ));
        }
        table = named;
    }
    let mut dropped = Vec::new();
    if let Some(property) = property("dropped") {
        for part in split_top_level(&property.expression) {
            match read_literal(part) {
                Some(FieldLiteral::Text(text)) => dropped.push(text),
                _ => {
                    return Err(refuse(
                        property.line,
                        "dropped names columns as strings: dropped: \"old\", \"older\"".into(),
                    ));
                }
            }
        }
    }

    let bound = document.bound();
    let mut fields = Vec::new();
    for declaration in &root.declarations {
        if let Directive::Field(declaration) = declaration {
            fields.push(field(declaration, &bound, filename)?);
        }
    }
    let is_field = |name: &str| fields.iter().any(|field| field.declaration.name == name);
    if let Some(field) = fields.iter().find(|field| field.declaration.name == "id") {
        return Err(refuse(
            field.declaration.line,
            "every table has an 'id' key already; a model does not declare it".into(),
        ));
    }
    for name in &dropped {
        if is_field(name) {
            let line = property("dropped").map_or(root.line, |property| property.line);
            return Err(refuse(line, format!("'{name}' is dropped and declared")));
        }
    }

    let mut indexes = Vec::new();
    for declaration in &root.declarations {
        if let Directive::Index(declaration) = declaration {
            for column in &declaration.columns {
                if !is_field(column) && column != "id" {
                    return Err(refuse(
                        declaration.line,
                        format!(
                            "{} covers '{column}', which is not a field",
                            declaration.name
                        ),
                    ));
                }
            }
            indexes.push(declaration.clone());
        }
    }

    let field_list: Vec<Field> = fields
        .iter()
        .map(|field| Field {
            name: &field.declaration.name,
            kind: field.kind,
            default: field.default.literal(),
            null: field.declaration.null,
        })
        .collect();
    let columns: Vec<Vec<&str>> = indexes
        .iter()
        .map(|index| index.columns.iter().map(String::as_str).collect())
        .collect();
    let index_list: Vec<Index> = indexes
        .iter()
        .zip(&columns)
        .map(|(index, columns)| Index {
            name: &index.name,
            columns,
            unique: index.unique,
        })
        .collect();
    let ddl = ddl_for(&table, &field_list, &index_list);
    let dropped_names: Vec<&str> = dropped.iter().map(String::as_str).collect();
    let schema = fingerprint(&ddl, &dropped_names);
    Ok(ResolvedModel {
        document: document.clone(),
        table,
        fields,
        indexes,
        dropped,
        ddl,
        schema,
    })
}

/// A `field` line as the column it declares.
fn field(
    declaration: &FieldDecl,
    bound: &std::collections::BTreeMap<String, String>,
    filename: &str,
) -> Result<ModelField, MarkupError> {
    let line = declaration.line;
    let refuse = |message: String| MarkupError::new(message, line, filename);
    let type_name = declaration.type_name.as_str();
    let spelled = if declaration.null {
        format!("Option<{type_name}>")
    } else {
        type_name.to_string()
    };
    let Some(kind) = Kind::named(type_name) else {
        let known: Vec<&str> = KINDS.iter().map(|(name, _)| *name).collect();
        return Err(refuse(format!(
            "a field holds one of {}, not {type_name}",
            known.join(", ")
        )));
    };
    if IMPORTED.contains(&kind) && !bound.contains_key(type_name) {
        return Err(refuse(format!("{type_name} is not imported")));
    }
    let default = match &declaration.default {
        None if declaration.null => Stored::Null,
        None => match kind.zero() {
            Some(zero) => stored(&zero),
            None => {
                return Err(refuse(format!(
                    "{} needs a default: a {type_name} has no empty value, so write \
                     'Option<{type_name}>'",
                    declaration.name
                )));
            }
        },
        Some(source) => {
            let literal = read_literal(source)
                .ok_or_else(|| refuse(format!("'{source}' is not a literal")))?;
            let inner = match (literal, declaration.null) {
                (FieldLiteral::None, false) => {
                    return Err(refuse(format!(
                        "{} defaults to None, so its type is 'Option<{type_name}>'",
                        declaration.name
                    )));
                }
                (FieldLiteral::None, true) => None,
                (FieldLiteral::Some(inner), true) => Some(*inner),
                (_, true) => {
                    return Err(refuse(format!(
                        "{source} is not a {spelled}: write Some({source})"
                    )));
                }
                (FieldLiteral::Some(_), false) => {
                    return Err(refuse(format!("{source} is not a {spelled}")));
                }
                (literal, false) => Some(literal),
            };
            match inner {
                None => Stored::Null,
                Some(literal) => holds(kind, &literal)
                    .ok_or_else(|| refuse(format!("{source} is not a {type_name}")))?,
            }
        }
    };
    Ok(ModelField {
        declaration: declaration.clone(),
        kind,
        default,
    })
}

fn stored(literal: &Literal) -> Stored {
    match literal {
        Literal::Null => Stored::Null,
        Literal::Integer(number) => Stored::Integer(*number),
        Literal::Real(number) => Stored::Real(*number),
        Literal::Text(text) => Stored::Text(text.to_string()),
        Literal::Blob(bytes) => Stored::Blob(bytes.to_vec()),
    }
}

/// `literal` as a field of `kind` stores it, or `None` when it is not one.
fn holds(kind: Kind, literal: &FieldLiteral) -> Option<Stored> {
    Some(match (kind, literal) {
        (Kind::Text | Kind::Path, FieldLiteral::Text(text)) => Stored::Text(text.clone()),
        (Kind::Integer, FieldLiteral::Integer(number)) => Stored::Integer(*number),
        (Kind::Real, FieldLiteral::Float(number)) => Stored::Real(*number),
        (Kind::Real, FieldLiteral::Integer(number)) => Stored::Real(*number as f64),
        (Kind::Bool, FieldLiteral::Bool(flag)) => Stored::Integer((*flag).into()),
        (Kind::Blob, FieldLiteral::Bytes(bytes)) => Stored::Blob(bytes.clone()),
        _ => return None,
    })
}

/// `source` cut at its top-level commas: the strings of a `dropped` line.
fn split_top_level(source: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, char) in source.char_indices() {
        match char {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted => {
                parts.push(source[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(source[start..].trim());
    parts
}

/// `HistoryEntry` -> `history_entry`: the table a model is named for.
fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (index, char) in chars.iter().enumerate() {
        if char.is_uppercase() && index > 0 && !chars[index - 1].is_uppercase() {
            out.push('_');
        }
        out.extend(char.to_lowercase());
    }
    out
}

// -- what it becomes ------------------------------------------------------------

/// The whole of `<stem>_nml.rs` for a model document.
pub fn generate_model(resolved: &ResolvedModel) -> String {
    let document = &resolved.document;
    let root = &document.root;
    let filename = resolved.filename();
    let name = &root.type_name;
    let base = root.base.as_deref().unwrap_or("Model");
    let database = "::navkit::database";
    let mut coder = Coder::default();

    coder.add(0, MARKER);
    coder.add(0, "//");
    coder.add(
        0,
        format!("// Generated from `{filename}` by navml-build, at every build.  Do not"),
    );
    coder.add(0, "// edit: edit the markup.");
    if !document.imports.is_empty() {
        coder.blank();
        for import in &document.imports {
            coder.cited(0, import.source.clone(), import.line);
        }
    }

    coder.blank();
    write_doc(&mut coder, 0, &root.doc);
    coder.add(0, "#[derive(Debug, Clone, PartialEq)]");
    coder.cited(0, format!("pub struct {name} {{"), root.line);
    coder.add(1, "/// The row's key: `None` until it is saved.");
    coder.add(1, "pub id: Option<i64>,");
    for field in &resolved.fields {
        let declaration = &field.declaration;
        if !declaration.doc.is_empty() {
            coder.blank();
            write_doc(&mut coder, 1, &declaration.doc);
        }
        coder.cited(
            1,
            format!("pub {}: {},", declaration.name, rust_type(declaration)),
            declaration.line,
        );
    }
    coder.add(0, "}");

    coder.blank();
    // Written out whatever the defaults, so it never depends on them all
    // being the types' own.
    coder.add(0, "#[allow(clippy::derivable_impls)]");
    coder.add(0, format!("impl ::std::default::Default for {name} {{"));
    coder.add(1, "fn default() -> Self {");
    coder.add(2, format!("{name} {{"));
    coder.add(3, "id: None,");
    for field in &resolved.fields {
        coder.cited(
            3,
            format!("{}: {},", field.declaration.name, default_expression(field)),
            field.declaration.line,
        );
    }
    coder.add(2, "}");
    coder.add(1, "}");
    coder.add(0, "}");

    coder.blank();
    coder.add(0, format!("impl {base} for {name} {{"));
    coder.add(
        1,
        format!("const TABLE: &'static str = {:?};", resolved.table),
    );
    coder.add(
        1,
        format!("const FIELDS: &'static [{database}::Field<'static>] = &["),
    );
    for field in &resolved.fields {
        coder.cited(
            2,
            format!(
                "{database}::Field {{ name: {:?}, kind: {database}::Kind::{:?}, default: {}, \
                 null: {} }},",
                field.declaration.name,
                field.kind,
                literal_expression(&field.default),
                field.declaration.null
            ),
            field.declaration.line,
        );
    }
    coder.add(1, "];");
    if !resolved.indexes.is_empty() {
        coder.add(
            1,
            format!("const INDEXES: &'static [{database}::Index<'static>] = &["),
        );
        for index in &resolved.indexes {
            coder.cited(
                2,
                format!(
                    "{database}::Index {{ name: {:?}, columns: &{:?}, unique: {} }},",
                    index.name, index.columns, index.unique
                ),
                index.line,
            );
        }
        coder.add(1, "];");
    }
    if !resolved.dropped.is_empty() {
        coder.add(
            1,
            format!(
                "const DROPPED: &'static [&'static str] = &{:?};",
                resolved.dropped
            ),
        );
    }
    coder.blank();
    coder.add(
        1,
        "/// What the table is made from, and the fingerprint `_navml_schema`",
    );
    coder.add(
        1,
        "/// keeps of it: a database whose row matches is never examined.",
    );
    coder.add(1, "fn ddl() -> &'static [&'static str] {");
    coder.add(2, "&[");
    for statement in &resolved.ddl {
        coder.add(3, format!("{statement:?},"));
    }
    coder.add(2, "]");
    coder.add(1, "}");
    coder.blank();
    coder.add(1, "fn schema() -> &'static str {");
    coder.add(2, format!("{:?}", resolved.schema));
    coder.add(1, "}");
    coder.blank();
    coder.add(1, "fn id(&self) -> Option<i64> {");
    coder.add(2, "self.id");
    coder.add(1, "}");
    coder.blank();
    coder.add(1, "fn set_id(&mut self, id: Option<i64>) {");
    coder.add(2, "self.id = id;");
    coder.add(1, "}");
    coder.blank();
    coder.add(
        1,
        format!("fn encode(&self) -> ::std::vec::Vec<{database}::Value> {{"),
    );
    coder.add(2, "::std::vec![");
    for field in &resolved.fields {
        coder.add(
            3,
            format!(
                "{database}::Column::encode(&self.{}),",
                field.declaration.name
            ),
        );
    }
    coder.add(2, "]");
    coder.add(1, "}");
    coder.blank();
    coder.add(
        1,
        format!(
            "fn decode(mut row: {database}::Row) -> ::std::result::Result<Self, \
             {database}::DatabaseError> {{"
        ),
    );
    coder.add(2, format!("::std::result::Result::Ok({name} {{"));
    coder.add(3, "id: row.take()?,");
    for field in &resolved.fields {
        coder.add(3, format!("{}: row.take()?,", field.declaration.name));
    }
    coder.add(2, "})");
    coder.add(1, "}");
    coder.add(0, "}");
    coder.render(filename)
}

fn write_doc(coder: &mut Coder, indent: usize, doc: &[String]) {
    for line in doc {
        if line.is_empty() {
            coder.add(indent, "///");
        } else {
            coder.add(indent, format!("/// {line}"));
        }
    }
}

/// The field's type as the struct spells it: the document's own name, so
/// an imported one is the import's.
fn rust_type(declaration: &FieldDecl) -> String {
    if declaration.null {
        format!("Option<{}>", declaration.type_name)
    } else {
        declaration.type_name.clone()
    }
}

/// What `Default` gives the field.
fn default_expression(field: &ModelField) -> String {
    let value = match (&field.default, field.kind) {
        (Stored::Null, _) => return "None".to_string(),
        (Stored::Text(text), Kind::Path) => format!("::std::path::PathBuf::from({text:?})"),
        (Stored::Text(text), _) if text.is_empty() => "::std::string::String::new()".to_string(),
        (Stored::Text(text), _) => format!("::std::string::String::from({text:?})"),
        (Stored::Integer(number), Kind::Bool) => (*number != 0).to_string(),
        (Stored::Integer(number), _) => number.to_string(),
        (Stored::Real(number), _) => format!("{number:?}"),
        (Stored::Blob(bytes), _) => format!("::std::vec!{bytes:?}"),
    };
    if field.declaration.null {
        format!("Some({value})")
    } else {
        value
    }
}

/// The default as `FIELDS` holds it.
fn literal_expression(value: &Stored) -> String {
    let database = "::navkit::database";
    match value {
        Stored::Null => format!("{database}::Literal::Null"),
        Stored::Integer(number) => format!("{database}::Literal::Integer({number})"),
        Stored::Real(number) => format!("{database}::Literal::Real({number:?})"),
        Stored::Text(text) => format!("{database}::Literal::Text({text:?})"),
        Stored::Blob(bytes) => format!("{database}::Literal::Blob(&{bytes:?})"),
    }
}
