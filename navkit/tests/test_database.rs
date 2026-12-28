//! The database: models, queries, and a schema examined only when it changed.
//!
//! Python's `test_database.py`.  Models here are written by hand with
//! [`model!`], the way the generator would write them, so the run time is
//! tested apart from the markup; navml-build's tests test the markup.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use navkit::database::{
    Column, Database, DatabaseError, Field, Index, Kind, Literal, Model, Row, Value, ddl_for,
    fingerprint, shared,
};

/// A model as the generator writes one, its DDL and fingerprint computed
/// here rather than by the build.
macro_rules! model {
    (
        $name:ident $table:literal {
            $($field:ident: $type:ty = $default:expr => $kind:ident $literal:expr, $null:literal;)*
        }
        indexes $indexes:expr;
        dropped $dropped:expr;
    ) => {
        #[derive(Debug, Clone, PartialEq)]
        struct $name {
            id: Option<i64>,
            $($field: $type,)*
        }

        impl Default for $name {
            fn default() -> Self {
                $name { id: None, $($field: $default,)* }
            }
        }

        impl Model for $name {
            const TABLE: &'static str = $table;
            const FIELDS: &'static [Field<'static>] = &[$(Field {
                name: stringify!($field),
                kind: Kind::$kind,
                default: $literal,
                null: $null,
            },)*];
            const INDEXES: &'static [Index<'static>] = $indexes;
            const DROPPED: &'static [&'static str] = $dropped;

            fn ddl() -> &'static [&'static str] {
                static DDL: OnceLock<Vec<&'static str>> = OnceLock::new();
                DDL.get_or_init(|| {
                    ddl_for(Self::TABLE, Self::FIELDS, Self::INDEXES)
                        .into_iter()
                        .map(|statement| &*statement.leak())
                        .collect()
                })
            }

            fn schema() -> &'static str {
                static SCHEMA: OnceLock<String> = OnceLock::new();
                SCHEMA.get_or_init(|| fingerprint(Self::ddl(), Self::DROPPED))
            }

            fn id(&self) -> Option<i64> {
                self.id
            }

            fn set_id(&mut self, id: Option<i64>) {
                self.id = id;
            }

            fn encode(&self) -> Vec<Value> {
                vec![$(Column::encode(&self.$field),)*]
            }

            fn decode(mut row: Row) -> Result<Self, DatabaseError> {
                Ok($name { id: row.take()?, $($field: row.take()?,)* })
            }
        }
    };
}

const UNIQUE: &[Index<'static>] = &[Index {
    name: "title",
    columns: &["title"],
    unique: true,
}];

model! {
    Note "note" {
        title: String = String::new() => Text Literal::Text(""), false;
        done: bool = false => Bool Literal::Integer(0), false;
    }
    indexes UNIQUE;
    dropped &[];
}

// `Note` without its unique index.
model! {
    Plain "note" {
        title: String = String::new() => Text Literal::Text(""), false;
        done: bool = false => Bool Literal::Integer(0), false;
    }
    indexes &[];
    dropped &[];
}

// `Note` and a field more.
model! {
    Wider "note" {
        title: String = String::new() => Text Literal::Text(""), false;
        done: bool = false => Bool Literal::Integer(0), false;
        rank: i64 = 7 => Integer Literal::Integer(7), false;
    }
    indexes UNIQUE;
    dropped &[];
}

// `Note` with `done` dropped and a `rank` of another type.
model! {
    Retyped "note" {
        title: String = String::new() => Text Literal::Text(""), false;
        rank: f64 = 0.0 => Real Literal::Real(0.0), false;
    }
    indexes UNIQUE;
    dropped &["done"];
}

model! {
    Stamp "stamp" {
        at: Option<SystemTime> = None => DateTime Literal::Null, true;
        place: Option<PathBuf> = None => Path Literal::Null, true;
        blob: Vec<u8> = Vec::new() => Blob Literal::Blob(b""), false;
        ratio: f64 = 0.0 => Real Literal::Real(0.0), false;
    }
    indexes &[];
    dropped &[];
}

// `Wider`, its `rank` changed one way at a time.
model! {
    Nullable "note" {
        title: String = String::new() => Text Literal::Text(""), false;
        done: bool = false => Bool Literal::Integer(0), false;
        rank: Option<i64> = Some(7) => Integer Literal::Integer(7), true;
    }
    indexes UNIQUE;
    dropped &[];
}

