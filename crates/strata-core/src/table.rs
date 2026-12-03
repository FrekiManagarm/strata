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
    pub kind: ColumnKind,
    pub primary_key: bool,
    pub unique: bool,
    /// Whether the inspector lets the user change it.
    pub editable: bool,
}

impl Column {
    pub fn new(name: impl Into<String>, ty: impl Into<String>, kind: ColumnKind) -> Self {
        let ty = ty.into();
        Self {
            name: name.into(),
            sql_type: ty.clone(),
            ty,
            kind,
            primary_key: false,
            unique: false,
            editable: false,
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

    pub fn is_number(&self) -> bool {
        self.kind == ColumnKind::Number
    }

    pub fn is_json(&self) -> bool {
        self.kind == ColumnKind::Json
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// One value per column, in column order.
    pub values: Vec<Value>,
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
    /// Index of the column that identifies rows (first primary key, else 0).
    pub fn key_index(&self) -> usize {
        self.columns.iter().position(|c| c.primary_key).unwrap_or(0)
    }

    pub fn key_column(&self) -> &Column {
        &self.columns[self.key_index()]
    }

    /// The identifying value of `row`.
    pub fn key_of(&self, row: &Row) -> RowKey {
        row.values[self.key_index()].clone().unwrap_or_default()
    }

    pub fn row_by_key(&self, key: &str) -> Option<&Row> {
        self.rows.iter().find(|r| self.key_of(r) == key)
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
