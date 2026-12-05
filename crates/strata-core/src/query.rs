//! The query behind the data grid: filters, sort order and pagination.
//!
//! Pages are fetched one after the other as the user scrolls. When the rows
//! are ordered by the primary key (no sort, or a sort on the key), the next
//! page starts after the last key seen (`WHERE id > '500'::bigint`): it stays
//! fast deep into a table and never skips or repeats a row when others insert
//! meanwhile. Any other sort falls back to `OFFSET`, with the key as a
//! tie-breaker so the order is stable from one page to the next.

use super::sql::{ident, quote};
use super::table::{Column, TableRef};

/// Rows per page.
pub const PAGE_SIZE: usize = 500;

/// A `WHERE` condition the user can toggle as a chip above the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    /// Stable identifier, used to remember which chips are on.
    pub id: String,
    /// The condition itself, e.g. `plan IN ('pro', 'team')`.
    pub sql: String,
}

impl Filter {
    pub fn new(id: impl Into<String>, sql: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            sql: sql.into(),
        }
    }
}

/// A filter set from a column header: some of the column's values, or a
/// condition typed for it (`>= 10000`, `LIKE '%@acme.io'`, `IS NULL`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnFilter {
    pub column: String,
    /// Numbers are compared unquoted.
    pub numeric: bool,
    /// json and jsonb are compared as text.
    pub json: bool,
    pub rule: Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Rows whose value is one of these (`None`: NULL).
    Values(Vec<Option<String>>),
    Condition(Condition),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    IsNull,
    IsNotNull,
    Like { negated: bool, insensitive: bool, pattern: String },
    Compare { op: CompareOp, value: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CompareOp {
    fn sql(self) -> &'static str {
        match self {
            CompareOp::Eq => "=",
            CompareOp::Ne => "!=",
            CompareOp::Lt => "<",
            CompareOp::Le => "<=",
            CompareOp::Gt => ">",
            CompareOp::Ge => ">=",
        }
    }
}

/// What the condition field accepts, for its error message.
const CONDITION_HELP: &str = "Try >= 10000, = 'FR', LIKE '%@example.com' or IS NULL.";

impl ColumnFilter {
    fn new(column: &Column, rule: Rule) -> Self {
        Self {
            column: column.name.clone(),
            numeric: column.is_number(),
            json: column.is_json(),
            rule,
        }
    }

    /// Rows whose `column` is one of `values`.
    pub fn values(column: &Column, values: Vec<Option<String>>) -> Self {
        Self::new(column, Rule::Values(values))
    }

    /// The condition typed for `column`, or why it can't be used. Only a
    /// fixed set of shapes is accepted, so the text never becomes SQL as is.
    pub fn parse(column: &Column, text: &str) -> Result<Self, String> {
        let t = text.trim().trim_end_matches(';').trim();
        let words: Vec<String> = t.split_whitespace().map(|w| w.to_lowercase()).collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let condition = match words.as_slice() {
            ["is", "null"] => Condition::IsNull,
            ["is", "not", "null"] => Condition::IsNotNull,
            _ => {
                if let Some(c) = parse_like(t) {
                    c?
                } else if let Some((op, rest)) = split_operator(t) {
                    let value = rest.trim();
                    match unquote(value) {
                        Some(v) if !column.is_number() => Condition::Compare { op, value: v },
                        None if column.is_number() && value.parse::<f64>().is_ok() => {
                            Condition::Compare { op, value: value.to_string() }
                        }
                        _ if column.is_number() => {
                            return Err(format!("{} is a number: try {} 10000.", column.name, op.sql()));
                        }
                        _ => return Err(format!("Quote text values: {} '{}'.", op.sql(), value.trim_matches('\''))),
                    }
                } else {
                    return Err(CONDITION_HELP.into());
                }
            }
        };
        Ok(Self::new(column, Rule::Condition(condition)))
    }

