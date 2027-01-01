//! Reads: the data grid's pages and the SQL console.
//!
//! Values travel as text: the column types come from preparing the
//! statement, the values from the simple-query protocol, already formatted
//! by Postgres. No per-type decoding in Rust, and every type (enums,
//! extensions, `interval`…) displays the way psql would show it.

use std::collections::BTreeSet;
use std::time::Instant;

use strata_core::changeset::{DraftAction, DraftProposal, DraftRow};
use strata_core::console::{QueryError, QueryOutcome, ResultSet};
use strata_core::plan::{PlanOutcome, QueryPlan};
use strata_core::query::{Page, TableQuery};
use strata_core::table::{Column, ColumnKind, Row, TableData, TableRef, TableStats, paging_key};
use strata_drafts::{Analysis, InsertPlan, InsertSource, MAX_DRAFT_ROWS, WriteKind, WritePlan, analyze};
use tokio_postgres::error::ErrorPosition;
use tokio_postgres::types::Kind;
use tokio_postgres::{Client, GenericClient, SimpleQueryMessage};

use crate::introspect::{resolve_table, table_columns};
use crate::{Error, Result};

/// Most rows the console shows for one statement.
const CONSOLE_ROWS: usize = 1_000;

/// Run `sql` with the simple-query protocol and collect its rows as text.
async fn text_rows(client: &impl GenericClient, sql: &str) -> Result<Vec<Row>> {
    Ok(client
        .simple_query(sql)
        .await?
        .into_iter()
        .filter_map(|m| match m {
            SimpleQueryMessage::Row(r) => Some(Row {
                values: (0..r.len()).map(|i| r.get(i).map(String::from)).collect(),
            }),
            _ => None,
        })
        .collect())
}

fn ms(since: Instant) -> u64 {
    since.elapsed().as_millis() as u64
}

/// One page of `table`. `known_columns`: the columns an earlier page of the
/// same table came back with, to skip reading them again.
pub async fn fetch_table(
    client: &mut Client,
    table: &TableRef,
    query: &TableQuery,
    known_columns: Option<Vec<Column>>,
) -> Result<TableData> {
    let columns = match known_columns {
        Some(columns) => columns,
        None => table_columns(client, table).await?,
    };
    for filter in &query.filters {
        strata_drafts::check_condition(&filter.sql).map_err(Error::Refused)?;
    }
    // Filters are SQL typed by people: make sure the whole thing is still a
    // single read before it goes anywhere near the server.
    let sql = match analyze(&query.page_sql(table, paging_key(&columns))) {
        Ok(Analysis::Read { sql, .. }) => sql,
        Ok(Analysis::Refused(why)) => return Err(Error::Refused(why)),
        Ok(Analysis::Write(_) | Analysis::Insert(_)) | Err(_) => {
            return Err(Error::Refused("The filters don't form a valid read query. Nothing was run.".into()));
        }
    };
    let started = Instant::now();
    // One round trip for the whole read-only transaction: it matters through
    // an SSH tunnel, once per page while scrolling. `sql` is a single
    // statement (checked above); the newlines end any `--` comment.
    let batch = format!("BEGIN TRANSACTION READ ONLY;\n{sql}\n;ROLLBACK");
    let mut rows = match text_rows(client, &batch).await {
        Ok(rows) => rows,
        Err(e) => {
            // The failed statement left the transaction open and aborted.
            let _ = client.batch_execute("ROLLBACK").await;
            return Err(e);
        }
    };
    // page_sql asks for one extra row: its presence means a next page.
    let has_more = rows.len() > query.limit;
    rows.truncate(query.limit);
    let elapsed_ms = ms(started);
    // The size and row estimate only show for the first page.
    let stats = if query.page == Page::First {
        client
            .query_opt(
                "SELECT greatest(c.reltuples, 0)::float8, pg_total_relation_size(c.oid)
                 FROM pg_class c WHERE c.oid = to_regclass($1)",
                &[&table.sql()],
            )
            .await?
            .map(|r| TableStats {
                row_estimate: r.get::<_, f64>(0) as u64,
                size_bytes: r.get::<_, i64>(1) as u64,
            })
            .unwrap_or_default()
    } else {
        TableStats::default()
    };
    Ok(TableData {
        table: table.clone(),
        columns,
        rows,
        stats,
        elapsed_ms,
        has_more,
        read_only: false,
    })
}

