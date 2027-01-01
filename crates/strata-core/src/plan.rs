//! Query plans: what `EXPLAIN (FORMAT JSON)` answers, flattened for display,
//! with the part of the work each step accounts for.

use serde_json::Value;

use crate::console::QueryError;

/// What asking for a statement's plan gives.
#[derive(Clone, Debug)]
pub enum PlanOutcome {
    Plan(QueryPlan),
    /// The statement has no plan to show; the message says why.
    Unavailable(String),
    /// The server rejected the statement.
    Failed(QueryError),
}

#[derive(Clone, Debug, PartialEq)]
pub struct QueryPlan {
    /// Every step, parents before their children.
    pub nodes: Vec<PlanNode>,
    /// The times of a plan that was run (`EXPLAIN ANALYZE`). `None`:
    /// Postgres only estimated it.
    pub timing: Option<PlanTiming>,
    /// Advice drawn from the plan.
    pub notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanTiming {
    pub planning_ms: f64,
    pub execution_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanNode {
    /// 0 for the outermost step.
    pub depth: usize,
    /// Step type, e.g. `Seq Scan`.
    pub node: String,
    /// What it works on: table, index, conditions.
    pub detail: String,
    /// Rows Postgres expects out of it, all its runs together when measured.
    pub estimated_rows: f64,
    /// Rows that came out of it, when measured.
    pub actual_rows: Option<f64>,
    /// Its part of the whole, its children left out, from 0 to 1: of the
    /// time when measured, else of the estimated cost.
    pub share: f64,
    /// Highlighted as the expensive part of the plan.
    pub costly: bool,
}

/// From this share on, the heaviest step is highlighted.
const COSTLY: f64 = 0.3;
/// Fewer rows than this are never worth an advice.
const MANY_ROWS: f64 = 10_000.;

impl QueryPlan {
    /// Read the output of `EXPLAIN (FORMAT JSON)`, with or without `ANALYZE`.
    pub fn parse(json: &str) -> Result<Self, String> {
        let doc: Value = serde_json::from_str(json).map_err(|e| format!("Strata couldn't read the plan: {e}"))?;
        let doc = doc.get(0).unwrap_or(&doc);
        let root = doc.get("Plan").ok_or("Strata couldn't read the plan: it has no steps")?;
        let timing = doc.get("Execution Time").map(|_| PlanTiming {
            planning_ms: number(doc, "Planning Time"),
            execution_ms: number(doc, "Execution Time"),
        });
        let mut plan = QueryPlan { nodes: vec![], timing, notes: vec![] };
        let whole = weight(root, 1., 1., timing.is_some());
        plan.walk(root, 0, 1., 1., whole, whole);
        let heaviest = (0..plan.nodes.len()).max_by(|&a, &b| plan.nodes[a].share.total_cmp(&plan.nodes[b].share));
        if let Some(i) = heaviest.filter(|&i| plan.nodes[i].share >= COSTLY) {
            plan.nodes[i].costly = true;
        }
        Ok(plan)
    }

    /// Add `node` and the steps under it. `times`: how often an estimated
    /// step runs; `workers`: how many processes share a measured one;
    /// `own`: its part, children included, of the `whole`.
    fn walk(&mut self, node: &Value, depth: usize, times: f64, workers: f64, own: f64, whole: f64) {
        let measured = self.timing.is_some();
        let children: &[Value] = node.get("Plans").and_then(Value::as_array).map_or(&[], Vec::as_slice);
        let workers_below = match node.get("Workers Launched").and_then(Value::as_f64) {
            // The leader works too.
            Some(launched) => launched + 1.,
            None => workers,
        };
        // The inner side of a nested loop runs once per outer row.
        let outer_rows = match string(node, "Node Type") {
            "Nested Loop" => children.first().map_or(1., |c| number(c, "Plan Rows").max(1.)),
            _ => 1.,
        };
        let times_of = |child: &Value| if string(child, "Parent Relationship") == "Inner" { times * outer_rows } else { times };
        // What the steps above it left of its own weight.
        let raw = weight(node, times, workers, measured);
        let kept = if raw > 0. { own / raw } else { 0. };
        let mut weights: Vec<f64> = children.iter().map(|c| weight(c, times_of(c), workers_below, measured) * kept).collect();
        // Children can seem heavier than their parent: a LIMIT stops them
        // early, repeated runs are cheaper. They share what it has.
        let sum: f64 = weights.iter().sum();
        if sum > own && sum > 0. {
            weights.iter_mut().for_each(|w| *w *= own / sum);
        }
        let left = (own - weights.iter().sum::<f64>()).max(0.);

        let loops = if measured { number(node, "Actual Loops") } else { 1. };
        let ran = measured && loops > 0.;
        let estimated_rows = number(node, "Plan Rows") * loops.max(1.);
        let actual_rows = measured.then(|| number(node, "Actual Rows") * loops);
        self.nodes.push(PlanNode {
            depth,
            node: label(node),
            detail: detail(node),
            estimated_rows,
            actual_rows,
            share: if whole > 0. { left / whole } else { 0. },
            costly: false,
        });
        if ran {
            self.advise(node, loops, estimated_rows, actual_rows.unwrap_or_default());
        }
        for (child, w) in children.iter().zip(weights) {
            self.walk(child, depth + 1, times_of(child), workers_below, w, whole);
        }
    }

    fn advise(&mut self, node: &Value, loops: f64, estimated: f64, actual: f64) {
        let Some(table) = node.get("Relation Name").and_then(Value::as_str) else { return };
        let removed = number(node, "Rows Removed by Filter") * loops;
        if string(node, "Node Type") == "Seq Scan" && removed >= MANY_ROWS && removed >= actual * 9. {
            self.notes.push(format!(
                "{table} was read in full to keep {} of {} rows: an index on the filtered columns could help.",
                rows(actual),
                rows(actual + removed)
            ));
        }
        let (low, high) = (estimated.min(actual).max(1.), estimated.max(actual));
        if high >= MANY_ROWS && high / low >= 10. {
            self.notes.push(format!(
                "Postgres expected {} rows from {table} and got {}: its statistics may be out of date, ANALYZE refreshes them.",
                rows(estimated),
                rows(actual)
            ));
        }
    }
}

/// What `node` and everything under it weigh: milliseconds when measured,
/// else Postgres's cost units.
fn weight(node: &Value, times: f64, workers: f64, measured: bool) -> f64 {
    if !measured {
        return number(node, "Total Cost") * times;
    }
    let loops = number(node, "Actual Loops");
    // The time is the average of a run. Workers run side by side.
    let in_a_row = if loops >= 1. { (loops / workers).max(1.) } else { 0. };
    number(node, "Actual Total Time") * in_a_row
}

fn number(node: &Value, key: &str) -> f64 {
    node.get(key).and_then(Value::as_f64).unwrap_or(0.)
}

fn string<'a>(node: &'a Value, key: &str) -> &'a str {
    node.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn rows(n: f64) -> String {
    thousands(n.round() as u64)
}

/// The step's name as `EXPLAIN` writes it in its text format.
fn label(node: &Value) -> String {
    let kind = string(node, "Node Type");
    let join = string(node, "Join Type");
    let mut name = match (kind, string(node, "Strategy")) {
        ("Aggregate", "Hashed") => "HashAggregate".to_string(),
        ("Aggregate", "Sorted") => "GroupAggregate".to_string(),
        ("Aggregate", "Mixed") => "MixedAggregate".to_string(),
        ("Hash Join" | "Merge Join", _) if !matches!(join, "" | "Inner") => format!("{} {join} Join", kind.trim_end_matches(" Join")),
        ("Nested Loop", _) if !matches!(join, "" | "Inner") => format!("Nested Loop {join} Join"),
        _ => kind.to_string(),
    };
    if string(node, "Scan Direction") == "Backward" {
        name.push_str(" Backward");
    }
    if let partial @ ("Partial" | "Finalize") = string(node, "Partial Mode") {
        name = format!("{partial} {name}");
    }
    if node.get("Parallel Aware").and_then(Value::as_bool) == Some(true) {
        name = format!("Parallel {name}");
    }
    name
}

fn detail(node: &Value) -> String {
    let mut parts = vec![];
    let named = |key: &str| Some(string(node, key)).filter(|s| !s.is_empty());
    if let Some(name) = named("Subplan Name") {
        parts.push(name.to_string());
    }
    let index = named("Index Name").map(|i| format!("using {i}"));
    let source = ["Relation Name", "CTE Name", "Function Name"].into_iter().find_map(named).map(|source| match named("Alias") {
        Some(alias) if alias != source => format!("on {source} {alias}"),
        _ => format!("on {source}"),
    });
    let target: Vec<String> = [index, source].into_iter().flatten().collect();
    if !target.is_empty() {
        parts.push(target.join(" "));
    }
    for key in ["Index Cond", "Recheck Cond", "Hash Cond", "Merge Cond", "Join Filter", "Filter"] {
        if let Some(condition) = named(key) {
            parts.push(format!("{key}: {condition}"));
        }
    }
    for key in ["Sort Key", "Group Key"] {
        if let Some(columns) = node.get(key).and_then(Value::as_array) {
            let columns: Vec<&str> = columns.iter().filter_map(Value::as_str).collect();
            parts.push(format!("{key}: {}", columns.join(", ")));
        }
    }
    parts.join(" · ")
}

/// `1248903` → `1,248,903`.
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shares(plan: &QueryPlan) -> Vec<(&str, usize, i64)> {
        plan.nodes.iter().map(|n| (n.node.as_str(), n.depth, (n.share * 100.).round() as i64)).collect()
    }

