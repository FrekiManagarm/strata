//! The explorer tree: connections, databases, schemas, tables and columns.

use super::connection::{ConnectionColor, Environment};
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
    /// A saved connection, with the color picked for it.
    Connection(Environment, Option<ConnectionColor>),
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

// ------------------------------------------------------------------ scopes
//
// The data screen's navigation reads the tree one level at a time: the rail
// lists connections, the breadcrumb a connection's databases and schemas,
// the schema panel one schema's tables. These helpers keep the shape of the
// tree (connection > database > schema > "tables" folder > table >
// "columns" folder > column) in one place.

/// A saved connection as the rail shows it.
pub struct ConnectionEntry<'a> {
    pub node: &'a CatalogNode,
    pub environment: Environment,
    pub color: Option<ConnectionColor>,
}

impl<'a> ConnectionEntry<'a> {
    /// Name of the saved connection.
    pub fn name(&self) -> &'a str {
        &self.node.label
    }

    /// Whether writes are refused: forced by the environment or set on the
    /// connection (the backend tags the node's meta with `read-only`).
    pub fn read_only(&self) -> bool {
        self.environment.forces_read_only() || self.node.meta.contains("read-only")
    }

    /// Two letters for the rail's connection tile: `staging` → `ST`.
    pub fn initials(&self) -> String {
        initials(&self.node.label)
    }

    /// The connection's databases.
    pub fn databases(&self) -> Vec<&'a CatalogNode> {
        self.node.children.iter().filter(|n| n.kind == NodeKind::Database).collect()
    }

    /// Why the connection has no tree, when introspection failed.
    pub fn error(&self) -> Option<&'a CatalogNode> {
        self.node.children.iter().find(|n| n.id.starts_with("err:"))
    }
}

/// Two uppercase letters naming `label`: the first letters of its first two
/// words when it has several (`prod-eu` → `PE`), else its first two letters.
pub fn initials(label: &str) -> String {
    let words: Vec<&str> = label.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let letters: String = match words.as_slice() {
        [] => String::new(),
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

/// Every saved connection, in tree order, looking inside project folders.
pub fn connections(nodes: &[CatalogNode]) -> Vec<ConnectionEntry<'_>> {
    let mut out = vec![];
    fn walk<'a>(n: &'a CatalogNode, out: &mut Vec<ConnectionEntry<'a>>) {
        match &n.kind {
            NodeKind::Connection(env, color) => out.push(ConnectionEntry {
                node: n,
                environment: *env,
                color: *color,
            }),
            NodeKind::Folder => n.children.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    nodes.iter().for_each(|n| walk(n, &mut out));
    out
}

/// The schemas of a database node.
pub fn schemas(database: &CatalogNode) -> Vec<&CatalogNode> {
    database
        .children
        .iter()
        .filter(|n| n.kind == NodeKind::Folder && n.id.starts_with("s:"))
        .collect()
}

/// The child folder of `node` labelled `label` (`tables`, `columns`…).
fn folder<'a>(node: &'a CatalogNode, label: &str) -> Option<&'a CatalogNode> {
    node.children.iter().find(|n| n.kind == NodeKind::Folder && n.label == label)
}

/// The tables of a schema node (views excluded).
pub fn schema_tables(schema: &CatalogNode) -> Vec<TableEntry<'_>> {
    folder(schema, "tables").map(|f| tables(&f.children)).unwrap_or_default()
}

/// The schema's other folders (views, functions, sequences) with how many
/// objects each holds, and the openable ones among them (views).
pub fn schema_extras(schema: &CatalogNode) -> Vec<(&CatalogNode, String)> {
    schema
        .children
        .iter()
        .filter(|n| n.kind == NodeKind::Folder && n.label != "tables")
        .map(|n| {
            let count = if n.meta.is_empty() { n.children.len().to_string() } else { n.meta.clone() };
            (n, count)
        })
        .collect()
}

/// The columns of a table node: `(name, type, badge)`.
pub fn table_columns(table: &CatalogNode) -> Vec<&CatalogNode> {
    folder(table, "columns")
        .map(|f| f.children.iter().filter(|n| matches!(n.kind, NodeKind::Column { .. })).collect())
        .unwrap_or_default()
}

/// Where a table sits in the tree.
pub struct TablePath<'a> {
    pub connection: ConnectionEntry<'a>,
    pub database: &'a CatalogNode,
    pub schema: &'a CatalogNode,
    pub table: &'a CatalogNode,
}

