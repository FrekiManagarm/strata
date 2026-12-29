//! What ran from the SQL console, kept in `console_history.json` next to
//! `connections.toml` so it survives a restart. The file holds statements as
//! typed, values included: it is readable by this user only, and Clear
//! removes it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use strata_core::console::QueryOutcome;

use super::sessions::{age, now};
use super::{HistoryEntry, HistoryStatus, private_file};

/// Statements kept; older ones are dropped.
pub const HISTORY_LIMIT: usize = 500;

/// The most SQL kept, in bytes: the file is written after every statement,
/// and a pasted `INSERT` can be huge. The newest statement always stays.
const SIZE_LIMIT: usize = 2_000_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Entry {
    id: u64,
    sql: String,
    connection: String,
    /// Seconds since the Unix epoch.
    ran: u64,
    /// `ok`, `failed` or `drafted`.
    status: String,
    /// How it went: `6 rows · 14 ms`.
    result: String,
}

/// The statements, newest first.
pub struct History {
    path: PathBuf,
    entries: Mutex<Vec<Entry>>,
}

impl History {
    /// The history saved in `dir`. An unreadable file is set aside
    /// (`console_history.json.bad`) rather than overwritten.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("console_history.json");
        let entries = Mutex::new(private_file::read_list(&path));
        Self { path, entries }
    }

    pub fn list(&self) -> Vec<HistoryEntry> {
        let now = now();
        let entry = |e: &Entry| HistoryEntry {
            id: format!("h{}", e.id),
            title: title(&e.sql),
            sql: e.sql.clone(),
            connection: e.connection.clone(),
            detail: format!("{} · {}", age(e.ran, now), e.result),
            status: match e.status.as_str() {
                "ok" => HistoryStatus::Ok,
                "drafted" => HistoryStatus::Drafted,
                _ => HistoryStatus::Failed,
            },
        };
        self.entries.lock().unwrap().iter().map(entry).collect()
    }

    /// Put `sql` on top and save. Run again right after, it takes the place
    /// of its last run.
    pub fn record(&self, connection: &str, sql: &str, result: String, status: HistoryStatus) -> Result<()> {
        if sql.trim().is_empty() {
            return Ok(());
        }
        let mut entries = self.entries.lock().unwrap();
        let id = entries.iter().map(|e| e.id + 1).max().unwrap_or_default();
        if entries.first().is_some_and(|e| e.sql == sql && e.connection == connection) {
            entries.remove(0);
        }
        let status = match status {
            HistoryStatus::Ok => "ok",
            HistoryStatus::Failed => "failed",
            HistoryStatus::Drafted => "drafted",
        };
        entries.insert(0, Entry { id, sql: sql.into(), connection: connection.into(), ran: now(), status: status.into(), result });
        let mut size = 0;
        let kept = entries.iter().take(HISTORY_LIMIT).take_while(|e| {
            let first = size == 0;
            size += e.sql.len();
            first || size <= SIZE_LIMIT
        });
        let kept = kept.count();
        entries.truncate(kept);
        self.save(&entries)
    }

    /// Statements run on connection `old` now belong to `new` (renamed).
    pub fn rename_connection(&self, old: &str, new: &str) -> Result<()> {
        let mut entries = self.entries.lock().unwrap();
        for e in entries.iter_mut().filter(|e| e.connection == old) {
            e.connection = new.to_string();
        }
        self.save(&entries)
    }

    /// Forget everything, on disk too.
    pub fn clear(&self) -> Result<()> {
        let mut entries = self.entries.lock().unwrap();
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e).with_context(|| format!("removing {}", self.path.display())),
            _ => entries.clear(),
        }
        Ok(())
    }

    fn save(&self, entries: &[Entry]) -> Result<()> {
        let saved: Vec<&Entry> = entries.iter().filter(|e| !sets_a_password(&e.sql)).collect();
        private_file::write(&self.path, &serde_json::to_string(&saved)?)
    }
}

/// `ALTER ROLE … PASSWORD '…'`: refused by the console, but typed there all
/// the same. It stays in the list until Strata quits, never on disk.
fn sets_a_password(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    let first = sql.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("--")).unwrap_or_default();
    sql.contains("password") && (first.starts_with("alter") || first.starts_with("create"))
}

