//! The one database: SQLite, a model per table, and a schema checked only
//! when it changed.  Python's `navkit/database.py`.
//!
//! What Navigator remembers between runs and that is not a setting --
//! input-line histories now, bookmarks and positions later -- lives in one
//! SQLite file, opened once by whoever owns the command line ([`shared`], the
//! thread's one database, as `navml::history::shared` and nav's
//! `settings::shared` are the one store of theirs; Python's process-wide
//! `DATABASE`).  Until something opens a file it is `:memory:`, which is what
//! keeps a test, or an application constructed without `main`, off the disk;
//! and since it is the thread's, every test starts with an empty one.
//!
//! **A model is a type, usually generated.**  A `.nml` document whose root
//! extends [`Model`] declares fields rather than children, and navml-build
//! writes the struct with everything this module needs already computed: the
//! fields, the statements that create the table ([`ddl_for`]) and their
//! fingerprint ([`fingerprint`]).  A handler then talks to the table through
//! the type alone -- `HistoryEntry::filter("list_id", "copy").order("-seq")`
//! -- with no session, engine or connection in sight.
//!
//! **The schema is examined only when it changed.**  Every fingerprint the
//! file has been migrated to is kept in one small table, `_navml_schema`,
//! read whole when the file is opened.  The first time a model touches the
//! database its own fingerprint is compared with that one row; a match costs
//! a map lookup and the model is never asked again on this connection, so a
//! file that is up to date is opened with one `SELECT` and no `PRAGMA
//! table_info` at all.  A mismatch -- a first run, a new field, a newer or
//! older Navigator having been there -- migrates that one table under `BEGIN
//! IMMEDIATE` and records the new fingerprint.
//!
//! **A migration diffs against the live table, not the old fingerprint**
//! ([`migrate`]): a missing table is created, a missing column added, the
//! indexes recreated, and only a column whose definition changed, or one a
//! model names in [`Model::DROPPED`], makes the table be rebuilt.  A column
//! the model does not mention is kept, which is what lets an older Navigator
//! open a newer file.
//!
//! The half that computes a schema -- [`Field`], [`Index`], [`ddl_for`],
//! [`fingerprint`] -- is always compiled, since navml-build runs it on markup
//! without opening anything; the connection, [`Model`] and [`Query`] are
//! behind the opt-in `database` feature, the only part that needs SQLite
//! (`rusqlite`, compiled in).
//!
//! Python stores a `datetime` as its naive `isoformat()`; here a
//! `SystemTime` is written as UTC with its offset ([`iso_utc`]), since
//! everything below the user interface is UTC.

use std::fmt::Write as _;

#[cfg(feature = "database")]
mod table;
#[cfg(feature = "database")]
pub use table::{
    Column, Database, DatabaseError, Model, Query, Row, Value, iso_utc, migrate, parse_iso, shared,
};

/// The table every fingerprint is kept in, one row per model table.
pub const SCHEMA_TABLE: &str = "_navml_schema";

/// The primary key every table has and no model declares.
pub const KEY: &str = "id";

/// How long a writer waits for another process's write to finish, in ms.
pub const BUSY_TIMEOUT: u64 = 2000;

// -- what a column holds ------------------------------------------------------

/// What one field holds: its Rust type and the column that keeps it.
/// Python's `CODECS`, keyed by type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Integer,
    Real,
    Bool,
    Blob,
    DateTime,
    Path,
}

/// Every type a field may hold, as markup spells it.  A type absent here is
/// refused by the build.
pub const KINDS: [(&str, Kind); 7] = [
    ("String", Kind::Text),
    ("i64", Kind::Integer),
    ("f64", Kind::Real),
    ("bool", Kind::Bool),
    ("Vec<u8>", Kind::Blob),
    ("SystemTime", Kind::DateTime),
    ("PathBuf", Kind::Path),
];

impl Kind {
    /// The kind markup's type name stands for.
    pub fn named(name: &str) -> Option<Kind> {
        KINDS
            .iter()
            .find(|(spelled, _)| *spelled == name)
            .map(|(_, kind)| *kind)
    }

