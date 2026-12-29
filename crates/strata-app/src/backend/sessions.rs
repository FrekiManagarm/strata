//! Agent sessions as the real backend keeps them: in memory, written to
//! `agent_sessions.json` next to `connections.toml` after every change, so
//! a session waiting for review survives a restart.
//!
//! A session holds what the user reviewed: for each proposed statement,
//! the rows it touches with their values as read when the agent proposed
//! (from the database, never from the agent) and the new ones. Apply
//! writes exactly those rows, by primary key, and only cells that still
//! hold the values read. A new row holds the values given, and what Postgres
//! will store for the others.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use strata_core::agent::{AgentKind, AgentSession, Cell, ChangeKind, ProposedChange, SessionStatus};
use strata_core::changeset::{ChangeSet, DraftAction, DraftProposal, DraftRow};
use strata_core::table::{Column, StoredRow, TableRef, Value, paging_key};

/// Resolved sessions kept in the history; older ones are dropped. Sessions
/// waiting for review are always kept.
pub const HISTORY_LIMIT: usize = 200;

/// Columns shown next to the key for a deleted row, so the user sees what
/// goes.
const DELETE_CONTEXT_COLUMNS: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedSession {
    pub id: String,
    /// `claude-code`, `codex`, `cursor`, or the name another MCP client gave.
    pub agent: String,
    pub task: String,
    pub connection: String,
    /// Seconds since the Unix epoch.
    pub created: u64,
    pub message: String,
    /// `pending`, `applying`, `blocked`, `applied`, `rejected`, `stale`,
    /// `unknown` or `withdrawn`.
    pub status: String,
    /// The user's message when rejected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(default)]
    pub changes: Vec<SavedChange>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedChange {
    pub id: String,
    /// `update`, `delete` or `insert`.
    pub kind: String,
    pub schema: String,
    pub table: String,
    /// The statement as the agent wrote it.
    pub sql: String,
    pub summary: String,
    /// The primary key first, then the columns an update sets (or a few
    /// columns of context for a delete, or the ones given for an insert).
    pub columns: Vec<String>,
    pub rows: Vec<Vec<SavedCell>>,
    /// The keys of the rows an applied insert created, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created: Vec<String>,
}

/// One cell: its value as read and, when the change sets it, the new one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedCell {
    pub from: Value,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub to: Value,
    /// In a new row, what Postgres stores for this column, left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<String>,
}

impl SavedCell {
    fn plain(value: Value) -> Self {
        Self { from: value, changed: false, to: None, omitted: None }
    }
}

impl SavedChange {
    /// The reviewable form of a write `strata-db` turned into a draft.
    /// Fails when it touches no row.
    pub fn from_draft(id: String, sql: &str, summary: &str, draft: &DraftProposal) -> Result<Self, String> {
        let table = &draft.table;
        let Some(first) = draft.rows.first() else {
            return Err(format!("it matches no row of {table}, or adds none"));
        };
        let key = paging_key(&draft.columns).ok_or_else(|| format!("{table} needs a single-column primary key"))?;
        let at = |name: &str| draft.columns.iter().position(|c| c.name == name);
        let key_at = at(&key.name).expect("the key is one of the columns");
        let (kind, columns, rows) = match &first.action {
            DraftAction::Update(cells) => {
                let set: Vec<String> = cells.iter().map(|(name, _)| name.clone()).collect();
                let mut rows = vec![];
                for row in &draft.rows {
                    let DraftAction::Update(cells) = &row.action else { return Err("mixed actions".into()) };
                    let mut out = vec![SavedCell::plain(row.stored.values[key_at].clone())];
                    for (name, to) in cells {
                        let from = row.stored.values[at(name).ok_or_else(|| format!("unknown column {name}"))?].clone();
                        out.push(SavedCell { changed: from != *to, from, to: to.clone(), omitted: None });
                    }
                    rows.push(out);
                }
                ("update", set, rows)
            }
            DraftAction::Delete => {
                let context: Vec<usize> = (0..draft.columns.len()).filter(|&i| i != key_at).take(DELETE_CONTEXT_COLUMNS).collect();
                let rows = draft
                    .rows
                    .iter()
                    .map(|row| {
                        std::iter::once(key_at).chain(context.iter().copied()).map(|i| SavedCell::plain(row.stored.values[i].clone())).collect()
                    })
                    .collect();
                ("delete", context.iter().map(|&i| draft.columns[i].name.clone()).collect(), rows)
            }
            DraftAction::Insert(_) => {
                let given = |row: &DraftRow| match &row.action {
                    DraftAction::Insert(cells) => Ok(cells.iter().cloned().collect::<BTreeMap<_, _>>()),
                    _ => Err("mixed actions".to_string()),
                };
                let given = draft.rows.iter().map(given).collect::<Result<Vec<_>, _>>()?;
                // The user can only take or leave the row: it must be whole.
                if let Some(c) = draft.columns.iter().find(|c| c.required() && given.iter().any(|r| !r.contains_key(&c.name))) {
                    return Err(format!("{} of {table} is required: it can't be null and has no default", c.name));
                }
                let columns: Vec<&Column> = draft.columns.iter().filter(|c| c.name != key.name && given.iter().any(|r| r.contains_key(&c.name))).collect();
                let cell = |row: &BTreeMap<String, Value>, c: &Column| match row.get(&c.name) {
                    Some(value) => SavedCell { from: None, changed: true, to: value.clone(), omitted: None },
                    None => SavedCell { omitted: Some(c.when_omitted()), ..SavedCell::plain(None) },
                };
                let rows = given.iter().map(|r| std::iter::once(key).chain(columns.iter().copied()).map(|c| cell(r, c)).collect()).collect();
                ("insert", columns.iter().map(|c| c.name.clone()).collect(), rows)
            }
        };
        Ok(Self {
            created: vec![],
            id,
            kind: kind.into(),
            schema: table.schema.clone(),
            table: table.name.clone(),
            sql: sql.trim().to_string(),
            summary: summary.trim().to_string(),
            columns: std::iter::once(key.name.clone()).chain(columns).collect(),
            rows,
        })
    }

