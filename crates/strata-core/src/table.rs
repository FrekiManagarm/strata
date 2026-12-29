//! Tables, columns, rows and cell values.
//!
//! Values travel as text (`Option<String>`, `None` being SQL `NULL`): the grid
//! only displays and edits text, and the backend is responsible for turning it
//! into typed parameters. Columns carry enough type information for the UI to
//! align numbers, offer an enum picker or a JSON editor.

use std::fmt;

/// A cell value as text. `None` is SQL `NULL`.
pub type Value = Option<String>;

/// Primary-key value of a row, as text. Identifies a row inside a changeset.
pub type RowKey = String;

/// A schema-qualified table name, e.g. `public.users`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TableRef {
    /// Name of the saved connection the table lives on. Empty when only one
    /// connection is in play (the mock, tests).
    pub connection: String,
    pub schema: String,
    pub name: String,
}

impl TableRef {
    pub fn new(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            connection: String::new(),
            schema: schema.into(),
            name: name.into(),
        }
    }

    /// The same table, tagged with the connection it lives on.
    pub fn on(mut self, connection: impl Into<String>) -> Self {
        self.connection = connection.into();
        self
    }

    /// The quoted, schema-qualified name to put in SQL: `"public"."users"`.
    pub fn sql(&self) -> String {
        format!("{}.{}", crate::sql::ident(&self.schema), crate::sql::ident(&self.name))
    }
}

impl fmt::Display for TableRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.schema, self.name)
    }
}

/// How a column's values behave in the UI and in generated SQL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColumnKind {
    /// Integer or numeric: right-aligned, unquoted in SQL.
    Number,
    Text,
    /// A Postgres enum; the inspector offers its labels as a picker.
    Enum(Vec<String>),
    Timestamp,
    /// json / jsonb: edited in a code editor, cast with `::jsonb` in SQL.
    Json,
}

#[derive(Clone, Debug)]
pub struct Column {
    pub name: String,
    /// Type as Postgres names it (`int8`, `timestamptz`, `plan_t`…).
    pub ty: String,
    /// Type as SQL can cast to it (`format_type` output: `bigint`,
    /// `public.plan_t`, `timestamp with time zone`). Defaults to `ty`.
    pub sql_type: String,
    /// The same with the length or precision the column declares:
    /// `numeric(6,2)`, `character varying(5)`.
    pub declared_type: String,
    pub kind: ColumnKind,
    pub primary_key: bool,
    pub unique: bool,
    /// Whether the inspector lets the user change it.
    pub editable: bool,
    /// What it points at, when it is a foreign key of its own (one column).
    pub foreign_key: Option<ForeignKey>,
    /// Refuses `NULL`.
    pub not_null: bool,
    /// What Postgres stores when an `INSERT` leaves the column out.
    pub default: Option<ColumnDefault>,
    /// Always written by Postgres (`GENERATED ALWAYS`, identity or
    /// computed): no `INSERT` can give it a value.
    pub generated: bool,
    /// A trigger runs on each new row before it is stored: it may fill a
    /// column left out, only Postgres can tell.
    pub insert_trigger: bool,
}

/// The value Postgres gives a column left out of an `INSERT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColumnDefault {
    /// The next number of an identity or a sequence, or a computed value.
    Auto,
    /// An SQL expression, as `pg_get_expr` prints it: `now()`, `'free'::plan_t`.
    Expression(String),
}

/// The column a foreign key points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignKey {
    pub schema: String,
    pub table: String,
    pub column: String,
}

impl Column {
    pub fn new(name: impl Into<String>, ty: impl Into<String>, kind: ColumnKind) -> Self {
        let ty = ty.into();
        Self {
            name: name.into(),
            sql_type: ty.clone(),
            declared_type: ty.clone(),
            ty,
            kind,
            primary_key: false,
            unique: false,
            editable: false,
            foreign_key: None,
            not_null: false,
            default: None,
            generated: false,
            insert_trigger: false,
        }
    }

