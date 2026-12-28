//! The connection, models and queries: the half of [`crate::database`] that
//! needs SQLite, behind the `database` feature.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::types::{Assign, FromSql, FromSqlResult, ToSql, ValueRef};
use rusqlite::{Connection, params_from_iter};

use super::{
    BUSY_TIMEOUT, Field, Index, KEY, Literal, SCHEMA_TABLE, create_index, create_table, literal,
    quote,
};

/// A model or a query asked for something its table cannot answer
/// (Python's `DatabaseError`), or SQLite refused (Python's `sqlite3.Error`),
/// or the file's directory could not be made (`OSError`).
#[derive(Debug)]
pub enum DatabaseError {
    Model(String),
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
}

impl fmt::Display for DatabaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DatabaseError::Model(message) => formatter.write_str(message),
            DatabaseError::Sqlite(error) => error.fmt(formatter),
            DatabaseError::Io(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for DatabaseError {}

impl From<rusqlite::Error> for DatabaseError {
    fn from(error: rusqlite::Error) -> Self {
        DatabaseError::Sqlite(error)
    }
}

impl From<std::io::Error> for DatabaseError {
    fn from(error: std::io::Error) -> Self {
        DatabaseError::Io(error)
    }
}

fn refuse<T>(message: impl Into<String>) -> Result<T, DatabaseError> {
    Err(DatabaseError::Model(message.into()))
}

// -- values ---------------------------------------------------------------------

/// One value as SQLite holds it: what a parameter is bound to and a column
/// read back as.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl ToSql for Value {
    fn to_sql(&self, assign: Assign) -> rusqlite::Result<()> {
        match self {
            Value::Null => ValueRef::Null,
            Value::Integer(number) => ValueRef::Integer(*number),
            Value::Real(number) => ValueRef::Real(*number),
            Value::Text(text) => ValueRef::Text(text.as_bytes()),
            Value::Blob(bytes) => ValueRef::Blob(bytes),
        }
        .to_sql(assign)
    }
}

impl FromSql for Value {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(match value {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(number) => Value::Integer(number),
            ValueRef::Real(number) => Value::Real(number),
            ValueRef::Text(text) => Value::Text(String::from_utf8_lossy(text).into_owned()),
            ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
        })
    }
}

impl From<&Literal<'_>> for Value {
    fn from(value: &Literal<'_>) -> Self {
        match value {
            Literal::Null => Value::Null,
            Literal::Integer(number) => Value::Integer(*number),
            Literal::Real(number) => Value::Real(*number),
            Literal::Text(text) => Value::Text(text.to_string()),
            Literal::Blob(bytes) => Value::Blob(bytes.to_vec()),
        }
    }
}

macro_rules! value_from {
    ($($type:ty => |$name:ident| $body:expr;)*) => {
        $(impl From<$type> for Value {
            fn from($name: $type) -> Self {
                $body
            }
        })*
    };
}

value_from! {
    &str => |text| Value::Text(text.to_string());
    String => |text| Value::Text(text);
    &String => |text| Value::Text(text.clone());
    i64 => |number| Value::Integer(number);
    i32 => |number| Value::Integer(number.into());
    u32 => |number| Value::Integer(number.into());
    bool => |flag| Value::Integer(flag.into());
    f64 => |number| Value::Real(number);
    Vec<u8> => |bytes| Value::Blob(bytes);
    &[u8] => |bytes| Value::Blob(bytes.to_vec());
    PathBuf => |path| Value::Text(path.to_string_lossy().into_owned());
    &Path => |path| Value::Text(path.to_string_lossy().into_owned());
    SystemTime => |time| Value::Text(iso_utc(time));
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Value::Null, Into::into)
    }
}

/// A type a field may have: how it is written to its column and read back.
/// Python's `Codec`, a direction each.
pub trait Column: Sized {
    fn encode(&self) -> Value;
    fn decode(value: Value) -> Result<Self, DatabaseError>;
}

fn mismatch<T>(value: &Value, wanted: &str) -> Result<T, DatabaseError> {
    refuse(format!("{value:?} is not a {wanted}"))
}

impl Column for String {
    fn encode(&self) -> Value {
        Value::Text(self.clone())
    }
    fn decode(value: Value) -> Result<Self, DatabaseError> {
        match value {
            Value::Text(text) => Ok(text),
            other => mismatch(&other, "String"),
        }
    }
}

impl Column for i64 {
    fn encode(&self) -> Value {
        Value::Integer(*self)
    }
    fn decode(value: Value) -> Result<Self, DatabaseError> {
        match value {
            Value::Integer(number) => Ok(number),
            other => mismatch(&other, "i64"),
        }
    }
}

impl Column for f64 {
    fn encode(&self) -> Value {
        Value::Real(*self)
    }
    fn decode(value: Value) -> Result<Self, DatabaseError> {
        match value {
            Value::Real(number) => Ok(number),
            // A REAL column keeps an integral value it was given as one.
            Value::Integer(number) => Ok(number as f64),
            other => mismatch(&other, "f64"),
        }
    }
}

impl Column for bool {
    fn encode(&self) -> Value {
        Value::Integer((*self).into())
    }
    fn decode(value: Value) -> Result<Self, DatabaseError> {
        match value {
            Value::Integer(number) => Ok(number != 0),
            other => mismatch(&other, "bool"),
        }
    }
}