/// What the list shows for `sql`: the start of its first line.
pub fn title(sql: &str) -> String {
    sql.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().chars().take(48).collect()
}

/// How a statement went, in a few words.
pub fn result_of(outcome: &QueryOutcome) -> (String, HistoryStatus) {
    let rows = |n: usize| if n == 1 { "1 row".to_string() } else { format!("{n} rows") };
    match outcome {
        QueryOutcome::Rows(r) => (format!("{} · {} ms", rows(r.rows.len()), r.elapsed_ms), HistoryStatus::Ok),
        QueryOutcome::Intercepted { draft, .. } => (format!("{} drafted", rows(draft.changed_rows())), HistoryStatus::Drafted),
        QueryOutcome::Failed(_) => ("error".into(), HistoryStatus::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("strata-history-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn run(history: &History, sql: &str) {
        history.record("dev", sql, "1 row · 2 ms".into(), HistoryStatus::Ok).unwrap();
    }

    fn statements(history: &History) -> Vec<String> {
        history.list().into_iter().map(|h| h.sql).collect()
    }

    #[test]
    fn statements_survive_a_restart() {
        let dir = temp_dir("restart");
        let history = History::open(&dir);
        run(&history, "SELECT 1");
        run(&history, "SELECT 2");
        run(&history, "SELECT 2");
        run(&history, "  \n");
        history.record("prod", "SELECT 2", "error".into(), HistoryStatus::Failed).unwrap();
        history.rename_connection("dev", "local").unwrap();

        let again = History::open(&dir);
        let list = again.list();
        let seen: Vec<_> = list.iter().map(|h| (h.sql.as_str(), h.connection.as_str(), h.detail.as_str(), h.status)).collect();
        assert_eq!(
            seen,
            [
                ("SELECT 2", "prod", "just now · error", HistoryStatus::Failed),
                ("SELECT 2", "local", "just now · 1 row · 2 ms", HistoryStatus::Ok),
                ("SELECT 1", "local", "just now · 1 row · 2 ms", HistoryStatus::Ok),
            ]
        );
        run(&again, "SELECT 3");
        let ids: std::collections::HashSet<_> = again.list().into_iter().map(|h| h.id).collect();
        assert_eq!(ids.len(), 4, "ids stay unique");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("console_history.json")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        again.clear().unwrap();
        again.clear().unwrap();
        assert!(again.list().is_empty() && !dir.join("console_history.json").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_history_is_bounded() {
        let dir = temp_dir("bounded");
        let many: Vec<Entry> = (0..HISTORY_LIMIT as u64 + 10)
            .map(|id| Entry { id, sql: format!("SELECT {id}"), connection: "dev".into(), ran: 0, status: "ok".into(), result: String::new() })
            .collect();
        let history = History { path: dir.join("console_history.json"), entries: Mutex::new(many) };
        run(&history, "SELECT 'new'");
        assert_eq!((history.list().len(), statements(&history)[0].as_str()), (HISTORY_LIMIT, "SELECT 'new'"));

        let huge = format!("SELECT '{}'", "x".repeat(SIZE_LIMIT));
        run(&history, &huge);
        assert_eq!(statements(&history), [huge], "the newest stays");
        run(&history, "SELECT 1");
        assert_eq!(statements(&history), ["SELECT 1"]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn passwords_stay_off_the_disk() {
        let dir = temp_dir("password");
        let history = History::open(&dir);
        let read = "SELECT password, created_at FROM users";
        run(&history, read);
        run(&history, "-- rotate\nalter ROLE app\nPASSWORD 'hunter2'");
        assert_eq!(history.list().len(), 2);
        assert!(!std::fs::read_to_string(dir.join("console_history.json")).unwrap().contains("hunter2"));
        assert_eq!(statements(&History::open(&dir)), [read]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let dir = temp_dir("bad");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("console_history.json"), "{ nope").unwrap();
        let history = History::open(&dir);
        assert!(history.list().is_empty());
        run(&history, "SELECT 1");
        assert_eq!(std::fs::read_to_string(dir.join("console_history.json.bad")).unwrap(), "{ nope");
        std::fs::remove_dir_all(dir).ok();
    }
}