model! {
    Defaulted "note" {
        title: String = String::new() => Text Literal::Text(""), false;
        done: bool = false => Bool Literal::Integer(0), false;
        rank: i64 = 9 => Integer Literal::Integer(9), false;
    }
    indexes UNIQUE;
    dropped &[];
}

model! {
    Kinded "note" {
        title: String = String::new() => Text Literal::Text(""), false;
        done: bool = false => Bool Literal::Integer(0), false;
        rank: String = String::new() => Text Literal::Integer(7), false;
    }
    indexes UNIQUE;
    dropped &[];
}

// `Note` with `done` dropped, and nothing said of `rank`.
model! {
    Bare "note" {
        title: String = String::new() => Text Literal::Text(""), false;
    }
    indexes UNIQUE;
    dropped &["done"];
}

// `Note` with an index more and no column more.
const INDEXED: &[Index<'static>] = &[
    Index {
        name: "title",
        columns: &["title"],
        unique: true,
    },
    Index {
        name: "by_done",
        columns: &["done"],
        unique: false,
    },
];

model! {
    Indexed "note" {
        title: String = String::new() => Text Literal::Text(""), false;
        done: bool = false => Bool Literal::Integer(0), false;
    }
    indexes INDEXED;
    dropped &[];
}

fn note(title: &str) -> Note {
    Note {
        title: title.to_string(),
        ..Note::default()
    }
}

/// Every test starts from an empty `:memory:` database, as Python's
/// conftest gives it one; the thread's is that already, said explicitly.
fn fresh() {
    shared().open_in_memory().unwrap();
}

fn open(path: &Path) {
    shared().open(path).unwrap();
}

/// What `database` runs from now on, statement by statement.
fn traced(database: &Database) -> Arc<Mutex<Vec<String>>> {
    let statements = Arc::new(Mutex::new(Vec::new()));
    let sink = statements.clone();
    database
        .trace(Some(Box::new(move |sql: &str| {
            sink.lock().unwrap().push(sql.to_string())
        })))
        .unwrap();
    statements
}

fn titles<M: Model>(rows: Vec<M>, title: impl Fn(&M) -> String) -> Vec<String> {
    rows.iter().map(title).collect()
}

// -- rows and queries -------------------------------------------------------------

#[test]
fn create_get_save_and_delete_a_row() {
    fresh();
    let mut milk = note("milk").create().unwrap();
    assert!(milk.id.is_some() && !milk.done);
    milk.done = true;
    milk.save().unwrap();
    assert_eq!(
        Note::get(&[("title", "milk".into())]).unwrap(),
        Some(milk.clone())
    );
    milk.delete().unwrap();
    assert_eq!(milk.id, None);
    assert_eq!(Note::get(&[("title", "milk".into())]).unwrap(), None);
    assert_eq!(Note::count(&[]).unwrap(), 0);
}

#[test]
fn a_query_filters_orders_limits_and_is_immutable() {
    fresh();
    for title in ["b", "a", "c", "d"] {
        Note {
            done: "ab".contains(title),
            ..note(title)
        }
        .create()
        .unwrap();
    }
    let everything = Note::query();
    let page = everything.clone().order("title").limit(2).offset(1);
    assert_eq!(titles(page.all().unwrap(), |n| n.title.clone()), ["b", "c"]);
    assert_eq!(everything.count().unwrap(), 4);
    assert_eq!(
        Note::filter("done", true)
            .order("-title")
            .values::<String>("title")
            .unwrap(),
        ["b", "a"]
    );
    assert_eq!(
        Note::query()
            .filter_in("title", ["a", "z"])
            .count()
            .unwrap(),
        1
    );
    assert_eq!(
        Note::query()
            .filter_in("title", Vec::<&str>::new())
            .count()
            .unwrap(),
        0
    );
    assert_eq!(Note::filter("title__gt", "b").count().unwrap(), 2);
    assert_eq!(Note::filter("title__ge", "b").count().unwrap(), 3);
    assert_eq!(Note::filter("title__lt", "b").count().unwrap(), 1);
    assert_eq!(Note::filter("title__le", "b").count().unwrap(), 2);
    assert_eq!(Note::filter("title__ne", "b").count().unwrap(), 3);
    assert_eq!(Note::filter("title__like", "%").count().unwrap(), 4);
    // A count of a page counts the page.
    assert_eq!(page.count().unwrap(), 2);
    assert!(Note::filter("title", "d").exists().unwrap());
    assert!(!Note::filter("title", "e").exists().unwrap());
}

