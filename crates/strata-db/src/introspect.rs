//! What the database contains, read from `pg_catalog`.

use std::collections::BTreeMap;

use strata_core::catalog::{Badge, CatalogNode, NodeKind};
use strata_core::graph::{self, CENTER_FIELDS, CHILD_ROWS, Children, GraphRow, Parent, RowGraph};
use strata_core::sql::{ident, quote};
use strata_core::table::{Column, ColumnDefault, ColumnKind, ForeignKey, Reference, RowKey, TableRef};
use tokio_postgres::Client;

use crate::{Error, Result};

/// Schemas Strata never shows.
const USER_SCHEMAS: &str = "n.nspname <> 'information_schema' AND n.nspname NOT LIKE 'pg\\_%'";

/// A column with the table it belongs to.
struct CatalogColumn {
    schema: String,
    table: String,
    column: Column,
    vector: bool,
}

/// Columns of every user relation, or of the one named `only` (as SQL,
/// e.g. `public.users`). Editable flags are final: a column is editable
/// when its table is a real table with a primary key, and the column is
/// neither part of that key nor generated.
async fn load_columns(client: &Client, only: Option<&str>) -> Result<Vec<CatalogColumn>> {
    let sql = format!(
        "SELECT n.nspname::text, c.relname::text, a.attname::text,
                CASE WHEN t.typcategory = 'A' THEN et.typname::text || '[]' ELSE t.typname::text END,
                -- The type Apply casts values to. Without a length,
                -- `character` and `bit` mean char(1) / bit(1), and an
                -- explicit cast to them truncates silently: cast to the
                -- unbounded bpchar / varbit and let the column enforce its
                -- own length (an error, never a cut).
                CASE t.typname
                     WHEN 'bpchar' THEN 'bpchar' WHEN '_bpchar' THEN 'bpchar[]'
                     WHEN 'bit' THEN 'varbit' WHEN '_bit' THEN 'varbit[]'
                     ELSE format_type(a.atttypid, NULL) END,
                t.typcategory::text,
                t.typtype::text,
                CASE WHEN t.typtype = 'e'
                     THEN ARRAY(SELECT e.enumlabel::text FROM pg_enum e WHERE e.enumtypid = t.oid ORDER BY e.enumsortorder)
                     ELSE '{{}}'::text[] END,
                EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conrelid = c.oid AND k.contype = 'p' AND a.attnum = ANY (k.conkey)),
                -- An index is enough: many tools never declare a constraint.
                EXISTS (SELECT 1 FROM pg_index x WHERE x.indrelid = c.oid AND x.indisunique AND NOT x.indisprimary
                        AND x.indpred IS NULL AND x.indnkeyatts = 1 AND x.indkey[0] = a.attnum),
                a.attgenerated <> '' OR a.attidentity = 'a',
                c.relkind IN ('r', 'p'),
                fk.target,
                -- A domain can refuse NULL and carry a default as well.
                a.attnotnull OR CASE WHEN t.typtype = 'd' THEN
                     (WITH RECURSIVE up AS (
                          SELECT t.typnotnull AS nn, t.typbasetype AS base
                          UNION ALL SELECT b.typnotnull, b.typbasetype FROM up JOIN pg_type b ON b.oid = up.base)
                      SELECT bool_or(nn) FROM up)
                     ELSE false END,
                a.attidentity <> '',
                -- Only read for one table: the catalog doesn't show it.
                CASE WHEN $1::text IS NOT NULL AND a.attgenerated = '' THEN
                     COALESCE((SELECT pg_get_expr(d.adbin, d.adrelid) FROM pg_attrdef d WHERE d.adrelid = c.oid AND d.adnum = a.attnum),
                              t.typdefault)
                END,
                format_type(a.atttypid, a.atttypmod),
                -- Row (1), BEFORE (2) and INSERT (4), and not disabled.
                EXISTS (SELECT 1 FROM pg_trigger g WHERE g.tgrelid = c.oid AND g.tgtype & 7 = 7 AND g.tgenabled IN ('O', 'A'))
         FROM pg_attribute a
         JOIN pg_class c ON c.oid = a.attrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         JOIN pg_type t ON t.oid = a.atttypid
         LEFT JOIN pg_type et ON et.oid = t.typelem
         LEFT JOIN LATERAL (
             SELECT ARRAY[fn.nspname::text, fc.relname::text, fa.attname::text] AS target
             FROM pg_constraint k
             JOIN pg_class fc ON fc.oid = k.confrelid
             JOIN pg_namespace fn ON fn.oid = fc.relnamespace
             JOIN pg_attribute fa ON fa.attrelid = k.confrelid AND fa.attnum = k.confkey[1]
             WHERE k.conrelid = c.oid AND k.contype = 'f' AND k.conkey = ARRAY[a.attnum]::int2[]
             ORDER BY k.conname LIMIT 1
         ) fk ON true
         WHERE a.attnum > 0 AND NOT a.attisdropped
           AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
           AND {USER_SCHEMAS}
           AND ($1::text IS NULL OR c.oid = to_regclass($1))
         ORDER BY 1, 2, a.attnum"
    );
    let rows = client.query(&sql, &[&only]).await?;
    let mut out: Vec<CatalogColumn> = rows
        .iter()
        .map(|r| {
            let (ty, typname_category, typtype): (String, String, String) = (r.get(3), r.get(5), r.get(6));
            let kind = if typtype == "e" {
                ColumnKind::Enum(r.get(7))
            } else if ty == "json" || ty == "jsonb" {
                ColumnKind::Json
            } else {
                match typname_category.as_str() {
                    "N" => ColumnKind::Number,
                    "D" => ColumnKind::Timestamp,
                    _ => ColumnKind::Text,
                }
            };
            let mut column = Column::new(r.get::<_, String>(2), ty.clone(), kind);
            column.sql_type = r.get(4);
            column.declared_type = r.get(16);
            column.insert_trigger = r.get(17);
            column.primary_key = r.get(8);
            column.unique = r.get(9);
            let generated: bool = r.get(10);
            let real_table: bool = r.get(11);
            if let Some([schema, table, target]) = r.get::<_, Option<Vec<String>>>(12).as_deref() {
                column.foreign_key = Some(ForeignKey {
                    schema: schema.clone(),
                    table: table.clone(),
                    column: target.clone(),
                });
            }
            column.not_null = r.get(13);
            column.generated = generated;
            column.default = match r.get::<_, Option<String>>(15) {
                _ if r.get(14) => Some(ColumnDefault::Auto),
                Some(sql) if sql.starts_with("nextval(") => Some(ColumnDefault::Auto),
                sql => sql.map(ColumnDefault::Expression),
            };
            // Provisional: tables without a primary key are fixed up below.
            column.editable = real_table && !column.primary_key && !generated;
            CatalogColumn {
                schema: r.get(0),
                table: r.get(1),
                vector: ty == "vector",
                column,
            }
        })
        .collect();
    // Rows of a table without a primary key can't be targeted one by one.
    let mut has_pk: BTreeMap<(String, String), bool> = BTreeMap::new();
    for c in &out {
        *has_pk.entry((c.schema.clone(), c.table.clone())).or_default() |= c.column.primary_key;
    }
    for c in &mut out {
        if !has_pk[&(c.schema.clone(), c.table.clone())] {
            c.column.editable = false;
        }
    }
    Ok(out)
}