impl Column for Vec<u8> {
    fn encode(&self) -> Value {
        Value::Blob(self.clone())
    }
    fn decode(value: Value) -> Result<Self, DatabaseError> {
        match value {
            Value::Blob(bytes) => Ok(bytes),
            other => mismatch(&other, "Vec<u8>"),
        }
    }
}

impl Column for PathBuf {
    fn encode(&self) -> Value {
        Value::from(self.as_path())
    }
    fn decode(value: Value) -> Result<Self, DatabaseError> {
        match value {
            Value::Text(text) => Ok(PathBuf::from(text)),
            other => mismatch(&other, "PathBuf"),
        }
    }
}

impl Column for SystemTime {
    fn encode(&self) -> Value {
        Value::Text(iso_utc(*self))
    }
    fn decode(value: Value) -> Result<Self, DatabaseError> {
        match value {
            Value::Text(text) => match parse_iso(&text) {
                Some(time) => Ok(time),
                None => refuse(format!("{text:?} is not an ISO-8601 time")),
            },
            other => mismatch(&other, "SystemTime"),
        }
    }
}

impl<T: Column> Column for Option<T> {
    fn encode(&self) -> Value {
        self.as_ref().map_or(Value::Null, Column::encode)
    }
    fn decode(value: Value) -> Result<Self, DatabaseError> {
        match value {
            Value::Null => Ok(None),
            other => T::decode(other).map(Some),
        }
    }
}

/// The columns of one row, in order, for a model's [`Model::decode`] to take
/// one at a time.
pub struct Row(std::vec::IntoIter<Value>);

impl Row {
    pub fn new(values: Vec<Value>) -> Row {
        Row(values.into_iter())
    }

    /// The next column as a `T`; a missing one reads as `NULL`.
    pub fn take<T: Column>(&mut self) -> Result<T, DatabaseError> {
        T::decode(self.0.next().unwrap_or(Value::Null))
    }
}

// -- times ------------------------------------------------------------------------

/// `time` as ISO-8601 in UTC, with its offset, to the microsecond when it has
/// a fraction: `2026-10-02T12:30:00+00:00`.
pub fn iso_utc(time: SystemTime) -> String {
    let (seconds, micros) = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => (after.as_secs() as i64, after.subsec_micros()),
        Err(before) => {
            let before = before.duration();
            let micros = before.subsec_micros();
            let seconds = -(before.as_secs() as i64);
            if micros == 0 {
                (seconds, 0)
            } else {
                (seconds - 1, 1_000_000 - micros)
            }
        }
    };
    let days = seconds.div_euclid(86_400);
    let of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let mut text = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        of_day / 3600,
        of_day / 60 % 60,
        of_day % 60
    );
    if micros != 0 {
        text.push_str(&format!(".{micros:06}"));
    }
    text.push_str("+00:00");
    text
}