#[test]
fn a_query_deletes_and_updates_what_it_selects() {
    fresh();
    for title in ["a", "b", "c", "d"] {
        note(title).create().unwrap();
    }
    assert_eq!(Note::query().order("title").offset(2).delete().unwrap(), 2);
    assert_eq!(
        Note::filter("title", "a")
            .update(&[("done", true.into())])
            .unwrap(),
        1
    );
    let rows: Vec<(String, bool)> = Note::query()
        .order("title")
        .all()
        .unwrap()
        .into_iter()
        .map(|n| (n.title, n.done))
        .collect();
    assert_eq!(rows, [("a".to_string(), true), ("b".to_string(), false)]);
    assert_eq!(Note::delete_where(&[("title", "b".into())]).unwrap(), 1);
    assert_eq!(
        Note::filter("title", "z")
            .update(&[("done", true.into())])
            .unwrap(),
        0
    );
}

#[test]
fn upsert_updates_only_the_fields_it_is_given() {
    fresh();
    Note {
        done: true,
        ..note("milk")
    }
    .create()
    .unwrap();
    let found = Note::upsert(&[("title", "milk".into())]).unwrap();
    assert!(found.done);
    assert_eq!(Note::count(&[]).unwrap(), 1);
    let bread = Note::upsert(&[("title", "bread".into()), ("done", false.into())]).unwrap();
    assert_ne!(bread.id, found.id);
    let again = Note::upsert(&[("title", "milk".into()), ("done", false.into())]).unwrap();
    assert_eq!((again.id, again.done), (found.id, false));
}

#[test]
fn upsert_needs_a_unique_index_its_values_cover() {
    fresh();
    assert!(matches!(
        Plain::upsert(&[("title", "x".into())]),
        Err(DatabaseError::Model(_))
    ));
    assert!(matches!(
        Note::upsert(&[("done", true.into())]),
        Err(DatabaseError::Model(_))
    ));
}

#[test]
fn an_unknown_field_or_operator_is_refused_before_any_sql() {
    fresh();
    let statements = traced(&shared());
    assert!(matches!(
        Note::filter("nope", 1).count(),
        Err(DatabaseError::Model(_))
    ));
    assert!(matches!(
        Note::filter("title__near", "x").count(),
        Err(DatabaseError::Model(_))
    ));
    assert!(matches!(
        Note::query().order("-nope").all(),
        Err(DatabaseError::Model(_))
    ));
    assert!(matches!(
        Note::query().values::<String>("nope"),
        Err(DatabaseError::Model(_))
    ));
    assert!(statements.lock().unwrap().is_empty());
    // Python's `Note(nope=1)` is a TypeError; a Rust struct has no such field
    // to name, which the compiler refuses.
}

#[test]
fn codecs_round_trip_and_none_compares_with_is() {
    fresh();
    let at = UNIX_EPOCH + Duration::from_secs(1_790_944_200);
    Stamp {
        at: Some(at),
        place: Some(PathBuf::from("/tmp")),
        blob: vec![0],
        ratio: 0.5,
        ..Stamp::default()
    }
    .create()
    .unwrap();
    Stamp::default().create().unwrap();
    let row = Stamp::filter("at__ne", None::<SystemTime>)
        .first()
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.at, row.place, row.blob, row.ratio),
        (Some(at), Some(PathBuf::from("/tmp")), vec![0], 0.5)
    );
    assert_eq!(Stamp::filter("at", Value::Null).count().unwrap(), 1);
    // Kept as UTC text with its offset, below the user interface.
    let stored = shared()
        .rows("SELECT at FROM stamp WHERE at IS NOT NULL", &[])
        .unwrap();
    assert_eq!(
        stored,
        [[Value::Text("2026-10-02T12:30:00+00:00".to_string())]]
    );
}

