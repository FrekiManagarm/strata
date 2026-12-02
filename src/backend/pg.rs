//! The real [`Backend`]: saved connections from the [`Store`], queries
//! through `strata-db`.
//!
//! Not wired to Postgres yet, and still served by the mock: agent sessions
//! (MCP, step 4) and the vector explorer.

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::{Result, anyhow, bail};
use strata_db::{ConnectParams, Db, Secret};

use super::store::{SavedConnection, Store};
use super::{AgentAccessEntry, ApplyPreview, ApplyReport, Backend, HistoryEntry, HistoryStatus, MockBackend};
use crate::domain::agent::{Access, AgentSession, Resolution};
use crate::domain::catalog::{CatalogNode, NodeKind};
use crate::domain::changeset::ChangeSet;
use crate::domain::connection::{ConnectionConfig, ServerInfo};
use crate::domain::console::QueryOutcome;
use crate::domain::query::{Filter, TableQuery};
use crate::domain::table::{Reference, TableData, TableRef};
use crate::domain::vectors::{NeighborQuery, VectorSearch};

pub struct PgBackend {
    db: Db,
    store: Store,
    /// Passwords read from the keychain, so it is asked once per run.
    passwords: Mutex<HashMap<String, String>>,
    history: Mutex<Vec<HistoryEntry>>,
    /// Agent access per connection. In memory until the MCP server lands.
    access: Mutex<HashMap<String, Access>>,
    /// Serves the screens that don't talk to Postgres yet.
    mock: MockBackend,
}

impl PgBackend {
    pub fn new() -> Result<Self> {
        Ok(Self {
            db: Db::new()?,
            store: Store::open()?,
            passwords: Mutex::default(),
            history: Mutex::default(),
            access: Mutex::default(),
            mock: MockBackend::new(),
        })
    }

    /// The saved connection named `name` (empty: the first one) and how to
    /// reach it.
    fn connection(&self, name: &str) -> Result<(SavedConnection, ConnectParams)> {
        let connections = self.store.list()?;
        let saved = if name.is_empty() {
            connections.into_iter().next().ok_or_else(|| anyhow!("No connection yet. Add one with “New connection”."))?
        } else {
            connections
                .into_iter()
                .find(|c| c.name == name)
                .ok_or_else(|| anyhow!("No saved connection named “{name}”."))?
        };
        let password = if let Some(command) = &saved.password_command {
            Secret::Command {
                command: command.clone(),
                ttl_secs: saved.password_ttl_secs,
            }
        } else {
            let mut cache = self.passwords.lock().unwrap();
            let password = match cache.get(&saved.name) {
                Some(p) => p.clone(),
                None => {
                    let p = self.store.password(&saved.name)?;
                    cache.insert(saved.name.clone(), p.clone());
                    p
                }
            };
            Secret::Plain(password)
        };
        let params = ConnectParams {
            name: saved.name.clone(),
            host: saved.host.clone(),
            port: saved.port,
            database: saved.database.clone(),
            user: saved.user.clone(),
            password,
            statement_timeout_secs: saved.statement_timeout_secs,
        };
        Ok((saved, params))
    }

    fn record(&self, sql: &str, outcome: &QueryOutcome) {
        let title: String = sql.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().chars().take(48).collect();
        let (detail, status) = match outcome {
            QueryOutcome::Rows(r) => (format!("just now · {} rows · {} ms", r.rows.len(), r.elapsed_ms), HistoryStatus::Ok),
            QueryOutcome::Intercepted { affected, .. } => (format!("just now · {affected} rows drafted"), HistoryStatus::Drafted),
            QueryOutcome::Failed(_) => ("just now · error".into(), HistoryStatus::Failed),
        };
        let mut history = self.history.lock().unwrap();
        let id = format!("h{}", history.len());
        history.insert(
            0,
            HistoryEntry {
                id,
                title,
                sql: sql.to_string(),
                detail,
                status,
            },
        );
    }
}

/// Connections with a project go under one folder per project (sorted);
/// the others follow at the top level, in saved order.
fn group_by_project(nodes: Vec<(Option<String>, CatalogNode)>) -> Vec<CatalogNode> {
    let mut projects: std::collections::BTreeMap<String, Vec<CatalogNode>> = Default::default();
    let mut loose = vec![];
    for (project, node) in nodes {
        match project {
            Some(p) => projects.entry(p).or_default().push(node),
            None => loose.push(node),
        }
    }
    let mut out: Vec<CatalogNode> = projects
        .into_iter()
        .map(|(name, children)| {
            CatalogNode::new(format!("p:{name}"), name, NodeKind::Folder)
                .meta(children.len().to_string())
                .children(children)
        })
        .collect();
    out.extend(loose);
    out
}