    /// The condition as the field shows it, to edit it again.
    pub fn condition_text(&self) -> Option<String> {
        let Rule::Condition(c) = &self.rule else { return None };
        Some(match c {
            Condition::IsNull => "IS NULL".into(),
            Condition::IsNotNull => "IS NOT NULL".into(),
            Condition::Like { negated, insensitive, pattern } => format!(
                "{}{} {}",
                if *negated { "NOT " } else { "" },
                if *insensitive { "ILIKE" } else { "LIKE" },
                quote(pattern)
            ),
            Condition::Compare { op, value } => {
                format!("{} {}", op.sql(), if self.numeric { value.clone() } else { quote(value) })
            }
        })
    }

    /// The `WHERE` condition, e.g. `plan IN ('pro', 'team')`.
    pub fn sql(&self) -> String {
        let col = ident(&self.column);
        let text = if self.json { format!("{col}::text") } else { col.clone() };
        let lit = |v: &str| if self.numeric && v.parse::<f64>().is_ok() { v.to_string() } else { quote(v) };
        match &self.rule {
            Rule::Values(values) => {
                let set: Vec<String> = values.iter().flatten().map(|v| lit(v)).collect();
                let null = values.iter().any(Option::is_none);
                let set = match set.len() {
                    0 => None,
                    1 => Some(format!("{text} = {}", set[0])),
                    _ => Some(format!("{text} IN ({})", set.join(", "))),
                };
                match (set, null) {
                    (Some(s), true) => format!("{s} OR {col} IS NULL"),
                    (Some(s), false) => s,
                    (None, true) => format!("{col} IS NULL"),
                    (None, false) => "false".into(),
                }
            }
            Rule::Condition(Condition::IsNull) => format!("{col} IS NULL"),
            Rule::Condition(Condition::IsNotNull) => format!("{col} IS NOT NULL"),
            Rule::Condition(Condition::Like { negated, insensitive, pattern }) => format!(
                "{text} {}{} {}",
                if *negated { "NOT " } else { "" },
                if *insensitive { "ILIKE" } else { "LIKE" },
                quote(pattern)
            ),
            Rule::Condition(Condition::Compare { op, value }) => format!("{text} {} {}", op.sql(), lit(value)),
        }
    }

    /// Whether a value passes, the way Postgres would decide (for backends
    /// that filter rows in memory).
    pub fn matches(&self, value: Option<&str>) -> bool {
        match &self.rule {
            Rule::Values(values) => values.iter().any(|v| v.as_deref() == value),
            Rule::Condition(Condition::IsNull) => value.is_none(),
            Rule::Condition(Condition::IsNotNull) => value.is_some(),
            Rule::Condition(Condition::Like { negated, insensitive, pattern }) => {
                value.is_some_and(|v| like(pattern, v, *insensitive) != *negated)
            }
            Rule::Condition(Condition::Compare { op, value: want }) => value.is_some_and(|v| {
                let ord = match (self.numeric, v.parse::<f64>(), want.parse::<f64>()) {
                    (true, Ok(a), Ok(b)) => a.partial_cmp(&b),
                    _ => Some(v.cmp(want.as_str())),
                };
                let Some(ord) = ord else { return false };
                match op {
                    CompareOp::Eq => ord.is_eq(),
                    CompareOp::Ne => ord.is_ne(),
                    CompareOp::Lt => ord.is_lt(),
                    CompareOp::Le => ord.is_le(),
                    CompareOp::Gt => ord.is_gt(),
                    CompareOp::Ge => ord.is_ge(),
                }
            }),
        }
    }
}

/// `'it''s'` → `it's`; `None` when not a single quoted literal.
fn unquote(s: &str) -> Option<String> {
    let inner = s.strip_prefix('\'')?.strip_suffix('\'')?;
    // A lone quote inside would end the literal early.
    if inner.replace("''", "").contains('\'') {
        return None;
    }
    Some(inner.replace("''", "'"))
}

