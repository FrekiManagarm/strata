//! The Postgres driver.
//!
//! [`Db`] owns a small tokio runtime (its own threads, named `strata-db`)
//! and one connection per saved connection, opened on first use. Its methods
//! are **blocking**: each one sends a future to the runtime and waits for the
//! answer on a oneshot channel. Callers (the app's backend) already run off
//! the UI thread, so the UI never sees async code.
//!
//! ## Safety layers
//!
//! 1. Every session starts with `default_transaction_read_only = on`.
//! 2. Reads run inside `BEGIN READ ONLY … ROLLBACK`, after `strata-drafts`
//!    checked they are a single read statement.
//! 3. The only `READ WRITE` transaction is [`Db::apply`], which runs the
//!    reviewed draft as parameterized statements and rolls back if any of
//!    them doesn't touch exactly one row.

mod connect;
mod error;
mod introspect;
mod password;
mod read;
mod tunnel;
mod write;

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use strata_core::catalog::CatalogNode;
use strata_core::changeset::ChangeSet;
use strata_core::connection::{ServerInfo, SslMode};
use strata_core::console::QueryOutcome;
use strata_core::plan::PlanOutcome;
use strata_core::query::{Page, TableQuery};
use strata_core::table::{Column, Reference, RowKey, TableData, TableRef};
use tokio::runtime::Runtime;
use tokio::sync::Mutex as AsyncMutex;
use tokio_postgres::Client;

pub use error::{Error, Result};
pub use tunnel::SshParams;
pub use write::Applied;

/// Everything needed to open a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectParams {
    /// Name of the saved connection; sessions are cached under it.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: Secret,
    /// Server-side `statement_timeout` for the session. `None`: no limit.
    pub statement_timeout_secs: Option<u64>,
    /// Reach `host:port` through this bastion. `None`: directly.
    pub ssh: Option<SshParams>,
    pub ssl_mode: SslMode,
}

/// Where the password comes from. Its `Debug` output never shows the
/// password.
#[derive(Clone, PartialEq, Eq)]
pub enum Secret {
    Plain(String),
    /// Printed by a shell command, run when a session opens. Its output is
    /// reused for `ttl_secs` (0: run it at every login), in memory only.
    Command { command: String, ttl_secs: u64 },
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Secret::Plain(p) if p.is_empty() => f.write_str("Plain(\"\")"),
            Secret::Plain(_) => f.write_str("Plain(<redacted>)"),
            Secret::Command { command, ttl_secs } => {
                f.debug_struct("Command").field("command", command).field("ttl_secs", ttl_secs).finish()
            }
        }
    }
}

/// Passwords printed by commands, per connection name, with when they
/// expire.
type PasswordCache = Arc<Mutex<HashMap<String, (String, Instant)>>>;

/// The password for `params`, running its command if needed.
async fn resolve_password(params: &ConnectParams, cache: &PasswordCache) -> Result<String> {
    match &params.password {
        Secret::Plain(p) => Ok(p.clone()),
        Secret::Command { command, ttl_secs } => {
            if *ttl_secs > 0
                && let Some((p, expires)) = cache.lock().unwrap().get(&params.name)
                && Instant::now() < *expires
            {
                return Ok(p.clone());
            }
            let p = password::run(command, &params.host, params.port, &params.user).await?;
            let mut cache = cache.lock().unwrap();
            // Expired passwords don't linger in memory.
            let now = Instant::now();
            cache.retain(|_, (_, expires)| now < *expires);
            if *ttl_secs > 0 {
                cache.insert(params.name.clone(), (p.clone(), now + Duration::from_secs(*ttl_secs)));
            }
            Ok(p)
        }
    }
}

/// Drop the sessions nobody used for [`IDLE_SESSION`] and nobody holds: the
/// client goes, which ends its connection task and closes its tunnel.
fn close_idle(sessions: &mut HashMap<String, CachedSession>, now: Instant) {
    sessions.retain(|_, c| now.duration_since(c.used) < IDLE_SESSION || Arc::strong_count(&c.session) > 1);
}

/// A session: one client, used by one operation at a time so that
/// transactions never interleave.
type Session = Arc<AsyncMutex<Client>>;

/// A cached session with what opened it, how to interrupt it, and when it
/// was last handed out.
/// Columns of each table read, by connection name and table.
type ColumnCache = HashMap<(String, TableRef), Vec<Column>>;