/// What [`iso_utc`] wrote, or any `YYYY-MM-DDTHH:MM[:SS[.fraction]]` with a
/// `Z` or `±HH:MM` offset; without one it is taken as UTC.
pub fn parse_iso(text: &str) -> Option<SystemTime> {
    let number = |part: &str| -> Option<i64> {
        (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let (date, rest) = text.split_once(['T', ' '])?;
    let mut date_parts = date.splitn(3, '-');
    let year = number(date_parts.next()?)?;
    let month = number(date_parts.next()?)?;
    let day = number(date_parts.next()?)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (clock, offset) = if let Some(clock) = rest.strip_suffix('Z') {
        (clock, 0)
    } else if let Some(at) = rest.rfind(['+', '-']) {
        let (clock, zone) = rest.split_at(at);
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let (hours, minutes) = zone[1..].split_once(':')?;
        (
            clock,
            sign * (number(hours)? * 3600 + number(minutes)? * 60),
        )
    } else {
        (rest, 0)
    };
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut clock_parts = clock.split(':');
    let hour = number(clock_parts.next()?)?;
    let minute = number(clock_parts.next()?)?;
    let second = clock_parts.next().map_or(Some(0), number)?;
    if clock_parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let nanos = if fraction.is_empty() {
        0
    } else {
        number(fraction)?;
        let digits: String = fraction
            .chars()
            .chain("000000000".chars())
            .take(9)
            .collect();
        digits.parse::<u32>().ok()?
    };
    let seconds =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let time = if seconds >= 0 {
        UNIX_EPOCH + whole
    } else {
        UNIX_EPOCH - whole
    };
    Some(time + Duration::from_nanos(nanos.into()))
}

/// Howard Hinnant's `civil_from_days`: the proleptic Gregorian date of a day
/// counted from 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// The inverse: the day a date is, counted from 1970-01-01.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

// -- the file -------------------------------------------------------------------

/// What [`Database::trace`] hands every statement to.
type Trace = Box<dyn FnMut(&str) + Send>;

/// One SQLite connection and the fingerprints its tables are migrated to.
///
/// Every method takes `&self` and borrows the connection only for the one
/// statement it runs, so a transaction's closure can use the models, which
/// reach the same database through [`shared`].
#[derive(Default)]
pub struct Database {
    connection: RefCell<Option<Connection>>,
    schemas: RefCell<HashMap<String, String>>,
    ensured: RefCell<HashSet<String>>,
    path: RefCell<Option<PathBuf>>,
    savepoints: Cell<u64>,
    generation: Cell<u64>,
}

thread_local! {
    static SHARED: Rc<Database> = Rc::new(Database::new());
}

/// The database every model uses: the thread's, as the application runs on
/// one (Python's process-wide `DATABASE`).
pub fn shared() -> Rc<Database> {
    SHARED.with(Rc::clone)
}

impl Database {
    pub fn new() -> Database {
        Database::default()
    }

    /// Connect to `path` (`:memory:` for none), creating the file and its
    /// directory if needed, closing whatever was open.
    ///
    /// An error when the file cannot be used; the caller decides whether to
    /// carry on in memory.
    pub fn open(&self, path: &Path) -> Result<(), DatabaseError> {
        self.close();
        let memory = path.as_os_str() == ":memory:";
        let connection = if memory {
            Connection::open_in_memory()?
        } else {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent)?;
            }
            Connection::open(path)?
        };
        connection.busy_timeout(Duration::from_millis(BUSY_TIMEOUT))?;
        if !memory {
            connection.execute_batch("PRAGMA journal_mode = WAL")?;
        }
        connection.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON")?;
        connection.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {} (name TEXT PRIMARY KEY, schema TEXT NOT NULL, \
             migrated TEXT NOT NULL)",
            quote(SCHEMA_TABLE)
        ))?;
        *self.schemas.borrow_mut() = read_schemas(&connection)?;
        *self.connection.borrow_mut() = Some(connection);
        self.ensured.borrow_mut().clear();
        *self.path.borrow_mut() = (!memory).then(|| path.to_path_buf());
        Ok(())
    }

    /// [`Database::open`] on `:memory:`.
    pub fn open_in_memory(&self) -> Result<(), DatabaseError> {
        self.open(Path::new(":memory:"))
    }

    pub fn close(&self) {
        self.generation.set(self.generation.get() + 1);
        self.connection.borrow_mut().take();
        self.schemas.borrow_mut().clear();
        self.ensured.borrow_mut().clear();
        self.path.borrow_mut().take();
    }

    /// Which connection is open: a number every [`Database::close`] changes
    /// -- and so every [`Database::open`], which closes first -- so what was read from one connection is
    /// never answered from another's.  Python compares the connection object
    /// itself; here the connection is borrowed only per statement.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    /// The file open now; `None` before anything was, or for `:memory:`.
    pub fn path(&self) -> Option<PathBuf> {
        self.path.borrow().clone()
    }

    /// Run `work` on the connection, opening `:memory:` if nothing has been.
    fn with<T>(
        &self,
        work: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, DatabaseError> {
        if self.connection.borrow().is_none() {
            self.open_in_memory()?;
        }
        let connection = self.connection.borrow();
        let connection = connection.as_ref().expect("the connection was just opened");
        Ok(work(connection)?)
    }

    /// Run one statement; how many rows it changed.  The way out when a
    /// query is beyond [`Query`].
    pub fn execute(&self, sql: &str, parameters: &[Value]) -> Result<usize, DatabaseError> {
        self.with(|connection| connection.execute(sql, params_from_iter(parameters)))
    }

    /// Run one `INSERT`; the key of the row it made.
    pub fn insert(&self, sql: &str, parameters: &[Value]) -> Result<i64, DatabaseError> {
        self.with(|connection| {
            connection.execute(sql, params_from_iter(parameters))?;
            Ok(connection.last_insert_rowid())
        })
    }

    /// Run one query; every row it answers, each column a [`Value`].
    pub fn rows(&self, sql: &str, parameters: &[Value]) -> Result<Vec<Vec<Value>>, DatabaseError> {
        self.with(|connection| {
            let mut statement = connection.prepare(sql)?;
            let width = statement.column_count();
            let rows = statement.query_map(params_from_iter(parameters), |row| {
                (0..width).map(|index| row.get::<_, Value>(index)).collect()
            })?;
            rows.collect()
        })
    }

    /// Hand every statement the connection starts to `trace`, as its SQL
    /// text (Python's `set_trace_callback`); `None` stops it.
    pub fn trace(&self, trace: Option<Trace>) -> Result<(), DatabaseError> {
        if self.connection.borrow().is_none() {
            self.open_in_memory()?;
        }
        let mut connection = self.connection.borrow_mut();
        let connection = connection.as_mut().expect("the connection was just opened");
        match trace {
            Some(mut trace) => connection.trace_v2(
                rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
                Some(move |event: rusqlite::trace::TraceEvent<'_>| {
                    if let rusqlite::trace::TraceEvent::Stmt(_, sql) = event {
                        trace(sql);
                    }
                }),
            )?,
            None => connection.trace_v2(
                rusqlite::trace::TraceEventCodes::empty(),
                None::<fn(rusqlite::trace::TraceEvent<'_>)>,
            )?,
        }
        Ok(())
    }

    /// Everything `work` does commits together, or not at all: an `Err` (or
    /// a panic) rolls it back.
    ///
    /// `BEGIN IMMEDIATE` takes the write lock up front, so two processes
    /// each reading before writing cannot both decide to.  A transaction
    /// opened inside another is a savepoint of it.
    pub fn transaction<T, E: From<DatabaseError>>(
        &self,
        work: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let nested = !self.with(|connection| Ok(connection.is_autocommit()))?;
        let savepoint = nested.then(|| {
            let number = self.savepoints.get() + 1;
            self.savepoints.set(number);
            format!("sp{number}")
        });
        match &savepoint {
            Some(name) => self.execute(&format!("SAVEPOINT {name}"), &[])?,
            None => self.execute("BEGIN IMMEDIATE", &[])?,
        };
        let mut guard = Rollback {
            database: self,
            savepoint,
            armed: true,
        };
        let result = work();
        if result.is_ok() {
            guard.armed = false;
            match &guard.savepoint {
                Some(name) => self.execute(&format!("RELEASE {name}"), &[])?,
                None => {
                    if let Err(error) = self.execute("COMMIT", &[]) {
                        guard.armed = true;
                        return Err(error.into());
                    }
                    0
                }
            };
        }
        result
    }

    /// Read the fingerprints again, after a rollback may have undone one.
    fn forget_schemas(&self) {
        let schemas = self
            .connection
            .borrow()
            .as_ref()
            .and_then(|connection| read_schemas(connection).ok())
            .unwrap_or_default();
        *self.schemas.borrow_mut() = schemas;
        self.ensured.borrow_mut().clear();
    }

    /// The fingerprint `table` was last migrated to, as read at open.
    pub fn schema_of(&self, table: &str) -> Option<String> {
        self.schemas.borrow().get(table).cloned()
    }

    /// Make `M`'s table match it, if it does not already.
    ///
    /// The fast path is the whole point: one set lookup once a model has
    /// been seen, one map lookup the first time when nothing changed.
    pub fn ensure<M: Model>(&self) -> Result<(), DatabaseError> {
        if self.ensured.borrow().contains(M::TABLE) {
            return Ok(());
        }
        // Opens :memory: if need be, which resets what was ensured.
        self.with(|_| Ok(()))?;
        if self.schemas.borrow().get(M::TABLE).map(String::as_str) != Some(M::schema()) {
            self.migrate_under_lock::<M>()?;
        }
        self.ensured.borrow_mut().insert(M::TABLE.to_string());
        Ok(())
    }

    /// Migrate under the write lock, unless another process just did.
    ///
    /// Inside a caller's transaction this is only a savepoint of it, and a
    /// rollback takes the table with it: [`Database::transaction`] forgets
    /// the caches when that happens, so they never claim a table that is
    /// not there.
    fn migrate_under_lock<M: Model>(&self) -> Result<(), DatabaseError> {
        let table = M::TABLE;
        self.transaction(|| {
            // Asked again under the lock: another process may have got here first.
            let rows = self.rows(
                &format!("SELECT schema FROM {} WHERE name = ?", quote(SCHEMA_TABLE)),
                &[table.into()],
            )?;
            let current = rows
                .into_iter()
                .next()
                .and_then(|row| row.into_iter().next());
            if current != Some(Value::from(M::schema())) {
                migrate::<M>(self)?;
                self.execute(
                    &format!(
                        "INSERT INTO {} (name, schema, migrated) VALUES (?, ?, ?) ON \
                         CONFLICT(name) DO UPDATE SET schema = excluded.schema, migrated = \
                         excluded.migrated",
                        quote(SCHEMA_TABLE)
                    ),
                    &[
                        table.into(),
                        M::schema().into(),
                        iso_utc(whole_seconds(SystemTime::now())).into(),
                    ],
                )?;
            }
            Ok::<_, DatabaseError>(())
        })?;
        self.schemas
            .borrow_mut()
            .insert(table.to_string(), M::schema().to_string());
        Ok(())
    }
}

