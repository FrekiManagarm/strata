//! Small SQL helpers shared by the changeset, the console and the UI.

use super::table::{Column, ColumnKind, Value};

/// Keywords tinted by the SQL highlighter.
pub const KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "ORDER", "BY", "LIMIT", "AND", "OR", "IN", "IS", "NULL", "NOT",
    "UPDATE", "SET", "DELETE", "INSERT", "INTO", "BEGIN", "COMMIT", "GROUP", "AS", "ASC", "DESC",
    "LIKE", "NULLS", "FIRST", "FILTER",
];

/// A string literal with single quotes doubled: `it's` → `'it''s'`.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The SQL literal for `value` in `column`.
///
/// Used only to *display* the statements a changeset will run; the real
/// backend must bind values as parameters instead of interpolating them.
pub fn literal(column: &Column, value: &Value) -> String {
    match (value, &column.kind) {
        (None, _) => "NULL".into(),
        (Some(v), ColumnKind::Number) => v.clone(),
        (Some(v), ColumnKind::Json) => format!("{}::jsonb", quote(v)),
        (Some(v), _) => quote(v),
    }
}

/// Wrap statements in a single transaction.
pub fn transaction(statements: &[String]) -> String {
    format!("BEGIN;\n{}\nCOMMIT;", statements.join("\n"))
}

/// What a statement would do if it ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatementKind {
    /// Reads only: Strata runs it directly.
    Read,
    /// Changes data or schema: Strata never runs it directly, it becomes a
    /// draft the user has to approve.
    Write,
}

/// Classify a statement from its first keyword.
pub fn classify(sql: &str) -> StatementKind {
    let first = sql
        .trim_start()
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    match first.as_str() {
        "UPDATE" | "DELETE" | "INSERT" | "MERGE" | "TRUNCATE" | "DROP" | "ALTER" | "CREATE" => {
            StatementKind::Write
        }
        _ => StatementKind::Read,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_literals() {
        assert_eq!(quote("it's"), "'it''s'");
        let num = Column::new("n", "int4", ColumnKind::Number);
        let json = Column::new("j", "jsonb", ColumnKind::Json);
        let text = Column::new("t", "text", ColumnKind::Text);
        assert_eq!(literal(&num, &Some("42".into())), "42");
        assert_eq!(literal(&json, &Some("{}".into())), "'{}'::jsonb");
        assert_eq!(literal(&text, &None), "NULL");
        assert_eq!(literal(&text, &Some("a'b".into())), "'a''b'");
    }

    #[test]
    fn classifies_statements() {
        assert_eq!(classify("  select 1"), StatementKind::Read);
        assert_eq!(classify("UPDATE users SET a = 1"), StatementKind::Write);
        assert_eq!(classify("delete from users"), StatementKind::Write);
        assert_eq!(classify("WITH x AS (SELECT 1) SELECT * FROM x"), StatementKind::Read);
    }
}