/// Most values a column filter lists.
pub const COLUMN_VALUES: usize = 50;

/// The most frequent values of `column` among the rows `query` keeps (its
/// own header filter left out), with their count. `search` narrows them.
pub async fn column_values(
    client: &mut Client,
    table: &TableRef,
    query: &TableQuery,
    column: &str,
    search: &str,
) -> Result<Vec<(Option<String>, u64)>> {
    let columns = table_columns(client, table).await?;
    let col = columns
        .iter()
        .find(|c| c.name == column)
        .ok_or_else(|| Error::Refused(format!("{} has no column {column}", table.sql())))?;
    for filter in &query.filters {
        strata_drafts::check_condition(&filter.sql).map_err(Error::Refused)?;
    }
    let sql = match analyze(&query.without_column(column).values_sql(table, col, search, COLUMN_VALUES)) {
        Ok(Analysis::Read { sql, .. }) => sql,
        Ok(Analysis::Refused(why)) => return Err(Error::Refused(why)),
        Ok(Analysis::Write(_) | Analysis::Insert(_)) | Err(_) => {
            return Err(Error::Refused("The filters don't form a valid read query. Nothing was run.".into()));
        }
    };
    let tx = client.build_transaction().read_only(true).start().await?;
    let rows = text_rows(&tx, &sql).await?;
    tx.rollback().await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let mut v = r.values.into_iter();
            let value = v.next().flatten();
            let count = v.next().flatten().and_then(|n| n.parse().ok()).unwrap_or(0);
            (value, count)
        })
        .collect())
}

/// How the console labels and aligns a result column.
fn result_column(c: &tokio_postgres::Column) -> Column {
    let ty = c.type_();
    let (name, kind) = match ty.kind() {
        Kind::Enum(labels) => (ty.name().to_string(), ColumnKind::Enum(labels.clone())),
        Kind::Array(member) => (format!("{}[]", member.name()), ColumnKind::Text),
        _ => {
            let kind = match ty.name() {
                "int2" | "int4" | "int8" | "numeric" | "float4" | "float8" | "oid" | "money" => ColumnKind::Number,
                "json" | "jsonb" => ColumnKind::Json,
                "date" | "time" | "timetz" | "timestamp" | "timestamptz" | "interval" => ColumnKind::Timestamp,
                _ => ColumnKind::Text,
            };
            (ty.name().to_string(), kind)
        }
    };
    Column::new(c.name(), name, kind)
}

/// psql's `LINE n: …` and caret under the 1-based character `position`.
fn caret(sql: &str, position: usize) -> (Option<u32>, String) {
    let mut offset = 0;
    for (n, line) in sql.lines().enumerate() {
        let len = line.chars().count();
        if position <= offset + len + 1 {
            let prefix = format!("LINE {}: ", n + 1);
            let column = position.saturating_sub(offset + 1);
            let pad = " ".repeat(prefix.len() + column);
            return (Some(n as u32 + 1), format!("{prefix}{line}\n{pad}^"));
        }
        offset += len + 1;
    }
    (None, String::new())
}

fn failure(message: impl Into<String>, elapsed_ms: u64) -> QueryOutcome {
    QueryOutcome::Failed(QueryError {
        message: message.into(),
        line: None,
        context: String::new(),
        suggestion: None,
        elapsed_ms,
    })
}

/// A server error as the console shows it. `positioned_in` is the text the
/// error position refers to, if it is the user's own statement.
fn server_failure(e: Error, positioned_in: Option<&str>, elapsed_ms: u64) -> Result<QueryOutcome> {
    server_error(e, positioned_in, elapsed_ms).map(QueryOutcome::Failed)
}