fn whole_seconds(time: SystemTime) -> SystemTime {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => UNIX_EPOCH + Duration::from_secs(after.as_secs()),
        Err(_) => time,
    }
}

fn read_schemas(connection: &Connection) -> rusqlite::Result<HashMap<String, String>> {
    let mut statement =
        connection.prepare(&format!("SELECT name, schema FROM {}", quote(SCHEMA_TABLE)))?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

/// Undoes a transaction unless it finished: an `Err`, or a panic unwinding
/// through it.
struct Rollback<'a> {
    database: &'a Database,
    savepoint: Option<String>,
    armed: bool,
}

impl Drop for Rollback<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        match &self.savepoint {
            Some(name) => {
                let _ = self.database.execute(&format!("ROLLBACK TO {name}"), &[]);
                let _ = self.database.execute(&format!("RELEASE {name}"), &[]);
            }
            None => {
                let _ = self.database.execute("ROLLBACK", &[]);
                self.database.forget_schemas();
            }
        }
    }
}

/// Bring `M`'s table in line with it, judged against the live table.
///
/// Called inside a transaction.  Public so a test can watch what it does.
pub fn migrate<M: Model>(database: &Database) -> Result<(), DatabaseError> {
    let table = M::TABLE;
    let live: Vec<Vec<Value>> =
        database.rows(&format!("PRAGMA table_info({})", quote(table)), &[])?;
    if live.is_empty() {
        for statement in M::ddl() {
            database.execute(statement, &[])?;
        }
        return Ok(());
    }
    let live: Vec<(String, Vec<Value>)> = live
        .into_iter()
        .map(|row| (text_of(&row[1]), row))
        .collect();
    let find = |name: &str| live.iter().find(|(column, _)| column == name);
    let dropped = M::DROPPED.iter().any(|name| find(name).is_some());
    let changed = M::FIELDS
        .iter()
        .any(|field| find(field.name).is_some_and(|(_, row)| !same_column(row, field)));
    if dropped || changed {
        return rebuild::<M>(database, &live);
    }
    for field in M::FIELDS {
        if find(field.name).is_none() {
            database.execute(
                &format!("ALTER TABLE {} ADD COLUMN {}", quote(table), field.column()),
                &[],
            )?;
        }
    }
    recreate_indexes(database, table, M::INDEXES)
}