/// `[NOT] LIKE|ILIKE 'pattern'`: `None` when the text has another shape.
fn parse_like(t: &str) -> Option<Result<Condition, String>> {
    let lower = t.to_lowercase();
    let (negated, rest) = match lower.strip_prefix("not ") {
        Some(r) => (true, &t[t.len() - r.len()..]),
        None => (false, t),
    };
    let rest = rest.trim_start();
    let lower = rest.to_lowercase();
    let (insensitive, value) = if lower.starts_with("ilike ") || lower.starts_with("ilike'") {
        (true, &rest[5..])
    } else if lower.starts_with("like ") || lower.starts_with("like'") {
        (false, &rest[4..])
    } else {
        return None;
    };
    Some(match unquote(value.trim()) {
        Some(pattern) => Ok(Condition::Like { negated, insensitive, pattern }),
        None => Err(format!("Quote the pattern: {} '%{}%'.", if insensitive { "ILIKE" } else { "LIKE" }, value.trim())),
    })
}

/// The comparison operator at the start of `t`, and what follows it.
fn split_operator(t: &str) -> Option<(CompareOp, &str)> {
    const OPS: [(&str, CompareOp); 7] = [
        (">=", CompareOp::Ge),
        ("<=", CompareOp::Le),
        ("!=", CompareOp::Ne),
        ("<>", CompareOp::Ne),
        ("=", CompareOp::Eq),
        (">", CompareOp::Gt),
        ("<", CompareOp::Lt),
    ];
    OPS.iter().find_map(|(s, op)| t.strip_prefix(s).map(|rest| (*op, rest)))
}