    pub fn primary_key(mut self) -> Self {
        self.primary_key = true;
        self
    }

    pub fn unique(mut self) -> Self {
        self.unique = true;
        self
    }

    pub fn editable(mut self) -> Self {
        self.editable = true;
        self
    }

    pub fn not_null(mut self) -> Self {
        self.not_null = true;
        self
    }

    pub fn default(mut self, default: ColumnDefault) -> Self {
        self.default = Some(default);
        self
    }

    /// Whether a new row must give it a value.
    pub fn required(&self) -> bool {
        self.not_null && self.default.is_none() && !self.generated && !self.insert_trigger
    }

    /// What a new row that doesn't set it shows: what Postgres will store,
    /// or `required`.
    pub fn when_omitted(&self) -> String {
        match &self.default {
            _ if self.generated => "auto".into(),
            Some(ColumnDefault::Auto) => "auto".into(),
            Some(ColumnDefault::Expression(sql)) => without_cast(sql).into(),
            None if self.required() => "required".into(),
            None if self.not_null => "by trigger".into(),
            None => "NULL".into(),
        }
    }

    /// The type to compute a value of a new row with, so it is reviewed as
    /// the column will store it: `1.555` is `1.56` in a `numeric(6,2)`. Not
    /// for text and bits, which such a cast cuts without a word.
    pub fn rounded_type(&self) -> &str {
        match self.ty.trim_end_matches("[]") {
            "numeric" | "time" | "timetz" | "timestamp" | "timestamptz" | "interval" => &self.declared_type,
            _ => &self.sql_type,
        }
    }

    /// Why the column can't hold `value`, too long for the length it
    /// declares.
    pub fn too_long(&self, value: &str) -> Option<String> {
        let length: usize = self.declared_type.strip_suffix(')')?.rsplit_once('(')?.1.parse().ok()?;
        let fits = match self.ty.as_str() {
            // Postgres drops the spaces past the end.
            "varchar" | "bpchar" => value.trim_end_matches(' ').chars().count() <= length,
            "varbit" => value.len() <= length,
            "bit" => value.len() == length,
            _ => true,
        };
        (!fits).then(|| format!("a value of {} doesn't fit {}", self.name, self.declared_type))
    }

    pub fn references(mut self, schema: impl Into<String>, table: impl Into<String>, column: impl Into<String>) -> Self {
        self.foreign_key = Some(ForeignKey {
            schema: schema.into(),
            table: table.into(),
            column: column.into(),
        });
        self
    }

    pub fn is_number(&self) -> bool {
        self.kind == ColumnKind::Number
    }

    pub fn is_json(&self) -> bool {
        self.kind == ColumnKind::Json
    }
}

/// `'free'::plan_t` → `'free'`: the type a lone literal is cast to is the
/// column's own. Anything else is left as it is.
fn without_cast(sql: &str) -> &str {
    let Some(rest) = sql.strip_prefix('\'') else { return sql };
    let mut chars = rest.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if ch != '\'' {
            continue;
        }
        if chars.next_if(|(_, next)| *next == '\'').is_some() {
            continue; // a doubled quote
        }
        let (end, cast) = (i + 2, &rest[i + 1..]);
        let is_type = |c: char| c.is_alphanumeric() || " _.\"()[],".contains(c);
        return if cast.strip_prefix("::").is_some_and(|t| t.chars().all(is_type)) { &sql[..end] } else { sql };
    }
    sql
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// One value per column, in column order.
    pub values: Vec<Value>,
}

/// A row as Postgres stored it, with the names its values go by: the table
/// may have changed since its columns were loaded.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredRow {
    pub columns: Vec<String>,
    pub values: Vec<Value>,
}

impl StoredRow {
    /// The row laid out as `columns`, or `None` if they aren't its own.
    pub fn arranged(&self, columns: &[Column]) -> Option<Row> {
        let value = |c: &Column| Some(self.values[self.columns.iter().position(|n| *n == c.name)?].clone());
        let values = columns.iter().map(value).collect::<Option<Vec<Value>>>()?;
        (values.len() == self.values.len()).then_some(Row { values })
    }
}

