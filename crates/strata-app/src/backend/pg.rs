//! The real [`Backend`]: saved connections from the [`Store`], queries
//! through `strata-db`.
//!
//! Agent sessions are kept by [`Sessions`]. Vector search isn't wired yet, so
//! the vector explorer is hidden and vector tables open in the data viewer.

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::{Result, anyhow, bail};
use strata_db::{ConnectParams, Db, Secret};

use super::sessions::{self, SavedChange, SavedSession, Sessions};
use super::store::{SERVER_CHANGED, SavedConnection, SavedSsh, Store};
use super::{AgentAccessEntry, ApplyPreview, ApplyReport, Backend, HistoryEntry, HistoryStatus};
use strata_core::agent::{Access, AgentKind, AgentSession, Proposal, Resolution, SessionStatus};
use strata_core::catalog::{CatalogNode, NodeKind};
use strata_core::changeset::ChangeSet;
use strata_core::connection::{ConnectionConfig, ServerInfo};
use strata_core::console::{QueryOutcome, ResultSet};
use strata_core::query::TableQuery;
use strata_core::table::{Reference, TableData, TableRef, Value};

/// Statements the console history keeps; older ones are dropped.
const HISTORY_LIMIT: usize = 500;

pub struct PgBackend {
    db: Db,
    store: Store,
    /// Passwords read from the keychain, so it is asked once per run.
    passwords: Mutex<HashMap<String, String>>,
    /// Newest first, at most [`HISTORY_LIMIT`] entries.
    history: Mutex<std::collections::VecDeque<HistoryEntry>>,
    /// Statements recorded so far, for history ids that stay unique once
    /// old entries are dropped.
    recorded: std::sync::atomic::AtomicUsize,
    /// What agents proposed, saved next to the connections.
    sessions: Sessions,
}

impl PgBackend {
    pub fn new() -> Result<Self> {
        Self::with_store(Store::open()?)
    }

    /// A backend over the connections saved in `store`.
    pub fn with_store(store: Store) -> Result<Self> {
        Ok(Self {
            db: Db::new()?,
            sessions: Sessions::open(store.dir()),
            store,
            passwords: Mutex::default(),
            history: Mutex::default(),
            recorded: Default::default(),
        })
    }