#[derive(Clone)]
struct CachedSession {
    params: ConnectParams,
    session: Session,
    canceller: Arc<connect::Canceller>,
    used: Instant,
}

/// A session unused this long is closed (and its SSH tunnel with it); the
/// next operation opens a new one.
const IDLE_SESSION: Duration = Duration::from_secs(10 * 60);

pub struct Db {
    runtime: Runtime,
    sessions: Arc<Mutex<HashMap<String, CachedSession>>>,
    passwords: PasswordCache,
    /// Columns of each table as its first page read them, per connection
    /// name, for the pages that follow.
    columns: Arc<Mutex<ColumnCache>>,
}

impl Db {
    pub fn new() -> Result<Self> {
        // rustls needs one process-wide crypto provider. Two get compiled in
        // (aws-lc-rs and ring, via different dependencies), so pick one
        // explicitly instead of letting rustls panic. `Err` means a provider
        // is already installed, which is fine.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("strata-db")
            .enable_all()
            .build()
            .map_err(|e| Error::Refused(format!("couldn't start the database thread: {e}")))?;
        let sessions: Arc<Mutex<HashMap<String, CachedSession>>> = Arc::default();
        let weak = Arc::downgrade(&sessions);
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let Some(sessions) = weak.upgrade() else { return };
                close_idle(&mut sessions.lock().unwrap(), Instant::now());
            }
        });
        Ok(Self {
            runtime,
            sessions,
            passwords: Arc::default(),
            columns: Arc::default(),
        })
    }

    /// Run `fut` on the database runtime and wait for its output.
    fn run<T: Send + 'static>(&self, fut: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.runtime.spawn(async move {
            let _ = tx.send(fut.await);
        });
        rx.blocking_recv().map_err(|_| Error::Stopped)?
    }

    /// The cached session for `params`, (re)connecting when it is missing,
    /// closed, or its settings changed.
    fn session(&self, params: &ConnectParams) -> impl Future<Output = Result<Session>> + Send + 'static {
        let sessions = self.sessions.clone();
        let passwords = self.passwords.clone();
        let params = params.clone();
        async move {
            let cached = sessions.lock().unwrap().get_mut(&params.name).map(|c| {
                c.used = Instant::now();
                c.clone()
            });
            if let Some(cached) = cached
                && cached.params == params
                && !cached.session.lock().await.is_closed()
            {
                return Ok(cached.session);
            }
            let password = resolve_password(&params, &passwords).await?;
            let (client, canceller) = connect::connect(&params, &password).await?;
            let session: Session = Arc::new(AsyncMutex::new(client));
            let cached = CachedSession {
                params: params.clone(),
                session: session.clone(),
                canceller: Arc::new(canceller),
                used: Instant::now(),
            };
            sessions.lock().unwrap().insert(params.name.clone(), cached);
            Ok(session)
        }
    }

    /// Drop the cached session and password of `name` (after its settings
    /// changed).
    pub fn forget(&self, name: &str) {
        self.sessions.lock().unwrap().remove(name);
        self.passwords.lock().unwrap().remove(name);
        self.columns.lock().unwrap().retain(|(connection, _), _| connection != name);
    }

    /// Stop the statement running on the session of connection `name`, if
    /// any. The operation waiting on it fails with Postgres's
    /// "canceling statement due to user request".
    pub fn cancel(&self, name: &str) -> Result<()> {
        let Some(canceller) = self.sessions.lock().unwrap().get(name).map(|c| c.canceller.clone()) else {
            return Ok(());
        };
        self.run(async move { canceller.cancel().await })
    }

    /// Open a fresh connection (not cached) and report on the server. A
    /// password command always runs.
    pub fn test(&self, params: &ConnectParams) -> Result<ServerInfo> {
        let params = params.clone();
        self.run(async move {
            let password = resolve_password(&params, &PasswordCache::default()).await?;
            connect::test(&params, &password).await
        })
    }

    /// The explorer subtree of one connection: its database, schemas,
    /// tables and views with their columns, keys and indexes.
    pub fn catalog(&self, params: &ConnectParams) -> Result<Vec<CatalogNode>> {
        let session = self.session(params);
        let (name, database) = (params.name.clone(), params.database.clone());
        self.run(async move {
            let session = session.await?;
            let client = session.lock().await;
            introspect::catalog(&client, &name, &database).await
        })
    }

    /// One page of `table`. The first page reads its columns; the next
    /// ones reuse them.
    pub fn fetch_table(&self, params: &ConnectParams, table: &TableRef, query: &TableQuery) -> Result<TableData> {
        let session = self.session(params);
        let cache_key = (params.name.clone(), table.clone());
        let known = match query.page {
            Page::First => None,
            _ => self.columns.lock().unwrap().get(&cache_key).cloned(),
        };
        let (table, query, cache) = (table.clone(), query.clone(), self.columns.clone());
        self.run(async move {
            let session = session.await?;
            let mut client = session.lock().await;
            let data = read::fetch_table(&mut client, &table, &query, known).await?;
            cache.lock().unwrap().insert(cache_key, data.columns.clone());
            Ok(data)
        })
    }

    /// The most frequent values of `column` for a column filter.
    pub fn column_values(
        &self,
        params: &ConnectParams,
        table: &TableRef,
        query: &TableQuery,
        column: &str,
        search: &str,
    ) -> Result<Vec<(Option<String>, u64)>> {
        let session = self.session(params);
        let (table, query, column, search) = (table.clone(), query.clone(), column.to_string(), search.to_string());
        self.run(async move {
            let session = session.await?;
            let mut client = session.lock().await;
            read::column_values(&mut client, &table, &query, &column, &search).await
        })
    }

    /// Rows of other tables pointing at the row `key` of `table`.
    pub fn references(&self, params: &ConnectParams, table: &TableRef, key: &str) -> Result<Vec<Reference>> {
        let session = self.session(params);
        let (table, key) = (table.clone(), key.to_string());
        self.run(async move {
            let session = session.await?;
            let client = session.lock().await;
            introspect::references(&client, &table, &key).await
        })
    }

    /// The row `key` of `table` with its parents and children through
    /// foreign keys (the relations graph).
    pub fn row_graph(&self, params: &ConnectParams, table: &TableRef, key: &str) -> Result<strata_core::graph::RowGraph> {
        let session = self.session(params);
        let (table, key) = (table.clone(), key.to_string());
        self.run(async move {
            let session = session.await?;
            let client = session.lock().await;
            introspect::row_graph(&client, &table, &key).await
        })
    }

    /// Side effects of deleting the rows in `changes` (cascades, rows that
    /// would block the delete…), per row.
    pub fn preview_apply(&self, params: &ConnectParams, table: &TableRef, changes: &ChangeSet) -> Result<Vec<(RowKey, String)>> {
        let session = self.session(params);
        let (table, changes) = (table.clone(), changes.clone());
        self.run(async move {
            let session = session.await?;
            let client = session.lock().await;
            introspect::delete_effects(&client, &table, changes.deleted_keys()).await
        })
    }

    /// Run `changes` in one `READ WRITE` transaction.
    pub fn apply(&self, params: &ConnectParams, table: &TableRef, changes: &ChangeSet) -> Result<Applied> {
        let session = self.session(params);
        let (table, changes) = (table.clone(), changes.clone());
        self.run(async move {
            let session = session.await?;
            let mut client = session.lock().await;
            write::apply(&mut client, &table, &changes).await
        })
    }

    /// Run changes to several tables in one `READ WRITE` transaction: all
    /// of them, or nothing. A row changed since it was read fails with
    /// [`Error::Conflict`].
    pub fn apply_all(&self, params: &ConnectParams, changes: &[(TableRef, ChangeSet)]) -> Result<Applied> {
        let session = self.session(params);
        let changes = changes.to_vec();
        self.run(async move {
            let session = session.await?;
            let mut client = session.lock().await;
            write::apply_all(&mut client, &changes).await
        })
    }

    /// Run one statement from the SQL console. Reads return rows; `UPDATE`
    /// and `DELETE` come back as a draft; everything else is refused.
    pub fn run_sql(&self, params: &ConnectParams, sql: &str) -> Result<QueryOutcome> {
        let session = self.session(params);
        let (connection, sql) = (params.name.clone(), sql.to_string());
        self.run(async move {
            let session = session.await?;
            let mut client = session.lock().await;
            read::run_sql(&mut client, &connection, &sql).await
        })
    }

    /// The plan of a read: estimated, or measured by running it in full in
    /// a read-only transaction.
    pub fn explain(&self, params: &ConnectParams, sql: &str, measure: bool) -> Result<PlanOutcome> {
        let session = self.session(params);
        let sql = sql.to_string();
        self.run(async move {
            let session = session.await?;
            let mut client = session.lock().await;
            read::explain(&mut client, &sql, measure).await
        })
    }
}