/// SQL `LIKE`: `%` any run of characters, `_` any one character.
fn like(pattern: &str, value: &str, insensitive: bool) -> bool {
    let fold = |s: &str| if insensitive { s.to_lowercase() } else { s.to_string() };
    let (p, v): (Vec<char>, Vec<char>) = (fold(pattern).chars().collect(), fold(value).chars().collect());
    // Classic wildcard matching with backtracking on the last `%`.
    let (mut pi, mut vi, mut star, mut mark) = (0, 0, None, 0);
    while vi < v.len() {
        if pi < p.len() && (p[pi] == '_' || p[pi] == v[vi]) {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == '%' {
            star = Some(pi);
            mark = vi;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            vi = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '%')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: String,
    pub descending: bool,
}

/// Where a page starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    First,
    /// After the row whose primary key is this value (keyset pagination).
    After(String),
    /// After skipping this many rows (any other sort).
    Offset(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableQuery {
    /// Conditions joined with `AND`.
    pub filters: Vec<Filter>,
    /// Filters set from the column headers, also joined with `AND`.
    pub columns: Vec<ColumnFilter>,
    pub sort: Option<Sort>,
    /// Rows per page.
    pub limit: usize,
    pub page: Page,
}

impl Default for TableQuery {
    fn default() -> Self {
        Self {
            filters: vec![],
            columns: vec![],
            sort: None,
            limit: PAGE_SIZE,
            page: Page::First,
        }
    }
}

impl TableQuery {
    /// The statement shown above the grid: what the filters and the sort
    /// mean, for the first page. Pagination details are left out.
    pub fn to_sql(&self, table: &TableRef) -> String {
        let mut sql = format!("SELECT * FROM {}", table.sql());
        let conds = self.conditions();
        if !conds.is_empty() {
            sql.push_str(&format!(" WHERE {}", conds.join(" AND ")));
        }
        if let Some(sort) = &self.sort {
            sql.push_str(&format!(" ORDER BY {} {}", ident(&sort.column), dir(sort.descending)));
        }
        sql.push_str(&format!(" LIMIT {};", self.limit));
        sql
    }

    /// Whether pages follow the primary key `key` (keyset pagination).
    pub fn is_keyset(&self, key: Option<&Column>) -> bool {
        match (key, &self.sort) {
            (Some(_), None) => true,
            (Some(k), Some(s)) => s.column == k.name,
            (None, _) => false,
        }
    }

    /// The statement that fetches this page. It asks for one row more than
    /// `limit`: if it comes back, there is a next page.
    ///
    /// `key` is the table's primary key column, if it has one.
    pub fn page_sql(&self, table: &TableRef, key: Option<&Column>) -> String {
        let mut conds = self.conditions();
        let keyset = self.is_keyset(key);
        let descending = self.sort.as_ref().is_some_and(|s| s.descending);
        if let (true, Some(k), Page::After(last)) = (keyset, key, &self.page) {
            let op = if descending { "<" } else { ">" };
            conds.push(format!("{} {op} {}::{}", ident(&k.name), quote(last), k.sql_type));
        }
        let mut sql = format!("SELECT * FROM {}", table.sql());
        if !conds.is_empty() {
            sql.push_str(&format!(" WHERE {}", conds.join(" AND ")));
        }
        let mut order = vec![];
        if let Some(sort) = &self.sort {
            order.push(format!("{} {}", ident(&sort.column), dir(sort.descending)));
        }
        if let Some(k) = key.filter(|_| !keyset || self.sort.is_none()) {
            // Keyset without a sort: order by the key. With another sort:
            // the key breaks ties, so OFFSET pages don't overlap.
            order.push(format!("{} {}", ident(&k.name), dir(keyset && descending)));
        }
        if !order.is_empty() {
            sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
        }
        sql.push_str(&format!(" LIMIT {}", self.limit + 1));
        if let (false, Page::Offset(n)) = (keyset, &self.page) {
            if *n > 0 {
                sql.push_str(&format!(" OFFSET {n}"));
            }
        }
        sql
    }

    /// The query for the page after one that ended with `last_key` (the
    /// primary key of its last row) and brought the total to `loaded` rows.
    pub fn next_page(&self, key: Option<&Column>, loaded: usize, last_key: Option<&str>) -> TableQuery {
        let page = match (self.is_keyset(key), last_key) {
            (true, Some(last)) => Page::After(last.to_string()),
            _ => Page::Offset(loaded),
        };
        TableQuery { page, ..self.clone() }
    }

    /// The query without the header filter of `column`.
    pub fn without_column(&self, column: &str) -> TableQuery {
        TableQuery {
            columns: self.columns.iter().filter(|f| f.column != column).cloned().collect(),
            ..self.clone()
        }
    }

    /// The most frequent values of `column` among the rows this query
    /// keeps, with their count, NULL last: what a column's filter offers.
    /// `search` narrows them to values containing it (case-insensitive).
    pub fn values_sql(&self, table: &TableRef, column: &Column, search: &str, limit: usize) -> String {
        let col = ident(&column.name);
        let mut conds = self.conditions();
        let search = search.trim();
        if !search.is_empty() {
            let escaped = search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            conds.push(format!("{col}::text ILIKE {}", quote(&format!("%{escaped}%"))));
        }
        let mut sql = format!("SELECT {col}::text, count(*) FROM {}", table.sql());
        if !conds.is_empty() {
            sql.push_str(&format!(" WHERE {}", conds.join(" AND ")));
        }
        sql.push_str(&format!(" GROUP BY 1 ORDER BY 1 IS NULL, 2 DESC, 1 LIMIT {limit}"));
        sql
    }

    /// Each filter in parentheses, so `a OR b` can't leak into its neighbours.
    fn conditions(&self) -> Vec<String> {
        self.filters
            .iter()
            .map(|f| f.sql.trim().to_string())
            .chain(self.columns.iter().map(ColumnFilter::sql))
            .filter(|s| !s.is_empty())
            .map(|s| format!("({s})"))
            .collect()
    }
}

fn dir(descending: bool) -> &'static str {
    if descending { "DESC" } else { "ASC" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::ColumnKind;

    fn id() -> Column {
        let mut c = Column::new("id", "int8", ColumnKind::Number).primary_key();
        c.sql_type = "bigint".into();
        c
    }

    fn text(name: &str) -> Column {
        Column::new(name, "text", ColumnKind::Text)
    }

    #[test]
    fn column_values_become_in_lists() {
        let plan = text("plan");
        let f = ColumnFilter::values(&plan, vec![Some("pro".into()), Some("team".into())]);
        assert_eq!(f.sql(), "plan IN ('pro', 'team')");
        assert!(f.matches(Some("pro")) && !f.matches(Some("free")) && !f.matches(None));
        let f = ColumnFilter::values(&plan, vec![Some("it's".into()), None]);
        assert_eq!(f.sql(), "plan = 'it''s' OR plan IS NULL");
        assert!(f.matches(None));
        let n = ColumnFilter::values(&id(), vec![Some("42".into())]);
        assert_eq!(n.sql(), "id = 42");
        let q = TableQuery { columns: vec![f.clone(), n], limit: 10, ..TableQuery::default() };
        assert_eq!(
            q.to_sql(&TableRef::new("public", "users")),
            "SELECT * FROM public.users WHERE (plan = 'it''s' OR plan IS NULL) AND (id = 42) LIMIT 10;"
        );
    }

    #[test]
    fn column_conditions_accept_a_few_shapes() {
        let (email, mrr) = (text("email"), Column::new("mrr_cents", "int4", ColumnKind::Number));
        let sql = |c: &Column, t: &str| ColumnFilter::parse(c, t).map(|f| f.sql());
        assert_eq!(sql(&mrr, ">= 10000").unwrap(), "mrr_cents >= 10000");
        assert_eq!(sql(&email, "like '%@example.com'").unwrap(), "email LIKE '%@example.com'");
        assert_eq!(sql(&email, "NOT ILIKE 'l%'").unwrap(), "email NOT ILIKE 'l%'");
        assert_eq!(sql(&email, "is  null").unwrap(), "email IS NULL");
        assert_eq!(sql(&email, "<> 'FR'").unwrap(), "email != 'FR'");
        let json = Column::new("meta", "jsonb", ColumnKind::Json);
        assert_eq!(sql(&json, "LIKE '%google%'").unwrap(), "meta::text LIKE '%google%'");
        // Anything else is refused with a hint, never passed through.
        assert_eq!(sql(&mrr, "= 'x'").unwrap_err(), "mrr_cents is a number: try = 10000.");
        assert_eq!(sql(&email, "= FR").unwrap_err(), "Quote text values: = 'FR'.");
        assert!(sql(&email, "= 'a' OR 1=1 --'").is_err());
        assert!(sql(&email, "; DROP TABLE users").is_err());
        let f = ColumnFilter::parse(&email, "ilike 'L%'").unwrap();
        assert!(f.matches(Some("lea@x.io")) && !f.matches(Some("bob@x.io")) && !f.matches(None));
        assert_eq!(f.condition_text().as_deref(), Some("ILIKE 'L%'"));
        let f = ColumnFilter::parse(&mrr, ">= 10000").unwrap();
        assert!(f.matches(Some("12000")) && !f.matches(Some("9000")));
    }

    #[test]
    fn values_query_skips_its_own_column() {
        let plan = text("plan");
        let q = TableQuery {
            columns: vec![
                ColumnFilter::values(&plan, vec![Some("pro".into())]),
                ColumnFilter::parse(&text("country"), "= 'FR'").unwrap(),
            ],
            ..TableQuery::default()
        };
        assert_eq!(
            q.without_column("plan").values_sql(&TableRef::new("public", "users"), &plan, "50%", 40),
            "SELECT plan::text, count(*) FROM public.users WHERE (country = 'FR') AND plan::text ILIKE '%50\\%%' \
             GROUP BY 1 ORDER BY 1 IS NULL, 2 DESC, 1 LIMIT 40"
        );
    }

    #[test]
    fn builds_select() {
        let table = TableRef::new("public", "users");
        let mut q = TableQuery { limit: 100, ..TableQuery::default() };
        assert_eq!(q.to_sql(&table), "SELECT * FROM public.users LIMIT 100;");
        q.filters = vec![Filter::new("a", "x = 1 OR y = 2"), Filter::new("b", "y IS NULL")];
        q.sort = Some(Sort {
            column: "created_at".into(),
            descending: true,
        });
        assert_eq!(
            q.to_sql(&table),
            "SELECT * FROM public.users WHERE (x = 1 OR y = 2) AND (y IS NULL) ORDER BY created_at DESC LIMIT 100;"
        );
        let odd = TableRef::new("public", "Order Items");
        q.filters.clear();
        q.sort = Some(Sort { column: "user".into(), descending: false });
        assert_eq!(q.to_sql(&odd), r#"SELECT * FROM public."Order Items" ORDER BY "user" ASC LIMIT 100;"#);
    }

    #[test]
    fn keyset_pages_follow_the_primary_key() {
        let table = TableRef::new("public", "users");
        let key = id();
        let q = TableQuery { filters: vec![Filter::new("a", "plan = 'pro'")], ..TableQuery::default() };
        assert!(q.is_keyset(Some(&key)));
        assert_eq!(
            q.page_sql(&table, Some(&key)),
            "SELECT * FROM public.users WHERE (plan = 'pro') ORDER BY id ASC LIMIT 501"
        );
        let next = q.next_page(Some(&key), 500, Some("500"));
        assert_eq!(next.page, Page::After("500".into()));
        assert_eq!(
            next.page_sql(&table, Some(&key)),
            "SELECT * FROM public.users WHERE (plan = 'pro') AND id > '500'::bigint ORDER BY id ASC LIMIT 501"
        );
        // Sorting on the key, descending: the cursor flips.
        let desc = TableQuery {
            sort: Some(Sort { column: "id".into(), descending: true }),
            page: Page::After("42".into()),
            ..TableQuery::default()
        };
        assert_eq!(
            desc.page_sql(&table, Some(&key)),
            "SELECT * FROM public.users WHERE id < '42'::bigint ORDER BY id DESC LIMIT 501"
        );
    }

    #[test]
    fn other_sorts_use_offset_with_the_key_as_tie_breaker() {
        let table = TableRef::new("public", "users");
        let key = id();
        let q = TableQuery { sort: Some(Sort { column: "plan".into(), descending: false }), ..TableQuery::default() };
        assert!(!q.is_keyset(Some(&key)));
        assert_eq!(q.page_sql(&table, Some(&key)), "SELECT * FROM public.users ORDER BY plan ASC, id ASC LIMIT 501");
        let next = q.next_page(Some(&key), 500, Some("123"));
        assert_eq!(next.page, Page::Offset(500));
        assert_eq!(
            next.page_sql(&table, Some(&key)),
            "SELECT * FROM public.users ORDER BY plan ASC, id ASC LIMIT 501 OFFSET 500"
        );
        // No primary key at all: plain OFFSET.
        let none = TableQuery::default().next_page(None, 500, None);
        assert_eq!(none.page_sql(&table, None), "SELECT * FROM public.users LIMIT 501 OFFSET 500");
    }

    #[test]
    fn cursor_values_are_quoted() {
        let table = TableRef::new("public", "t");
        let mut key = Column::new("code", "text", ColumnKind::Text).primary_key();
        key.sql_type = "text".into();
        let q = TableQuery { page: Page::After("x' OR '1'='1".into()), ..TableQuery::default() };
        assert_eq!(
            q.page_sql(&table, Some(&key)),
            "SELECT * FROM public.t WHERE code > 'x'' OR ''1''=''1'::text ORDER BY code ASC LIMIT 501"
        );
    }
}