/// The columns of `table`, in table order. Errors if it doesn't exist.
pub async fn table_columns(client: &Client, table: &TableRef) -> Result<Vec<Column>> {
    let columns: Vec<Column> = load_columns(client, Some(&table.sql())).await?.into_iter().map(|c| c.column).collect();
    if columns.is_empty() {
        return Err(Error::Refused(format!("relation {table} does not exist or has no columns")));
    }
    Ok(columns)
}

/// Resolve a relation as written in SQL (`users`, `public.users`) to its
/// schema and name, following the search path like Postgres does.
pub async fn resolve_table(client: &Client, relation: &str, connection: &str) -> Result<TableRef> {
    let row = client
        .query_opt(
            "SELECT n.nspname::text, c.relname::text FROM pg_class c
             JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = to_regclass($1)",
            &[&relation],
        )
        .await?
        .ok_or_else(|| Error::Refused(format!("relation {relation} does not exist")))?;
    Ok(TableRef::new(row.get::<_, String>(0), row.get::<_, String>(1)).on(connection))
}

/// Row estimate as the explorer shows it: `2,340`, `412k`, `1.2M`.
fn short_count(n: f64) -> String {
    let n = n.max(0.0);
    if n >= 1_000_000.0 {
        format!("{:.1}M", n / 1_000_000.0).replace(".0M", "M")
    } else if n >= 100_000.0 {
        format!("{}k", (n / 1000.0).round())
    } else {
        let digits = (n.round() as u64).to_string();
        let mut out = String::new();
        for (i, ch) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }
}

