//! Agent sessions: what coding agents propose over MCP, and what they may do.
//!
//! Agents never write directly. Their `INSERT`s, `UPDATE`s and `DELETE`s arrive as a
//! session of proposed changes that the user approves (all or some) or
//! rejects with a message the agent receives.

use super::connection::Environment;
use super::sql::{ident, quote};
use super::table::Value;

/// `42` or `-1.5` as is; `NULL` for a SQL null; anything else (`1e9`,
/// `NaN`, `1); DROP …`) as a quoted string literal.
fn literal(value: Option<&str>) -> String {
    let Some(value) = value else { return "NULL".into() };
    let digits = value.strip_prefix('-').unwrap_or(value);
    let (int, frac) = digits.split_once('.').unwrap_or((digits, "0"));
    // `0612` is a phone number or a code, not 612.
    let number = !(int.len() > 1 && int.starts_with('0')) && !int.is_empty() && !frac.is_empty() && (int.chars().chain(frac.chars())).all(|c| c.is_ascii_digit());
    if number { value.to_string() } else { quote(value) }
}

/// The agent behind a session, from the name its MCP client gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    Cursor,
    /// Any other MCP client, by the name it gave.
    Other(String),
}

/// Longest client name kept for an unknown agent.
const OTHER_NAME_CHARS: usize = 40;

impl AgentKind {
    const KNOWN: [AgentKind; 3] = [AgentKind::ClaudeCode, AgentKind::Codex, AgentKind::Cursor];

    /// How a session file names the agent: a known tag, or the client's
    /// own name.
    pub fn tag(&self) -> &str {
        match self {
            AgentKind::ClaudeCode => "claude-code",
            AgentKind::Codex => "codex",
            AgentKind::Cursor => "cursor",
            AgentKind::Other(name) => name,
        }
    }

    pub fn from_tag(tag: &str) -> Self {
        Self::KNOWN.into_iter().find(|a| a.tag() == tag).unwrap_or_else(|| AgentKind::Other(tag.to_string()))
    }

    /// The agent behind an MCP client, from the `clientInfo.name` it sends
    /// (`claude-code`, `codex-mcp-client`, `cursor-vscode`…).
    pub fn from_client(name: &str) -> Self {
        let name = name.trim();
        let lower = name.to_ascii_lowercase();
        if let Some(known) = Self::KNOWN.into_iter().find(|a| lower.starts_with(a.tag())) {
            return known;
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(OTHER_NAME_CHARS).collect();
        AgentKind::Other(if name.is_empty() { "Unknown agent".into() } else { name })
    }

    pub fn name(&self) -> &str {
        match self {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Cursor => "Cursor",
            AgentKind::Other(name) => name,
        }
    }

    /// Two letters shown in the agent's badge.
    pub fn initials(&self) -> String {
        match self {
            AgentKind::ClaudeCode => "CC".into(),
            AgentKind::Codex => "CX".into(),
            AgentKind::Cursor => "CU".into(),
            AgentKind::Other(name) => name.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase(),
        }
    }
}

/// A cell of a proposed row: unchanged, or changed from one value to
/// another; or, in a new row, given or left to Postgres. `None` is SQL
/// `NULL`.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Plain(Value),
    Diff { from: Value, to: Value },
    Given(Value),
    /// What Postgres will store, as [`Column::when_omitted`] says it.
    ///
    /// [`Column::when_omitted`]: super::table::Column::when_omitted
    Omitted(String),
}

impl Cell {
    pub fn plain(v: impl Into<String>) -> Self {
        Cell::Plain(Some(v.into()))
    }

    pub fn diff(from: impl Into<String>, to: impl Into<String>) -> Self {
        Cell::Diff {
            from: Some(from.into()),
            to: Some(to.into()),
        }
    }

    /// The value after the change.
    pub fn new_value(&self) -> Option<&str> {
        match self {
            Cell::Plain(v) | Cell::Diff { to: v, .. } | Cell::Given(v) => v.as_deref(),
            Cell::Omitted(_) => None,
        }
    }
}