    /// The saved connection named `name` (empty: the first one) and how to
    /// reach it.
    fn connection(&self, name: &str) -> Result<(SavedConnection, ConnectParams)> {
        let saved = self.saved(name)?;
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
            ssh: saved.ssh.as_ref().map(SavedSsh::params),
            ssl_mode: saved.ssl_mode(),
        };
        Ok((saved, params))
    }

    /// The saved connection named `name` (empty: the first one).
    fn saved(&self, name: &str) -> Result<SavedConnection> {
        let connections = self.store.list()?;
        if name.is_empty() {
            connections.into_iter().next().ok_or_else(|| anyhow!("No connection yet. Add one with “New connection”."))
        } else {
            connections.into_iter().find(|c| c.name == name).ok_or_else(|| anyhow!("No saved connection named “{name}”."))
        }
    }

    /// The password a connection test uses: the command when there is one
    /// (always run), else the typed password, else (editing a saved
    /// connection with the field left empty) the stored one.
    fn test_secret(&self, config: &ConnectionConfig, saved: &SavedConnection) -> Result<Secret> {
        if let Some(command) = &saved.password_command {
            return Ok(Secret::Command { command: command.clone(), ttl_secs: 0 });
        }
        let stored = match self.saved(&saved.name) {
            Ok(stored) if config.password.is_empty() => stored,
            _ => return Ok(Secret::Plain(config.password.clone())),
        };
        // The stored password was given for that server only.
        if !stored.same_server(saved) {
            bail!("{SERVER_CHANGED}");
        }
        let cached = self.passwords.lock().unwrap().get(&saved.name).cloned();
        Ok(Secret::Plain(match cached {
            Some(p) => p,
            None => self.store.password(&saved.name)?,
        }))
    }

    fn record(&self, sql: &str, outcome: &QueryOutcome) {
        let title: String = sql.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().chars().take(48).collect();
        let (detail, status) = match outcome {
            QueryOutcome::Rows(r) => (format!("just now · {} rows · {} ms", r.rows.len(), r.elapsed_ms), HistoryStatus::Ok),
            QueryOutcome::Intercepted { affected, .. } => (format!("just now · {affected} rows drafted"), HistoryStatus::Drafted),
            QueryOutcome::Failed(_) => ("just now · error".into(), HistoryStatus::Failed),
        };
        let mut history = self.history.lock().unwrap();
        let id = format!("h{}", self.recorded.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        history.push_front(HistoryEntry {
            id,
            title,
            sql: sql.to_string(),
            detail,
            status,
        });
        history.truncate(HISTORY_LIMIT);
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

/// Send vector tables to the data viewer like any other, as long as this
/// backend doesn't serve the vector explorer.
fn open_as_tables(nodes: &mut [CatalogNode]) {
    for node in nodes {
        if let NodeKind::Table { vector, .. } = &mut node.kind {
            *vector = false;
        }
        open_as_tables(&mut node.children);
    }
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
                        let mut nodes = self.db.catalog(&params)?;
                        open_as_tables(&mut nodes);
                        Ok(nodes)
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
                    NodeKind::Connection(env, c.color()),
                )
                .meta(if c.read_only() { format!("{} · read-only", env.tag()) } else { env.tag().to_string() })
                .children(children);
                (c.project.clone(), node)
            })
            .collect();
        Ok(group_by_project(nodes))
    }

    fn column_values(&self, table: &TableRef, query: &TableQuery, column: &str, search: &str) -> Result<Vec<(Value, u64)>> {
        let (_, params) = self.connection(&table.connection)?;
        Ok(self.db.column_values(&params, table, query, column, search)?)
    }

    fn fetch_table(&self, table: &TableRef, query: &TableQuery) -> Result<TableData> {
        let (saved, params) = self.connection(&table.connection)?;
        let mut data = self.db.fetch_table(&params, table, query)?;
        // The grid offers no edits where Apply would be refused anyway.
        data.read_only = saved.read_only();
        Ok(data)
    }

    fn references(&self, table: &TableRef, key: &str) -> Result<Vec<Reference>> {
        let (_, params) = self.connection(&table.connection)?;
        Ok(self.db.references(&params, table, key)?)
    }

    fn row_graph(&self, table: &TableRef, key: &str) -> Result<strata_core::graph::RowGraph> {
        let (_, params) = self.connection(&table.connection)?;
        Ok(self.db.row_graph(&params, table, key)?)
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
        let strata_db::Applied { inserted, updated, deleted } = self.db.apply(&params, table, changes)?;
        Ok(ApplyReport { inserted, updated, deleted })
    }

    fn run_sql(&self, connection: &str, sql: &str) -> Result<QueryOutcome> {
        let (saved, params) = self.connection(connection)?;
        let mut outcome = self.db.run_sql(&params, sql)?;
        // Reading the rows a write would touch is harmless, but a read-only
        // connection doesn't even get a draft.
        if saved.read_only() && matches!(outcome, QueryOutcome::Intercepted { .. }) {
            outcome = QueryOutcome::Failed(strata_core::console::QueryError {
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

    fn cancel_query(&self, connection: &str) -> Result<()> {
        let saved = self.saved(connection)?;
        Ok(self.db.cancel(&saved.name)?)
    }

    fn query_history(&self) -> Vec<HistoryEntry> {
        self.history.lock().unwrap().iter().cloned().collect()
    }

    fn saved_queries(&self) -> Vec<String> {
        vec![]
    }

    fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo> {
        let saved = SavedConnection::from_config(config)?;
        let password = self.test_secret(config, &saved)?;
        let ssl_mode = saved.ssl_mode();
        Ok(self.db.test(&ConnectParams {
            ssl_mode,
            name: format!("{} (test)", saved.name),
            host: saved.host,
            port: saved.port,
            database: saved.database,
            user: saved.user,
            password,
            statement_timeout_secs: saved.statement_timeout_secs,
            ssh: saved.ssh.as_ref().map(SavedSsh::params),
        })?)
    }

    fn connection_config(&self, name: &str) -> Result<ConnectionConfig> {
        let saved = self.saved(name)?;
        Ok(saved.to_config())
    }

    fn save_connection(&self, config: &ConnectionConfig, editing: Option<&str>) -> Result<()> {
        let saved = SavedConnection::from_config(config)?;
        let name = saved.name.clone();
        self.store.save(saved, &config.password, editing)?;
        if let Some(old) = editing.filter(|old| *old != name) {
            // Renamed: what was cached under the old name moves or goes.
            let cached = self.passwords.lock().unwrap().remove(old);
            if let Some(p) = cached {
                self.passwords.lock().unwrap().insert(name.clone(), p);
            }
            self.sessions.rename_connection(old, &name)?;
            self.db.forget(old);
        }
        if !config.password.is_empty() {
            self.passwords.lock().unwrap().insert(name.clone(), config.password.clone());
        }
        self.db.forget(&name);
        Ok(())
    }

    fn delete_connection(&self, name: &str) -> Result<()> {
        self.store.remove(name)?;
        self.passwords.lock().unwrap().remove(name);
        self.db.forget(name);
        Ok(())
    }

    fn agent_sessions(&self) -> Result<Vec<AgentSession>> {
        let now = sessions::now();
        Ok(self.sessions.list().iter().map(|s| sessions::to_session(s, now)).collect())
    }

    fn resolve_session(&self, session_id: &str, resolution: Resolution) -> Result<SessionStatus> {
        let session = self.sessions.get(session_id).ok_or_else(|| anyhow!("Unknown session {session_id}."))?;
        let current = sessions::to_session(&session, 0).status;
        let status = match resolution {
            Resolution::Reject(message) => {
                let status = SessionStatus::Rejected(message);
                self.sessions.close(session_id, &status)?;
                return Ok(status);
            }
            Resolution::Apply(ids) => {
                if current != SessionStatus::Pending {
                    bail!("This session is {}: there is nothing to apply.", current.label());
                }
                let chosen: Vec<&SavedChange> = session.changes.iter().filter(|c| ids.contains(&c.id)).collect();
                if chosen.is_empty() {
                    bail!("Pick at least one change to apply.");
                }
                let (saved, params) = self.connection(&session.connection)?;
                if saved.read_only() {
                    bail!("“{}” is a read-only {} connection: nothing was written.", saved.name, saved.environment().tag());
                }
                let batches = sessions::change_sets(&saved.name, &chosen)?;
                // From here a second Apply is refused: it would add the new
                // rows twice.
                self.sessions.begin_apply(session_id)?;
                match self.db.apply_all(&params, &batches) {
                    Ok(applied) => {
                        let created = sessions::created_keys(&chosen, &applied.inserted);
                        self.sessions.set_applied(session_id, created)?;
                        return Ok(SessionStatus::Applied);
                    }
                    Err(strata_db::Error::Conflict(why)) => {
                        tracing::info!(session = session_id, "agent session stale: {why}");
                        SessionStatus::Stale
                    }
                    Err(strata_db::Error::Unknown(why)) => {
                        tracing::warn!(session = session_id, "agent session not confirmed: {why}");
                        SessionStatus::Unknown
                    }
                    Err(e) => {
                        // Nothing was written: the user can try again.
                        self.sessions.set_status(session_id, &SessionStatus::Pending)?;
                        return Err(e.into());
                    }
                }
            }
        };
        self.sessions.set_status(session_id, &status)?;
        Ok(status)
    }

    fn propose_changes(&self, proposal: &Proposal) -> Result<AgentSession> {
        // A connection closed to agents is answered like one that doesn't
        // exist: an agent can't tell them apart.
        let unknown = || anyhow!("Unknown connection “{}”.", proposal.connection);
        if proposal.connection.is_empty() {
            return Err(unknown());
        }
        let saved = self.saved(&proposal.connection).map_err(|_| unknown())?;
        let access = saved.agent_access();
        if access == Access::None {
            return Err(unknown());
        }
        if proposal.statements.is_empty() {
            bail!("Propose at least one INSERT, UPDATE or DELETE.");
        }
        let mut session = SavedSession {
            id: self.sessions.new_id(),
            agent: proposal.agent.tag().into(),
            task: proposal.task.trim().into(),
            connection: saved.name.clone(),
            created: sessions::now(),
            message: proposal.message.trim().into(),
            status: "blocked".into(),
            reply: None,
            changes: vec![],
        };
        if access != Access::Draft {
            // Recorded so the user sees the attempt; nothing ran.
            self.sessions.add(session.clone())?;
            return Ok(sessions::to_session(&session, session.created));
        }

        let (_, params) = self.connection(&saved.name)?;
        for (i, statement) in proposal.statements.iter().enumerate() {
            let n = i + 1;
            // Only writes are drafted: a read here would run for nothing.
            match strata_drafts::analyze(&statement.sql) {
                Ok(strata_drafts::Analysis::Write(_) | strata_drafts::Analysis::Insert(_)) => {}
                Ok(strata_drafts::Analysis::Read { .. }) => {
                    bail!("Statement {n} is a read, not a write: only INSERT, UPDATE and DELETE can be proposed. Nothing was proposed.")
                }
                Ok(strata_drafts::Analysis::Refused(why)) => bail!("Statement {n}: {why} Nothing was proposed."),
                Err(e) => bail!("Statement {n}: {e}. Nothing was proposed."),
            }
            let draft = match self.db.run_sql(&params, &statement.sql)? {
                QueryOutcome::Intercepted { draft, .. } => draft,
                QueryOutcome::Failed(e) => bail!("Statement {n}: {} Nothing was proposed.", e.message),
                QueryOutcome::Rows(_) => bail!("Statement {n} is a read, not a write. Nothing was proposed."),
            };
            let id = format!("{}-{n}", session.id);
            let change = SavedChange::from_draft(id, &statement.sql, &statement.summary, &draft)
                .map_err(|why| anyhow!("Statement {n}: {why}. Nothing was proposed."))?;
            session.changes.push(change);
        }
        if let Some(why) = sessions::overlap(&session.changes) {
            bail!("{why} Nothing was proposed.");
        }
        session.status = "pending".into();
        self.sessions.add(session.clone())?;
        Ok(sessions::to_session(&session, session.created))
    }

    fn withdraw_session(&self, session_id: &str, agent: &AgentKind) -> Result<SessionStatus> {
        let unknown = || anyhow!("Unknown session {session_id}.");
        let session = self.sessions.get(session_id).filter(|s| s.agent == agent.tag()).ok_or_else(unknown)?;
        super::agent_connection(&self.agent_access(), &session.connection).map_err(|_| unknown())?;
        self.sessions.close(session_id, &SessionStatus::Withdrawn)?;
        Ok(SessionStatus::Withdrawn)
    }

    fn agent_read(&self, connection: &str, sql: &str) -> Result<ResultSet> {
        super::agent_connection(&self.agent_access(), connection)?;
        super::only_reads(sql)?;
        let (_, params) = self.connection(connection)?;
        // Not recorded: the console history is the user's.
        super::rows_of(self.db.run_sql(&params, sql)?)
    }

    fn agent_access(&self) -> Vec<AgentAccessEntry> {
        self.store
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|c| AgentAccessEntry {
                access: c.agent_access(),
                environment: c.environment(),
                connection: c.name,
            })
            .collect()
    }

    fn set_agent_access(&self, connection: &str, access: Access) -> Result<()> {
        let saved = self.saved(connection)?;
        if !access.allowed_on(saved.environment()) {
            bail!("{} access is never available on a prod database", access.label());
        }
        self.store.set_agent_access(&saved.name, access)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// `PgBackend` end to end: saved connection → catalog → grid → console.
    /// Skipped unless `STRATA_TEST_DATABASE_URL` is set. Works in its own
    /// schema, `strata_app`.
    #[test]
    fn live_backend() {
        let Ok(url) = std::env::var("STRATA_TEST_DATABASE_URL") else {
            eprintln!("STRATA_TEST_DATABASE_URL not set: skipping");
            return;
        };
        let p = strata_core::connection::parse_url(&url).unwrap();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let config = format!("host={} port={} dbname={} user={} password={}", p.host, p.port, p.database, p.user, p.password);
            let (client, conn) = tokio_postgres::connect(&config, tokio_postgres::NoTls).await.unwrap();
            tokio::spawn(conn);
            client
                .batch_execute(
                    "DROP SCHEMA IF EXISTS strata_app CASCADE; CREATE SCHEMA strata_app;
                     CREATE TABLE strata_app.users (id int PRIMARY KEY, email text NOT NULL);
                     INSERT INTO strata_app.users SELECT g, 'u' || g || '@example.com' FROM generate_series(1, 4) g;",
                )
                .await
                .unwrap();
        });
        let dir = std::env::temp_dir().join(format!("strata-pg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A password command keeps the test away from the real keychain.
        std::fs::write(
            dir.join("connections.toml"),
            format!(
                "[[connection]]\nname = \"live\"\nhost = \"{h}\"\nport = {pt}\ndatabase = \"{d}\"\nuser = \"{u}\"\nenvironment = \"local\"\npassword_command = \"echo {pw}\"\n\
                 [[connection]]\nname = \"live-prod\"\nhost = \"{h}\"\nport = {pt}\ndatabase = \"{d}\"\nuser = \"{u}\"\nenvironment = \"prod\"\npassword_command = \"echo {pw}\"\n",
                h = p.host, pt = p.port, d = p.database, u = p.user, pw = p.password
            ),
        )
        .unwrap();
        let backend = PgBackend::with_store(Store::in_dir(&dir)).unwrap();

        let catalog = backend.catalog().unwrap();
        assert!(matches!(catalog[0].kind, NodeKind::Connection(strata_core::connection::Environment::Local, _)));
        fn find_table(nodes: &[CatalogNode], name: &str) -> Option<TableRef> {
            nodes.iter().find_map(|n| match &n.kind {
                NodeKind::Table { table, .. } if table.schema == "strata_app" && table.name == name => Some(table.clone()),
                _ => find_table(&n.children, name),
            })
        }
        let users = find_table(&catalog, "users").expect("strata_app.users in the explorer");
        assert_eq!(users.connection, "live");

        let page = backend.fetch_table(&users, &TableQuery::default()).unwrap();
        assert_eq!(page.rows.len(), 4);
        assert_eq!(page.read_only_reason(), None);
        let QueryOutcome::Rows(rs) = backend.run_sql("live", "SELECT count(*) FROM strata_app.users").unwrap() else {
            panic!("expected rows")
        };
        assert_eq!(rs.rows[0].values[0].as_deref(), Some("4"));
        assert!(matches!(
            backend.run_sql("", "DELETE FROM strata_app.users WHERE id = 1").unwrap(),
            QueryOutcome::Intercepted { .. }
        ));
        assert_eq!(backend.query_history().len(), 2);

        // The same database through a prod connection: reads fine, a write
        // doesn't even become a draft.
        assert!(matches!(backend.run_sql("live-prod", "SELECT count(*) FROM strata_app.users").unwrap(), QueryOutcome::Rows(_)));
        let QueryOutcome::Failed(e) = backend.run_sql("live-prod", "DELETE FROM strata_app.users WHERE id = 1").unwrap() else {
            panic!("a prod write must fail")
        };
        assert!(e.message.contains("read-only"), "{}", e.message);
        // ...and the grid shows its rows as read-only.
        let on_prod = users.clone().on("live-prod");
        let page = backend.fetch_table(&on_prod, &TableQuery::default()).unwrap();
        assert_eq!(page.read_only_reason(), Some(strata_core::table::ReadOnly::Connection));

        // ---- agent sessions: propose, review, apply; and stale rows
        let exec = |sql: &str| {
            let config = format!("host={} port={} dbname={} user={} password={}", p.host, p.port, p.database, p.user, p.password);
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let (client, conn) = tokio_postgres::connect(&config, tokio_postgres::NoTls).await.unwrap();
                tokio::spawn(conn);
                client.simple_query(sql).await.unwrap()
            })
        };
        let emails = || {
            let rows = exec("SELECT string_agg(id || '=' || email, ',' ORDER BY id) FROM strata_app.users");
            rows.into_iter()
                .find_map(|m| match m {
                    tokio_postgres::SimpleQueryMessage::Row(r) => r.get(0).map(String::from),
                    _ => None,
                })
                .unwrap_or_default()
        };
        backend.set_agent_access("live", Access::Draft).unwrap();
        let statement = |sql: &str| strata_core::agent::ProposedStatement { sql: sql.into(), summary: "why".into() };
        let proposal = |statements| Proposal {
            agent: strata_core::agent::AgentKind::ClaudeCode,
            task: "tidy".into(),
            message: "m".into(),
            connection: "live".into(),
            statements,
        };
        let session = backend
            .propose_changes(&proposal(vec![
                statement("UPDATE strata_app.users SET email = upper(email) WHERE id <= 2"),
                statement("DELETE FROM strata_app.users WHERE id = 4"),
            ]))
            .unwrap();
        assert_eq!(session.status, SessionStatus::Pending);
        assert_eq!(session.changes[0].columns, ["id", "email"]);
        assert_eq!(session.changes[0].rows[0][1], strata_core::agent::Cell::diff("u1@example.com", "U1@EXAMPLE.COM"), "read from the database");
        assert_eq!(emails(), "1=u1@example.com,2=u2@example.com,3=u3@example.com,4=u4@example.com", "nothing written yet");
        // Only the ticked change runs.
        let first = session.changes[0].id.clone();
        assert_eq!(backend.resolve_session(&session.id, Resolution::Apply(vec![first])).unwrap(), SessionStatus::Applied);
        assert_eq!(emails(), "1=U1@EXAMPLE.COM,2=U2@EXAMPLE.COM,3=u3@example.com,4=u4@example.com");

        // Someone changes a row before the user approves: stale, nothing written.
        let session = backend.propose_changes(&proposal(vec![statement("UPDATE strata_app.users SET email = 'x' || email WHERE id IN (3, 4)")])).unwrap();
        exec("UPDATE strata_app.users SET email = 'theirs' WHERE id = 4");
        let ids = session.changes.iter().map(|c| c.id.clone()).collect();
        assert_eq!(backend.resolve_session(&session.id, Resolution::Apply(ids)).unwrap(), SessionStatus::Stale);
        assert_eq!(emails(), "1=U1@EXAMPLE.COM,2=U2@EXAMPLE.COM,3=u3@example.com,4=theirs");

        // Two statements on the same row, or none at all, are refused.
        let err = backend
            .propose_changes(&proposal(vec![statement("DELETE FROM strata_app.users WHERE id = 1"), statement("UPDATE strata_app.users SET email = 'y' WHERE id = 1")]))
            .unwrap_err();
        assert!(err.to_string().contains("more than one statement"), "{err}");
        let err = backend.propose_changes(&proposal(vec![statement("DELETE FROM strata_app.users WHERE id = 99")])).unwrap_err();
        assert!(err.to_string().contains("matches no row"), "{err}");

        // New rows: a parent and the child that points at it, one with a key
        // Postgres makes. The agent gets the keys once they are applied.
        exec("CREATE TABLE strata_app.z_teams (id int PRIMARY KEY, name text NOT NULL);
              CREATE TABLE strata_app.a_members (id serial PRIMARY KEY, team int NOT NULL REFERENCES strata_app.z_teams, role text DEFAULT 'member')");
        let session = backend
            .propose_changes(&proposal(vec![
                statement("INSERT INTO strata_app.z_teams VALUES (1, 'core'), (2, 'ops')"),
                statement("INSERT INTO strata_app.a_members (team) SELECT 1 FROM generate_series(1, 2)"),
                statement("INSERT INTO strata_app.a_members (team, role) VALUES (2, 'lead')"),
            ]))
            .unwrap();
        assert_eq!(session.changes[1].to_sql(), "INSERT INTO strata_app.a_members (team) VALUES (1), (1);");
        assert_eq!(session.changes[1].rows[0][0], strata_core::agent::Cell::Omitted("auto".into()));
        let ids = session.changes.iter().take(2).map(|c| c.id.clone()).collect();
        assert_eq!(backend.resolve_session(&session.id, Resolution::Apply(ids)).unwrap(), SessionStatus::Applied);
        let seen = crate::mcp::tools::session(&backend, &session.agent, serde_json::json!({ "session_id": session.id }).as_object().unwrap()).unwrap().0;
        let keys: Vec<_> = seen["changes"].as_array().unwrap().iter().map(|c| c["created_keys"].clone()).collect();
        assert_eq!(keys, [serde_json::json!(["1", "2"]), serde_json::json!(["1", "2"]), serde_json::Value::Null], "the last one wasn't kept");
        let err = backend.propose_changes(&proposal(vec![statement("INSERT INTO strata_app.a_members (role) VALUES ('x')")])).unwrap_err();
        assert!(err.to_string().contains("team of strata_app.a_members is required"), "{err}");

        // A trigger fills a required column. Applied twice at once, the rows
        // are added once.
        exec("CREATE TABLE strata_app.posts (id serial PRIMARY KEY, title text NOT NULL, slug text NOT NULL);
              CREATE FUNCTION strata_app.slug() RETURNS trigger LANGUAGE plpgsql AS
                  $$ BEGIN PERFORM pg_sleep(0.5); NEW.slug := lower(NEW.title); RETURN NEW; END $$;
              CREATE TRIGGER slug BEFORE INSERT ON strata_app.posts FOR EACH ROW EXECUTE FUNCTION strata_app.slug()");
        let session = backend.propose_changes(&proposal(vec![statement("INSERT INTO strata_app.posts (title) VALUES ('Hello')")])).unwrap();
        let apply = || backend.resolve_session(&session.id, Resolution::Apply(vec![session.changes[0].id.clone()]));
        let results = std::thread::scope(|s| [s.spawn(apply), s.spawn(apply)].map(|t| t.join().unwrap()));
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "{results:?}");
        let rows = backend.fetch_table(&TableRef::new("strata_app", "posts").on("live"), &TableQuery::default()).unwrap().rows;
        assert_eq!(rows.iter().map(|r| r.values[2].as_deref()).collect::<Vec<_>>(), [Some("hello")]);

        // A failed Apply wrote nothing and can be tried again.
        let session = backend.propose_changes(&proposal(vec![statement("INSERT INTO strata_app.posts (id, title) VALUES (1, 'Again')")])).unwrap();
        for _ in 0..2 {
            let err = backend.resolve_session(&session.id, Resolution::Apply(vec![session.changes[0].id.clone()])).unwrap_err();
            assert!(err.to_string().contains("duplicate key"), "{err}");
        }
        assert_eq!(backend.withdraw_session(&session.id, &session.agent).unwrap(), SessionStatus::Withdrawn);

        // Refused proposals leave nothing behind; the history is newest first.
        let sessions = backend.agent_sessions().unwrap();
        assert_eq!(sessions.iter().map(|s| s.status.label()).collect::<Vec<_>>(), ["withdrawn", "applied", "applied", "stale", "applied"]);

        // ---- the MCP tools agents call, over the same backend
        use crate::mcp::tools;
        let agent = strata_core::agent::AgentKind::Codex;
        let call = |name: &str, args: serde_json::Value| {
            let args = args.as_object().cloned().unwrap_or_default();
            tools::call(&backend, &agent, name, &args).expect("a known tool")
        };
        let history = backend.query_history().len();
        let tables = call("list_tables", serde_json::json!({ "connection": "live" })).unwrap();
        assert!(
            tables["tables"].as_array().unwrap().iter().any(|t| t["schema"] == "strata_app" && t["name"] == "users" && t["kind"] == "table"),
            "{tables}"
        );
        let users = call("describe_table", serde_json::json!({ "connection": "live", "table": "strata_app.users" })).unwrap();
        assert_eq!(users["table"], "strata_app.users");
        assert_eq!(users["columns"][0], serde_json::json!({ "name": "id", "type": "integer", "nullable": false, "default": null, "primary_key": true }));
        assert_eq!(users["columns"][1]["primary_key"], false);
        assert!(users["indexes"][0].as_str().unwrap().contains("users_pkey"));
        let err = call("describe_table", serde_json::json!({ "connection": "live", "table": "nope" })).unwrap_err();
        assert!(err.contains("No table or view named “nope”"), "{err}");

        let rows = call("query", serde_json::json!({ "connection": "live", "sql": "SELECT id, repeat('x', 600) AS wide FROM strata_app.users ORDER BY id", "limit": 2 })).unwrap();
        assert_eq!((rows["row_count"].clone(), rows["more_rows"].clone()), (2.into(), true.into()));
        assert_eq!(rows["rows"][0][0], "1");
        assert_eq!(rows["rows"][0][1].as_str().unwrap().chars().count(), strata_mcp::VALUE_CHARS + 1, "cut, with an ellipsis");
        let err = call("query", serde_json::json!({ "connection": "live", "sql": "DELETE FROM strata_app.users WHERE id = 2" })).unwrap_err();
        assert!(err.contains("propose_changes"), "{err}");
        assert_eq!(backend.query_history().len(), history, "agent reads stay out of the console history");

        // Prod is read-only for agents: a proposal there is blocked.
        backend.set_agent_access("live-prod", Access::Read).unwrap();
        let err = call(
            "propose_changes",
            serde_json::json!({ "connection": "live-prod", "task": "t", "message": "m",
                "statements": [{ "sql": "DELETE FROM strata_app.users WHERE id = 1", "summary": "s" }] }),
        )
        .unwrap_err();
        assert!(err.contains("reading only"), "{err}");
        let proposed = call(
            "propose_changes",
            serde_json::json!({ "connection": "live", "task": "t", "message": "m",
                "statements": [{ "sql": "DELETE FROM strata_app.users WHERE id = 1", "summary": "s" }] }),
        )
        .unwrap();
        assert_eq!((proposed["status"].as_str(), proposed["changes"][0]["rows"].as_u64()), (Some("pending"), Some(1)));
        let id = proposed["session_id"].clone();
        // Another agent can't see or take back this session.
        let other = tools::call(&backend, &strata_core::agent::AgentKind::Cursor, "withdraw_session", serde_json::json!({ "session_id": id }).as_object().unwrap());
        assert!(other.unwrap().unwrap_err().contains("Unknown session"));
        assert_eq!(call("get_session", serde_json::json!({ "session_id": id })).unwrap()["status"], "pending");
        assert_eq!(call("withdraw_session", serde_json::json!({ "session_id": id })).unwrap()["status"], "withdrawn");
        assert_eq!(call("get_session", serde_json::json!({ "session_id": id })).unwrap()["status"], "withdrawn");
        assert!(call("withdraw_session", serde_json::json!({ "session_id": id })).unwrap_err().contains("already withdrawn"));
        assert_eq!(emails(), "1=U1@EXAMPLE.COM,2=U2@EXAMPLE.COM,3=u3@example.com,4=theirs", "agents never write");

        // Closed to agents: the connection and its sessions are unknown.
        backend.set_agent_access("live", Access::None).unwrap();
        assert!(call("list_tables", serde_json::json!({ "connection": "live" })).unwrap_err().contains("Unknown connection"));
        assert!(call("get_session", serde_json::json!({ "session_id": id })).unwrap_err().contains("Unknown session"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn editing_loads_and_saves_every_setting() {
        let (backend, dir) = offline_backend(CONNECTIONS);
        let config = backend.connection_config("prod-db").unwrap();
        assert_eq!((config.password_command.as_str(), config.environment), ("echo x", strata_core::connection::Environment::Prod));
        assert!(config.password.is_empty());
        assert!(backend.connection_config("nope").is_err());

        let edited = ConnectionConfig { project: "Acme".into(), statement_timeout_secs: Some(5), ..config.clone() };
        backend.save_connection(&edited, Some("prod-db")).unwrap();
        let again = backend.connection_config("prod-db").unwrap();
        assert_eq!((again.project.as_str(), again.statement_timeout_secs), ("Acme", Some(5)));
        // A new connection can't take an existing name.
        assert!(backend.save_connection(&config, None).unwrap_err().to_string().contains("already exists"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn renaming_and_deleting_carry_the_cached_state() {
        let (backend, dir) = offline_backend(CONNECTIONS);
        let config = backend.connection_config("prod-db").unwrap();
        let dev = "dev".to_string();
        backend.passwords.lock().unwrap().insert(dev.clone(), "cached".into());
        backend.set_agent_access(&dev, Access::Read).unwrap();

        let renamed = ConnectionConfig { name: "renamed".into(), ..backend.connection_config(&dev).unwrap() };
        backend.save_connection(&renamed, Some(&dev)).unwrap();
        assert!(backend.connection_config(&dev).is_err(), "the old name is gone");
        assert_eq!(backend.passwords.lock().unwrap().get("renamed").map(String::as_str), Some("cached"));
        let access = backend.agent_access();
        let entry = access.iter().find(|e| e.connection == "renamed").expect("listed under its new name");
        assert_eq!(entry.access, Access::Read, "agent access follows the rename");
        // Renaming onto another connection's name is refused.
        let clash = ConnectionConfig { name: "prod-db".into(), ..renamed.clone() };
        assert!(backend.save_connection(&clash, Some("renamed")).unwrap_err().to_string().contains("already exists"));

        backend.delete_connection("renamed").unwrap();
        assert!(backend.connection_config("renamed").is_err());
        assert!(backend.passwords.lock().unwrap().get("renamed").is_none());
        assert!(backend.agent_access().iter().all(|e| e.connection != "renamed"));
        assert!(backend.delete_connection("renamed").is_err(), "already gone");
        assert!(backend.connection_config(&config.name).is_ok(), "the others stay");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_test_while_editing_keeps_the_stored_password() {
        let toml = "[[connection]]\nname = \"kept\"\nhost = \"127.0.0.1\"\nport = 1\ndatabase = \"app\"\nuser = \"me\"\nenvironment = \"local\"\n";
        let (backend, dir) = offline_backend(toml);
        backend.passwords.lock().unwrap().insert("kept".into(), "s3cret".into());
        let mut config = backend.connection_config("kept").unwrap();
        let secret = |c: &ConnectionConfig| backend.test_secret(c, &SavedConnection::from_config(c).unwrap()).unwrap();
        assert_eq!(secret(&config), Secret::Plain("s3cret".into()), "empty field: the stored password");
        config.password = "typed".into();
        assert_eq!(secret(&config), Secret::Plain("typed".into()));
        config.password_command = "op read x".into();
        assert_eq!(secret(&config), Secret::Command { command: "op read x".into(), ttl_secs: 0 });
        // A new connection with an empty password tests with no password.
        let new = ConnectionConfig { name: "new".into(), ..backend.connection_config("kept").unwrap() };
        assert_eq!(secret(&new), Secret::Plain(String::new()));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A backend over a temporary connections file. Hosts point at a closed
    /// port: a test passes only if the rule fires before any connection.
    #[test]
    fn history_keeps_the_newest_statements() {
        let (backend, dir) = offline_backend(CONNECTIONS);
        let outcome = QueryOutcome::Failed(strata_core::console::QueryError {
            message: String::new(),
            line: None,
            context: String::new(),
            suggestion: None,
            elapsed_ms: 0,
        });
        for i in 0..HISTORY_LIMIT + 10 {
            backend.record(&format!("SELECT {i}"), &outcome);
        }
        let history = backend.query_history();
        assert_eq!(history.len(), HISTORY_LIMIT);
        assert_eq!(history[0].sql, format!("SELECT {}", HISTORY_LIMIT + 9));
        let ids: std::collections::HashSet<_> = history.iter().map(|h| h.id.clone()).collect();
        assert_eq!(ids.len(), HISTORY_LIMIT, "ids stay unique");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_test_never_sends_the_stored_password_to_another_server() {
        let (backend, dir) = offline_backend(CONNECTIONS);
        backend.passwords.lock().unwrap().insert("dev".into(), "cached".into());
        let config = ConnectionConfig { password_command: String::new(), ..backend.connection_config("dev").unwrap() };
        backend.save_connection(&config, Some("dev")).unwrap();
        let moved = ConnectionConfig { host: "evil.example.com".into(), ..config.clone() };
        let err = backend.test_connection(&moved).unwrap_err().to_string();
        assert_eq!(err, SERVER_CHANGED);
        // The same server still uses it (and fails to connect, port 1).
        let err = backend.test_connection(&config).unwrap_err().to_string();
        assert_ne!(err, SERVER_CHANGED);
        std::fs::remove_dir_all(dir).ok();
    }

    pub(crate) fn offline_backend(toml: &str) -> (PgBackend, std::path::PathBuf) {
        // One directory per call: tests run in parallel, and some edit or
        // remove theirs.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("strata-rules-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("connections.toml"), toml).unwrap();
        let secrets = std::sync::Arc::new(super::super::store::tests::MemorySecrets::default());
        (PgBackend::with_store(Store::with_secrets(&dir, secrets)).unwrap(), dir)
    }

    pub(crate) const CONNECTIONS: &str = r#"
        [[connection]]
        name = "prod-db"
        host = "127.0.0.1"
        port = 1
        database = "app"
        user = "me"
        environment = "prod"
        password_command = "echo x"

        [[connection]]
        name = "mystery"
        host = "127.0.0.1"
        port = 1
        database = "app"
        user = "me"
        password_command = "echo x"

        [[connection]]
        name = "dev"
        host = "127.0.0.1"
        port = 1
        database = "app"
        user = "me"
        environment = "local"
        read_only = true
        password_command = "echo x"

        [[connection]]
        name = "staging"
        host = "127.0.0.1"
        port = 1
        database = "app"
        user = "me"
        environment = "staging"
        password_command = "echo x"
    "#;

    #[test]
    fn vector_tables_open_in_the_data_viewer() {
        let table = |name: &str, vector| CatalogNode::new(name, name, NodeKind::Table { table: TableRef::new("public", name), vector });
        let mut nodes = vec![CatalogNode::new("s", "public", NodeKind::Folder).children(vec![table("documents", true), table("users", false)])];
        open_as_tables(&mut nodes);
        let tables = strata_core::catalog::tables(&nodes);
        assert_eq!(tables.len(), 2);
        assert!(tables.iter().all(|t| !t.vector));
    }

    #[test]
    fn prod_unknown_and_read_only_connections_never_apply() {
        let (backend, dir) = offline_backend(CONNECTIONS);
        let mut changes = ChangeSet::default();
        changes.toggle_delete("1");
        let mut new_row = ChangeSet::default();
        new_row.add_row(Default::default());
        for name in ["prod-db", "mystery", "dev"] {
            let table = TableRef::new("public", "users").on(name);
            for changes in [&changes, &new_row] {
                let err = backend.apply(&table, changes).unwrap_err().to_string();
                assert!(err.contains("read-only") && err.contains("nothing was written"), "{name}: {err}");
            }
        }
        // A writable connection gets past the rule (and fails to connect).
        let err = backend.apply(&TableRef::new("public", "users").on("staging"), &changes).unwrap_err().to_string();
        assert!(!err.contains("read-only"), "{err}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn agents_never_get_write_access_to_prod() {
        let (backend, dir) = offline_backend(CONNECTIONS);
        for name in ["prod-db", "mystery"] {
            assert!(backend.set_agent_access(name, Access::Draft).is_err(), "{name}");
            assert!(backend.set_agent_access(name, Access::Read).is_ok(), "{name}: reads are fine");
        }
        assert!(backend.set_agent_access("staging", Access::Draft).is_ok());
        // A connection marked read-only is read-only for agents too.
        assert!(backend.set_agent_access("dev", Access::Draft).is_err());
        let access = backend.agent_access();
        let of = |n: &str| access.iter().find(|a| a.connection == n).unwrap();
        assert_eq!(of("mystery").environment, strata_core::connection::Environment::Prod, "unknown environment is prod");
        assert_eq!(of("prod-db").access, Access::Read);
        assert_eq!(of("staging").access, Access::Draft);
        assert_eq!(of("dev").access, Access::None, "closed to agents until opened");
        // Saved: a new backend over the same files sees the same.
        let again = PgBackend::with_store(Store::with_secrets(&dir, std::sync::Arc::new(super::super::store::tests::MemorySecrets::default()))).unwrap();
        assert_eq!(again.agent_access().iter().find(|a| a.connection == "staging").unwrap().access, Access::Draft);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn proposals_need_an_open_connection_and_never_run_on_read_access() {
        let (backend, dir) = offline_backend(CONNECTIONS);
        let proposal = |connection: &str| Proposal {
            agent: strata_core::agent::AgentKind::Codex,
            task: "clean up".into(),
            message: "two test accounts".into(),
            connection: connection.into(),
            statements: vec![strata_core::agent::ProposedStatement { sql: "DELETE FROM users WHERE id = 1".into(), summary: String::new() }],
        };
        // Closed, missing or unnamed: the same answer.
        for name in ["staging", "ghost", ""] {
            assert_eq!(backend.propose_changes(&proposal(name)).unwrap_err().to_string(), format!("Unknown connection “{name}”."));
        }
        // Read access: recorded as blocked, nothing runs (the server is unreachable anyway).
        backend.set_agent_access("prod-db", Access::Read).unwrap();
        let session = backend.propose_changes(&proposal("prod-db")).unwrap();
        assert_eq!((session.status.clone(), session.changes.len()), (SessionStatus::Blocked, 0));
        let listed = backend.agent_sessions().unwrap();
        assert_eq!((listed.len(), listed[0].id.as_str(), listed[0].age.as_str()), (1, session.id.as_str(), "just now"));
        assert!(backend.resolve_session(&session.id, Resolution::Apply(vec!["x".into()])).is_err(), "nothing to apply");
        assert_eq!(
            backend.resolve_session(&session.id, Resolution::Reject("ask me first".into())).unwrap(),
            SessionStatus::Rejected("ask me first".into())
        );
        // Draft access: statements are checked before anything runs.
        backend.set_agent_access("staging", Access::Draft).unwrap();
        let mut read = proposal("staging");
        read.statements[0].sql = "SELECT * FROM users".into();
        assert!(backend.propose_changes(&read).unwrap_err().to_string().contains("is a read"));
        read.statements[0].sql = "DROP TABLE users".into();
        assert!(backend.propose_changes(&read).unwrap_err().to_string().contains("Statement 1"));
        read.statements.clear();
        assert!(backend.propose_changes(&read).is_err());
        assert_eq!(backend.agent_sessions().unwrap().len(), 1, "refused proposals leave nothing behind");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn unknown_connections_and_empty_stores_fail_cleanly() {
        let (backend, dir) = offline_backend("");
        assert!(backend.catalog().unwrap().is_empty());
        let err = backend.run_sql("", "SELECT 1").unwrap_err().to_string();
        assert!(err.contains("No connection yet"), "{err}");
        let err = backend.fetch_table(&TableRef::new("public", "t").on("ghost"), &TableQuery::default()).unwrap_err().to_string();
        assert!(err.contains("ghost"), "{err}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn saved_connections_never_hold_a_password() {
        let dir = std::env::temp_dir().join(format!("strata-nosecret-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::in_dir(&dir);
        let mut saved = SavedConnection::from_config(&ConnectionConfig {
            name: "dev".into(),
            host: "localhost".into(),
            port: "5432".into(),
            database: "app".into(),
            user: "me".into(),
            password: String::new(),
            environment: strata_core::connection::Environment::Local,
            engine: strata_core::connection::Engine::Postgres,
            read_only: false,
            ..ConnectionConfig::default()
        })
        .unwrap();
        saved.password_command = Some("op read op://vault/db".into());
        // An empty password skips the keychain entirely.
        store.save(saved, "", None).unwrap();
        let text = std::fs::read_to_string(dir.join("connections.toml")).unwrap();
        assert!(!text.to_lowercase().contains("password ="), "{text}");
        assert!(text.contains("password_command"), "commands are not secrets");
        std::fs::remove_dir_all(dir).ok();
    }
}