fn server_error(e: Error, positioned_in: Option<&str>, elapsed_ms: u64) -> Result<QueryError> {
    let Error::Postgres(pg) = &e else { return Err(e) };
    let Some(db) = pg.as_db_error() else { return Err(e) };
    let mut message = db.message().to_string();
    if let Some(hint) = db.hint() {
        message.push_str(&format!("\nHINT: {hint}"));
    }
    let (line, context) = match (db.position(), positioned_in) {
        (Some(ErrorPosition::Original(pos)), Some(sql)) => caret(sql, *pos as usize),
        _ => (None, String::new()),
    };
    Ok(QueryError {
        message,
        line,
        context,
        suggestion: None,
        elapsed_ms,
    })
}

/// One statement from the console.
pub async fn run_sql(client: &mut Client, connection: &str, sql: &str) -> Result<QueryOutcome> {
    let started = Instant::now();
    match analyze(sql) {
        // Not valid SQL for the parser: ask the server where it breaks.
        // Preparing a statement never executes it.
        Err(parse_error) => {
            let text = sql.trim().trim_end_matches(';').trim();
            match client.prepare(text).await {
                Err(e) => server_failure(e.into(), Some(text), ms(started)),
                Ok(_) => Ok(failure(
                    format!("Strata couldn't analyze this statement ({parse_error}). Nothing was run."),
                    ms(started),
                )),
            }
        }
        Ok(Analysis::Refused(why)) => Ok(failure(why, ms(started))),
        Ok(Analysis::Read { sql, cursor }) => match read(client, &sql, cursor, started).await {
            Ok(outcome) => Ok(outcome),
            Err(e) => server_failure(e, Some(&sql), ms(started)),
        },
        Ok(Analysis::Write(plan)) => match draft(client, connection, &plan, started).await {
            Ok(outcome) => Ok(outcome),
            // The position would point into the preview query, not the
            // user's statement: drop it.
            Err(e) => server_failure(e, None, ms(started)),
        },
        Ok(Analysis::Insert(plan)) => match draft_insert(client, connection, &plan, started).await {
            Ok(outcome) => Ok(outcome),
            Err(e) => server_failure(e, None, ms(started)),
        },
    }
}

/// Run a read in a `READ ONLY` transaction that is always rolled back.
async fn read(client: &mut Client, sql: &str, cursor: bool, started: Instant) -> Result<QueryOutcome> {
    let tx = client.build_transaction().read_only(true).start().await?;
    let result = async {
        let prepared = tx.prepare(sql).await?;
        let columns: Vec<Column> = prepared.columns().iter().map(result_column).collect();
        let rows = if cursor {
            // A cursor fetches the first rows without materializing a huge
            // result on either side.
            tx.batch_execute(&format!("DECLARE strata_console NO SCROLL CURSOR FOR {sql}")).await?;
            text_rows(&tx, &format!("FETCH FORWARD {CONSOLE_ROWS} FROM strata_console")).await?
        } else {
            let mut rows = text_rows(&tx, sql).await?;
            rows.truncate(CONSOLE_ROWS);
            rows
        };
        Ok::<_, Error>((columns, rows))
    }
    .await;
    let _ = tx.rollback().await;
    let (columns, rows) = result?;
    let note = (rows.len() == CONSOLE_ROWS).then(|| format!("Showing the first {CONSOLE_ROWS} rows."));
    Ok(QueryOutcome::Rows(ResultSet {
        columns,
        rows,
        elapsed_ms: ms(started),
        note,
    }))
}