/// A value as the review screen shows it.
pub fn display(value: &Value) -> &str {
    value.as_deref().unwrap_or("NULL")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Update,
    Delete,
    Insert,
}

impl ChangeKind {
    pub fn keyword(self) -> &'static str {
        match self {
            ChangeKind::Update => "UPDATE",
            ChangeKind::Delete => "DELETE",
            ChangeKind::Insert => "INSERT",
        }
    }
}

/// One statement an agent wants to run, with the rows it touches.
/// The first column is the table's primary key.
#[derive(Clone, Debug)]
pub struct ProposedChange {
    pub id: String,
    pub kind: ChangeKind,
    pub table: String,
    /// The agent's one-line justification.
    pub summary: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    /// Once applied, the primary keys of the rows it inserted, in order.
    pub created_keys: Vec<String>,
}

impl ProposedChange {
    /// The SQL this change runs once approved, for review. Every name and
    /// value comes from the agent, so names are quoted as identifiers and
    /// values as literals, unless they are plain numbers. (Apply itself
    /// binds values as parameters.)
    pub fn to_sql(&self) -> String {
        let id = |r: &Vec<Cell>| literal(r[0].new_value());
        let key = ident(self.columns.first().map(String::as_str).unwrap_or("id"));
        let table = self.table.split('.').map(ident).collect::<Vec<_>>().join(".");
        match self.kind {
            ChangeKind::Delete => {
                let ids: Vec<String> = self.rows.iter().map(id).collect();
                format!("DELETE FROM {table} WHERE {key} IN ({});", ids.join(", "))
            }
            ChangeKind::Insert => {
                let given = |i: &usize| self.rows.iter().any(|r| matches!(r[*i], Cell::Given(_)));
                let columns: Vec<usize> = (0..self.columns.len()).filter(given).collect();
                if columns.is_empty() {
                    return vec![format!("INSERT INTO {table} DEFAULT VALUES;"); self.rows.len()].join("\n");
                }
                let names: Vec<String> = columns.iter().map(|&i| ident(&self.columns[i])).collect();
                let value = |cell: &Cell| match cell {
                    Cell::Omitted(_) => "DEFAULT".into(),
                    cell => literal(cell.new_value()),
                };
                let rows: Vec<String> =
                    self.rows.iter().map(|r| format!("({})", columns.iter().map(|&i| value(&r[i])).collect::<Vec<_>>().join(", "))).collect();
                format!("INSERT INTO {table} ({}) VALUES {};", names.join(", "), rows.join(", "))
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
                            Cell::Diff { to, .. } => Some(format!("{} = {}", ident(name), literal(to.as_deref()))),
                            _ => None,
                        })
                        .collect();
                    format!("UPDATE {table} SET {} WHERE {key} = {};", set.join(", "), id(r))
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
    /// Approved, but rows changed since the agent proposed: nothing was
    /// written, the agent has to read again and propose again.
    Stale,
    /// Approved, but Postgres never confirmed: written or not, only the
    /// tables can tell. Never applied again, it could add rows twice.
    Unknown,
    /// Taken back by the agent before the user decided.
    Withdrawn,
}

impl SessionStatus {
    pub fn label(&self) -> &'static str {
        match self {
            SessionStatus::Pending => "to review",
            SessionStatus::Blocked => "blocked",
            SessionStatus::Applied => "applied",
            SessionStatus::Rejected(_) => "rejected",
            SessionStatus::Stale => "stale",
            SessionStatus::Unknown => "unconfirmed",
            SessionStatus::Withdrawn => "withdrawn",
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

/// What an agent sends to propose changes: one or more `INSERT`s, `UPDATE`s
/// and `DELETE`s on one connection. They become one session, reviewed and
/// applied in one transaction.
#[derive(Clone, Debug)]
pub struct Proposal {
    pub agent: AgentKind,
    /// What the agent says it is doing.
    pub task: String,
    /// Its explanation for the user.
    pub message: String,
    pub connection: String,
    pub statements: Vec<ProposedStatement>,
}

#[derive(Clone, Debug)]
pub struct ProposedStatement {
    pub sql: String,
    /// One-line justification.
    pub summary: String,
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

    /// How `connections.toml` writes it.
    pub fn tag(self) -> &'static str {
        match self {
            Access::None => "none",
            Access::Read => "read",
            Access::Draft => "draft",
        }
    }

    /// Case doesn't matter; anything unknown is `None`, the safe side.
    pub fn from_tag(tag: &str) -> Self {
        Access::ALL.into_iter().find(|a| a.tag().eq_ignore_ascii_case(tag.trim())).unwrap_or(Access::None)
    }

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
            created_keys: vec![],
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
    fn sql_targets_the_key_column_and_writes_nulls() {
        let mut c = change(ChangeKind::Update, vec![vec![Cell::plain("ab"), Cell::Diff { from: Some("x".into()), to: None }, Cell::plain("0")]]);
        c.columns[0] = "Code".into();
        assert_eq!(c.to_sql(), r#"UPDATE public.users SET plan = NULL WHERE "Code" = 'ab';"#);
        c.kind = ChangeKind::Delete;
        assert_eq!(c.to_sql(), r#"DELETE FROM public.users WHERE "Code" IN ('ab');"#);
    }

    #[test]
    fn insert_sql_leaves_to_postgres_what_wasnt_given() {
        let auto = || Cell::Omitted("auto".into());
        let given = |v: &str| Cell::Given(Some(v.into()));
        let c = change(ChangeKind::Insert, vec![vec![auto(), given("it's"), given("0612")], vec![auto(), Cell::Omitted("'free'".into()), Cell::Given(None)]]);
        assert_eq!(c.to_sql(), "INSERT INTO public.users (plan, mrr_cents) VALUES ('it''s', '0612'), (DEFAULT, NULL);");
        let c = change(ChangeKind::Insert, vec![vec![auto(), auto(), auto()]]);
        assert_eq!(c.to_sql(), "INSERT INTO public.users DEFAULT VALUES;");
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
    fn access_and_agents_read_back_from_their_tags() {
        for a in Access::ALL {
            assert_eq!(Access::from_tag(a.tag()), a);
        }
        assert_eq!(Access::from_tag(" Draft "), Access::Draft);
        assert_eq!(Access::from_tag("write"), Access::None, "unknown is none");
        assert_eq!(AgentKind::from_tag("codex"), AgentKind::Codex);
        assert_eq!(AgentKind::from_tag("Zed"), AgentKind::Other("Zed".into()));
        assert_eq!(AgentKind::from_tag(AgentKind::Other("Zed".into()).tag()), AgentKind::Other("Zed".into()));
    }

    #[test]
    fn agents_are_known_by_their_client_name() {
        assert_eq!(AgentKind::from_client("claude-code"), AgentKind::ClaudeCode);
        assert_eq!(AgentKind::from_client("codex-mcp-client"), AgentKind::Codex);
        assert_eq!(AgentKind::from_client("Cursor-VSCode"), AgentKind::Cursor);
        let zed = AgentKind::from_client(" zed\u{7} ");
        assert_eq!((zed.name(), zed.initials().as_str()), ("zed", "ZE"));
        assert_eq!(AgentKind::from_client("  "), AgentKind::Other("Unknown agent".into()));
        assert_eq!(AgentKind::from_client(&"x".repeat(100)).name().len(), 40);
    }

    #[test]
    fn draft_access_never_on_prod() {
        assert!(!Access::Draft.allowed_on(Environment::Prod));
        assert!(Access::Read.allowed_on(Environment::Prod));
        assert!(Access::Draft.allowed_on(Environment::Staging));
    }
}
