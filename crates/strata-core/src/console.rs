//! Results of statements run from the SQL console.

use super::changeset::DraftProposal;
use super::table::{Column, Row, TableRef};

/// What happened when a statement ran.
#[derive(Clone, Debug)]
pub enum QueryOutcome {
    /// A read query returned rows.
    Rows(ResultSet),
    /// A write was intercepted: nothing ran, the affected rows go to the
    /// table's draft for the user to review and apply.
    Intercepted { table: TableRef, affected: u64, draft: DraftProposal },
    /// The server rejected the statement.
    Failed(QueryError),
}

#[derive(Clone, Debug)]
pub struct ResultSet {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub elapsed_ms: u64,
    /// `EXPLAIN ANALYZE` output, outermost node first.
    pub plan: Vec<PlanNode>,
    /// One-line advice drawn from the plan, if any.
    pub plan_note: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PlanNode {
    /// Node type, e.g. `Seq Scan`.
    pub node: String,
    pub detail: String,
    pub time_ms: f64,
    /// Highlighted as the expensive part of the plan.
    pub costly: bool,
}

#[derive(Clone, Debug)]
pub struct QueryError {
    pub message: String,
    pub line: Option<u32>,
    /// The server's caret output (`LINE 1: …` and the `^` marker).
    pub context: String,
    /// A suggested fix: replace the first `.0` with `.1`.
    pub suggestion: Option<(String, String)>,
    pub elapsed_ms: u64,
}

impl QueryOutcome {
    /// Short status shown next to the result tabs.
    pub fn summary(&self) -> String {
        match self {
            QueryOutcome::Rows(r) => format!("{} rows · {} ms", r.rows.len(), r.elapsed_ms),
            QueryOutcome::Intercepted { draft, .. } if draft.changed_rows() == 0 => "0 rows to change".into(),
            QueryOutcome::Intercepted { .. } => "0 rows changed · draft".into(),
            QueryOutcome::Failed(e) => format!("Failed · {} ms", e.elapsed_ms),
        }
    }

    /// Text of the Messages tab, like psql would print it.
    pub fn messages(&self) -> String {
        match self {
            QueryOutcome::Rows(_) => format!("Query ran read-only.\n{}.", self.summary()),
            QueryOutcome::Intercepted { table, affected, draft } => format!(
                "NOTICE: write query intercepted, no data changed.\n{affected} rows matched, {} added to the {table} draft.",
                draft.changed_rows()
            ),
            QueryOutcome::Failed(e) => format!("ERROR:  {}\n{}", e.message, e.context),
        }
    }
}
