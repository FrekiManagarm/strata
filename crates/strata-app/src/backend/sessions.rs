//! Agent sessions as the real backend keeps them: in memory, written to
//! `agent_sessions.json` next to `connections.toml` after every change, so
//! a session waiting for review survives a restart.
//!
//! A session holds what the user reviewed: for each proposed statement,
//! the rows it touches with their values as read when the agent proposed
//! (from the database, never from the agent) and the new ones. Apply
//! writes exactly those rows, by primary key, and only cells that still
//! hold the values read.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};

use strata_core::agent::{AgentKind, AgentSession, Cell, ChangeKind, ProposedChange, SessionStatus};
use strata_core::changeset::{ChangeSet, DraftAction, DraftProposal};
use strata_core::table::{TableRef, Value, paging_key};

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
    /// `pending`, `blocked`, `applied`, `rejected`, `stale` or `withdrawn`.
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
    /// `update` or `delete`.
    pub kind: String,
    pub schema: String,
    pub table: String,
    /// The statement as the agent wrote it.
    pub sql: String,
    pub summary: String,
    /// The primary key first, then the columns an update sets (or a few
    /// columns of context for a delete).
    pub columns: Vec<String>,
    pub rows: Vec<Vec<SavedCell>>,
}

/// One cell: its value as read and, when the change sets it, the new one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedCell {
    pub from: Value,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub to: Value,
}

impl SavedCell {
    fn plain(value: Value) -> Self {
        Self { from: value, changed: false, to: None }
    }
}

impl SavedChange {
    /// The reviewable form of a write `strata-db` turned into a draft.
    /// Fails when it touches no row.
    pub fn from_draft(id: String, sql: &str, summary: &str, draft: &DraftProposal) -> Result<Self, String> {
        let table = &draft.table;
        let Some(first) = draft.rows.first() else {
            return Err(format!("it matches no row of {table}"));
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
                        out.push(SavedCell { changed: from != *to, from, to: to.clone() });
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
        };
        Ok(Self {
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
        let kind = if self.kind == "delete" { ChangeKind::Delete } else { ChangeKind::Update };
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
                        .map(|c| match c.changed {
                            true => Cell::Diff { from: c.from.clone(), to: c.to.clone() },
                            false => Cell::Plain(c.from.clone()),
                        })
                        .collect()
                })
                .collect(),
        }
    }
}

/// The changes to run for `chosen`, one change set per table. Fails when
/// two of them touch the same row.
pub fn change_sets(connection: &str, chosen: &[&SavedChange]) -> Result<Vec<(TableRef, ChangeSet)>> {
    let mut by_table: BTreeMap<TableRef, ChangeSet> = BTreeMap::new();
    for change in chosen {
        let set = by_table.entry(change.table_ref(connection)).or_default();
        for row in &change.rows {
            let key = row[0].from.clone().ok_or_else(|| anyhow!("a row of {} has no key", change.table_ref(connection)))?;
            if change.kind == "delete" {
                set.toggle_delete(&key);
            } else {
                let cells = change.columns.iter().zip(row).skip(1).map(|(name, c)| (name.clone(), c.from.clone(), c.to.clone()));
                set.stage_diff(&key, cells);
            }
        }
    }
    Ok(by_table.into_iter().collect())
}

/// Two changes touching the same row can't be reviewed one by one: the
/// second was read without the first. `None` when every row is distinct.
pub fn overlap(changes: &[SavedChange]) -> Option<String> {
    let mut seen = HashSet::new();
    for change in changes {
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
        "pending" => SessionStatus::Pending,
        "blocked" => SessionStatus::Blocked,
        "applied" => SessionStatus::Applied,
        "stale" => SessionStatus::Stale,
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
        let sessions = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!("{} is unreadable ({e}): set aside", path.display());
                let _ = fs::rename(&path, path.with_extension("json.bad"));
                vec![]
            }),
            Err(_) => vec![],
        };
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

    /// Change the status of session `id` and save.
    pub fn set_status(&self, id: &str, status: &SessionStatus) -> Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.iter_mut().find(|s| s.id == id).ok_or_else(|| anyhow!("Unknown session {id}."))?;
        set_status(session, status);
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
            if matches!(s.status.as_str(), "pending") {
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
    use strata_core::changeset::DraftRow;
    use strata_core::table::{Column, ColumnKind, Row};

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