    #[test]
    fn an_estimate_shares_the_cost() {
        let plan = QueryPlan::parse(
            r#"[{"Plan": {"Node Type": "Sort", "Total Cost": 100, "Plan Rows": 5, "Sort Key": ["a DESC", "b"], "Plans": [
                {"Node Type": "Hash Join", "Join Type": "Left", "Parent Relationship": "Outer", "Total Cost": 90, "Plan Rows": 5,
                 "Hash Cond": "(o.user_id = u.id)", "Plans": [
                  {"Node Type": "Seq Scan", "Relation Name": "orders", "Alias": "o", "Total Cost": 60, "Plan Rows": 1000, "Filter": "(total > 5)"},
                  {"Node Type": "Index Scan", "Scan Direction": "Backward", "Index Name": "users_pkey", "Relation Name": "users", "Alias": "users", "Total Cost": 20, "Plan Rows": 10}
                 ]}]}}]"#,
        )
        .unwrap();
        assert_eq!(plan.timing, None);
        assert_eq!(shares(&plan), [("Sort", 0, 10), ("Hash Left Join", 1, 10), ("Seq Scan", 2, 60), ("Index Scan Backward", 2, 20)]);
        let details: Vec<&str> = plan.nodes.iter().map(|n| n.detail.as_str()).collect();
        assert_eq!(details, [
            "Sort Key: a DESC, b",
            "Hash Cond: (o.user_id = u.id)",
            "on orders o · Filter: (total > 5)",
            "using users_pkey on users",
        ]);
        assert_eq!(plan.nodes.iter().map(|n| n.costly).collect::<Vec<_>>(), [false, false, true, false]);
        assert!(plan.notes.is_empty(), "nothing to say before it is measured");
    }

    #[test]
    fn a_limit_or_a_loop_never_gives_more_than_the_whole() {
        let plan = QueryPlan::parse(
            r#"[{"Plan": {"Node Type": "Limit", "Total Cost": 10, "Plan Rows": 1, "Plans": [
                {"Node Type": "Nested Loop", "Join Type": "Inner", "Parent Relationship": "Outer", "Total Cost": 1000, "Plan Rows": 100, "Plans": [
                  {"Node Type": "Seq Scan", "Parent Relationship": "Outer", "Total Cost": 100, "Plan Rows": 100},
                  {"Node Type": "Index Scan", "Parent Relationship": "Inner", "Total Cost": 8, "Plan Rows": 1}
                ]}]}}]"#,
        )
        .unwrap();
        // 100 runs of the index scan: 800 of the loop's 1000.
        assert_eq!(shares(&plan), [("Limit", 0, 0), ("Nested Loop", 1, 10), ("Seq Scan", 2, 10), ("Index Scan", 2, 80)]);
    }

    #[test]
    fn a_measured_plan_shares_the_time_and_gives_advice() {
        let plan = QueryPlan::parse(
            r#"[{"Plan": {"Node Type": "Gather", "Workers Launched": 1, "Total Cost": 1, "Plan Rows": 40, "Actual Total Time": 100.0, "Actual Rows": 42, "Actual Loops": 1, "Plans": [
                {"Node Type": "Seq Scan", "Parallel Aware": true, "Relation Name": "users", "Alias": "users", "Filter": "(plan = 'pro')", "Total Cost": 1, "Plan Rows": 20000,
                 "Actual Total Time": 90.0, "Actual Rows": 21, "Actual Loops": 2, "Rows Removed by Filter": 600000},
                {"Node Type": "Result", "Parent Relationship": "InitPlan", "Subplan Name": "InitPlan 1", "Total Cost": 1, "Plan Rows": 1, "Actual Total Time": 0.0, "Actual Rows": 0, "Actual Loops": 0}
               ]}, "Planning Time": 0.5, "Execution Time": 101.5}]"#,
        )
        .unwrap();
        assert_eq!(plan.timing, Some(PlanTiming { planning_ms: 0.5, execution_ms: 101.5 }));
        assert_eq!(shares(&plan), [("Gather", 0, 10), ("Parallel Seq Scan", 1, 90), ("Result", 1, 0)]);
        assert_eq!((plan.nodes[1].estimated_rows, plan.nodes[1].actual_rows), (40_000., Some(42.)));
        assert_eq!(plan.nodes[2].detail, "InitPlan 1");
        assert_eq!(plan.notes, [
            "users was read in full to keep 42 of 1,200,042 rows: an index on the filtered columns could help.",
            "Postgres expected 40,000 rows from users and got 42: its statistics may be out of date, ANALYZE refreshes them.",
        ]);
    }

    #[test]
    fn something_else_than_a_plan_is_an_error() {
        assert!(QueryPlan::parse("nope").is_err());
        assert!(QueryPlan::parse("[]").is_err());
        assert!(QueryPlan::parse("[{}]").is_err());
    }
}