/// The subtree under a connection node: one database node with its schemas.
pub async fn catalog(client: &Client, connection: &str, database: &str) -> Result<Vec<CatalogNode>> {
    let relations = client
        .query(
            &format!(
                "SELECT n.nspname::text, c.relname::text, c.relkind::text, c.reltuples::float8
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition AND {USER_SCHEMAS}
                 ORDER BY 1, 2"
            ),
            &[],
        )
        .await?;
    let keys = client
        .query(
            &format!(
                "SELECT n.nspname::text, c.relname::text, k.conname::text, k.contype::text,
                        ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY u(attnum, ord)
                              JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.attnum ORDER BY u.ord)
                 FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE k.contype IN ('p', 'u', 'f') AND {USER_SCHEMAS}
                 ORDER BY 1, 2, k.contype, 3"
            ),
            &[],
        )
        .await?;
    let indexes = client
        .query(
            &format!(
                "SELECT n.nspname::text, t.relname::text, i.relname::text, am.amname::text
                 FROM pg_index x JOIN pg_class i ON i.oid = x.indexrelid JOIN pg_class t ON t.oid = x.indrelid
                 JOIN pg_namespace n ON n.oid = t.relnamespace JOIN pg_am am ON am.oid = i.relam
                 WHERE {USER_SCHEMAS}
                 ORDER BY 1, 2, 3"
            ),
            &[],
        )
        .await?;
    let columns = load_columns(client, None).await?;

    type Key = (String, String);
    let mut cols_by: BTreeMap<Key, Vec<&CatalogColumn>> = BTreeMap::new();
    for c in &columns {
        cols_by.entry((c.schema.clone(), c.table.clone())).or_default().push(c);
    }
    let mut keys_by: BTreeMap<Key, Vec<(String, String, Vec<String>)>> = BTreeMap::new();
    for r in &keys {
        keys_by
            .entry((r.get(0), r.get(1)))
            .or_default()
            .push((r.get(2), r.get(3), r.get(4)));
    }
    let mut idx_by: BTreeMap<Key, Vec<(String, String)>> = BTreeMap::new();
    for r in &indexes {
        idx_by.entry((r.get(0), r.get(1))).or_default().push((r.get(2), r.get(3)));
    }

    // schema → (tables, views)
    let mut schemas: BTreeMap<String, (Vec<CatalogNode>, Vec<CatalogNode>)> = BTreeMap::new();
    for r in &relations {
        let (schema, name, kind, tuples): (String, String, String, f64) = (r.get(0), r.get(1), r.get(2), r.get(3));
        let key = (schema.clone(), name.clone());
        let path = format!("{connection}/{schema}.{name}");
        let table_cols = cols_by.get(&key).map(Vec::as_slice).unwrap_or_default();
        let column_nodes: Vec<CatalogNode> = table_cols
            .iter()
            .map(|c| {
                let badge = if c.column.primary_key {
                    Some(Badge::PrimaryKey)
                } else if c.column.unique {
                    Some(Badge::Unique)
                } else {
                    None
                };
                CatalogNode::new(format!("col:{path}.{}", c.column.name), c.column.name.clone(), NodeKind::Column { badge })
                    .meta(c.column.ty.clone())
            })
            .collect();
        let mut children = vec![
            CatalogNode::new(format!("f:{path}:cols"), "columns", NodeKind::Folder)
                .meta(column_nodes.len().to_string())
                .children(column_nodes),
        ];
        if let Some(keys) = keys_by.get(&key) {
            let nodes: Vec<CatalogNode> = keys
                .iter()
                .map(|(conname, contype, cols)| {
                    let badge = match contype.as_str() {
                        "p" => Some(Badge::PrimaryKey),
                        "u" => Some(Badge::Unique),
                        _ => None,
                    };
                    let label = if contype == "f" { "FK" } else { "" };
                    CatalogNode::new(format!("k:{path}:{conname}"), conname.clone(), NodeKind::Column { badge })
                        .meta(format!("{label}({})", cols.join(", ")).trim().to_string())
                })
                .collect();
            children.push(
                CatalogNode::new(format!("f:{path}:keys"), "keys", NodeKind::Folder)
                    .meta(nodes.len().to_string())
                    .children(nodes),
            );
        }
        if let Some(idx) = idx_by.get(&key) {
            let nodes: Vec<CatalogNode> = idx
                .iter()
                .map(|(iname, method)| {
                    CatalogNode::new(format!("i:{path}:{iname}"), iname.clone(), NodeKind::Column { badge: Some(Badge::Index) })
                        .meta(method.clone())
                })
                .collect();
            children.push(
                CatalogNode::new(format!("f:{path}:idx"), "indexes", NodeKind::Folder)
                    .meta(nodes.len().to_string())
                    .children(nodes),
            );
        }
        let is_view = kind == "v" || kind == "m";
        let node = CatalogNode::new(
            format!("t:{path}"),
            name.clone(),
            NodeKind::Table {
                table: TableRef::new(schema.clone(), name.clone()).on(connection),
                vector: table_cols.iter().any(|c| c.vector),
            },
        )
        .meta(if is_view { String::new() } else { short_count(tuples) })
        .children(children);
        let entry = schemas.entry(schema).or_default();
        if is_view { entry.1.push(node) } else { entry.0.push(node) }
    }

    let schema_count = schemas.len();
    let schema_nodes = schemas
        .into_iter()
        .map(|(schema, (tables, views))| {
            let id = format!("{connection}/{schema}");
            let mut folders = vec![
                CatalogNode::new(format!("f:{id}:tables"), "tables", NodeKind::Folder)
                    .meta(tables.len().to_string())
                    .children(tables),
            ];
            if !views.is_empty() {
                folders.push(
                    CatalogNode::new(format!("f:{id}:views"), "views", NodeKind::Folder)
                        .meta(views.len().to_string())
                        .children(views),
                );
            }
            CatalogNode::new(format!("s:{id}"), schema, NodeKind::Folder).children(folders)
        })
        .collect();
    Ok(vec![
        CatalogNode::new(format!("d:{connection}/{database}"), database, NodeKind::Database)
            .meta(format!("{schema_count} schema{}", if schema_count == 1 { "" } else { "s" }))
            .children(schema_nodes),
    ])
}

