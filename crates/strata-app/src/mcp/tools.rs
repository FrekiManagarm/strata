//! What each MCP tool does, over the [`Backend`]. Blocking, like the
//! backend: the server runs every call on a blocking thread.
//!
//! A tool that can't do what the agent asked returns `Err` with a message
//! written for the agent (it is shown as the tool's result), never a
//! protocol error.

use serde_json::{Map, Value, json};

use crate::backend::{Backend, agent_connection};
use strata_core::agent::{Access, AgentKind, AgentSession, Proposal, ProposedStatement, SessionStatus};
use strata_core::console::ResultSet;
use strata_core::sql::{ident, quote};
use strata_mcp::{QUERY_ROWS, QUERY_ROWS_MAX, VALUE_CHARS, WAIT_SECONDS_MAX};

pub type Args = Map<String, Value>;

/// JSON for the agent, or why the tool didn't do it.
pub type Outcome = Result<Value, String>;

/// Tables and views outside the system schemas, as one JSON array.
const LIST_TABLES: &str = "SELECT coalesce(json_agg(json_build_object(
        'schema', n.nspname, 'name', c.relname,
        'kind', CASE c.relkind WHEN 'v' THEN 'view' WHEN 'm' THEN 'materialized view' WHEN 'f' THEN 'foreign table' ELSE 'table' END,
        'estimated_rows', CASE WHEN c.reltuples < 0 THEN NULL ELSE c.reltuples::bigint END
    ) ORDER BY n.nspname, c.relname), '[]')::text
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition
      AND n.nspname <> 'information_schema' AND n.nspname NOT LIKE 'pg\\_%'";

/// One table's columns, constraints and indexes as one JSON object, or no
/// row when `{table}` (a quoted literal) names none.
const DESCRIBE_TABLE: &str = "WITH t AS (SELECT to_regclass({table}) AS oid)
    SELECT json_build_object(
        'table', t.oid::regclass::text,
        'columns', (SELECT coalesce(json_agg(json_build_object(
                'name', a.attname, 'type', format_type(a.atttypid, a.atttypmod), 'nullable', NOT a.attnotnull,
                'default', pg_get_expr(d.adbin, d.adrelid), 'primary_key', coalesce(a.attnum = ANY (p.conkey), false)
            ) ORDER BY a.attnum), '[]')
            FROM pg_attribute a
            LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
            LEFT JOIN pg_constraint p ON p.conrelid = a.attrelid AND p.contype = 'p'
            WHERE a.attrelid = t.oid AND a.attnum > 0 AND NOT a.attisdropped),
        'constraints', (SELECT coalesce(json_agg(json_build_object('name', k.conname, 'definition', pg_get_constraintdef(k.oid))
            ORDER BY k.conname), '[]') FROM pg_constraint k WHERE k.conrelid = t.oid),
        'referenced_by', (SELECT coalesce(json_agg(json_build_object('table', k.conrelid::regclass::text, 'definition', pg_get_constraintdef(k.oid))
            ORDER BY k.conname), '[]') FROM pg_constraint k WHERE k.confrelid = t.oid AND k.contype = 'f'),
        'indexes', (SELECT coalesce(json_agg(pg_get_indexdef(x.indexrelid) ORDER BY x.indexrelid), '[]')
            FROM pg_index x WHERE x.indrelid = t.oid)
    )::text FROM t WHERE t.oid IS NOT NULL";

/// Run the tool `name`. `None` when there is no such tool.
pub fn call(backend: &dyn Backend, agent: &AgentKind, name: &str, args: &Args) -> Option<Outcome> {
    Some(match name {
        "list_connections" => Ok(list_connections(backend)),
        "list_tables" => list_tables(backend, args),
        "describe_table" => describe_table(backend, args),
        "query" => query(backend, args),
        "propose_changes" => propose_changes(backend, agent, args),
        "get_session" => session(backend, agent, args).map(|(value, _)| value),
        "withdraw_session" => withdraw_session(backend, agent, args),
        _ => return None,
    })
}