    /// The type name markup spells it with.
    pub fn name(self) -> &'static str {
        KINDS
            .iter()
            .find(|(_, kind)| *kind == self)
            .map(|(name, _)| *name)
            .unwrap_or_default()
    }

    /// The column type.
    pub fn sql(self) -> &'static str {
        match self {
            Kind::Text | Kind::DateTime | Kind::Path => "TEXT",
            Kind::Integer | Kind::Bool => "INTEGER",
            Kind::Real => "REAL",
            Kind::Blob => "BLOB",
        }
    }

    /// The default a field of this kind has when it names none, as stored;
    /// `None` for a kind with no natural empty value.  Python's `zero_of`.
    pub fn zero(self) -> Option<Literal<'static>> {
        match self {
            Kind::Text => Some(Literal::Text("")),
            Kind::Integer | Kind::Bool => Some(Literal::Integer(0)),
            Kind::Real => Some(Literal::Real(0.0)),
            Kind::Blob => Some(Literal::Blob(b"")),
            Kind::DateTime | Kind::Path => None,
        }
    }
}

/// A value as a column stores it, borrowed, so a field can be a `const`: a
/// `bool` is already its integer, a path its text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Literal<'a> {
    Null,
    Integer(i64),
    Real(f64),
    Text(&'a str),
    Blob(&'a [u8]),
}

/// One column: its name, what it holds, and its default.
///
/// `null` is whether `None` is a value it may hold (the field is an
/// `Option`); a field that is not nullable is `NOT NULL` with its default as
/// the column's `DEFAULT`, which is what keeps a row inserted by an older
/// model -- one that never heard of this field -- a valid row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Field<'a> {
    pub name: &'a str,
    pub kind: Kind,
    pub default: Literal<'a>,
    pub null: bool,
}

impl Field<'_> {
    /// The column definition, as `CREATE TABLE` and `ADD COLUMN` take it.
    pub fn column(&self) -> String {
        let mut text = format!("{} {}", quote(self.name), self.kind.sql());
        if !self.null {
            text.push_str(" NOT NULL");
        }
        if let Some(default) = literal(&self.default) {
            let _ = write!(text, " DEFAULT {default}");
        }
        text
    }
}

/// `CREATE [UNIQUE] INDEX`: a name of its own, and the columns it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Index<'a> {
    pub name: &'a str,
    pub columns: &'a [&'a str],
    pub unique: bool,
}

// -- the statements a model is made of ----------------------------------------

/// The `CREATE TABLE` statement for `fields`, with the implicit key first.
pub fn create_table(table: &str, fields: &[Field]) -> String {
    let mut columns = vec![format!("{} INTEGER PRIMARY KEY", quote(KEY))];
    columns.extend(fields.iter().map(Field::column));
    format!("CREATE TABLE {} ({})", quote(table), columns.join(", "))
}

pub fn create_index(table: &str, index: &Index) -> String {
    let unique = if index.unique { "UNIQUE " } else { "" };
    let columns: Vec<String> = index.columns.iter().map(|column| quote(column)).collect();
    format!(
        "CREATE {unique}INDEX {} ON {} ({})",
        quote(&index_name(table, index)),
        quote(table),
        columns.join(", ")
    )
}

/// Index names are per database, so each is prefixed with its table's.
pub fn index_name(table: &str, index: &Index) -> String {
    format!("{table}_{}", index.name)
}

/// Every statement that makes `table` from nothing, in order.
///
/// The build calls this to write a model's `ddl()` and a test calls it to
/// make one by hand, so the two can never disagree about what a table is.
pub fn ddl_for(table: &str, fields: &[Field], indexes: &[Index]) -> Vec<String> {
    let mut statements = vec![create_table(table, fields)];
    statements.extend(indexes.iter().map(|index| create_index(table, index)));
    statements
}

/// What `_navml_schema` records for a model: a hash of its statements.
///
/// The dropped columns are in it because they change what a migration does
/// without changing a single statement.
pub fn fingerprint<S: AsRef<str>>(ddl: &[S], dropped: &[&str]) -> String {
    let mut text = ddl
        .iter()
        .map(|statement| statement.as_ref())
        .collect::<Vec<_>>()
        .join("\n");
    if !dropped.is_empty() {
        text.push_str("\n-- dropped: ");
        text.push_str(&dropped.join(", "));
    }
    let mut digest = crate::sha256::hex_digest(text.as_bytes());
    digest.truncate(16);
    digest
}