/// The plan of a read. Estimated, nothing runs; with `measure`, the whole
/// statement does (`EXPLAIN ANALYZE`), in a `READ ONLY` transaction that is
/// always rolled back.
pub async fn explain(client: &mut Client, sql: &str, measure: bool) -> Result<PlanOutcome> {
    let started = Instant::now();
    let sql = match analyze(sql) {
        // `cursor`: a plain SELECT, VALUES or WITH.
        Ok(Analysis::Read { sql, cursor: true }) => sql,
        Ok(Analysis::Read { .. }) => return Ok(PlanOutcome::Unavailable("This statement has no plan of its own. Run it to see its result.".into())),
        Ok(Analysis::Write(_) | Analysis::Insert(_)) => {
            return Ok(PlanOutcome::Unavailable("Only reads have their plan shown. Nothing was run.".into()));
        }
        Ok(Analysis::Refused(why)) => return Ok(PlanOutcome::Unavailable(why)),
        Err(parse_error) => {
            // The server says where it breaks. Preparing executes nothing.
            let text = sql.trim().trim_end_matches(';').trim();
            return match client.prepare(text).await {
                Err(e) => server_error(e.into(), Some(text), ms(started)).map(PlanOutcome::Failed),
                Ok(_) => Ok(PlanOutcome::Unavailable(format!("Strata couldn't analyze this statement ({parse_error}). Nothing was run."))),
            };
        }
    };
    // First alone, for errors to point into the user's own text.
    if let Err(e) = client.prepare(&sql).await {
        return server_error(e.into(), Some(&sql), ms(started)).map(PlanOutcome::Failed);
    }
    let options = if measure { "ANALYZE, FORMAT JSON" } else { "FORMAT JSON" };
    let tx = client.build_transaction().read_only(true).start().await?;
    let answer = text_rows(&tx, &format!("EXPLAIN ({options}) {sql}")).await;
    let _ = tx.rollback().await;
    let rows = match answer {
        Ok(rows) => rows,
        Err(e) => return server_error(e, None, ms(started)).map(PlanOutcome::Failed),
    };
    let json: Vec<String> = rows.into_iter().filter_map(|r| r.values.into_iter().next().flatten()).collect();
    Ok(match QueryPlan::parse(&json.join("\n")) {
        Ok(plan) => PlanOutcome::Plan(plan),
        Err(why) => PlanOutcome::Unavailable(why),
    })
}

/// Turn an `UPDATE` or `DELETE` into a draft: read the rows it would touch
/// (and, for updates, the new values computed by the server) without
/// changing anything.
async fn draft(client: &mut Client, connection: &str, plan: &WritePlan, started: Instant) -> Result<QueryOutcome> {
    let table = match resolve_table(client, &plan.relation, connection).await {
        Ok(t) => t,
        Err(Error::Refused(why)) => return Ok(failure(why, ms(started))),
        Err(e) => return Err(e),
    };
    let columns = table_columns(client, &table).await?;
    let pk: Vec<usize> = (0..columns.len()).filter(|&i| columns[i].primary_key).collect();
    let [key] = pk.as_slice() else {
        return Ok(failure(
            format!("{table} needs a single-column primary key for its rows to become a draft. Nothing was run."),
            ms(started),
        ));
    };
    for name in &plan.set_columns {
        let Some(column) = columns.iter().find(|c| &c.name == name) else {
            return Ok(failure(format!("column \"{name}\" of relation {table} does not exist"), ms(started)));
        };
        if column.primary_key {
            return Ok(failure("Changing a primary key can't become a draft yet. Nothing was run.", ms(started)));
        }
        if !column.editable {
            return Ok(failure(format!("Column {name} can't be edited (generated or identity). Nothing was run."), ms(started)));
        }
    }

    let tx = client.build_transaction().read_only(true).start().await?;
    let rows = text_rows(&tx, &plan.preview_sql).await;
    let _ = tx.rollback().await;
    let rows = rows?;
    if rows.len() > MAX_DRAFT_ROWS {
        return Ok(failure(
            format!("This would change more than {MAX_DRAFT_ROWS} rows, too many to review as a draft. Narrow the WHERE clause. Nothing was run."),
            ms(started),
        ));
    }

    let n = columns.len();
    let mut seen = BTreeSet::new();
    let mut draft_rows = vec![];
    for row in rows {
        if row.values.len() != n + plan.set_columns.len() {
            return Err(Error::Refused("The preview returned an unexpected shape. Nothing was run.".into()));
        }
        // An UPDATE … FROM join can match a row several times; Postgres
        // updates it once.
        if !seen.insert(row.values[*key].clone()) {
            continue;
        }
        let stored = Row { values: row.values[..n].to_vec() };
        let action = match plan.kind {
            WriteKind::Delete => DraftAction::Delete,
            WriteKind::Update => DraftAction::Update(
                plan.set_columns.iter().cloned().zip(row.values[n..].iter().cloned()).collect(),
            ),
        };
        draft_rows.push(DraftRow { stored, action });
    }
    Ok(QueryOutcome::Intercepted {
        table: table.clone(),
        affected: draft_rows.len() as u64,
        draft: DraftProposal {
            table,
            columns,
            rows: draft_rows,
        },
    })
}