/// A foreign key pointing at a table through its single-column primary key.
struct IncomingKey {
    source: TableRef,
    column: String,
    /// `confdeltype`: `c` cascade, `n` set null, `d` set default,
    /// `a` no action, `r` restrict.
    on_delete: String,
}

/// Foreign keys pointing at `table`'s primary key, with the key column.
async fn incoming_keys(client: &Client, table: &TableRef) -> Result<(Column, Vec<IncomingKey>)> {
    let columns = table_columns(client, table).await?;
    let pk: Vec<&Column> = columns.iter().filter(|c| c.primary_key).collect();
    let [pk] = pk.as_slice() else {
        return Err(Error::Refused(format!("{table} needs a single-column primary key")));
    };
    let rows = client
        .query(
            "SELECT n.nspname::text, c.relname::text, k.confdeltype::text,
                    ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY u(attnum, ord)
                          JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.attnum ORDER BY u.ord),
                    ARRAY(SELECT a.attname::text FROM unnest(k.confkey) WITH ORDINALITY u(attnum, ord)
                          JOIN pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = u.attnum ORDER BY u.ord)
             FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE k.contype = 'f' AND k.confrelid = to_regclass($1)
             ORDER BY 1, 2",
            &[&table.sql()],
        )
        .await?;
    let keys = rows
        .iter()
        .filter_map(|r| {
            let (cols, ref_cols): (Vec<String>, Vec<String>) = (r.get(3), r.get(4));
            (cols.len() == 1 && ref_cols == [pk.name.clone()]).then(|| IncomingKey {
                source: TableRef::new(r.get::<_, String>(0), r.get::<_, String>(1)),
                column: cols[0].clone(),
                on_delete: r.get(2),
            })
        })
        .collect();
    Ok(((*pk).clone(), keys))
}