#[test]
fn a_transaction_commits_together_or_not_at_all() {
    fresh();
    let database = shared();
    let result: Result<(), DatabaseError> = database.transaction(|| {
        note("a").create()?;
        database.transaction(|| note("b").create().map(|_| ()))?;
        Err(DatabaseError::Model("on purpose".to_string()))
    });
    assert!(result.is_err());
    assert_eq!(Note::count(&[]).unwrap(), 0);
    database
        .transaction(|| {
            note("a").create()?;
            let inner: Result<(), DatabaseError> = database.transaction(|| {
                note("b").create()?;
                Err(DatabaseError::Model("only this".to_string()))
            });
            assert!(inner.is_err());
            Ok::<_, DatabaseError>(())
        })
        .unwrap();
    assert_eq!(Note::query().values::<String>("title").unwrap(), ["a"]);
}

#[test]
fn a_panic_rolls_a_transaction_back() {
    fresh();
    let database = shared();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _: Result<(), DatabaseError> = database.transaction(|| {
            note("a").create()?;
            panic!("on purpose");
        });
    }));
    assert!(caught.is_err());
    assert_eq!(Note::count(&[]).unwrap(), 0);
}

// -- the schema, examined only when it changed --------------------------------------

#[test]
fn a_fresh_file_creates_the_table_and_records_its_fingerprint() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("deep").join("x.db");
    open(&path);
    note("a").create().unwrap();
    assert_eq!(shared().schema_of("note").as_deref(), Some(Note::schema()));
    assert_eq!(shared().path(), Some(path.clone()));
    let other = Database::new();
    other.open(&path).unwrap();
    assert_eq!(
        other.rows("SELECT schema FROM _navml_schema", &[]).unwrap(),
        [[Value::Text(Note::schema().to_string())]]
    );
}

#[test]
fn reopening_an_unchanged_file_examines_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("x.db");
    open(&path);
    note("a").create().unwrap();
    open(&path);
    let statements = traced(&shared());
    assert_eq!(Note::count(&[]).unwrap(), 1);
    assert_eq!(
        *statements.lock().unwrap(),
        ["SELECT COUNT(*) FROM \"note\""]
    );
}

#[test]
fn a_model_is_checked_once_per_process() {
    let directory = tempfile::tempdir().unwrap();
    open(&directory.path().join("x.db"));
    let statements = traced(&shared());
    Note::count(&[]).unwrap();
    Note::count(&[]).unwrap();
    let examined = statements
        .lock()
        .unwrap()
        .iter()
        .filter(|sql| sql.contains("PRAGMA table_info"))
        .count();
    assert_eq!(examined, 1);
}

#[test]
fn a_new_field_is_added_and_the_rows_are_kept() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("x.db");
    open(&path);
    Note {
        done: true,
        ..note("a")
    }
    .create()
    .unwrap();
    open(&path);
    let statements = traced(&shared());
    let row = Wider::get(&[("title", "a".into())]).unwrap().unwrap();
    assert_eq!((row.done, row.rank), (true, 7));
    let statements = statements.lock().unwrap();
    assert!(statements.iter().any(|sql| sql.contains("ADD COLUMN")));
    assert!(!statements.iter().any(|sql| sql.contains("DROP TABLE")));
}

#[test]
fn a_dropped_or_retyped_field_rebuilds_the_table_keeping_the_rest() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("x.db");
    open(&path);
    Note {
        done: true,
        ..note("a")
    }
    .create()
    .unwrap();
    open(&path);
    let statements = traced(&shared());
    let rows: Vec<(String, f64)> = Retyped::all()
        .unwrap()
        .into_iter()
        .map(|row| (row.title, row.rank))
        .collect();
    assert_eq!(rows, [("a".to_string(), 0.0)]);
    assert!(
        statements
            .lock()
            .unwrap()
            .iter()
            .any(|sql| sql.contains("DROP TABLE"))
    );
    let columns: Vec<Value> = shared()
        .rows("PRAGMA table_info(\"note\")", &[])
        .unwrap()
        .into_iter()
        .map(|row| row[1].clone())
        .collect();
    assert_eq!(columns, [Value::from("id"), "title".into(), "rank".into()]);
    // The index came back.
    let upserted = Retyped::upsert(&[("title", "a".into()), ("rank", 2.0.into())]).unwrap();
    assert_eq!(upserted.rank, 2.0);
    assert_eq!(Retyped::count(&[]).unwrap(), 1);
}