fn text<'a>(args: &'a Args, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| format!("“{key}” is missing: it must be a string."))
}

/// A whole number argument, at most `max`; `None` when left out.
fn whole(args: &Args, key: &str, max: u64) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(|n| Some(n.min(max))).ok_or_else(|| format!("“{key}” must be a whole number from 0 to {max}.")),
    }
}

fn why(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn list_connections(backend: &dyn Backend) -> Value {
    let connections: Vec<Value> = backend
        .agent_access()
        .into_iter()
        .filter(|e| e.access != Access::None)
        .map(|e| json!({ "name": e.connection, "environment": e.environment.tag(), "access": e.access.tag() }))
        .collect();
    json!({ "connections": connections })
}

/// The JSON the single cell of `rows` holds.
fn json_cell(rows: ResultSet) -> Result<Option<Value>, String> {
    let Some(cell) = rows.rows.into_iter().next().and_then(|r| r.values.into_iter().next().flatten()) else {
        return Ok(None);
    };
    serde_json::from_str(&cell).map(Some).map_err(|e| format!("Strata couldn't read the catalog: {e}"))
}

fn list_tables(backend: &dyn Backend, args: &Args) -> Outcome {
    let connection = text(args, "connection")?;
    let tables = json_cell(backend.agent_read(connection, LIST_TABLES).map_err(why)?)?;
    Ok(json!({ "tables": tables.unwrap_or_else(|| json!([])) }))
}

/// `schema.table` or `table` as `to_regclass` reads it: each part quoted
/// when it needs to be, unless the agent quoted it already.
fn regclass(name: &str) -> String {
    let name = name.trim();
    if name.contains('"') {
        return name.to_string();
    }
    match name.split_once('.') {
        Some((schema, table)) => format!("{}.{}", ident(schema), ident(table)),
        None => ident(name),
    }
}

fn describe_table(backend: &dyn Backend, args: &Args) -> Outcome {
    let (connection, table) = (text(args, "connection")?, text(args, "table")?);
    let sql = DESCRIBE_TABLE.replace("{table}", &quote(&regclass(table)));
    json_cell(backend.agent_read(connection, &sql).map_err(why)?)?
        .ok_or_else(|| format!("No table or view named “{table}” on “{connection}”. list_tables gives their names."))
}

/// `value`, cut to [`VALUE_CHARS`] characters.
fn cut(value: String) -> Value {
    match value.char_indices().nth(VALUE_CHARS) {
        Some((end, _)) => Value::String(format!("{}…", &value[..end])),
        None => Value::String(value),
    }
}

fn query(backend: &dyn Backend, args: &Args) -> Outcome {
    let (connection, sql) = (text(args, "connection")?, text(args, "sql")?);
    let limit = whole(args, "limit", QUERY_ROWS_MAX as u64)?.map_or(QUERY_ROWS, |n| (n as usize).max(1));
    let result = backend.agent_read(connection, sql).map_err(why)?;
    // The server never returns more than QUERY_ROWS_MAX: as many may mean more.
    let more = result.rows.len() > limit || result.rows.len() >= QUERY_ROWS_MAX;
    let columns: Vec<Value> = result.columns.iter().map(|c| json!({ "name": c.name, "type": c.ty })).collect();
    let rows: Vec<Value> = result
        .rows
        .into_iter()
        .take(limit)
        .map(|r| Value::Array(r.values.into_iter().map(|v| v.map_or(Value::Null, cut)).collect()))
        .collect();
    Ok(json!({ "columns": columns, "row_count": rows.len(), "more_rows": more, "rows": rows }))
}

/// How the agent reads a status.
fn status_tag(status: &SessionStatus) -> &'static str {
    match status {
        SessionStatus::Pending => "pending",
        SessionStatus::Blocked => "blocked",
        SessionStatus::Applied => "applied",
        SessionStatus::Rejected(_) => "rejected",
        SessionStatus::Stale => "stale",
        SessionStatus::Unknown => "unknown",
        SessionStatus::Withdrawn => "withdrawn",
    }
}