    pub fn table_ref(&self, connection: &str) -> TableRef {
        TableRef::new(&self.schema, &self.table).on(connection)
    }

    /// The primary key of each row.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.rows.iter().map(|r| r[0].from.as_deref().unwrap_or_default())
    }

    fn to_change(&self) -> ProposedChange {
        let kind = match self.kind.as_str() {
            "delete" => ChangeKind::Delete,
            "insert" => ChangeKind::Insert,
            _ => ChangeKind::Update,
        };
        ProposedChange {
            id: self.id.clone(),
            kind,
            table: format!("{}.{}", self.schema, self.table),
            summary: self.summary.clone(),
            columns: self.columns.clone(),
            rows: self
                .rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|c| match (kind, &c.omitted) {
                            (ChangeKind::Insert, Some(stored)) => Cell::Omitted(stored.clone()),
                            (ChangeKind::Insert, None) => Cell::Given(c.to.clone()),
                            _ if c.changed => Cell::Diff { from: c.from.clone(), to: c.to.clone() },
                            _ => Cell::Plain(c.from.clone()),
                        })
                        .collect()
                })
                .collect(),
            created_keys: self.created.clone(),
        }
    }
}

/// The changes to run for `chosen`, one change set per table, in the order
/// the statements first name them: an agent adds a row before the ones that
/// point at it, and deletes it after. Fails when two of them touch the same
/// row.
pub fn change_sets(connection: &str, chosen: &[&SavedChange]) -> Result<Vec<(TableRef, ChangeSet)>> {
    let mut by_table: Vec<(TableRef, ChangeSet)> = vec![];
    for change in chosen {
        let table = change.table_ref(connection);
        let at = by_table.iter().position(|(t, _)| *t == table).unwrap_or_else(|| {
            by_table.push((table, ChangeSet::default()));
            by_table.len() - 1
        });
        let set = &mut by_table[at].1;
        for row in &change.rows {
            if change.kind == "insert" {
                let given = change.columns.iter().zip(row).filter(|(_, c)| c.omitted.is_none());
                set.add_row(given.map(|(name, c)| (name.clone(), c.to.clone())).collect());
                continue;
            }
            let key = row[0].from.clone().ok_or_else(|| anyhow!("a row of {} has no key", change.table_ref(connection)))?;
            if change.kind == "delete" {
                set.toggle_delete(&key);
            } else {
                let cells = change.columns.iter().zip(row).skip(1).map(|(name, c)| (name.clone(), c.from.clone(), c.to.clone()));
                set.stage_diff(&key, cells);
            }
        }
    }
    Ok(by_table)
}

