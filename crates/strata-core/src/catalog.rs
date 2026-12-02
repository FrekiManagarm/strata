//! The explorer tree: connections, databases, schemas, tables and columns.

use super::connection::Environment;
use super::table::TableRef;

/// Marker shown in front of a column-like node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    PrimaryKey,
    Unique,
    Index,
}

impl Badge {
    pub fn label(self) -> &'static str {
        match self {
            Badge::PrimaryKey => "PK",
            Badge::Unique => "UQ",
            Badge::Index => "IX",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    Connection(Environment),
    Database,
    /// A grouping node: schema, "tables", "columns", "indexes"…
    Folder,
    Table {
        table: TableRef,
        /// Has a pgvector column: opens in the vector explorer.
        vector: bool,
    },
    /// A column, key or index.
    Column { badge: Option<Badge> },
}

#[derive(Clone, Debug)]
pub struct CatalogNode {
    /// Unique across the whole tree; remembers expansion and selection.
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    /// Right-aligned detail: row count, type, environment…
    pub meta: String,
    pub children: Vec<CatalogNode>,
}

impl CatalogNode {
    pub fn new(id: impl Into<String>, label: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            meta: String::new(),
            children: vec![],
        }
    }

    pub fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = meta.into();
        self
    }

    pub fn children(mut self, children: Vec<CatalogNode>) -> Self {
        self.children = children;
        self
    }

    /// Whether the node shows a disclosure chevron. Containers do even before
    /// their children are loaded; columns never do.
    pub fn expandable(&self) -> bool {
        !self.children.is_empty() || !matches!(self.kind, NodeKind::Column { .. })
    }

    /// Whether the node or one of its descendants matches the lower-case
    /// filter `q` (an empty filter matches everything).
    pub fn matches(&self, q: &str) -> bool {
        q.is_empty()
            || self.label.to_lowercase().contains(q)
            || self.children.iter().any(|c| c.matches(q))
    }
}

/// A table found in the catalog, for the command palette.
pub struct TableEntry<'a> {
    pub table: &'a TableRef,
    pub vector: bool,
    pub node: &'a CatalogNode,
}

/// A column found in the catalog, with the table it belongs to.
pub struct ColumnEntry<'a> {
    pub table: &'a TableRef,
    pub node: &'a CatalogNode,
}

/// Every table in the tree, depth first.
pub fn tables(nodes: &[CatalogNode]) -> Vec<TableEntry<'_>> {
    let mut out = vec![];
    fn walk<'a>(n: &'a CatalogNode, out: &mut Vec<TableEntry<'a>>) {
        if let NodeKind::Table { table, vector } = &n.kind {
            out.push(TableEntry {
                table,
                vector: *vector,
                node: n,
            });
        }
        n.children.iter().for_each(|c| walk(c, out));
    }
    nodes.iter().for_each(|n| walk(n, &mut out));
    out
}

/// Every column (not keys or indexes) in the tree, with its table.
pub fn columns(nodes: &[CatalogNode]) -> Vec<ColumnEntry<'_>> {
    let mut out = vec![];
    fn walk<'a>(n: &'a CatalogNode, table: Option<&'a TableRef>, out: &mut Vec<ColumnEntry<'a>>) {
        let table = match &n.kind {
            NodeKind::Table { table, .. } => Some(table),
            NodeKind::Column { badge } if *badge != Some(Badge::Index) && n.id.starts_with("col:") => {
                if let Some(table) = table {
                    out.push(ColumnEntry { table, node: n });
                }
                table
            }
            _ => table,
        };
        n.children.iter().for_each(|c| walk(c, table, out));
    }
    nodes.iter().for_each(|n| walk(n, None, &mut out));
    out
}