/// `name` as an SQL identifier.
pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `value` as an SQL literal, for a `DEFAULT` clause, which takes no
/// parameter; `None` for `NULL`, which no clause names.
pub fn literal(value: &Literal) -> Option<String> {
    Some(match value {
        Literal::Null => return None,
        Literal::Integer(number) => number.to_string(),
        Literal::Real(number) => float_repr(*number),
        Literal::Blob(bytes) => {
            let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            format!("X'{hex}'")
        }
        Literal::Text(text) => format!("'{}'", text.replace('\'', "''")),
    })
}

/// A float as Python's `repr` writes it, which the fingerprint hashes:
/// Rust's shortest round trip, with Python's `e+NN` exponent.
pub fn float_repr(number: f64) -> String {
    if number.is_infinite() {
        return if number > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    if number.is_nan() {
        return "nan".to_string();
    }
    let magnitude = number.abs();
    if magnitude != 0.0 && !(1e-4..1e16).contains(&magnitude) {
        let text = format!("{number:e}");
        let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        let (sign, digits) = match exponent.strip_prefix('-') {
            Some(digits) => ('-', digits),
            None => ('+', exponent),
        };
        return format!("{mantissa}e{sign}{digits:0>2}");
    }
    format!("{number:?}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_are_written_as_python_writes_them() {
        for (number, python) in [
            (0.0, "0.0"),
            (1.5, "1.5"),
            (-2.0, "-2.0"),
            (1e16, "1e+16"),
            (1.5e-7, "1.5e-07"),
            (0.0001, "0.0001"),
            (123456789.0, "123456789.0"),
        ] {
            assert_eq!(float_repr(number), python);
        }
    }

    #[test]
    fn the_history_table_has_python_s_fingerprint() {
        // navml/models/history_entry/history_entry_nml.py at 301ea04a8.
        let fields = [
            Field {
                name: "list_id",
                kind: Kind::Text,
                default: Literal::Text(""),
                null: false,
            },
            Field {
                name: "text",
                kind: Kind::Text,
                default: Literal::Text(""),
                null: false,
            },
            Field {
                name: "pinned",
                kind: Kind::Bool,
                default: Literal::Integer(0),
                null: false,
            },
            Field {
                name: "seq",
                kind: Kind::Integer,
                default: Literal::Integer(0),
                null: false,
            },
        ];
        let indexes = [
            Index {
                name: "entry",
                columns: &["list_id", "text"],
                unique: true,
            },
            Index {
                name: "by_list",
                columns: &["list_id", "seq"],
                unique: false,
            },
        ];
        let ddl = ddl_for("history", &fields, &indexes);
        assert_eq!(
            ddl,
            [
                "CREATE TABLE \"history\" (\"id\" INTEGER PRIMARY KEY, \"list_id\" TEXT NOT NULL \
                 DEFAULT '', \"text\" TEXT NOT NULL DEFAULT '', \"pinned\" INTEGER NOT NULL \
                 DEFAULT 0, \"seq\" INTEGER NOT NULL DEFAULT 0)",
                "CREATE UNIQUE INDEX \"history_entry\" ON \"history\" (\"list_id\", \"text\")",
                "CREATE INDEX \"history_by_list\" ON \"history\" (\"list_id\", \"seq\")",
            ]
        );
        assert_eq!(fingerprint(&ddl, &[]), "b1c0f09837ffbc20");
        assert_ne!(fingerprint(&ddl, &["old"]), "b1c0f09837ffbc20");
    }

    #[test]
    fn a_column_says_null_and_default_as_python_does() {
        let blob = Field {
            name: "blob",
            kind: Kind::Blob,
            default: Literal::Blob(b"\x00\xff"),
            null: false,
        };
        assert_eq!(blob.column(), "\"blob\" BLOB NOT NULL DEFAULT X'00ff'");
        let at = Field {
            name: "at",
            kind: Kind::DateTime,
            default: Literal::Null,
            null: true,
        };
        assert_eq!(at.column(), "\"at\" TEXT");
        let quoted = Field {
            name: "a\"b",
            kind: Kind::Text,
            default: Literal::Text("it's"),
            null: false,
        };
        assert_eq!(quoted.column(), "\"a\"\"b\" TEXT NOT NULL DEFAULT 'it''s'");
    }
}
