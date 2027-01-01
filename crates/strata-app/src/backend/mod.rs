//! The boundary between the UI and the databases.
//!
//! Views never talk to a database directly: they call the [`Backend`] trait.
//! [`PgBackend`] is the real one (saved connections, keychain, `strata-db`);
//! [`MockBackend`] serves in-memory fixtures so the app runs without a server
//! (`STRATA_BACKEND=mock`).
//!
//! ## Threading
//!
//! Methods are **blocking** and must never run on the UI thread. Views call
//! them through [`spawn`], which runs the call on a thread of its own (see
//! [`blocking`]) and hands the result back to the view on the UI thread. Blocking calls keep
//! implementations simple (a sync driver, a pool, or `block_on` over an async
//! one all fit) and keep async runtimes out of the views.

mod fixtures;
mod history;
mod mock;
pub(crate) mod pg;
mod private_file;
mod queries;
mod sessions;
mod store;

use std::sync::Arc;

use anyhow::Result;
use gpui_kit::{App, AppContext, Context, Global, Task, Window};

use strata_core::agent::{Access, AgentKind, AgentSession, Proposal, Resolution, SessionStatus};
use strata_core::catalog::CatalogNode;
use strata_core::changeset::ChangeSet;
use strata_core::connection::{ConnectionConfig, Environment, ServerInfo};
use strata_core::console::{QueryOutcome, ResultSet};
use strata_core::plan::PlanOutcome;
use strata_core::query::{ColumnFilter, Sort, TableQuery};
use strata_core::table::{Reference, RowKey, StoredRow, TableData, TableRef, Value};
use strata_core::vectors::{NeighborQuery, VectorSearch};

pub use mock::MockBackend;
pub use pg::PgBackend;

/// A statement shown in the console's history.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub id: String,
    pub title: String,
    pub sql: String,
    /// The connection it ran on.
    pub connection: String,
    /// When it ran and how it went, e.g. `2 min ago · 6 rows · 14 ms`.
    pub detail: String,
    pub status: HistoryStatus,
}

/// How saving a query went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Under this name.
    Saved(String),
    /// Something else changed it since it was opened: left as it is.
    ChangedOnDisk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryStatus {
    Ok,
    Failed,
    /// A write that was turned into a draft.
    Drafted,
}

/// What Apply would also affect, computed before the user confirms.
#[derive(Clone, Debug, Default)]
pub struct ApplyPreview {
    /// Per deleted row: side effects such as `ON DELETE CASCADE`.
    pub warnings: Vec<(RowKey, String)>,
}

#[derive(Clone, Debug)]
pub struct ApplyReport {
    /// The new rows as stored, in the order they were added.
    pub inserted: Vec<StoredRow>,
    pub updated: usize,
    pub deleted: usize,
}

/// The table the data screen opens at launch, with its query and selection.
#[derive(Clone, Debug)]
pub struct StartView {
    pub table: TableRef,
    /// Filters set in the column headers.
    pub column_filters: Vec<ColumnFilter>,
    pub sort: Option<Sort>,
    pub selected: Option<RowKey>,
}

/// A connection the agents panel can grant access to.
#[derive(Clone, Debug)]
pub struct AgentAccessEntry {
    pub connection: String,
    pub environment: Environment,
    pub access: Access,
}