#[test]
fn an_older_model_still_writes_to_a_newer_table() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("x.db");
    open(&path);
    Wider {
        title: "new".to_string(),
        ..Wider::default()
    }
    .create()
    .unwrap();
    open(&path);
    note("old").create().unwrap();
    open(&path);
    let rows: Vec<(String, i64)> = Wider::query()
        .order("title")
        .all()
        .unwrap()
        .into_iter()
        .map(|row| (row.title, row.rank))
        .collect();
    assert_eq!(rows, [("new".to_string(), 7), ("old".to_string(), 7)]);
}

#[test]
fn a_rebuild_keeps_a_column_only_a_newer_model_knows() {
    // Beyond Python's tests: a mutation dropping the kept columns survived them.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("x.db");
    open(&path);
    Wider {
        title: "a".to_string(),
        rank: 3,
        ..Wider::default()
    }
    .create()
    .unwrap();
    open(&path);
    let statements = traced(&shared());
    assert_eq!(Bare::count(&[]).unwrap(), 1);
    assert!(
        statements
            .lock()
            .unwrap()
            .iter()
            .any(|sql| sql.contains("DROP TABLE"))
    );
    open(&path);
    let row = Wider::get(&[("title", "a".into())]).unwrap().unwrap();
    assert_eq!((row.rank, row.done), (3, false));
}

#[test]
fn a_column_changed_in_one_way_alone_rebuilds_the_table() {
    // Beyond Python's tests: each part of the comparison, apart.
    fn rebuilds<M: Model>(path: &Path) -> bool {
        open(path);
        Wider::count(&[]).unwrap();
        open(path);
        let statements = traced(&shared());
        M::count(&[]).unwrap();
        statements
            .lock()
            .unwrap()
            .iter()
            .any(|sql| sql.contains("DROP TABLE"))
    }
    let directory = tempfile::tempdir().unwrap();
    assert!(rebuilds::<Nullable>(&directory.path().join("null.db")));
    assert!(rebuilds::<Defaulted>(&directory.path().join("default.db")));
    assert!(rebuilds::<Kinded>(&directory.path().join("kind.db")));
    assert!(!rebuilds::<Wider>(&directory.path().join("same.db")));
}

#[test]
fn a_new_index_is_made_without_a_rebuild() {
    // Beyond Python's tests: the indexes are recreated when only they changed.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("x.db");
    open(&path);
    note("a").create().unwrap();
    open(&path);
    Indexed::count(&[]).unwrap();
    let names: Vec<Value> = shared()
        .rows("PRAGMA index_list(\"note\")", &[])
        .unwrap()
        .into_iter()
        .map(|row| row[1].clone())
        .collect();
    assert!(names.contains(&Value::from("note_by_done")), "{names:?}");
    assert!(names.contains(&Value::from("note_title")), "{names:?}");
}

#[test]
fn two_processes_migrate_once() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("x.db");
    let (first, second) = (Database::new(), Database::new());
    first.open(&path).unwrap();
    // Read the fingerprints before either migrated.
    second.open(&path).unwrap();
    first.ensure::<Note>().unwrap();
    let statements = traced(&second);
    second.ensure::<Note>().unwrap();
    assert!(
        !statements
            .lock()
            .unwrap()
            .iter()
            .any(|sql| sql.contains("PRAGMA table_info"))
    );
    first.close();
    second.close();
}

#[test]
fn a_model_first_used_inside_a_transaction_is_cached_once_committed() {
    let directory = tempfile::tempdir().unwrap();
    open(&directory.path().join("x.db"));
    let database = shared();
    database
        .transaction(|| note("a").create().map(|_| ()))
        .unwrap();
    let statements = traced(&database);
    for _ in 0..3 {
        database.transaction(|| Note::count(&[])).unwrap();
    }
    assert!(
        !statements
            .lock()
            .unwrap()
            .iter()
            .any(|sql| sql.contains("_navml_schema"))
    );
}

#[test]
fn a_rolled_back_migration_is_forgotten() {
    // Beyond Python's tests: the caches must not claim a table the rollback
    // took away.
    let directory = tempfile::tempdir().unwrap();
    open(&directory.path().join("x.db"));
    let database = shared();
    let _: Result<(), DatabaseError> = database.transaction(|| {
        note("a").create()?;
        Err(DatabaseError::Model("on purpose".to_string()))
    });
    assert_eq!(database.schema_of("note"), None);
    assert_eq!(Note::count(&[]).unwrap(), 0);
}