/// Find `table` in the tree. A table tagged with a connection is looked for
/// on that connection only; an untagged one (the mock) on every connection.
pub fn locate<'a>(nodes: &'a [CatalogNode], table: &TableRef) -> Option<TablePath<'a>> {
    for connection in connections(nodes) {
        if !table.connection.is_empty() && connection.name() != table.connection {
            continue;
        }
        for database in connection.databases() {
            for schema in schemas(database) {
                let found = schema.children.iter().filter(|f| f.kind == NodeKind::Folder).find_map(|f| {
                    f.children.iter().find(|n| {
                        matches!(&n.kind, NodeKind::Table { table: t, .. }
                            if t.schema == table.schema && t.name == table.name
                                && (table.connection.is_empty() || t.connection == table.connection))
                    })
                });
                if let Some(node) = found {
                    return Some(TablePath {
                        connection: ConnectionEntry {
                            node: connection.node,
                            environment: connection.environment,
                            color: connection.color,
                        },
                        database,
                        schema,
                        table: node,
                    });
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    fn tree() -> Vec<CatalogNode> {
        let table = |name: &str, conn: &str| {
            CatalogNode::new(
                format!("t:{conn}/{name}"),
                name,
                NodeKind::Table {
                    table: TableRef::new("public", name).on(conn),
                    vector: false,
                },
            )
            .meta("12")
            .children(vec![CatalogNode::new(format!("f:{name}:cols"), "columns", NodeKind::Folder).children(vec![
                CatalogNode::new(format!("col:{name}.id"), "id", NodeKind::Column { badge: Some(Badge::PrimaryKey) }).meta("int8"),
            ])])
        };
        let conn = |name: &str, env: Environment, meta: &str| {
            CatalogNode::new(format!("c:{name}"), name, NodeKind::Connection(env, None)).meta(meta).children(vec![
                CatalogNode::new(format!("d:{name}/app"), "app", NodeKind::Database).children(vec![
                    CatalogNode::new(format!("s:{name}/public"), "public", NodeKind::Folder).children(vec![
                        CatalogNode::new("f:tables", "tables", NodeKind::Folder)
                            .children(vec![table("users", name), table("orders", name)]),
                        CatalogNode::new("f:views", "views", NodeKind::Folder).meta("2"),
                    ]),
                ]),
            ])
        };
        vec![
            CatalogNode::new("p:acme", "acme", NodeKind::Folder).children(vec![conn("prod-eu", Environment::Prod, "prod")]),
            conn("local", Environment::Local, "local · read-only"),
        ]
    }

    #[test]
    fn connections_look_inside_projects() {
        let t = tree();
        let names: Vec<&str> = connections(&t).iter().map(|c| c.name()).collect();
        assert_eq!(names, ["prod-eu", "local"]);
        assert!(connections(&t).iter().all(|c| c.read_only()));
    }

    #[test]
    fn initials_take_two_letters() {
        assert_eq!(initials("staging"), "ST");
        assert_eq!(initials("prod-eu"), "PE");
        assert_eq!(initials("my db"), "MD");
        assert_eq!(initials("x"), "X");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn scopes_follow_the_tree() {
        let t = tree();
        let c = &connections(&t)[1];
        let db = c.databases()[0];
        let schema = schemas(db)[0];
        let names: Vec<&str> = schema_tables(schema).iter().map(|e| e.table.name.as_str()).collect();
        assert_eq!(names, ["users", "orders"]);
        let extras: Vec<(&str, String)> = schema_extras(schema).iter().map(|(n, k)| (n.label.as_str(), k.clone())).collect();
        assert_eq!(extras, [("views", "2".to_string())]);
        assert_eq!(table_columns(schema_tables(schema)[0].node)[0].label, "id");
    }

    #[test]
    fn locate_respects_the_connection() {
        let t = tree();
        let path = locate(&t, &TableRef::new("public", "orders").on("local")).unwrap();
        assert_eq!(path.connection.name(), "local");
        assert_eq!(path.table.label, "orders");
        // Untagged tables (the mock) match on any connection.
        assert_eq!(locate(&t, &TableRef::new("public", "users")).unwrap().connection.name(), "prod-eu");
        assert!(locate(&t, &TableRef::new("public", "nope")).is_none());
    }
}