/// Everything the UI needs from the data layer. See the module docs for the
/// threading contract.
pub trait Backend: Send + Sync + 'static {
    // ---- explorer
    /// The explorer tree for every saved connection.
    fn catalog(&self) -> Result<Vec<CatalogNode>>;

    // ---- data viewer
    /// What the data screen shows at launch. `None` (the default): nothing
    /// until the user opens a table; no table is assumed to exist.
    fn start_view(&self) -> Option<StartView> {
        None
    }
    /// The most frequent values of `column` among the rows `query` keeps
    /// (its own header filter left out), with their count, for the column's
    /// filter. `search` narrows them to values containing it.
    fn column_values(&self, table: &TableRef, query: &TableQuery, column: &str, search: &str) -> Result<Vec<(Value, u64)>>;
    /// One page of `table` for `query`.
    fn fetch_table(&self, table: &TableRef, query: &TableQuery) -> Result<TableData>;
    /// Rows in other tables pointing at the row `key` of `table`.
    fn references(&self, table: &TableRef, key: &str) -> Result<Vec<Reference>>;
    /// The row `key` of `table` with the rows it points at and the rows
    /// pointing at it (the relations graph).
    fn row_graph(&self, table: &TableRef, key: &str) -> Result<strata_core::graph::RowGraph>;
    /// Side effects of applying `changes`, for the confirmation dialog.
    fn preview_apply(&self, table: &TableRef, changes: &ChangeSet) -> Result<ApplyPreview>;
    /// Run `changes` in one transaction.
    fn apply(&self, table: &TableRef, changes: &ChangeSet) -> Result<ApplyReport>;

    // ---- SQL console
    /// Run one statement on `connection` (empty: the first saved one).
    /// Writes are intercepted and become drafts.
    fn run_sql(&self, connection: &str, sql: &str) -> Result<QueryOutcome>;
    /// The plan of a read on `connection`. Estimated unless `measure`: the
    /// statement then runs in full, read-only.
    fn explain(&self, connection: &str, sql: &str, measure: bool) -> Result<PlanOutcome>;
    /// Stop the statement running on `connection` (empty: the first saved
    /// one). The call waiting on it returns the server's cancel error.
    fn cancel_query(&self, _connection: &str) -> Result<()> {
        Ok(())
    }
    /// What ran from the console, newest first.
    fn query_history(&self) -> Vec<HistoryEntry>;
    fn clear_history(&self) -> Result<()>;
    /// Names of the saved queries, shared by every connection.
    fn saved_queries(&self) -> Vec<String>;
    fn read_query(&self, name: &str) -> Result<String>;
    /// Save `sql` as `name`. `was` is what the query held when it was opened,
    /// `None` for a new one: nothing else is ever overwritten.
    fn save_query(&self, name: &str, sql: &str, was: Option<&str>) -> Result<SaveOutcome>;
    /// Returns the name it now has (spaces and `.sql` left out).
    fn rename_query(&self, from: &str, to: &str) -> Result<String>;
    fn delete_query(&self, name: &str) -> Result<()>;

    // ---- connections
    /// Try `config` without saving it. Editing a saved connection with the
    /// password field left empty tests with the stored password.
    fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo>;
    /// The settings of the saved connection `name`, for the edit form. The
    /// password is left empty: it stays in the keychain.
    fn connection_config(&self, name: &str) -> Result<ConnectionConfig>;
    /// Save a new connection (`editing: None`; its name must be free), or
    /// replace the one named `editing`. A different name renames it (the new
    /// name must be free) and its stored password moves with it. The password
    /// goes to the system keychain; an empty one keeps the stored password.
    fn save_connection(&self, config: &ConnectionConfig, editing: Option<&str>) -> Result<()>;
    /// Remove the saved connection `name`, its password and its agent access.
    fn delete_connection(&self, name: &str) -> Result<()>;

    // ---- agents (MCP)
    /// Sessions newest first.
    fn agent_sessions(&self) -> Result<Vec<AgentSession>>;
    /// Apply or reject a session. Returns its new status: `Stale` when rows
    /// changed since the agent proposed (nothing was written).
    fn resolve_session(&self, session_id: &str, resolution: Resolution) -> Result<SessionStatus>;
    /// Turn an agent's statements into a session waiting for review. Where
    /// the agent may only read, the session is `Blocked` and nothing runs.
    /// Fails, with nothing recorded, when a statement isn't a write Strata
    /// can draft, or the connection isn't open to agents.
    fn propose_changes(&self, proposal: &Proposal) -> Result<AgentSession> {
        let _ = proposal;
        anyhow::bail!("This backend doesn't take proposals from agents.")
    }
    /// The agent `agent` takes back its session `session_id`, which the
    /// user hasn't decided on yet. Another agent's session is unknown to it.
    fn withdraw_session(&self, session_id: &str, agent: &AgentKind) -> Result<SessionStatus> {
        let _ = (session_id, agent);
        anyhow::bail!("This backend doesn't take sessions back.")
    }
    /// Run one read for an agent on `connection`: like [`Self::run_sql`],
    /// but kept out of the console history, and refused where agents have
    /// no access (as an unknown connection) or for anything but a read.
    fn agent_read(&self, connection: &str, sql: &str) -> Result<ResultSet> {
        agent_connection(&self.agent_access(), connection)?;
        only_reads(sql)?;
        rows_of(self.run_sql(connection, sql)?)
    }
    fn agent_access(&self) -> Vec<AgentAccessEntry>;
    fn set_agent_access(&self, connection: &str, access: Access) -> Result<()>;

    // ---- vectors
    /// Whether [`Self::nearest_neighbors`] answers from the tables the user
    /// sees. When it doesn't, the vector explorer stays out of the UI.
    fn explores_vectors(&self) -> bool {
        false
    }
    fn nearest_neighbors(&self, table: &TableRef, query: &NeighborQuery) -> Result<VectorSearch> {
        let _ = (table, query);
        anyhow::bail!("This backend doesn't search vectors yet.")
    }
}

