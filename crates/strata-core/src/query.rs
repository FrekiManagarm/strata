//! The query behind the data grid: filters, sort order and page size.

use super::table::TableRef;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableQuery {
    /// Conditions joined with `AND`.
    pub filters: Vec<Filter>,
    pub sort: Option<Sort>,
    pub limit: usize,
}

impl Default for TableQuery {
    fn default() -> Self {
        Self {
            filters: vec![],
            sort: None,
            limit: 100,
        }
    }
}

impl TableQuery {
    /// The statement shown above the grid (and run by a SQL backend).
    pub fn to_sql(&self, table: &TableRef) -> String {
        let mut sql = format!("SELECT * FROM {}", table.sql());
        if !self.filters.is_empty() {
            let conds: Vec<&str> = self.filters.iter().map(|f| f.sql.as_str()).collect();
            sql.push_str(&format!(" WHERE {}", conds.join(" AND ")));
        }
        if let Some(sort) = &self.sort {
            let dir = if sort.descending { "DESC" } else { "ASC" };
            sql.push_str(&format!(" ORDER BY {} {dir}", super::sql::ident(&sort.column)));
        }
        sql.push_str(&format!(" LIMIT {};", self.limit));
        sql
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_select() {
        let table = TableRef::new("public", "users");
        let mut q = TableQuery::default();
        assert_eq!(q.to_sql(&table), "SELECT * FROM public.users LIMIT 100;");
        q.filters = vec![Filter::new("a", "x = 1"), Filter::new("b", "y IS NULL")];
        q.sort = Some(Sort {
            column: "created_at".into(),
            descending: true,
        });
        assert_eq!(
            q.to_sql(&table),
            "SELECT * FROM public.users WHERE x = 1 AND y IS NULL ORDER BY created_at DESC LIMIT 100;"
        );
        let odd = TableRef::new("public", "Order Items");
        q.filters.clear();
        q.sort = Some(Sort { column: "user".into(), descending: false });
        assert_eq!(q.to_sql(&odd), r#"SELECT * FROM public."Order Items" ORDER BY "user" ASC LIMIT 100;"#);
    }
}