/// Turn an `INSERT` into new rows of a draft: compute the values it gives
/// without inserting anything.
async fn draft_insert(client: &mut Client, connection: &str, plan: &InsertPlan, started: Instant) -> Result<QueryOutcome> {
    let refused = |why: String| Ok(failure(format!("{why}. Nothing was run."), ms(started)));
    let table = match resolve_table(client, &plan.relation, connection).await {
        Ok(t) => t,
        Err(Error::Refused(why)) => return Ok(failure(why, ms(started))),
        Err(e) => return Err(e),
    };
    let columns = table_columns(client, &table).await?;
    if columns.iter().filter(|c| c.primary_key).count() != 1 {
        return refused(format!("{table} needs a single-column primary key for its rows to become a draft"));
    }

    let tx = client.build_transaction().read_only(true).start().await?;
    let read = async {
        let width = match &plan.source {
            InsertSource::Defaults => 0,
            InsertSource::Values(rows) => rows[0].len(),
            InsertSource::Select(sql) => tx.prepare(sql).await?.columns().len(),
        };
        let targets = plan.targets(&columns, width).map_err(Error::Refused)?;
        let rows = match plan.preview_sql(&targets).map_err(Error::Refused)? {
            Some(sql) => text_rows(&tx, &sql).await?,
            None => vec![Row { values: vec![] }],
        };
        let too_long = |row: &Row| targets.iter().zip(&row.values).find_map(|(c, v)| c.too_long(v.as_deref()?));
        if let Some(why) = rows.iter().find_map(too_long) {
            return Err(Error::Refused(why));
        }
        Ok::<_, Error>((targets, rows))
    }
    .await;
    let _ = tx.rollback().await;
    let (targets, rows) = match read {
        Ok(read) => read,
        Err(Error::Refused(why)) => return refused(why),
        Err(e) => return Err(e),
    };
    if rows.len() > MAX_DRAFT_ROWS {
        return refused(format!("This would add more than {MAX_DRAFT_ROWS} rows, too many to review as a draft"));
    }

    let given = |row: usize, i: usize| match &plan.source {
        InsertSource::Values(rows) => rows[row][i].is_some(),
        _ => true,
    };
    let draft_rows: Vec<DraftRow> = rows
        .iter()
        .enumerate()
        .map(|(n, row)| {
            let cell = |c: &Column| {
                let i = targets.iter().position(|t| t.name == c.name).filter(|&i| given(n, i))?;
                Some((c.name.clone(), row.values[i].clone()))
            };
            DraftRow { stored: Row { values: vec![None; columns.len()] }, action: DraftAction::Insert(columns.iter().filter_map(cell).collect()) }
        })
        .collect();
    Ok(QueryOutcome::Intercepted {
        table: table.clone(),
        affected: draft_rows.len() as u64,
        draft: DraftProposal { table, columns, rows: draft_rows },
    })
}

#[cfg(test)]
mod tests {
    use super::caret;

    #[test]
    fn caret_points_at_the_error() {
        assert_eq!(caret("SELEC email FROM users", 1), (Some(1), "LINE 1: SELEC email FROM users\n        ^".into()));
        let (line, context) = caret("SELECT id\nFROM userz", 16);
        assert_eq!(line, Some(2));
        assert_eq!(context, "LINE 2: FROM userz\n             ^");
    }
}