/// The connection named `name` as agents see it. One closed to agents is
/// answered like one that doesn't exist: an agent can't tell them apart.
pub fn agent_connection(entries: &[AgentAccessEntry], name: &str) -> Result<AgentAccessEntry> {
    entries
        .iter()
        .find(|e| !name.is_empty() && e.connection == name && e.access != Access::None)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("Unknown connection “{name}”."))
}

/// Agents read through `agent_read`; writes go through `propose_changes`.
fn only_reads(sql: &str) -> Result<()> {
    match strata_drafts::analyze(sql) {
        Ok(strata_drafts::Analysis::Write(_) | strata_drafts::Analysis::Insert(_)) => {
            anyhow::bail!("This is a write: propose it with propose_changes, the user reviews it first. Nothing was run.")
        }
        Ok(strata_drafts::Analysis::Refused(why)) => anyhow::bail!("{why}"),
        // Unparsable SQL: the server says where it breaks.
        Ok(strata_drafts::Analysis::Read { .. }) | Err(_) => Ok(()),
    }
}

/// The rows of a read, or why there are none.
fn rows_of(outcome: QueryOutcome) -> Result<ResultSet> {
    match outcome {
        QueryOutcome::Rows(rows) => Ok(rows),
        QueryOutcome::Failed(e) => anyhow::bail!("{}", e.message),
        QueryOutcome::Intercepted { .. } => anyhow::bail!("This is a write: propose it with propose_changes. Nothing was run."),
    }
}

/// The app-wide backend, installed once at startup.
pub struct BackendHandle(pub Arc<dyn Backend>);

impl Global for BackendHandle {}

/// Install `backend` for the whole app.
pub fn install(backend: impl Backend, cx: &mut App) {
    cx.set_global(BackendHandle(Arc::new(backend)));
}

/// The installed backend.
pub fn get(cx: &App) -> Arc<dyn Backend> {
    cx.global::<BackendHandle>().0.clone()
}

/// Run a blocking `call` off the UI thread; the task resolves to its result,
/// or `None` if it panicked.
///
/// The call gets a thread of its own rather than one of GPUI's background
/// executor threads: those are few, and GPUI needs them for its own work
/// (text layout, image decoding…). A slow query or an unreachable host that
/// held one would slow the whole UI down, and a few at once would freeze it.
/// Waiting for the result is asynchronous, so it holds no thread.
///
/// Tests keep the executor so `run_until_parked` still sees the call finish.
pub fn blocking<T: Send + 'static>(cx: &App, call: impl FnOnce() -> T + Send + 'static) -> Task<Option<T>> {
    #[cfg(test)]
    {
        cx.background_spawn(async move { Some(call()) })
    }
    #[cfg(not(test))]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let started = std::thread::Builder::new().name("strata-backend".into()).spawn(move || {
            let _ = tx.send(call());
        });
        if let Err(e) = started {
            tracing::error!("couldn't start a backend thread: {e}");
        }
        cx.background_spawn(async move { rx.await.ok() })
    }
}

/// Run `call` off the UI thread (see [`blocking`]), then `done` on the UI thread with
/// the view and the result. Dropped silently if the view is gone by then, or if
/// `call` panicked.
pub fn spawn<V, T>(
    cx: &mut Context<V>,
    call: impl FnOnce(&dyn Backend) -> T + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) where
    V: 'static,
    T: Send + 'static,
{
    let backend = get(cx);
    let task = blocking(cx, move || call(backend.as_ref()));
    cx.spawn(async move |this, cx| {
        let Some(result) = task.await else { return };
        this.update(cx, |view, cx| done(view, result, cx)).ok();
    })
    .detach();
}

/// [`spawn`], for callbacks that need the window (to set an input's value,
/// move focus…). Dropped if the view or its window is gone.
pub fn spawn_in<V, T>(
    window: &Window,
    cx: &mut Context<V>,
    call: impl FnOnce(&dyn Backend) -> T + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) where
    V: 'static,
    T: Send + 'static,
{
    let backend = get(cx);
    let task = blocking(cx, move || call(backend.as_ref()));
    cx.spawn_in(window, async move |this, cx| {
        let Some(result) = task.await else { return };
        this.update_in(cx, |view, window, cx| done(view, result, window, cx)).ok();
    })
    .detach();
}
