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
    pub sort: Option<Sort>,
    /// Rows per page.
    pub limit: usize,
    pub page: Page,
}

impl Default for TableQuery {
    fn default() -> Self {
        Self {
            filters: vec![],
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

    /// Each filter in parentheses, so `a OR b` can't leak into its neighbours.
    fn conditions(&self) -> Vec<String> {
        self.filters
            .iter()
            .map(|f| f.sql.trim())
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