/// The keys of the rows each of `chosen` created, by change id. `inserted`
/// has the rows of [`change_sets`] in the order it gives them: table by
/// table, then in the order of the statements.
pub fn created_keys(chosen: &[&SavedChange], inserted: &[StoredRow]) -> BTreeMap<String, Vec<String>> {
    let mut tables: Vec<(&str, &str)> = vec![];
    for c in chosen {
        if !tables.contains(&(&c.schema, &c.table)) {
            tables.push((&c.schema, &c.table));
        }
    }
    let mut rows = inserted.iter();
    let mut created = BTreeMap::new();
    for table in tables {
        for change in chosen.iter().filter(|c| c.kind == "insert" && (c.schema.as_str(), c.table.as_str()) == table) {
            let key = |row: &StoredRow| {
                let at = row.columns.iter().position(|n| *n == change.columns[0])?;
                row.values[at].clone()
            };
            created.insert(change.id.clone(), rows.by_ref().take(change.rows.len()).filter_map(key).collect());
        }
    }
    created
}

/// Two changes touching the same row can't be reviewed one by one: the
/// second was read without the first. `None` when every row is distinct.
pub fn overlap(changes: &[SavedChange]) -> Option<String> {
    let mut seen = HashSet::new();
    // New rows have no key yet, or one no other statement could have read.
    for change in changes.iter().filter(|c| c.kind != "insert") {
        for key in change.keys() {
            if !seen.insert((change.schema.as_str(), change.table.as_str(), key)) {
                return Some(format!("Row {key} of {}.{} is touched by more than one statement. Combine them into one.", change.schema, change.table));
            }
        }
    }
    None
}

fn status_of(saved: &SavedSession) -> SessionStatus {
    match saved.status.as_str() {
        // The user hasn't the outcome yet, nor has the agent.
        "pending" | "applying" => SessionStatus::Pending,
        "blocked" => SessionStatus::Blocked,
        "applied" => SessionStatus::Applied,
        "stale" => SessionStatus::Stale,
        "unknown" => SessionStatus::Unknown,
        "withdrawn" => SessionStatus::Withdrawn,
        _ => SessionStatus::Rejected(saved.reply.clone().unwrap_or_default()),
    }
}

fn set_status(saved: &mut SavedSession, status: &SessionStatus) {
    saved.status = match status {
        SessionStatus::Pending => "pending",
        SessionStatus::Blocked => "blocked",
        SessionStatus::Applied => "applied",
        SessionStatus::Rejected(_) => "rejected",
        SessionStatus::Stale => "stale",
        SessionStatus::Unknown => "unknown",
        SessionStatus::Withdrawn => "withdrawn",
    }
    .into();
    saved.reply = match status {
        SessionStatus::Rejected(message) => Some(message.clone()),
        _ => None,
    };
}

