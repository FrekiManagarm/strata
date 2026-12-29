//! `strata mcp`: the process an agent launches
//! (`claude mcp add strata -- strata mcp`), and what it shares with the
//! MCP server inside the app.
//!
//! The app is the MCP server: it owns connections, drafts and the review
//! queue, so an agent's writes can never bypass human review. It listens on
//! a local socket ([`socket_path`]). The relay is a thin pipe: MCP on
//! stdio from the agent, forwarded to that socket line by line. When the app
//! isn't running, the relay still lists the [`tools`] and answers each call
//! with [`APP_NOT_RUNNING`] (see [`relay`]).

mod relay;

use std::path::{Path, PathBuf};

pub use relay::{PROTOCOL_VERSIONS, offline, relay};

use serde_json::{Value, json};

/// Message shown when the relay can't reach the app.
pub const APP_NOT_RUNNING: &str = "Strata isn't running. Open Strata, then retry.";

/// Name of the app's socket, in the config directory.
pub const SOCKET: &str = "strata.sock";

/// Rows `query` returns unless the agent asks for another `limit`.
pub const QUERY_ROWS: usize = 100;
/// Most rows `query` returns.
pub const QUERY_ROWS_MAX: usize = 1_000;
/// Longer values are cut, so one wide column doesn't flood the agent.
pub const VALUE_CHARS: usize = 500;
/// Longest `get_session` waits for the user's decision.
pub const WAIT_SECONDS_MAX: u64 = 60;

/// Where Strata keeps its settings: `STRATA_CONFIG_DIR` when set
/// (development and tests, to keep the real files untouched), else the
/// user's config directory. `None` without a home directory.
pub fn config_dir() -> Option<PathBuf> {
    match std::env::var_os("STRATA_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => directories::ProjectDirs::from("dev", "strata", "Strata").map(|d| d.config_dir().to_path_buf()),
    }
}

/// The app's socket in the config directory `dir`.
pub fn socket_path(dir: &Path) -> PathBuf {
    dir.join(SOCKET)
}

/// What the server tells the agent once connected.
pub const INSTRUCTIONS: &str = "Strata is the user's Postgres client. Read freely where the user allows it \
(list_connections, list_tables, describe_table, query). Writes never run directly: propose INSERTs, \
UPDATEs and DELETEs with propose_changes, then call get_session to learn whether the user applied or rejected them.";

/// The tools the server offers, as `tools/list` returns them.
pub fn tools() -> Vec<Value> {
    let connection = json!({
        "type": "string",
        "description": "A connection name, as list_connections gives it."
    });
    let session_id = json!({ "type": "string", "description": "The id propose_changes returned." });
    vec![
        json!({
            "name": "list_connections",
            "description": "The databases the user opened to agents, with their environment (dev, staging, prod) \
                and what you may do there: read, or draft (propose writes for review).",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true }
        }),
        json!({
            "name": "list_tables",
            "description": "Tables and views of a connection, by schema, with their estimated row count.",
            "inputSchema": {
                "type": "object",
                "properties": { "connection": connection },
                "required": ["connection"]
            },
            "annotations": { "readOnlyHint": true }
        }),
        json!({
            "name": "describe_table",
            "description": "Columns (type, nullable, default, primary key), constraints and indexes of a table.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": connection,
                    "table": {
                        "type": "string",
                        "description": "`schema.table`, or `table` to look it up in the search path."
                    }
                },
                "required": ["connection", "table"]
            },
            "annotations": { "readOnlyHint": true }
        }),
        json!({
            "name": "query",
            "description": format!(
                "Run one read-only statement (SELECT, WITH, EXPLAIN…) in a read-only transaction. Returns \
                 {QUERY_ROWS} rows unless you set limit (at most {QUERY_ROWS_MAX}); values longer than \
                 {VALUE_CHARS} characters are cut. Writes are refused: use propose_changes."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": connection,
                    "sql": { "type": "string", "description": "One statement." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": QUERY_ROWS_MAX }
                },
                "required": ["connection", "sql"]
            },
            "annotations": { "readOnlyHint": true }
        }),
        json!({
            "name": "propose_changes",
            "description": "Propose INSERT, UPDATE and DELETE statements on one connection. Nothing runs: they become one \
                session the user reviews in Strata, then applies (all or some, in one transaction) or rejects \
                with a message. Strata reads the rows each statement touches now; if they change before the \
                user applies, nothing is written and the session is stale. Each statement is read against the \
                database as it is now, without the others; tables are written in the order the statements name \
                them. INSERT takes VALUES or SELECT, without ON CONFLICT or RETURNING: leave generated keys out, \
                get_session gives them back once applied. To add rows that point at them, propose again then. \
                Call get_session for the outcome.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": connection,
                    "task": { "type": "string", "description": "What you are doing, in a few words." },
                    "message": { "type": "string", "description": "Why, for the user reviewing it." },
                    "statements": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "sql": { "type": "string", "description": "One INSERT, UPDATE or DELETE." },
                                "summary": { "type": "string", "description": "One line on what it does." }
                            },
                            "required": ["sql", "summary"]
                        }
                    }
                },
                "required": ["connection", "task", "message", "statements"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false }
        }),
        json!({
            "name": "get_session",
            "description": format!(
                "The state of a session you proposed: pending, applied, rejected (with the user's message), stale, \
                 withdrawn, or unknown (applied, but never confirmed: read the tables). Once applied, each INSERT the user kept has created_keys, the primary keys of its \
                 rows in order. With wait_seconds (at most {WAIT_SECONDS_MAX}), waits that long for the user to \
                 decide."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": session_id,
                    "wait_seconds": { "type": "integer", "minimum": 0, "maximum": WAIT_SECONDS_MAX }
                },
                "required": ["session_id"]
            },
            "annotations": { "readOnlyHint": true }
        }),
        json!({
            "name": "withdraw_session",
            "description": "Take back a session you proposed that the user hasn't decided on yet.",
            "inputSchema": {
                "type": "object",
                "properties": { "session_id": session_id },
                "required": ["session_id"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true }
        }),
    ]
}

/// Run the relay on stdin and stdout until the agent closes stdin.
pub fn run() -> anyhow::Result<()> {
    let socket = config_dir().map(|dir| socket_path(&dir));
    relay(std::io::stdin().lock(), std::io::stdout(), socket)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_name_a_description_and_an_object_schema() {
        let tools = tools();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            ["list_connections", "list_tables", "describe_table", "query", "propose_changes", "get_session", "withdraw_session"]
        );
        for tool in &tools {
            assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()));
            assert_eq!(tool["inputSchema"]["type"], "object");
            for required in tool["inputSchema"]["required"].as_array().into_iter().flatten() {
                assert!(tool["inputSchema"]["properties"].get(required.as_str().unwrap()).is_some());
            }
        }
    }

    #[test]
    fn the_socket_lives_in_the_config_directory() {
        assert_eq!(socket_path(Path::new("/tmp/strata")), Path::new("/tmp/strata/strata.sock"));
    }
}