fn text_of(value: &Value) -> String {
    match value {
        Value::Text(text) => text.clone(),
        _ => String::new(),
    }
}

/// Does a `PRAGMA table_info` row say what `field` would create?
fn same_column(row: &[Value], field: &Field) -> bool {
    let not_null = matches!(row[3], Value::Integer(number) if number != 0);
    let default = match &row[4] {
        Value::Null => None,
        other => Some(text_of(other)),
    };
    text_of(&row[2]).to_uppercase() == field.kind.sql()
        && not_null == !field.null
        && default == literal(&field.default)
}

fn recreate_indexes(
    database: &Database,
    table: &str,
    indexes: &[Index<'static>],
) -> Result<(), DatabaseError> {
    for row in database.rows(&format!("PRAGMA index_list({})", quote(table)), &[])? {
        // Made by CREATE INDEX, so ours to drop.
        if row[3] == Value::from("c") {
            database.execute(&format!("DROP INDEX {}", quote(&text_of(&row[1]))), &[])?;
        }
    }
    for index in indexes {
        database.execute(&create_index(table, index), &[])?;
    }
    Ok(())
}

/// SQLite's own recipe for a change `ALTER TABLE` cannot make.
///
/// Create the new table beside the old one, copy every column the two
/// share, drop the old one and rename the new one into its place.  A live
/// column the model does not mention and does not drop is carried over as it
/// was, so a newer Navigator's columns survive an older one rebuilding the
/// table.
fn rebuild<M: Model>(
    database: &Database,
    live: &[(String, Vec<Value>)],
) -> Result<(), DatabaseError> {
    let table = M::TABLE;
    let staging = format!("{table}__navml_new");
    let known = |name: &str| M::FIELDS.iter().any(|field| field.name == name);
    let kept: Vec<&(String, Vec<Value>)> = live
        .iter()
        .filter(|(name, _)| name != KEY && !known(name) && !M::DROPPED.contains(&name.as_str()))
        .collect();
    let mut statement = create_table(&staging, M::FIELDS);
    if !kept.is_empty() {
        let extra: Vec<String> = kept.iter().map(|(_, row)| column_from(row)).collect();
        statement.pop();
        statement.push_str(&format!(", {})", extra.join(", ")));
    }
    database.execute(&statement, &[])?;
    let is_live = |name: &str| live.iter().any(|(column, _)| column == name);
    let mut common = vec![KEY.to_string()];
    common.extend(
        M::FIELDS
            .iter()
            .map(|field| field.name.to_string())
            .chain(kept.iter().map(|(name, _)| name.clone()))
            .filter(|name| is_live(name)),
    );
    let columns: Vec<String> = common.iter().map(|name| quote(name)).collect();
    let columns = columns.join(", ");
    database.execute(
        &format!(
            "INSERT INTO {} ({columns}) SELECT {columns} FROM {}",
            quote(&staging),
            quote(table)
        ),
        &[],
    )?;
    database.execute(&format!("DROP TABLE {}", quote(table)), &[])?;
    database.execute(
        &format!("ALTER TABLE {} RENAME TO {}", quote(&staging), quote(table)),
        &[],
    )?;
    for index in M::INDEXES {
        database.execute(&create_index(table, index), &[])?;
    }
    Ok(())
}

/// A column definition recovered from a `PRAGMA table_info` row.
fn column_from(row: &[Value]) -> String {
    let mut text = format!("{} {}", quote(&text_of(&row[1])), text_of(&row[2]));
    if matches!(row[3], Value::Integer(number) if number != 0) {
        text.push_str(" NOT NULL");
    }
    if row[4] != Value::Null {
        text.push_str(&format!(" DEFAULT {}", text_of(&row[4])));
    }
    text
}

// -- models and queries ---------------------------------------------------------

const OPERATORS: [(&str, &str); 8] = [
    ("", "="),
    ("eq", "="),
    ("ne", "!="),
    ("lt", "<"),
    ("le", "<="),
    ("gt", ">"),
    ("ge", ">="),
    ("like", "LIKE"),
];

/// A `SELECT` being described: a value, run by the method that ends it.
///
/// `filter` takes `field` for equality and `field__op` for the rest (`lt le
/// gt ge ne like`), `filter_in` a list; [`Value::Null`] compares with `IS`.
/// Names are checked against the model and every value is a parameter, so
/// nothing a caller passes is ever spliced into the SQL.  Python refuses an
/// unknown name at `where`; a builder cannot fail, so the first refusal is
/// kept and the method that runs the query answers it.
pub struct Query<M> {
    clauses: Vec<String>,
    parameters: Vec<Value>,
    order: Vec<String>,
    limit: Option<i64>,
    offset: Option<i64>,
    error: Option<String>,
    model: PhantomData<fn() -> M>,
}

impl<M> Clone for Query<M> {
    fn clone(&self) -> Self {
        Query {
            clauses: self.clauses.clone(),
            parameters: self.parameters.clone(),
            order: self.order.clone(),
            limit: self.limit,
            offset: self.offset,
            error: self.error.clone(),
            model: PhantomData,
        }
    }
}

impl<M: Model> Default for Query<M> {
    fn default() -> Self {
        Query {
            clauses: Vec::new(),
            parameters: Vec::new(),
            order: Vec::new(),
            limit: None,
            offset: None,
            error: None,
            model: PhantomData,
        }
    }
}

impl<M: Model> Query<M> {
    fn refused(mut self, message: String) -> Self {
        self.error.get_or_insert(message);
        self
    }

    fn known(&self, name: &str) -> Result<(), String> {
        if name == KEY || M::FIELDS.iter().any(|field| field.name == name) {
            Ok(())
        } else {
            Err(format!("{} has no field {name:?}", M::TABLE))
        }
    }

    /// Only the rows whose `key` compares so with `value`.
    pub fn filter(mut self, key: &str, value: impl Into<Value>) -> Self {
        let (name, operator) = key.split_once("__").unwrap_or((key, ""));
        if let Err(message) = self.known(name) {
            return self.refused(message);
        }
        let Some((_, sql)) = OPERATORS.iter().find(|(word, _)| *word == operator) else {
            return self.refused(format!("no operator {operator:?} in {key:?}"));
        };
        let column = quote(name);
        let value = value.into();
        if value == Value::Null && (*sql == "=" || *sql == "!=") {
            let not = if *sql == "!=" { "NOT " } else { "" };
            self.clauses.push(format!("{column} IS {not}NULL"));
            return self;
        }
        self.clauses.push(format!("{column} {sql} ?"));
        self.parameters.push(value);
        self
    }

    /// Every one of `conditions`, as [`Query::filter`] reads each.
    pub fn filters(self, conditions: &[(&str, Value)]) -> Self {
        conditions
            .iter()
            .fold(self, |query, (key, value)| query.filter(key, value.clone()))
    }

    /// Only the rows whose `name` is one of `values`: Python's `name__in`.
    pub fn filter_in<V: Into<Value>>(
        mut self,
        name: &str,
        values: impl IntoIterator<Item = V>,
    ) -> Self {
        if let Err(message) = self.known(name) {
            return self.refused(message);
        }
        let values: Vec<Value> = values.into_iter().map(Into::into).collect();
        if values.is_empty() {
            self.clauses.push("0".to_string());
            return self;
        }
        let marks = vec!["?"; values.len()].join(", ");
        self.clauses.push(format!("{} IN ({marks})", quote(name)));
        self.parameters.extend(values);
        self
    }

    /// Sort by `name`, after any sort already given; a leading `-` sorts it
    /// descending.
    pub fn order(mut self, name: &str) -> Self {
        let descending = name.starts_with('-');
        let name = name.trim_start_matches('-');
        if let Err(message) = self.known(name) {
            return self.refused(message);
        }
        let direction = if descending { " DESC" } else { "" };
        self.order.push(format!("{}{direction}", quote(name)));
        self
    }

    pub fn limit(mut self, count: i64) -> Self {
        self.limit = Some(count);
        self
    }

    pub fn offset(mut self, count: i64) -> Self {
        self.offset = Some(count);
        self
    }

    /// The statement and its parameters, selecting `what`.
    pub fn sql(&self, what: &str) -> (String, Vec<Value>) {
        let mut sql = format!("SELECT {what} FROM {}", quote(M::TABLE));
        if !self.clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&self.clauses.join(" AND "));
        }
        if !self.order.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&self.order.join(", "));
        }
        if self.limit.is_some() || self.offset.is_some() {
            sql.push_str(&format!(" LIMIT {}", self.limit.unwrap_or(-1)));
            if let Some(offset) = self.offset {
                sql.push_str(&format!(" OFFSET {offset}"));
            }
        }
        (sql, self.parameters.clone())
    }

    fn run(&self, what: &str) -> Result<Vec<Vec<Value>>, DatabaseError> {
        if let Some(message) = &self.error {
            return refuse(message.clone());
        }
        let database = M::database()?;
        let (sql, parameters) = self.sql(what);
        database.rows(&sql, &parameters)
    }

    fn columns() -> String {
        let mut columns = vec![quote(KEY)];
        columns.extend(M::FIELDS.iter().map(|field| quote(field.name)));
        columns.join(", ")
    }

    /// Every row selected.
    pub fn all(&self) -> Result<Vec<M>, DatabaseError> {
        self.run(&Self::columns())?
            .into_iter()
            .map(|row| M::decode(Row::new(row)))
            .collect()
    }

    pub fn first(&self) -> Result<Option<M>, DatabaseError> {
        Ok(self.clone().limit(1).all()?.into_iter().next())
    }

    pub fn count(&self) -> Result<usize, DatabaseError> {
        if self.limit.is_none() && self.offset.is_none() {
            let rows = self.run("COUNT(*)")?;
            return Ok(match rows.first().and_then(|row| row.first()) {
                Some(Value::Integer(count)) => *count as usize,
                _ => 0,
            });
        }
        Ok(self.run(&quote(KEY))?.len())
    }

    pub fn exists(&self) -> Result<bool, DatabaseError> {
        Ok(self.first()?.is_some())
    }

    /// One column of every row, decoded.
    pub fn values<T: Column>(&self, name: &str) -> Result<Vec<T>, DatabaseError> {
        if let Err(message) = self.known(name) {
            return refuse(message);
        }
        self.run(&quote(name))?
            .into_iter()
            .map(|row| T::decode(row.into_iter().next().unwrap_or(Value::Null)))
            .collect()
    }

    fn keys(&self) -> Result<Vec<Value>, DatabaseError> {
        Ok(self
            .run(&quote(KEY))?
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .collect())
    }

    /// Delete every row this query selects; how many there were.
    pub fn delete(&self) -> Result<usize, DatabaseError> {
        if let Some(message) = &self.error {
            return refuse(message.clone());
        }
        let database = M::database()?;
        let table = quote(M::TABLE);
        if self.limit.is_none() && self.offset.is_none() && self.order.is_empty() {
            let mut sql = format!("DELETE FROM {table}");
            if !self.clauses.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&self.clauses.join(" AND "));
            }
            return database.execute(&sql, &self.parameters);
        }
        let keys = self.keys()?;
        if keys.is_empty() {
            return Ok(0);
        }
        let marks = vec!["?"; keys.len()].join(", ");
        database.execute(
            &format!("DELETE FROM {table} WHERE {} IN ({marks})", quote(KEY)),
            &keys,
        )
    }

    /// Set `values` on every row this query selects; how many there were.
    pub fn update(&self, values: &[(&str, Value)]) -> Result<usize, DatabaseError> {
        if values.is_empty() {
            return Ok(0);
        }
        for (name, _) in values {
            if let Err(message) = self.known(name) {
                return refuse(message);
            }
        }
        let keys = self.keys()?;
        if keys.is_empty() {
            return Ok(0);
        }
        let assignments: Vec<String> = values
            .iter()
            .map(|(name, _)| format!("{} = ?", quote(name)))
            .collect();
        let mut parameters: Vec<Value> = values.iter().map(|(_, value)| value.clone()).collect();
        let marks = vec!["?"; keys.len()].join(", ");
        parameters.extend(keys);
        M::database()?.execute(
            &format!(
                "UPDATE {} SET {} WHERE {} IN ({marks})",
                quote(M::TABLE),
                assignments.join(", "),
                quote(KEY)
            ),
            &parameters,
        )
    }
}