/// Size information shown in the data viewer header.
#[derive(Clone, Debug, Default)]
pub struct TableStats {
    /// Planner estimate (`pg_class.reltuples`), not an exact count.
    pub row_estimate: u64,
    pub size_bytes: u64,
}

/// One page of a table as returned by the backend.
#[derive(Clone, Debug)]
pub struct TableData {
    pub table: TableRef,
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub stats: TableStats,
    /// Time the query took on the server, in milliseconds.
    pub elapsed_ms: u64,
    /// Whether another page follows this one.
    pub has_more: bool,
    /// The connection refuses writes (prod, or set read-only).
    pub read_only: bool,
}

/// Why the rows of a page can't be edited from the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOnly {
    /// The connection is read-only (always the case on prod).
    Connection,
    /// A table with no columns at all.
    NoColumns,
    /// No primary key: a row can't be targeted on its own.
    NoPrimaryKey,
    /// A primary key over several columns: not supported for edits yet.
    CompositeKey,
}

impl ReadOnly {
    /// Short explanation for the UI.
    pub fn label(self) -> &'static str {
        match self {
            ReadOnly::Connection => "Read-only connection",
            ReadOnly::NoColumns => "Read-only: no columns",
            ReadOnly::NoPrimaryKey => "Read-only: no primary key",
            ReadOnly::CompositeKey => "Read-only: composite primary key",
        }
    }
}

/// The column pages are keyed on: the primary key when it is a single
/// column. Composite keys (and tables without one) page with `OFFSET`.
pub fn paging_key(columns: &[Column]) -> Option<&Column> {
    let mut keys = columns.iter().filter(|c| c.primary_key);
    match (keys.next(), keys.next()) {
        (Some(k), None) => Some(k),
        _ => None,
    }
}

impl TableData {
    /// Index of the primary-key column when the key is a single column:
    /// the only case where rows can be targeted by their key.
    pub fn single_key(&self) -> Option<usize> {
        let key = paging_key(&self.columns)?;
        self.columns.iter().position(|c| c.name == key.name)
    }

    /// Why rows can't be edited here, or `None` when they can.
    pub fn read_only_reason(&self) -> Option<ReadOnly> {
        if self.read_only {
            return Some(ReadOnly::Connection);
        }
        if self.columns.is_empty() {
            return Some(ReadOnly::NoColumns);
        }
        match self.columns.iter().filter(|c| c.primary_key).count() {
            0 => Some(ReadOnly::NoPrimaryKey),
            1 => None,
            _ => Some(ReadOnly::CompositeKey),
        }
    }

    /// The identity of row `i` in the grid: its primary-key value, or its
    /// position (`#i`) when the table has no single-column key. Positional
    /// keys never reach SQL: such tables are read-only.
    pub fn key_at(&self, i: usize) -> RowKey {
        match self.single_key() {
            Some(k) => self.rows[i].values[k].clone().unwrap_or_default(),
            None => format!("#{i}"),
        }
    }

    pub fn row_by_key(&self, key: &str) -> Option<&Row> {
        self.rows.get(self.position_of(key)?)
    }

    /// The index of the row whose key is `key` ([`TableData::key_at`]'s
    /// inverse), without building every row's key.
    pub fn position_of(&self, key: &str) -> Option<usize> {
        match self.single_key() {
            Some(k) => self.rows.iter().position(|r| r.values[k].as_deref() == Some(key)),
            None => key.strip_prefix('#')?.parse::<usize>().ok().filter(|&i| i < self.rows.len()),
        }
    }
}

/// A table referencing a row through a foreign key, with how many rows do.
/// Shown under "Foreign keys pointing here" in the inspector.
#[derive(Clone, Debug)]
pub struct Reference {
    /// `table.column` holding the foreign key, e.g. `orders.user_id`.
    pub source: String,
    pub count: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(columns: Vec<Column>, rows: &[&[&str]]) -> TableData {
        TableData {
            table: TableRef::new("public", "t"),
            rows: rows.iter().map(|r| Row { values: r.iter().map(|v| Some(v.to_string())).collect() }).collect(),
            columns,
            stats: TableStats::default(),
            elapsed_ms: 0,
            has_more: false,
            read_only: false,
        }
    }

