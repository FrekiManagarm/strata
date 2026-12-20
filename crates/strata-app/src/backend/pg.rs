//! The real [`Backend`]: saved connections from the [`Store`], queries
//! through `strata-db`.
//!
//! Still served by the mock: agent sessions (MCP, build step 6) and the
//! vector explorer.

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::{Result, anyhow, bail};
use strata_db::{ConnectParams, Db, Secret};

use super::store::{SERVER_CHANGED, SavedConnection, SavedSsh, Store};
use super::{AgentAccessEntry, ApplyPreview, ApplyReport, Backend, HistoryEntry, HistoryStatus, MockBackend};
use strata_core::agent::{Access, AgentSession, Resolution};
use strata_core::catalog::{CatalogNode, NodeKind};
use strata_core::changeset::ChangeSet;
use strata_core::connection::{ConnectionConfig, ServerInfo};
use strata_core::console::QueryOutcome;
use strata_core::query::TableQuery;
use strata_core::table::{Reference, TableData, TableRef, Value};
use strata_core::vectors::{NeighborQuery, VectorSearch};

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
    /// Agent access per connection. In memory until the MCP server lands.
    access: Mutex<HashMap<String, Access>>,
    /// Serves the screens that don't talk to Postgres yet.
    mock: MockBackend,
}

impl PgBackend {
    pub fn new() -> Result<Self> {
        Self::with_store(Store::open()?)
    }

    /// A backend over the connections saved in `store`.
    pub fn with_store(store: Store) -> Result<Self> {
        Ok(Self {
            db: Db::new()?,
            store,
            passwords: Mutex::default(),
            history: Mutex::default(),
            recorded: Default::default(),
            access: Mutex::default(),
            mock: MockBackend::new(),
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
        let (updated, deleted) = self.db.apply(&params, table, changes)?;
        Ok(ApplyReport { updated, deleted })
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
            let access = self.access.lock().unwrap().remove(old);
            if let Some(a) = access {
                self.access.lock().unwrap().insert(name.clone(), a);
            }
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
        self.access.lock().unwrap().remove(name);
        self.db.forget(name);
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

#[cfg(test)]
mod tests {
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
        backend.set_agent_access(&dev, Access::Draft).unwrap();

        let renamed = ConnectionConfig { name: "renamed".into(), ..backend.connection_config(&dev).unwrap() };
        backend.save_connection(&renamed, Some(&dev)).unwrap();
        assert!(backend.connection_config(&dev).is_err(), "the old name is gone");
        assert_eq!(backend.passwords.lock().unwrap().get("renamed").map(String::as_str), Some("cached"));
        let access = backend.agent_access();
        let entry = access.iter().find(|e| e.connection == "renamed").expect("listed under its new name");
        assert_eq!(entry.access, Access::Draft, "agent access follows the rename");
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

    fn offline_backend(toml: &str) -> (PgBackend, std::path::PathBuf) {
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

    const CONNECTIONS: &str = r#"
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
    fn prod_unknown_and_read_only_connections_never_apply() {
        let (backend, dir) = offline_backend(CONNECTIONS);
        let mut changes = ChangeSet::default();
        changes.toggle_delete("1");
        for name in ["prod-db", "mystery", "dev"] {
            let table = TableRef::new("public", "users").on(name);
            let err = backend.apply(&table, &changes).unwrap_err().to_string();
            assert!(err.contains("read-only") && err.contains("nothing was written"), "{name}: {err}");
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
        let access = backend.agent_access();
        let of = |n: &str| access.iter().find(|a| a.connection == n).unwrap();
        assert_eq!(of("mystery").environment, strata_core::connection::Environment::Prod, "unknown environment is prod");
        assert_eq!(of("prod-db").access, Access::Read);
        assert_eq!(of("staging").access, Access::Draft);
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
