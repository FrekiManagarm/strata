//! An in-memory [`Backend`] serving the design's fixtures.
//!
//! It behaves like a server would where it matters for the UI: filters and
//! sorting are applied, Apply really changes the stored rows, writes from the
//! console are intercepted, and slow calls sleep to make loading states
//! visible. Only `public.users` and `public.documents` have data.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};

use super::fixtures::{self, UserFixture};
use super::{history, AgentAccessEntry, ApplyPreview, ApplyReport, Backend, HistoryEntry, SaveOutcome, StartView};
use super::queries::valid_name;
use strata_core::agent::{Access, AgentSession, Resolution, SessionStatus};
use strata_core::catalog::{CatalogNode, NodeKind};
use strata_core::changeset::{ChangeSet, DraftAction, DraftProposal, DraftRow, RowChange};
use strata_core::connection::{ConnectionConfig, Environment, ServerInfo};
use strata_core::graph::{CENTER_FIELDS, CHILD_ROWS, Children, GraphRow, RowGraph};
use strata_core::console::{QueryError, QueryOutcome, ResultSet};
use strata_core::plan::{PlanOutcome, QueryPlan};
use strata_core::query::{ColumnFilter, Page, Sort, TableQuery};
use strata_core::sql::{self, StatementKind};
use strata_core::table::{Column, ColumnKind, Reference, Row, StoredRow, TableData, TableRef, TableStats, Value, paging_key};
use strata_core::vectors::{Chunk, Metric, NeighborQuery, Projection, VectorSearch};

/// Mutable state behind the mock, as a server would hold it.
struct State {
    users: Vec<UserFixture>,
    catalog: Vec<CatalogNode>,
    sessions: Vec<AgentSession>,
    access: Vec<AgentAccessEntry>,
    history: Vec<HistoryEntry>,
    /// Name and text of the saved queries.
    queries: BTreeMap<String, String>,
    /// Settings of the connections saved or edited through the form.
    configs: Vec<ConnectionConfig>,
}

pub struct MockBackend {
    state: Mutex<State>,
}