    fn col(name: &str) -> Column {
        Column::new(name, "int4", ColumnKind::Number).editable()
    }

    #[test]
    fn a_new_row_shows_what_postgres_will_store() {
        let expr = |sql: &str| col("c").not_null().default(ColumnDefault::Expression(sql.into())).when_omitted();
        assert_eq!(expr("'free'::plan_t"), "'free'");
        assert_eq!(expr("'it''s'::character varying(20)"), "'it''s'");
        assert_eq!(expr("now()"), "now()");
        assert_eq!(expr("'a'::text || 'b'::text"), "'a'::text || 'b'::text");
        assert_eq!(expr("('now'::text)::date"), "('now'::text)::date");
        assert_eq!(col("c").not_null().default(ColumnDefault::Auto).when_omitted(), "auto");
        assert_eq!(col("c").when_omitted(), "NULL");
        let needed = col("c").not_null();
        assert!(needed.required() && needed.when_omitted() == "required");
        let filled = Column { insert_trigger: true, ..needed };
        assert!(!filled.required() && filled.when_omitted() == "by trigger");
        let mut computed = col("c").not_null();
        computed.generated = true;
        assert!(!computed.required() && computed.when_omitted() == "auto");
    }

    #[test]
    fn single_primary_key_identifies_rows_by_value() {
        let data = page(vec![col("id").primary_key(), col("n")], &[&["7", "1"], &["9", "1"]]);
        assert_eq!(data.single_key(), Some(0));
        assert_eq!(data.read_only_reason(), None);
        assert_eq!(data.key_at(1), "9");
        assert_eq!(data.row_by_key("9"), Some(&data.rows[1]));
        assert_eq!(data.row_by_key("8"), None);
    }

    #[test]
    fn composite_key_rows_are_distinct_and_read_only() {
        // Same first key column: identifying by it alone would merge rows.
        let data = page(vec![col("a").primary_key(), col("b").primary_key()], &[&["1", "1"], &["1", "2"]]);
        assert_eq!(data.single_key(), None);
        assert_eq!(data.read_only_reason(), Some(ReadOnly::CompositeKey));
        assert_ne!(data.key_at(0), data.key_at(1));
        assert_eq!(data.row_by_key(&data.key_at(1)), Some(&data.rows[1]));
    }

    #[test]
    fn rows_without_primary_key_are_distinct_and_read_only() {
        let data = page(vec![col("a"), col("b")], &[&["1", "1"], &["1", "1"]]);
        assert_eq!(data.read_only_reason(), Some(ReadOnly::NoPrimaryKey));
        assert_ne!(data.key_at(0), data.key_at(1));
        assert_eq!(data.row_by_key(&data.key_at(1)), Some(&data.rows[1]));
        assert_eq!(data.row_by_key("#5"), None);
        assert_eq!(data.row_by_key("1"), None);
    }

    #[test]
    fn table_without_columns_does_not_panic() {
        let mut data = page(vec![], &[&[], &[]]);
        assert_eq!(data.read_only_reason(), Some(ReadOnly::NoColumns));
        assert_eq!(data.single_key(), None);
        assert_ne!(data.key_at(0), data.key_at(1));
        data.rows.clear();
        assert_eq!(data.row_by_key("#0"), None);
    }

    #[test]
    fn read_only_connection_wins() {
        let mut data = page(vec![col("id").primary_key()], &[&["1"]]);
        data.read_only = true;
        assert_eq!(data.read_only_reason(), Some(ReadOnly::Connection));
        // Rows are still identified by their key (selection, references).
        assert_eq!(data.single_key(), Some(0));
        assert_eq!(data.key_at(0), "1");
    }
}