impl Backend for PgBackend {
    fn catalog(&self) -> Result<Vec<CatalogNode>> {
        let connections = self.store.list()?;
        // Introspect every connection in parallel: an unreachable server
        // shouldn't hold the others back for its whole connect timeout.
        let subtrees: Vec<Result<Vec<CatalogNode>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = connections
                .iter()
                .map(|c| {
                    scope.spawn(move || {
                        let (_, params) = self.connection(&c.name)?;
                        Ok(self.db.catalog(&params)?)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow!("introspection panicked")))).collect()
        });
        let nodes: Vec<(Option<String>, CatalogNode)> = connections
            .iter()
            .zip(subtrees)
            .map(|(c, subtree)| {
                let env = c.environment();
                let children = subtree.unwrap_or_else(|e| {
                    tracing::warn!(connection = %c.name, "catalog failed: {e:#}");
                    let reason = format!("{e:#}").lines().next().unwrap_or_default().to_string();
                    vec![
                        CatalogNode::new(format!("err:{}", c.name), "Can't connect", NodeKind::Column { badge: None })
                            .meta(reason),
                    ]
                });
                let node = CatalogNode::new(
                    format!("c:{}", c.name),
                    c.name.clone(),
                    NodeKind::Connection {
                        environment: env,
                        color: c.color(),
                    },
                )
                .meta(if c.read_only() { format!("{} · read-only", env.tag()) } else { env.tag().to_string() })
                .children(children);
                (c.project.clone(), node)
            })
            .collect();
        Ok(group_by_project(nodes))
    }

    fn suggested_filters(&self, _table: &TableRef) -> Vec<Filter> {
        vec![]
    }

    fn fetch_table(&self, table: &TableRef, query: &TableQuery) -> Result<TableData> {
        let (_, params) = self.connection(&table.connection)?;
        Ok(self.db.fetch_table(&params, table, query)?)
    }

    fn references(&self, table: &TableRef, key: &str) -> Result<Vec<Reference>> {
        let (_, params) = self.connection(&table.connection)?;
        Ok(self.db.references(&params, table, key)?)
    }

    fn preview_apply(&self, table: &TableRef, changes: &ChangeSet) -> Result<ApplyPreview> {
        let (_, params) = self.connection(&table.connection)?;
        Ok(ApplyPreview {
            warnings: self.db.preview_apply(&params, table, changes)?,
        })
    }

    fn apply(&self, table: &TableRef, changes: &ChangeSet) -> Result<ApplyReport> {
        let (saved, params) = self.connection(&table.connection)?;
        if saved.read_only() {
            bail!(
                "“{}” is a read-only {} connection: nothing was written.",
                saved.name,
                saved.environment().tag()
            );
        }
        let (updated, deleted) = self.db.apply(&params, table, changes)?;
        Ok(ApplyReport { updated, deleted })
    }

    fn run_sql(&self, connection: &str, sql: &str) -> Result<QueryOutcome> {
        let (saved, params) = self.connection(connection)?;
        let mut outcome = self.db.run_sql(&params, sql)?;
        // Reading the rows a write would touch is harmless, but a read-only
        // connection doesn't even get a draft.
        if saved.read_only() && matches!(outcome, QueryOutcome::Intercepted { .. }) {
            outcome = QueryOutcome::Failed(crate::domain::console::QueryError {
                message: format!(
                    "“{}” is a read-only {} connection: writes can't even become drafts. Nothing was run.",
                    saved.name,
                    saved.environment().tag()
                ),
                line: None,
                context: String::new(),
                suggestion: None,
                elapsed_ms: 0,
            });
        }
        self.record(sql, &outcome);
        Ok(outcome)
    }

    fn query_history(&self) -> Vec<HistoryEntry> {
        self.history.lock().unwrap().clone()
    }

    fn saved_queries(&self) -> Vec<String> {
        vec![]
    }

    fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo> {
        let saved = SavedConnection::from_config(config)?;
        let password = match saved.password_command {
            Some(command) => Secret::Command {
                command,
                ttl_secs: 0,
            },
            None => Secret::Plain(config.password.clone()),
        };
        Ok(self.db.test(&ConnectParams {
            name: format!("{} (test)", saved.name),
            host: saved.host,
            port: saved.port,
            database: saved.database,
            user: saved.user,
            password,
            statement_timeout_secs: saved.statement_timeout_secs,
        })?)
    }

    fn save_connection(&self, config: &ConnectionConfig) -> Result<()> {
        let saved = SavedConnection::from_config(config)?;
        let name = saved.name.clone();
        self.store.save(saved, &config.password)?;
        if !config.password.is_empty() {
            self.passwords.lock().unwrap().insert(name.clone(), config.password.clone());
        }
        self.db.forget(&name);
        Ok(())
    }

    fn agent_sessions(&self) -> Result<Vec<AgentSession>> {
        self.mock.agent_sessions()
    }

    fn resolve_session(&self, session_id: &str, resolution: Resolution) -> Result<()> {
        self.mock.resolve_session(session_id, resolution)
    }

    fn agent_access(&self) -> Vec<AgentAccessEntry> {
        let access = self.access.lock().unwrap();
        self.store
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|c| AgentAccessEntry {
                access: access.get(&c.name).copied().unwrap_or(Access::Read),
                environment: c.environment(),
                connection: c.name,
            })
            .collect()
    }

    fn set_agent_access(&self, connection: &str, access: Access) -> Result<()> {
        let (saved, _) = self.connection(connection)?;
        if !access.allowed_on(saved.environment()) {
            bail!("{} access is never available on a prod database", access.label());
        }
        self.access.lock().unwrap().insert(saved.name, access);
        Ok(())
    }

    fn nearest_neighbors(&self, table: &TableRef, query: &NeighborQuery) -> Result<VectorSearch> {
        self.mock.nearest_neighbors(table, query)
    }
}
