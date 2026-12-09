//! Agent sessions: what coding agents propose over MCP, and what they may do.
//!
//! Agents never write directly. Their `UPDATE`s and `DELETE`s arrive as a
//! session of proposed changes that the user approves (all or some) or
//! rejects with a message the agent receives.

use super::connection::Environment;
use super::sql::{ident, quote};

/// `42` or `-1.5` as is; anything else (`1e9`, `NaN`, `1); DROP …`) as a
/// quoted string literal.
fn literal(value: &str) -> String {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let (int, frac) = digits.split_once('.').unwrap_or((digits, "0"));
    let number = !int.is_empty() && !frac.is_empty() && (int.chars().chain(frac.chars())).all(|c| c.is_ascii_digit());
    if number { value.to_string() } else { quote(value) }
}

/// The coding agents Strata knows how to present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    Cursor,
}

impl AgentKind {
    pub fn name(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Cursor => "Cursor",
        }
    }

    /// Two letters shown in the agent's badge.
    pub fn initials(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "CC",
            AgentKind::Codex => "CX",
            AgentKind::Cursor => "CU",
        }
    }
}

/// A cell of a proposed row: unchanged, or changed from one value to another.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Plain(String),
    Diff { from: String, to: String },
}

impl Cell {
    pub fn plain(v: impl Into<String>) -> Self {
        Cell::Plain(v.into())
    }

    pub fn diff(from: impl Into<String>, to: impl Into<String>) -> Self {
        Cell::Diff {
            from: from.into(),
            to: to.into(),
        }
    }

    /// The value after the change.
    pub fn new_value(&self) -> &str {
        match self {
            Cell::Plain(v) | Cell::Diff { to: v, .. } => v,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Update,
    Delete,
}

impl ChangeKind {
    pub fn keyword(self) -> &'static str {
        match self {
            ChangeKind::Update => "UPDATE",
            ChangeKind::Delete => "DELETE",
        }
    }
}

/// One statement an agent wants to run, with the rows it touches.
/// The first column is the row's primary key (`id`).
#[derive(Clone, Debug)]
pub struct ProposedChange {
    pub id: String,
    pub kind: ChangeKind,
    pub table: String,
    /// The agent's one-line justification.
    pub summary: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

impl ProposedChange {
    /// The SQL this change runs once approved. Every name and value comes
    /// from the agent, so names are quoted as identifiers and values as
    /// literals, unless they are plain numbers.
    pub fn to_sql(&self) -> String {
        let id = |r: &Vec<Cell>| literal(r[0].new_value());
        let table = self.table.split('.').map(ident).collect::<Vec<_>>().join(".");
        match self.kind {
            ChangeKind::Delete => {
                let ids: Vec<String> = self.rows.iter().map(id).collect();
                format!("DELETE FROM {table} WHERE id IN ({});", ids.join(", "))
            }
            ChangeKind::Update => self
                .rows
                .iter()
                .map(|r| {
                    let set: Vec<String> = self
                        .columns
                        .iter()
                        .zip(r)
                        .filter_map(|(name, cell)| match cell {
                            Cell::Diff { to, .. } => Some(format!("{} = {}", ident(name), literal(to))),
                            Cell::Plain(_) => None,
                        })
                        .collect();
                    format!("UPDATE {table} SET {} WHERE id = {};", set.join(", "), id(r))
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    /// Waiting for the user.
    Pending,
    /// The agent tried to write where it may not; nothing ran.
    Blocked,
    Applied,
    /// Rejected, with the message sent back to the agent.
    Rejected(String),
}

impl SessionStatus {
    pub fn label(&self) -> &'static str {
        match self {
            SessionStatus::Pending => "to review",
            SessionStatus::Blocked => "blocked",
            SessionStatus::Applied => "applied",
            SessionStatus::Rejected(_) => "rejected",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AgentSession {
    pub id: String,
    pub agent: AgentKind,
    /// What the agent says it is doing.
    pub task: String,
    /// Connection name the session targets.
    pub connection: String,
    /// Relative time, preformatted by the backend (e.g. `4 min ago`).
    pub age: String,
    pub message: String,
    pub changes: Vec<ProposedChange>,
    pub status: SessionStatus,
}

/// The user's answer to a session.
#[derive(Clone, Debug)]
pub enum Resolution {
    /// Run these changes (by id) in one transaction.
    Apply(Vec<String>),
    /// Refuse, sending this message to the agent.
    Reject(String),
}

/// What agents may do on a connection over MCP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The agent cannot see this database.
    None,
    /// Schema and read-only queries.
    Read,
    /// Writes are accepted as drafts waiting for approval.
    Draft,
}

impl Access {
    pub const ALL: [Access; 3] = [Access::None, Access::Read, Access::Draft];

    pub fn label(self) -> &'static str {
        match self {
            Access::None => "None",
            Access::Read => "Read",
            Access::Draft => "Draft",
        }
    }

    /// A prod database can never be opened to agent writes.
    pub fn allowed_on(self, env: Environment) -> bool {
        !(self == Access::Draft && env == Environment::Prod)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(kind: ChangeKind, rows: Vec<Vec<Cell>>) -> ProposedChange {
        ProposedChange {
            id: "c".into(),
            kind,
            table: "public.users".into(),
            summary: String::new(),
            columns: vec!["id".into(), "plan".into(), "mrr_cents".into()],
            rows,
        }
    }

    #[test]
    fn delete_sql_lists_ids() {
        let c = change(
            ChangeKind::Delete,
            vec![vec![Cell::plain("1"), Cell::plain("a"), Cell::plain("0")], vec![Cell::plain("2"), Cell::plain("b"), Cell::plain("0")]],
        );
        assert_eq!(c.to_sql(), "DELETE FROM public.users WHERE id IN (1, 2);");
    }

    #[test]
    fn update_sql_sets_only_diffs() {
        let c = change(
            ChangeKind::Update,
            vec![vec![Cell::plain("7"), Cell::diff("team", "free"), Cell::diff("14900", "0")]],
        );
        assert_eq!(c.to_sql(), "UPDATE public.users SET plan = 'free', mrr_cents = 0 WHERE id = 7;");
    }

    #[test]
    fn names_and_values_from_the_agent_are_quoted() {
        let mut c = change(
            ChangeKind::Update,
            vec![vec![Cell::plain("1); DROP TABLE users; --"), Cell::diff("a", "1e9"), Cell::diff("0", "NaN")]],
        );
        c.table = "public.Order".into();
        c.columns = vec!["id".into(), "user".into(), "x = 1, y".into()];
        assert_eq!(
            c.to_sql(),
            r#"UPDATE public."Order" SET "user" = '1e9', "x = 1, y" = 'NaN' WHERE id = '1); DROP TABLE users; --';"#
        );
        c.kind = ChangeKind::Delete;
        assert_eq!(c.to_sql(), r#"DELETE FROM public."Order" WHERE id IN ('1); DROP TABLE users; --');"#);
    }

    #[test]
    fn draft_access_never_on_prod() {
        assert!(!Access::Draft.allowed_on(Environment::Prod));
        assert!(Access::Read.allowed_on(Environment::Prod));
        assert!(Access::Draft.allowed_on(Environment::Staging));
    }
}