fn status_detail(status: &SessionStatus) -> &'static str {
    match status {
        SessionStatus::Pending => "Waiting for the user to review it in Strata.",
        SessionStatus::Blocked => "Agents may only read on this connection: nothing ran.",
        SessionStatus::Applied => "The user applied the changes they kept, in one transaction.",
        SessionStatus::Rejected(_) => "The user rejected it: nothing was written. Read their reply.",
        SessionStatus::Stale => "Rows changed since you proposed: nothing was written. Read them again and propose again.",
        SessionStatus::Unknown => {
            "The user applied it, but the connection dropped before the database confirmed: read the tables to see whether it was written, before proposing again."
        }
        SessionStatus::Withdrawn => "You withdrew it: nothing was written.",
    }
}

fn session_json(session: &AgentSession) -> Value {
    let changes: Vec<Value> = session
        .changes
        .iter()
        .map(|c| {
            let mut change = json!({
                "id": c.id, "kind": c.kind.keyword(), "table": c.table, "summary": c.summary,
                "rows": c.rows.len(), "sql": c.to_sql(),
            });
            if !c.created_keys.is_empty() {
                change["created_keys"] = json!(c.created_keys);
            }
            change
        })
        .collect();
    let mut value = json!({
        "session_id": session.id,
        "connection": session.connection,
        "task": session.task,
        "status": status_tag(&session.status),
        "detail": status_detail(&session.status),
        "changes": changes,
    });
    if let SessionStatus::Rejected(reply) = &session.status {
        value["reply"] = json!(reply);
    }
    value
}

fn propose_changes(backend: &dyn Backend, agent: &AgentKind, args: &Args) -> Outcome {
    let statements = args
        .get("statements")
        .and_then(Value::as_array)
        .ok_or("“statements” is missing: a list of { sql, summary }.")?
        .iter()
        .map(|s| {
            let s = s.as_object().ok_or("Each statement is an object { sql, summary }.")?;
            Ok(ProposedStatement { sql: text(s, "sql")?.to_string(), summary: text(s, "summary")?.to_string() })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let proposal = Proposal {
        agent: agent.clone(),
        task: text(args, "task")?.to_string(),
        message: text(args, "message")?.to_string(),
        connection: text(args, "connection")?.to_string(),
        statements,
    };
    let session = backend.propose_changes(&proposal).map_err(why)?;
    if session.status == SessionStatus::Blocked {
        return Err(format!(
            "“{}” is open to agents for reading only: nothing ran. The user sees the attempt in Strata.",
            session.connection
        ));
    }
    Ok(session_json(&session))
}

/// The agent's session named in `args`, and whether it still waits for the
/// user. Another agent's session, or one on a connection since closed to
/// agents, is unknown.
pub fn session(backend: &dyn Backend, agent: &AgentKind, args: &Args) -> Result<(Value, bool), String> {
    let id = text(args, "session_id")?;
    let unknown = || format!("Unknown session {id}.");
    let sessions = backend.agent_sessions().map_err(why)?;
    let session = sessions.iter().find(|s| s.id == id && s.agent == *agent).ok_or_else(unknown)?;
    agent_connection(&backend.agent_access(), &session.connection).map_err(|_| unknown())?;
    Ok((session_json(session), session.status == SessionStatus::Pending))
}

/// How long `get_session` may wait, in seconds.
pub fn wait_seconds(args: &Args) -> Result<u64, String> {
    Ok(whole(args, "wait_seconds", WAIT_SECONDS_MAX)?.unwrap_or(0))
}

fn withdraw_session(backend: &dyn Backend, agent: &AgentKind, args: &Args) -> Outcome {
    let id = text(args, "session_id")?;
    let status = backend.withdraw_session(id, agent).map_err(why)?;
    Ok(json!({ "session_id": id, "status": status_tag(&status), "detail": status_detail(&status) }))
}