impl MockBackend {
    pub fn new() -> Self {
        let access = vec![
            ("localhost", Environment::Local, Access::Draft),
            ("staging", Environment::Staging, Access::Read),
            ("prod-eu", Environment::Prod, Access::Read),
        ]
        .into_iter()
        .map(|(c, environment, access)| AgentAccessEntry {
            connection: c.into(),
            environment,
            access,
        })
        .collect();
        Self {
            state: Mutex::new(State {
                users: fixtures::users(),
                catalog: fixtures::catalog(),
                sessions: fixtures::sessions(),
                access,
                history: fixtures::history(),
                queries: fixtures::queries(),
                configs: vec![],
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("mock state poisoned")
    }

    /// What the console gets back for `statement`.
    fn answer(&self, statement: &str) -> Result<QueryOutcome> {
        sleep(Duration::from_millis(550));
        let upper = statement.trim().to_uppercase();
        if sql::classify(statement) == StatementKind::Write {
            let table = fixtures::users_table();
            // Whatever the statement says: one new account, or the first paying
            // ones, moved
            // to the free plan or deleted.
            let action = || match upper.starts_with("DELETE") {
                true => DraftAction::Delete,
                false => DraftAction::Update(vec![("plan".into(), Some("free".into())), ("mrr_cents".into(), Some("0".into()))]),
            };
            let paying = |u: &&fixtures::UserFixture| u.row.values[3].as_deref() != Some("free");
            let columns = fixtures::users_columns();
            let new = || {
                let cells = [("email", "nora@example.com"), ("full_name", "Nora Haddad")];
                DraftRow {
                    stored: Row { values: vec![None; columns.len()] },
                    action: DraftAction::Insert(cells.map(|(n, v)| (n.to_string(), Some(v.to_string()))).into()),
                }
            };
            let rows: Vec<DraftRow> = if upper.starts_with("INSERT") {
                vec![new()]
            } else {
                self.state().users.iter().filter(paying).take(4).map(|u| DraftRow { stored: u.row.clone(), action: action() }).collect()
            };
            return Ok(QueryOutcome::Intercepted {
                affected: rows.len() as u64,
                draft: DraftProposal { table: table.clone(), columns, rows },
                table,
            });
        }
        if upper.starts_with("SELEC ") || upper.starts_with("SELEC\n") {
            let first_line = statement.lines().next().unwrap_or_default();
            return Ok(QueryOutcome::Failed(QueryError {
                message: "syntax error at or near \"SELEC\"".into(),
                line: Some(1),
                context: format!("LINE 1: {first_line}\n        ^"),
                suggestion: Some(("SELEC".into(), "SELECT".into())),
                elapsed_ms: 2,
            }));
        }
        let text = |v: &str| Some(v.to_string());
        if upper.contains("DATE_TRUNC") {
            let rows = [
                ("2026-11-01", "412", "18,940"),
                ("2026-10-01", "398", "18,120"),
                ("2026-09-01", "371", "16,870"),
                ("2026-08-01", "352", "15,990"),
                ("2026-07-01", "340", "15,210"),
                ("2026-06-01", "318", "14,380"),
            ];
            return Ok(QueryOutcome::Rows(ResultSet {
                columns: vec![
                    Column::new("month", "timestamptz", ColumnKind::Timestamp),
                    Column::new("paying", "int8", ColumnKind::Number),
                    Column::new("mrr_eur", "numeric", ColumnKind::Number),
                ],
                rows: rows
                    .iter()
                    .map(|(m, p, e)| Row {
                        values: vec![Some(format!("{m} 00:00:00+01")), text(p), text(e)],
                    })
                    .collect(),
                elapsed_ms: 14,
                note: None,
            }));
        }
        // Anything else answers with the "inactive paying accounts" result.
        let rows = [
            ("100228", "ines@example.com", "team", None),
            ("100236", "nina@example.com", "pro", None),
            ("100231", "paul@example.com", "pro", Some("2026-10-12 18:04:51+01")),
            ("100225", "karim@example.com", "team", Some("2026-10-21 09:42:10+01")),
        ];
        Ok(QueryOutcome::Rows(ResultSet {
            columns: vec![
                Column::new("id", "int8", ColumnKind::Number),
                Column::new("email", "text", ColumnKind::Text),
                Column::new("plan", "plan_t", ColumnKind::Text),
                Column::new("last_seen_at", "timestamptz", ColumnKind::Timestamp),
            ],
            rows: rows
                .iter()
                .map(|(i, e, p, s)| Row {
                    values: vec![text(i), text(e), text(p), s.map(String::from)],
                })
                .collect(),
            elapsed_ms: 9,
            note: None,
        }))
    }
}

/// Error for tables the mock has no rows for.
fn no_data(table: &TableRef) -> anyhow::Error {
    anyhow!("The mock backend only has data for public.users. Connect a real database to open {table}.")
}

/// How the mock evaluates the filters it suggests (a server would run SQL).
/// Whether `row` passes the header filters of `query` (the free WHERE is
/// not evaluated by the demo).
fn row_matches(query: &TableQuery, row: &Row, cols: &[Column]) -> bool {
    query.columns.iter().all(|f| match cols.iter().position(|c| c.name == f.column) {
        Some(i) => f.matches(row.values[i].as_deref()),
        None => true,
    })
}

impl Backend for MockBackend {
    fn catalog(&self) -> Result<Vec<CatalogNode>> {
        Ok(self.state().catalog.clone())
    }

    /// The demo opens on paid users, newest first, one row selected.
    fn start_view(&self) -> Option<StartView> {
        Some(StartView {
            table: fixtures::users_table(),
            column_filters: vec![ColumnFilter::values(
                fixtures::users_columns().iter().find(|c| c.name == "plan").expect("plan column"),
                vec![Some("pro".into()), Some("team".into())],
            )],
            sort: Some(Sort {
                column: "created_at".into(),
                descending: true,
            }),
            selected: Some("100226".into()),
        })
    }

    fn column_values(&self, table: &TableRef, query: &TableQuery, column: &str, search: &str) -> Result<Vec<(Value, u64)>> {
        if *table != fixtures::users_table() {
            return Err(no_data(table));
        }
        let columns = fixtures::users_columns();
        let i = columns.iter().position(|c| c.name == column).ok_or_else(|| anyhow!("no column {column}"))?;
        let query = query.without_column(column);
        let search = search.trim().to_lowercase();
        let mut counts: Vec<(Value, u64)> = vec![];
        for u in &self.state().users {
            if !row_matches(&query, &u.row, &columns) {
                continue;
            }
            let v = u.row.values[i].clone();
            if !search.is_empty() && !v.as_deref().unwrap_or("NULL").to_lowercase().contains(&search) {
                continue;
            }
            match counts.iter_mut().find(|(x, _)| *x == v) {
                Some((_, n)) => *n += 1,
                None => counts.push((v, 1)),
            }
        }
        counts.sort_by(|(a, n), (b, m)| a.is_none().cmp(&b.is_none()).then(m.cmp(n)).then(a.cmp(b)));
        counts.truncate(50);
        Ok(counts)
    }

    fn fetch_table(&self, table: &TableRef, query: &TableQuery) -> Result<TableData> {
        if *table != fixtures::users_table() {
            return Err(no_data(table));
        }
        let columns = fixtures::users_columns();
        let mut rows: Vec<Row> = self
            .state()
            .users
            .iter()
            .map(|u| u.row.clone())
            .filter(|r| row_matches(query, r, &columns))
            .collect();
        if let Some(sort) = &query.sort {
            let i = columns.iter().position(|c| c.name == sort.column).unwrap_or(0);
            let numeric = columns[i].is_number();
            rows.sort_by(|a, b| {
                use std::cmp::Ordering::*;
                // NULLs sort last in both directions, like `NULLS LAST`.
                match (&a.values[i], &b.values[i]) {
                    (None, None) => Equal,
                    (None, _) => Greater,
                    (_, None) => Less,
                    (Some(x), Some(y)) => {
                        let o = if numeric {
                            x.parse::<i64>().unwrap_or(0).cmp(&y.parse::<i64>().unwrap_or(0))
                        } else {
                            x.cmp(y)
                        };
                        if sort.descending { o.reverse() } else { o }
                    }
                }
            });
        }
        let start = match &query.page {
            Page::First => 0,
            Page::Offset(n) => *n,
            Page::After(last) => {
                let k = paging_key(&columns).map(|k| columns.iter().position(|c| c.name == k.name).unwrap_or(0)).unwrap_or(0);
                rows.iter().position(|r| r.values[k].as_deref() == Some(last.as_str())).map_or(rows.len(), |i| i + 1)
            }
        };
        let mut rows: Vec<Row> = rows.into_iter().skip(start).collect();
        let has_more = rows.len() > query.limit;
        rows.truncate(query.limit);
        Ok(TableData {
            has_more,
            table: table.clone(),
            columns,
            rows,
            stats: TableStats {
                row_estimate: 1_248_903,
                size_bytes: 412 * 1024 * 1024,
            },
            elapsed_ms: 18,
            read_only: false,
        })
    }

    fn references(&self, table: &TableRef, key: &str) -> Result<Vec<Reference>> {
        if *table != fixtures::users_table() {
            return Ok(vec![]);
        }
        let state = self.state();
        let user = state
            .users
            .iter()
            .find(|u| u.row.values[0].as_deref() == Some(key))
            .ok_or_else(|| anyhow!("no row with id = {key}"))?;
        Ok(vec![
            Reference {
                source: "orders.user_id".into(),
                count: user.orders,
            },
            Reference {
                source: "sessions.user_id".into(),
                count: user.sessions,
            },
        ])
    }

    fn row_graph(&self, table: &TableRef, key: &str) -> Result<RowGraph> {
        if *table != fixtures::users_table() {
            return Err(no_data(table));
        }
        let state = self.state();
        let user = state
            .users
            .iter()
            .find(|u| u.row.values[0].as_deref() == Some(key))
            .ok_or_else(|| anyhow!("no row with id = {key}"))?;
        let columns = fixtures::users_columns();
        let value = |name: &str| {
            let i = columns.iter().position(|c| c.name == name)?;
            user.row.values.get(i).cloned().flatten()
        };
        let title = value("full_name").unwrap_or_else(|| key.to_string());
        let fields = columns
            .iter()
            .zip(&user.row.values)
            .take(CENTER_FIELDS)
            .map(|(c, v)| (c.name.clone(), v.clone().unwrap_or_else(|| "NULL".into())))
            .collect();
        let id: u64 = key.parse().unwrap_or(0);
        let child = |name: &str, count: u64, what: &str| Children {
            table: TableRef::new("public", name),
            column: "user_id".into(),
            count,
            rows: (0..count.min(CHILD_ROWS as u64))
                .map(|i| {
                    let key = (id * 10 + i).to_string();
                    GraphRow {
                        table: TableRef::new("public", name),
                        title: format!("{what} {key}"),
                        key,
                    }
                })
                .collect(),
        };
        Ok(RowGraph {
            center: GraphRow {
                table: table.clone(),
                key: key.to_string(),
                title,
            },
            key_column: "id".into(),
            fields,
            parents: vec![],
            children: vec![child("orders", user.orders, "Order"), child("sessions", user.sessions, "Session")],
            sql: vec![
                format!("select * from public.users where id = {key};"),
                format!("select * from public.orders where user_id = {key} limit {CHILD_ROWS};"),
                format!("select * from public.sessions where user_id = {key} limit {CHILD_ROWS};"),
            ],
        })
    }

    fn preview_apply(&self, table: &TableRef, changes: &ChangeSet) -> Result<ApplyPreview> {
        if *table != fixtures::users_table() {
            return Err(no_data(table));
        }
        let state = self.state();
        let warnings = changes
            .deleted_keys()
            .iter()
            .filter_map(|key| {
                let user = state.users.iter().find(|u| u.row.values[0].as_deref() == Some(key))?;
                (user.orders > 0).then(|| {
                    (
                        key.clone(),
                        format!("{} linked row(s) in orders will also be deleted (ON DELETE CASCADE)", user.orders),
                    )
                })
            })
            .collect();
        Ok(ApplyPreview { warnings })
    }

    fn apply(&self, table: &TableRef, changes: &ChangeSet) -> Result<ApplyReport> {
        if *table != fixtures::users_table() {
            return Err(no_data(table));
        }
        let columns = fixtures::users_columns();
        let mut state = self.state();
        let (mut updated, mut deleted, mut inserted) = (0, 0, vec![]);
        for change in changes.changes(&columns) {
            match change {
                RowChange::Update { key, cells, .. } => {
                    if let Some(u) = state.users.iter_mut().find(|u| u.row.values[0].as_deref() == Some(&key)) {
                        for (name, value) in cells {
                            let i = columns.iter().position(|c| c.name == name).unwrap();
                            u.row.values[i] = value;
                        }
                        updated += 1;
                    }
                }
                RowChange::Delete { key } => {
                    let before = state.users.len();
                    state.users.retain(|u| u.row.values[0].as_deref() != Some(&key));
                    deleted += before - state.users.len();
                }
                RowChange::Insert { cells, .. } => {
                    let last = state.users.iter().filter_map(|u| u.row.values[0].as_ref()?.parse::<u64>().ok()).max();
                    let values = columns.iter().map(|col| match cells.iter().find(|(name, _)| *name == col.name) {
                        Some((_, value)) => value.clone(),
                        None => match col.name.as_str() {
                            "id" => Some((last.unwrap_or(100_223) + 1).to_string()),
                            "plan" => Some("free".into()),
                            "mrr_cents" => Some("0".into()),
                            "created_at" => Some("2026-12-01 09:00:00+01".into()),
                            _ => None,
                        },
                    });
                    let row = Row { values: values.collect() };
                    inserted.push(StoredRow { columns: columns.iter().map(|c| c.name.clone()).collect(), values: row.values.clone() });
                    state.users.push(fixtures::UserFixture { row, orders: 0, sessions: 0 });
                }
            }
        }
        Ok(ApplyReport { inserted, updated, deleted })
    }

    fn run_sql(&self, connection: &str, statement: &str) -> Result<QueryOutcome> {
        let outcome = self.answer(statement)?;
        let (result, status) = history::result_of(&outcome);
        let mut state = self.state();
        state.history.retain(|h| h.sql != statement);
        let id = format!("ran-{}", state.history.len());
        let entry = HistoryEntry {
            id,
            title: history::title(statement),
            sql: statement.into(),
            connection: if connection.is_empty() { "localhost" } else { connection }.into(),
            detail: format!("just now · {result}"),
            status,
        };
        state.history.insert(0, entry);
        Ok(outcome)
    }

    fn explain(&self, _connection: &str, statement: &str, measure: bool) -> Result<PlanOutcome> {
        sleep(Duration::from_millis(if measure { 550 } else { 120 }));
        if sql::classify(statement) == StatementKind::Write {
            return Ok(PlanOutcome::Unavailable("Only reads have their plan shown. Nothing was run.".into()));
        }
        Ok(match QueryPlan::parse(if measure { fixtures::MEASURED_PLAN } else { fixtures::ESTIMATED_PLAN }) {
            Ok(plan) => PlanOutcome::Plan(plan),
            Err(why) => PlanOutcome::Unavailable(why),
        })
    }

    fn query_history(&self) -> Vec<HistoryEntry> {
        self.state().history.clone()
    }

    fn clear_history(&self) -> Result<()> {
        self.state().history.clear();
        Ok(())
    }

    fn saved_queries(&self) -> Vec<String> {
        self.state().queries.keys().cloned().collect()
    }

    fn read_query(&self, name: &str) -> Result<String> {
        self.state().queries.get(name).cloned().ok_or_else(|| anyhow!("“{name}” couldn't be read"))
    }

    fn save_query(&self, name: &str, sql: &str, was: Option<&str>) -> Result<SaveOutcome> {
        let name = valid_name(name)?;
        let mut state = self.state();
        match (state.queries.get(&name), was) {
            (Some(_), None) => bail!("There is already a query named “{name}”."),
            (Some(now), Some(was)) if now != was => return Ok(SaveOutcome::ChangedOnDisk),
            _ => state.queries.insert(name.clone(), sql.into()),
        };
        Ok(SaveOutcome::Saved(name))
    }

    fn rename_query(&self, from: &str, to: &str) -> Result<String> {
        let to = valid_name(to)?;
        let mut state = self.state();
        if state.queries.contains_key(&to) {
            bail!("There is already a query named “{to}”.");
        }
        let sql = state.queries.remove(from).ok_or_else(|| anyhow!("“{from}” couldn't be renamed"))?;
        state.queries.insert(to.clone(), sql);
        Ok(to)
    }

    fn delete_query(&self, name: &str) -> Result<()> {
        self.state().queries.remove(name);
        Ok(())
    }

    fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo> {
        sleep(Duration::from_millis(700));
        if !config.engine.available() {
            bail!("{} is not supported yet", config.engine.label());
        }
        if config.host.is_empty() || config.database.is_empty() {
            bail!("host and database are required");
        }
        if config.port.parse::<u16>().is_err() {
            bail!("invalid port \"{}\"", config.port);
        }
        if let Some(ssh) = &config.ssh
            && (ssh.host.trim().is_empty() || ssh.user.trim().is_empty())
        {
            bail!("SSH tunnel: it needs a bastion host and a user");
        }
        // Editing keeps the stored password; a command prints one.
        let known = self.connection_config(&config.name).is_ok();
        if config.password.is_empty() && config.password_command.trim().is_empty() && !known {
            bail!("FATAL: password authentication failed for user \"{}\"", config.user);
        }
        Ok(ServerInfo {
            version: "PostgreSQL 17.2".into(),
            public_tables: 6,
            latency_ms: 38,
        })
    }

    fn connection_config(&self, name: &str) -> Result<ConnectionConfig> {
        let state = self.state();
        if let Some(config) = state.configs.iter().find(|c| c.name == name) {
            return Ok(ConnectionConfig { password: String::new(), ..config.clone() });
        }
        // A fixture connection: plausible settings from its explorer node.
        let node = state
            .catalog
            .iter()
            .find(|n| matches!(n.kind, NodeKind::Connection(..)) && n.label == name)
            .ok_or_else(|| anyhow!("No saved connection named “{name}”."))?;
        let NodeKind::Connection(environment, color) = node.kind else { unreachable!() };
        Ok(ConnectionConfig {
            name: name.into(),
            host: if environment == Environment::Local { "localhost".into() } else { format!("{name}.db.internal") },
            port: "5432".into(),
            database: node.children.first().map(|d| d.label.clone()).unwrap_or_else(|| "postgres".into()),
            user: "strata".into(),
            environment,
            read_only: environment.forces_read_only() || node.meta.contains("read-only"),
            color,
            ..ConnectionConfig::default()
        })
    }

    fn save_connection(&self, config: &ConnectionConfig, editing: Option<&str>) -> Result<()> {
        if let Some(ssh) = &config.ssh
            && (ssh.host.trim().is_empty() || ssh.user.trim().is_empty())
        {
            bail!("The SSH tunnel needs a host and a user.");
        }
        let mut state = self.state();
        let exists = state.catalog.iter().any(|n| matches!(n.kind, NodeKind::Connection(..)) && n.label == config.name);
        let is_connection = |n: &CatalogNode, name: &str| matches!(n.kind, NodeKind::Connection(..)) && n.label == name;
        match editing {
            None if exists => bail!("A connection named “{}” already exists. Pick another name.", config.name),
            Some(old) if old != config.name => {
                if exists {
                    bail!("A connection named “{}” already exists. Pick another name.", config.name);
                }
                let node = state
                    .catalog
                    .iter_mut()
                    .find(|n| is_connection(n, old))
                    .ok_or_else(|| anyhow!("No saved connection named “{old}”."))?;
                node.label = config.name.clone();
                node.id = format!("c:{}", config.name);
                state.configs.retain(|c| c.name != old);
                for entry in state.access.iter_mut().filter(|e| e.connection == old) {
                    entry.connection = config.name.clone();
                }
            }
            Some(old) if !exists => bail!("No saved connection named “{old}”."),
            _ => {}
        }
        let env = config.environment;
        let tag = if config.read_only {
            format!("{} · read-only", env.tag())
        } else {
            env.tag().to_string()
        };
        state.configs.retain(|c| c.name != config.name);
        state.configs.push(ConnectionConfig { password: String::new(), ..config.clone() });
        if editing.is_some() {
            if let Some(node) = state.catalog.iter_mut().find(|n| n.label == config.name) {
                node.kind = NodeKind::Connection(env, config.color);
                node.meta = tag;
            }
            return Ok(());
        }
        state.catalog.push(
            CatalogNode::new(format!("c:{}", config.name), config.name.clone(), NodeKind::Connection(env, config.color))
                .meta(tag)
                .children(vec![CatalogNode::new(
                    format!("d:{}:{}", config.name, config.database),
                    config.database.clone(),
                    NodeKind::Database,
                )]),
        );
        state.access.push(AgentAccessEntry {
            connection: config.name.clone(),
            environment: env,
            access: Access::Read,
        });
        Ok(())
    }

    fn delete_connection(&self, name: &str) -> Result<()> {
        let mut state = self.state();
        let before = state.catalog.len();
        state.catalog.retain(|n| !(matches!(n.kind, NodeKind::Connection(..)) && n.label == name));
        if state.catalog.len() == before {
            bail!("No saved connection named “{name}”.");
        }
        state.configs.retain(|c| c.name != name);
        state.access.retain(|e| e.connection != name);
        Ok(())
    }

    fn agent_sessions(&self) -> Result<Vec<AgentSession>> {
        Ok(self.state().sessions.clone())
    }

    fn resolve_session(&self, session_id: &str, resolution: Resolution) -> Result<SessionStatus> {
        let mut state = self.state();
        let session = state
            .sessions
            .iter_mut()
            .find(|s| s.id == session_id)
            .ok_or_else(|| anyhow!("unknown session {session_id}"))?;
        session.status = match resolution {
            Resolution::Apply(ids) if ids.is_empty() => bail!("nothing selected to apply"),
            Resolution::Apply(_) => SessionStatus::Applied,
            Resolution::Reject(message) => SessionStatus::Rejected(message),
        };
        Ok(session.status.clone())
    }

    fn agent_access(&self) -> Vec<AgentAccessEntry> {
        self.state().access.clone()
    }

    fn set_agent_access(&self, connection: &str, access: Access) -> Result<()> {
        let mut state = self.state();
        let entry = state
            .access
            .iter_mut()
            .find(|e| e.connection == connection)
            .ok_or_else(|| anyhow!("unknown connection {connection}"))?;
        if !access.allowed_on(entry.environment) {
            bail!("{} access is never available on a prod database", access.label());
        }
        entry.access = access;
        Ok(())
    }

    fn explores_vectors(&self) -> bool {
        true
    }

    fn nearest_neighbors(&self, table: &TableRef, query: &NeighborQuery) -> Result<VectorSearch> {
        if *table != fixtures::documents_table() {
            return Err(no_data(table));
        }
        sleep(Duration::from_millis(250));
        // Scores in each metric's unit, derived from the stored cosine values.
        let score = |similarity: f32| match query.metric {
            Metric::Cosine => similarity,
            Metric::L2 => 1.4 - (similarity - 0.11),
            Metric::InnerProduct => similarity + 0.03,
        };
        let neighbors = fixtures::DOCS
            .iter()
            .filter(|d| !query.excluded_sources.iter().any(|s| s == d.source))
            .take(query.k)
            .map(|d| Chunk {
                id: d.id.into(),
                title: d.title.into(),
                source: d.source.into(),
                score: score(d.similarity),
                tokens: d.tokens,
                x: d.x,
                y: d.y,
                outdated: fixtures::OUTDATED_SOURCES
                    .iter()
                    .find(|(s, _)| *s == d.source)
                    .map(|(_, year)| year.to_string()),
                text: d.text.into(),
            })
            .collect();
        Ok(VectorSearch {
            neighbors,
            cloud: fixtures::cloud(query.projection == Projection::Umap),
            query_point: (55., 44.),
        })
    }
}