/// `4 min ago`, as the sessions list shows it.
fn age(created: u64, now: u64) -> String {
    let secs = now.saturating_sub(created);
    match secs {
        0..60 => "just now".into(),
        60..3_600 => format!("{} min ago", secs / 60),
        3_600..86_400 => format!("{} h ago", secs / 3_600),
        86_400..172_800 => "yesterday".into(),
        _ => format!("{} days ago", secs / 86_400),
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

pub fn to_session(saved: &SavedSession, now: u64) -> AgentSession {
    AgentSession {
        id: saved.id.clone(),
        agent: AgentKind::from_tag(&saved.agent),
        task: saved.task.clone(),
        connection: saved.connection.clone(),
        age: age(saved.created, now),
        message: saved.message.clone(),
        changes: saved.changes.iter().map(SavedChange::to_change).collect(),
        status: status_of(saved),
    }
}

/// The sessions, newest first.
pub struct Sessions {
    path: PathBuf,
    sessions: Mutex<Vec<SavedSession>>,
    /// Ids handed out by this process, appended to the creation time.
    next: std::sync::atomic::AtomicU64,
}

impl Sessions {
    /// The sessions saved in `dir`. An unreadable file is set aside
    /// (`agent_sessions.json.bad`) rather than overwritten.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("agent_sessions.json");
        let mut sessions: Vec<SavedSession> = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!("{} is unreadable ({e}): set aside", path.display());
                let _ = fs::rename(&path, path.with_extension("json.bad"));
                vec![]
            }),
            Err(_) => vec![],
        };
        // Strata stopped in the middle of an Apply.
        for s in sessions.iter_mut().filter(|s| s.status == "applying") {
            set_status(s, &SessionStatus::Unknown);
        }
        Self { path, sessions: Mutex::new(sessions), next: Default::default() }
    }

    pub fn list(&self) -> Vec<SavedSession> {
        self.sessions.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<SavedSession> {
        self.sessions.lock().unwrap().iter().find(|s| s.id == id).cloned()
    }

    /// A new id, unique across restarts.
    pub fn new_id(&self) -> String {
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let millis = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or_default();
        format!("s{millis:x}{n:x}")
    }

    /// Add a session on top and save.
    pub fn add(&self, session: SavedSession) -> Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.insert(0, session);
        self.save(&mut sessions)
    }

    /// Reserve session `id` for one Apply: a second one, a rejection or a
    /// withdrawal is refused until [`Self::set_status`] gives the outcome.
    /// Saved first, so that a crash doesn't offer to apply it again.
    pub fn begin_apply(&self, id: &str) -> Result<()> {
        self.leave(id, &["pending"], |s| s.status = "applying".into())
    }

    /// Close session `id`, still open, without writing anything.
    pub fn close(&self, id: &str, status: &SessionStatus) -> Result<()> {
        self.leave(id, &["pending", "blocked"], |s| set_status(s, status))
    }

    fn leave(&self, id: &str, from: &[&str], change: impl FnOnce(&mut SavedSession)) -> Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        let at = sessions.iter().position(|s| s.id == id).ok_or_else(|| anyhow!("Unknown session {id}."))?;
        let before = sessions[at].clone();
        if before.status == "applying" {
            bail!("This session is being applied.");
        }
        if !from.contains(&before.status.as_str()) {
            bail!("This session is already {}.", status_of(&before).label());
        }
        change(&mut sessions[at]);
        self.save(&mut sessions).inspect_err(|_| {
            if let Some(s) = sessions.iter_mut().find(|s| s.id == id) {
                *s = before;
            }
        })
    }

    /// Change the status of session `id` and save.
    pub fn set_status(&self, id: &str, status: &SessionStatus) -> Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.iter_mut().find(|s| s.id == id).ok_or_else(|| anyhow!("Unknown session {id}."))?;
        set_status(session, status);
        self.save(&mut sessions)
    }

    /// Session `id` was applied; `created` has the keys of the new rows, by
    /// change id.
    pub fn set_applied(&self, id: &str, mut created: BTreeMap<String, Vec<String>>) -> Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.iter_mut().find(|s| s.id == id).ok_or_else(|| anyhow!("Unknown session {id}."))?;
        set_status(session, &SessionStatus::Applied);
        for change in &mut session.changes {
            change.created = created.remove(&change.id).unwrap_or_default();
        }
        self.save(&mut sessions)
    }

    /// Sessions on connection `old` now belong to `new` (renamed).
    pub fn rename_connection(&self, old: &str, new: &str) -> Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        let mut changed = false;
        for s in sessions.iter_mut().filter(|s| s.connection == old) {
            s.connection = new.to_string();
            changed = true;
        }
        if changed { self.save(&mut sessions) } else { Ok(()) }
    }

    /// Drop the oldest resolved sessions past [`HISTORY_LIMIT`], then write
    /// the file (write then rename, readable by this user only: it holds
    /// row values).
    fn save(&self, sessions: &mut Vec<SavedSession>) -> Result<()> {
        let mut resolved = 0;
        sessions.retain(|s| {
            if matches!(s.status.as_str(), "pending" | "applying") {
                return true;
            }
            resolved += 1;
            resolved <= HISTORY_LIMIT
        });
        let text = serde_json::to_string_pretty(&*sessions)?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension(format!("json.{}.tmp", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options.open(&tmp).and_then(|mut f| {
            std::io::Write::write_all(&mut f, text.as_bytes())?;
            f.sync_all()
        });
        if let Err(e) = written.and_then(|()| fs::rename(&tmp, &self.path)) {
            let _ = fs::remove_file(&tmp);
            return Err(e).with_context(|| format!("writing {}", self.path.display()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_core::table::{ColumnDefault, ColumnKind, Row};

    fn draft(rows: Vec<(Vec<&str>, DraftAction)>) -> DraftProposal {
        DraftProposal {
            table: TableRef::new("public", "users").on("dev"),
            columns: vec![
                Column::new("email", "text", ColumnKind::Text),
                Column::new("uid", "int8", ColumnKind::Number).primary_key(),
                Column::new("plan", "text", ColumnKind::Text).editable(),
                Column::new("note", "text", ColumnKind::Text).editable(),
            ],
            rows: rows
                .into_iter()
                .map(|(values, action)| DraftRow {
                    stored: Row { values: values.into_iter().map(|v| (v != "∅").then(|| v.to_string())).collect() },
                    action,
                })
                .collect(),
        }
    }

    fn update(cells: &[(&str, Option<&str>)]) -> DraftAction {
        DraftAction::Update(cells.iter().map(|(n, v)| (n.to_string(), v.map(String::from))).collect())
    }

    #[test]
    fn an_update_keeps_the_key_and_what_each_cell_held() {
        let d = draft(vec![
            (vec!["a@x", "1", "free", "∅"], update(&[("plan", Some("pro")), ("note", None)])),
            (vec!["b@x", "2", "pro", "hi"], update(&[("plan", Some("pro")), ("note", None)])),
        ]);
        let change = SavedChange::from_draft("c1".into(), " UPDATE users SET plan = 'pro', note = NULL ", "upgrade", &d).unwrap();
        assert_eq!(change.columns, ["uid", "plan", "note"], "the key first");
        assert_eq!(change.sql, "UPDATE users SET plan = 'pro', note = NULL");
        let shown = change.to_change();
        assert_eq!(shown.rows[0], vec![Cell::plain("1"), Cell::diff("free", "pro"), Cell::Plain(None)]);
        assert_eq!(shown.rows[1], vec![Cell::plain("2"), Cell::Plain(Some("pro".into())), Cell::Diff { from: Some("hi".into()), to: None }]);
        assert_eq!(shown.to_sql(), "UPDATE public.users SET plan = 'pro' WHERE uid = 1;\nUPDATE public.users SET note = NULL WHERE uid = 2;");

        // Apply runs only what changes, checking the values read.
        let sets = change_sets("dev", &[&change]).unwrap();
        let changes = sets[0].1.changes(&d.columns);
        assert_eq!(changes.len(), 2);
        assert_eq!(
            changes[1],
            strata_core::changeset::RowChange::Update {
                key: "2".into(),
                cells: vec![("note".into(), None)],
                expected: vec![("note".into(), Some("hi".into()))],
            }
        );
    }

    #[test]
    fn a_delete_shows_some_context_and_runs_by_key() {
        let d = draft(vec![(vec!["a@x", "7", "free", "∅"], DraftAction::Delete)]);
        let change = SavedChange::from_draft("c1".into(), "DELETE FROM users WHERE uid = 7", "cleanup", &d).unwrap();
        assert_eq!(change.columns, ["uid", "email", "plan", "note"]);
        assert_eq!(change.to_change().kind, ChangeKind::Delete);
        let sets = change_sets("dev", &[&change]).unwrap();
        assert_eq!(sets[0].0, TableRef::new("public", "users").on("dev"));
        assert_eq!(sets[0].1.deleted_keys(), ["7"]);
    }

    #[test]
    fn no_rows_and_overlapping_statements_are_refused() {
        assert!(SavedChange::from_draft("c".into(), "", "", &draft(vec![])).unwrap_err().contains("no row"));
        let a = SavedChange::from_draft("a".into(), "", "", &draft(vec![(vec!["a", "1", "f", "∅"], DraftAction::Delete)])).unwrap();
        let b = SavedChange::from_draft("b".into(), "", "", &draft(vec![(vec!["a", "1", "f", "∅"], update(&[("plan", Some("x"))]))])).unwrap();
        assert!(overlap(std::slice::from_ref(&a)).is_none());
        assert!(overlap(&[a, b]).unwrap().contains("Row 1 of public.users"));
    }

    #[test]
    fn an_insert_shows_what_is_given_and_what_is_left_to_postgres() {
        let insert = |cells: &[(&str, Option<&str>)]| DraftAction::Insert(cells.iter().map(|(n, v)| (n.to_string(), v.map(String::from))).collect());
        let blank = || vec!["∅"; 4];
        let mut d = draft(vec![(blank(), insert(&[("email", Some("a@x")), ("note", None)])), (blank(), insert(&[("email", Some("b@x")), ("uid", Some("9"))]))]);
        d.columns[0].not_null = true;
        d.columns[1].default = Some(ColumnDefault::Auto);
        let change = SavedChange::from_draft("c1".into(), "INSERT …", "seed", &d).unwrap();
        assert_eq!(change.columns, ["uid", "email", "note"], "the key first, even when Postgres makes it");
        let given = |v: &str| Cell::Given(Some(v.into()));
        let shown = change.to_change();
        assert_eq!(shown.rows[0], vec![Cell::Omitted("auto".into()), given("a@x"), Cell::Given(None)]);
        assert_eq!(shown.rows[1], vec![given("9"), given("b@x"), Cell::Omitted("NULL".into())]);

        // Saved and read back, it applies the same rows; keys go to their change.
        let change: SavedChange = serde_json::from_str(&serde_json::to_string(&change).unwrap()).unwrap();
        let mut child = change.clone();
        (child.id, child.table) = ("c0".into(), "accounts".into());
        assert!(overlap(&[change.clone(), change.clone()]).is_none());
        let sets = change_sets("dev", &[&change, &child]).unwrap();
        assert_eq!(sets.iter().map(|(t, _)| t.name.as_str()).collect::<Vec<_>>(), ["users", "accounts"], "in the order given, not by name");
        assert_eq!(sets[0].1.new_rows()[0].cells, BTreeMap::from([("email".into(), Some("a@x".into())), ("note".into(), None)]));
        let stored = |key: &str| StoredRow { columns: vec!["email".into(), "uid".into()], values: vec![None, Some(key.into())] };
        let keys = created_keys(&[&change, &child], &["1", "9", "5", "6"].map(stored));
        assert_eq!(keys, BTreeMap::from([("c1".into(), vec!["1".into(), "9".into()]), ("c0".into(), vec!["5".into(), "6".into()])]));

        d.rows[1].action = insert(&[("uid", Some("9"))]);
        assert!(SavedChange::from_draft("c".into(), "", "", &d).unwrap_err().contains("email of public.users is required"));
    }

    fn session(id: &str, status: &str) -> SavedSession {
        SavedSession {
            id: id.into(),
            agent: "codex".into(),
            task: "t".into(),
            connection: "dev".into(),
            created: 0,
            message: String::new(),
            status: status.into(),
            reply: None,
            changes: vec![],
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("strata-sessions-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn sessions_survive_a_restart_and_the_history_is_bounded() {
        let dir = temp_dir("persist");
        let sessions = Sessions::open(&dir);
        sessions.add(session("old-pending", "pending")).unwrap();
        for i in 0..HISTORY_LIMIT + 5 {
            sessions.add(session(&format!("r{i}"), "applied")).unwrap();
        }
        sessions.add(session("new", "pending")).unwrap();
        sessions.set_status("new", &SessionStatus::Rejected("not now".into())).unwrap();
        sessions.rename_connection("dev", "renamed").unwrap();

        let again = Sessions::open(&dir);
        let list = again.list();
        assert_eq!(list.len(), HISTORY_LIMIT + 1, "200 resolved, plus every pending one");
        assert_eq!(list[0].id, "new", "newest first");
        assert_eq!(status_of(&list[0]), SessionStatus::Rejected("not now".into()));
        assert_eq!(list.last().unwrap().id, "old-pending", "pending sessions are never dropped");
        assert!(list.iter().all(|s| s.connection == "renamed"));
        assert!(again.set_status("ghost", &SessionStatus::Applied).is_err());
        assert_ne!(again.new_id(), again.new_id());

        // One Apply at a time, and nothing else meanwhile.
        again.begin_apply("old-pending").unwrap();
        assert_eq!(status_of(&again.get("old-pending").unwrap()), SessionStatus::Pending, "no outcome to tell yet");
        for refused in [again.begin_apply("old-pending"), again.close("old-pending", &SessionStatus::Withdrawn)] {
            assert!(refused.unwrap_err().to_string().contains("being applied"));
        }
        // Strata stops there: nobody knows, so it isn't offered again.
        let after = Sessions::open(&dir);
        assert_eq!(status_of(&after.get("old-pending").unwrap()), SessionStatus::Unknown);
        assert!(after.begin_apply("old-pending").unwrap_err().to_string().contains("already"));
        assert!(after.close("new", &SessionStatus::Withdrawn).is_err(), "already rejected");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join("agent_sessions.json")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let dir = temp_dir("bad");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("agent_sessions.json"), "{ not json").unwrap();
        let sessions = Sessions::open(&dir);
        assert!(sessions.list().is_empty());
        assert!(dir.join("agent_sessions.json.bad").exists());
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn ages_read_like_a_person_would_say_them() {
        assert_eq!(age(100, 130), "just now");
        assert_eq!(age(0, 4 * 60 + 5), "4 min ago");
        assert_eq!(age(0, 3 * 3600), "3 h ago");
        assert_eq!(age(0, 90_000), "yesterday");
        assert_eq!(age(0, 5 * 86_400), "5 days ago");
        assert_eq!(age(50, 10), "just now", "a clock set back");
    }
}