/// Most rows counted per reference; the UI shows larger counts as this.
const COUNT_CAP: i64 = 10_000;

async fn count_referencing(client: &Client, fk: &IncomingKey, pk: &Column, key: &str) -> Result<u64> {
    let sql = format!(
        "SELECT count(*) FROM (SELECT 1 FROM {} WHERE {} = $1::text::{} LIMIT {COUNT_CAP}) s",
        fk.source.sql(),
        ident(&fk.column),
        pk.sql_type
    );
    let n: i64 = client.query_one(&sql, &[&key]).await?.get(0);
    Ok(n as u64)
}

pub async fn references(client: &Client, table: &TableRef, key: &str) -> Result<Vec<Reference>> {
    let Ok((pk, keys)) = incoming_keys(client, table).await else {
        return Ok(vec![]);
    };
    let mut out = vec![];
    for fk in &keys {
        out.push(Reference {
            source: format!("{}.{}", fk.source.name, fk.column),
            count: count_referencing(client, fk, &pk, key).await?,
        });
    }
    Ok(out)
}

/// The single-column primary key of `columns`, if it has one.
fn single_pk(columns: &[Column]) -> Option<&Column> {
    let mut pk = columns.iter().filter(|c| c.primary_key);
    match (pk.next(), pk.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// Up to `limit` rows of `table` where `column = value`, as graph rows:
/// their key and title. `None` when the table has no single-column key.
async fn graph_rows(client: &Client, table: &TableRef, column: &Column, value: &str, limit: usize) -> Result<Option<Vec<GraphRow>>> {
    let columns = table_columns(client, table).await?;
    let Some(pk) = single_pk(&columns) else {
        return Ok(None);
    };
    let title = graph::title_column(&columns).map(|i| &columns[i]).unwrap_or(pk);
    let sql = format!(
        "SELECT {}::text, {}::text FROM {} WHERE {} = $1::text::{} LIMIT {limit}",
        ident(&pk.name),
        ident(&title.name),
        table.sql(),
        ident(&column.name),
        column.sql_type
    );
    let rows = client.query(&sql, &[&value]).await?;
    Ok(Some(
        rows.iter()
            .map(|r| {
                let key: Option<String> = r.get(0);
                let key = key.unwrap_or_default();
                let title: Option<String> = r.get(1);
                GraphRow {
                    table: table.clone(),
                    title: title.filter(|t| !t.is_empty()).unwrap_or_else(|| key.clone()),
                    key,
                }
            })
            .collect(),
    ))
}

/// The row `key` of `table` with the rows it points at and, per foreign key
/// pointing at it, how many rows do and the first few. Composite keys are
/// left out.
pub async fn row_graph(client: &Client, table: &TableRef, key: &str) -> Result<RowGraph> {
    let columns = table_columns(client, table).await?;
    let pk = single_pk(&columns).ok_or_else(|| Error::Refused(format!("{table} needs a single-column primary key")))?;
    let select = columns.iter().map(|c| format!("{}::text", ident(&c.name))).collect::<Vec<_>>().join(", ");
    let row = client
        .query_opt(
            &format!("SELECT {select} FROM {} WHERE {} = $1::text::{}", table.sql(), ident(&pk.name), pk.sql_type),
            &[&key],
        )
        .await?
        .ok_or_else(|| Error::Refused(format!("no row of {table} with {} = {key}", pk.name)))?;
    let values: Vec<Option<String>> = (0..columns.len()).map(|i| row.get(i)).collect();
    let title = graph::title_column(&columns)
        .and_then(|i| values[i].clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| key.to_string());
    let fields = columns
        .iter()
        .zip(&values)
        .take(CENTER_FIELDS)
        .map(|(c, v)| (c.name.clone(), v.clone().unwrap_or_else(|| "NULL".into())))
        .collect();
    let mut sql = vec![format!("select * from {} where {} = {};", table.sql(), ident(&pk.name), quote(key))];

    // Parents: single-column foreign keys out of this row.
    let outgoing = client
        .query(
            "SELECT n.nspname::text, c.relname::text,
                    ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY u(attnum, ord)
                          JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.attnum ORDER BY u.ord),
                    ARRAY(SELECT a.attname::text FROM unnest(k.confkey) WITH ORDINALITY u(attnum, ord)
                          JOIN pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = u.attnum ORDER BY u.ord)
             FROM pg_constraint k JOIN pg_class c ON c.oid = k.confrelid JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE k.contype = 'f' AND k.conrelid = to_regclass($1)
             ORDER BY 1, 2",
            &[&table.sql()],
        )
        .await?;
    let mut parents = vec![];
    for r in &outgoing {
        let (cols, ref_cols): (Vec<String>, Vec<String>) = (r.get(2), r.get(3));
        let ([col], [ref_col]) = (cols.as_slice(), ref_cols.as_slice()) else {
            continue;
        };
        let Some(value) = columns.iter().position(|c| c.name == *col).and_then(|i| values[i].clone()) else {
            continue;
        };
        let parent = TableRef::new(r.get::<_, String>(0), r.get::<_, String>(1)).on(&table.connection);
        let parent_columns = table_columns(client, &parent).await?;
        let Some(ref_column) = parent_columns.iter().find(|c| c.name == *ref_col) else {
            continue;
        };
        sql.push(format!("select * from {} where {} = {};", parent.sql(), ident(ref_col), quote(&value)));
        if let Some(row) = graph_rows(client, &parent, ref_column, &value, 1).await?.and_then(|rows| rows.into_iter().next()) {
            parents.push(Parent { column: col.clone(), row });
        }
    }

    // Children: foreign keys pointing at this row's key.
    let mut children = vec![];
    if let Ok((pk, incoming)) = incoming_keys(client, table).await {
        for fk in incoming {
            let source = fk.source.clone().on(&table.connection);
            let count = count_referencing(client, &fk, &pk, key).await?;
            let column = table_columns(client, &source).await?.into_iter().find(|c| c.name == fk.column);
            let rows = match (&column, count) {
                (Some(column), 1..) => graph_rows(client, &source, column, key, CHILD_ROWS).await?.unwrap_or_default(),
                _ => vec![],
            };
            sql.push(format!("select * from {} where {} = {} limit {CHILD_ROWS};", source.sql(), ident(&fk.column), quote(key)));
            children.push(Children {
                table: source,
                column: fk.column,
                count,
                rows,
            });
        }
    }

    Ok(RowGraph {
        center: GraphRow {
            table: table.clone(),
            key: key.to_string(),
            title,
        },
        key_column: pk.name.clone(),
        fields,
        parents,
        children,
        sql,
    })
}

/// What deleting each row in `keys` would do elsewhere, one level deep.
pub async fn delete_effects(client: &Client, table: &TableRef, keys: &[RowKey]) -> Result<Vec<(RowKey, String)>> {
    if keys.is_empty() {
        return Ok(vec![]);
    }
    let (pk, incoming) = incoming_keys(client, table).await?;
    let mut out = vec![];
    for key in keys {
        for fk in &incoming {
            let n = count_referencing(client, fk, &pk, key).await?;
            if n == 0 {
                continue;
            }
            let shown = if n as i64 >= COUNT_CAP { format!("{COUNT_CAP}+") } else { n.to_string() };
            let (source, column) = (&fk.source, &fk.column);
            let message = match fk.on_delete.as_str() {
                "c" => format!("{shown} linked row(s) in {source} will also be deleted (ON DELETE CASCADE)"),
                "n" => format!("{shown} row(s) in {source} will get {column} = NULL (ON DELETE SET NULL)"),
                "d" => format!("{shown} row(s) in {source} will get the default {column} (ON DELETE SET DEFAULT)"),
                _ => format!("{shown} row(s) in {source} still reference it: Apply will fail and roll back"),
            };
            out.push((key.clone(), message));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::short_count;

    #[test]
    fn counts_read_like_the_design() {
        assert_eq!(short_count(2340.0), "2,340");
        assert_eq!(short_count(12480.0), "12,480");
        assert_eq!(short_count(412_300.0), "412k");
        assert_eq!(short_count(1_248_903.0), "1.2M");
        assert_eq!(short_count(18_000_000.0), "18M");
        assert_eq!(short_count(-1.0), "0");
    }
}