impl<M: Model> fmt::Debug for Query<M> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (sql, parameters) = self.sql("*");
        write!(formatter, "<Query {sql} {parameters:?}>")
    }
}

/// A row of a table, and through its type the table itself.
///
/// Generated from markup, normally: the build writes the struct (an `id`
/// and a field per column) and this implementation, with every constant
/// computed.  A hand-written half adds methods freely.
pub trait Model: Sized {
    /// The table the rows live in.
    const TABLE: &'static str;
    /// Every declared field, in the order the document gives them.
    const FIELDS: &'static [Field<'static>];
    /// `index` and `unique` lines.
    const INDEXES: &'static [Index<'static>] = &[];
    /// Columns a migration removes, by name.
    const DROPPED: &'static [&'static str] = &[];

    /// What [`super::ddl_for`] made of the three above.
    fn ddl() -> &'static [&'static str];
    /// [`super::fingerprint`] of [`Model::ddl`], compared with `_navml_schema`.
    fn schema() -> &'static str;

    fn id(&self) -> Option<i64>;
    fn set_id(&mut self, id: Option<i64>);
    /// Every field's value, in [`Model::FIELDS`] order, as stored.
    fn encode(&self) -> Vec<Value>;
    /// A row read back: its key first, then the fields in order.
    fn decode(row: Row) -> Result<Self, DatabaseError>;

    // -- the table ---------------------------------------------------------------

    /// The shared database, this model's table made to match it.
    fn database() -> Result<Rc<Database>, DatabaseError> {
        let database = shared();
        database.ensure::<Self>()?;
        Ok(database)
    }

    fn query() -> Query<Self> {
        Query::default()
    }

    /// [`Query::filter`] on the whole table: Python's `where`.
    fn filter(key: &str, value: impl Into<Value>) -> Query<Self> {
        Self::query().filter(key, value)
    }

    fn all() -> Result<Vec<Self>, DatabaseError> {
        Self::query().all()
    }

    /// The one row matching `conditions`, or `None`.
    fn get(conditions: &[(&str, Value)]) -> Result<Option<Self>, DatabaseError> {
        Self::query().filters(conditions).first()
    }

    fn count(conditions: &[(&str, Value)]) -> Result<usize, DatabaseError> {
        Self::query().filters(conditions).count()
    }

    fn delete_where(conditions: &[(&str, Value)]) -> Result<usize, DatabaseError> {
        Self::query().filters(conditions).delete()
    }

    /// Insert this row and return it, its `id` filled in.
    fn create(mut self) -> Result<Self, DatabaseError> {
        self.save()?;
        Ok(self)
    }

    /// Insert a row, or update the one a unique index says it already is.
    ///
    /// The index is the first unique one whose columns `values` covers.
    /// Only the fields given are written over an existing row; the rest keep
    /// what they held, which is how a history entry added again keeps its
    /// pin.
    fn upsert(values: &[(&str, Value)]) -> Result<Self, DatabaseError> {
        let given = |column: &&str| values.iter().any(|(name, _)| name == column);
        let Some(target) = Self::INDEXES
            .iter()
            .find(|index| index.unique && index.columns.iter().all(&given))
        else {
            let mut names: Vec<&str> = values.iter().map(|(name, _)| *name).collect();
            names.sort_unstable();
            return refuse(format!(
                "{}::upsert needs every column of a unique index, and {names:?} covers none",
                Self::TABLE
            ));
        };
        for (name, _) in values {
            if !Self::FIELDS.iter().any(|field| field.name == *name) {
                return refuse(format!("{} has no field {name:?}", Self::TABLE));
            }
        }
        let names: Vec<String> = values.iter().map(|(name, _)| quote(name)).collect();
        let updates: Vec<String> = values
            .iter()
            .filter(|(name, _)| !target.columns.contains(name))
            .map(|(name, _)| format!("{0} = excluded.{0}", quote(name)))
            .collect();
        let conflict: Vec<String> = target.columns.iter().map(|column| quote(column)).collect();
        let action = if updates.is_empty() {
            "DO NOTHING".to_string()
        } else {
            format!("DO UPDATE SET {}", updates.join(", "))
        };
        let parameters: Vec<Value> = values.iter().map(|(_, value)| value.clone()).collect();
        Self::database()?.execute(
            &format!(
                "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT({}) {action}",
                quote(Self::TABLE),
                names.join(", "),
                vec!["?"; names.len()].join(", "),
                conflict.join(", ")
            ),
            &parameters,
        )?;
        let key: Vec<(&str, Value)> = values
            .iter()
            .filter(|(name, _)| target.columns.contains(name))
            .cloned()
            .collect();
        match Self::get(&key)? {
            Some(found) => Ok(found),
            None => refuse(format!("{}: the row upserted is not there", Self::TABLE)),
        }
    }

    // -- one row -------------------------------------------------------------------

    /// Insert this row, or write it over the one with its `id`.
    fn save(&mut self) -> Result<(), DatabaseError> {
        let database = Self::database()?;
        let names: Vec<String> = Self::FIELDS.iter().map(|field| quote(field.name)).collect();
        let mut values = self.encode();
        let table = quote(Self::TABLE);
        match self.id() {
            None => {
                let id = database.insert(
                    &format!(
                        "INSERT INTO {table} ({}) VALUES ({})",
                        names.join(", "),
                        vec!["?"; names.len()].join(", ")
                    ),
                    &values,
                )?;
                self.set_id(Some(id));
            }
            Some(id) => {
                let assignments: Vec<String> =
                    names.iter().map(|name| format!("{name} = ?")).collect();
                values.push(Value::Integer(id));
                database.execute(
                    &format!(
                        "UPDATE {table} SET {} WHERE {} = ?",
                        assignments.join(", "),
                        quote(KEY)
                    ),
                    &values,
                )?;
            }
        }
        Ok(())
    }

    /// Delete this row; it keeps its values and loses its `id`.
    fn delete(&mut self) -> Result<(), DatabaseError> {
        let Some(id) = self.id() else {
            return Ok(());
        };
        Self::database()?.execute(
            &format!(
                "DELETE FROM {} WHERE {} = ?",
                quote(Self::TABLE),
                quote(KEY)
            ),
            &[Value::Integer(id)],
        )?;
        self.set_id(None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_round_trip_through_iso_text() {
        let at = UNIX_EPOCH + Duration::from_secs(1_790_944_200);
        assert_eq!(iso_utc(at), "2026-10-02T12:30:00+00:00");
        assert_eq!(parse_iso("2026-10-02T12:30:00+00:00"), Some(at));
        assert_eq!(parse_iso("2026-10-02T15:30:00+03:00"), Some(at));
        assert_eq!(parse_iso("2026-10-02 12:30:00"), Some(at));
        assert_eq!(parse_iso("2026-10-02T12:30Z"), Some(at));
        let fine = at + Duration::from_micros(250);
        assert_eq!(iso_utc(fine), "2026-10-02T12:30:00.000250+00:00");
        assert_eq!(parse_iso(&iso_utc(fine)), Some(fine));
        let before = UNIX_EPOCH - Duration::from_micros(1_500_000);
        assert_eq!(iso_utc(before), "1969-12-31T23:59:58.500000+00:00");
        assert_eq!(parse_iso(&iso_utc(before)), Some(before));
        assert_eq!(iso_utc(UNIX_EPOCH), "1970-01-01T00:00:00+00:00");
        assert_eq!(
            parse_iso("2000-02-29T00:00:00"),
            Some(UNIX_EPOCH + Duration::from_secs(951_782_400))
        );
        for bad in [
            "",
            "2026-13-01T00:00",
            "2026-10-02",
            "2026-10-02T25:00",
            "x-y-zT1:2",
        ] {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
    }
}
