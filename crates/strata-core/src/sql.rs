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

/// An identifier as Postgres's `quote_ident` writes it: bare when it is
/// lowercase, simple and not a keyword (`users`), double-quoted otherwise
/// with inner quotes doubled (`"user"`, `"Order Items"`, `"a""b"`).
pub fn ident(name: &str) -> String {
    let simple = name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '$');
    if simple && !QUOTED_KEYWORDS.contains(&name) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// Keywords `quote_ident` quotes: every Postgres keyword that is not
/// "unreserved" (reserved, type/function name, column name categories).
const QUOTED_KEYWORDS: &[&str] = &[
    // reserved
    "all", "analyse", "analyze", "and", "any", "array", "as", "asc", "asymmetric", "both", "case",
    "cast", "check", "collate", "column", "constraint", "create", "current_catalog", "current_date",
    "current_role", "current_time", "current_timestamp", "current_user", "default", "deferrable",
    "desc", "distinct", "do", "else", "end", "except", "false", "fetch", "for", "foreign", "from",
    "grant", "group", "having", "in", "initially", "intersect", "into", "lateral", "leading", "limit",
    "localtime", "localtimestamp", "not", "null", "offset", "on", "only", "or", "order", "placing",
    "primary", "references", "returning", "select", "session_user", "some", "symmetric",
    "system_user", "table", "then", "to", "trailing", "true", "union", "unique", "user", "using",
    "variadic", "when", "where", "window", "with",
    // type or function name
    "authorization", "binary", "collation", "concurrently", "cross", "current_schema", "freeze",
    "full", "ilike", "inner", "is", "isnull", "join", "left", "like", "natural", "notnull", "outer",
    "overlaps", "right", "similar", "tablesample", "verbose",
    // column name
    "between", "bigint", "bit", "boolean", "char", "character", "coalesce", "dec", "decimal",
    "exists", "extract", "float", "greatest", "grouping", "inout", "int", "integer", "interval",
    "json", "json_array", "json_arrayagg", "json_exists", "json_object", "json_objectagg",
    "json_query", "json_scalar", "json_serialize", "json_table", "json_value", "least",
    "merge_action", "national", "nchar", "none", "normalize", "nullif", "numeric", "out", "overlay",
    "position", "precision", "real", "row", "setof", "smallint", "substring", "time", "timestamp",
    "treat", "trim", "values", "varchar", "xmlattributes", "xmlconcat", "xmlelement", "xmlexists",
    "xmlforest", "xmlnamespaces", "xmlparse", "xmlpi", "xmlroot", "xmlserialize", "xmltable",
];

/// The SQL literal for `value` in `column`.
///
/// Used only to *display* the statements a changeset will run; the real
/// backend must bind values as parameters instead of interpolating them.
pub fn literal(column: &Column, value: &Value) -> String {
    match (value, &column.kind) {
        (None, _) => "NULL".into(),
        // `NaN`, or money (`$1,234.50`), needs quotes.
        (Some(v), ColumnKind::Number) if v.parse::<f64>().is_ok_and(f64::is_finite) => v.clone(),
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
        assert_eq!(literal(&num, &Some("$1,234.50".into())), "'$1,234.50'");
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

    #[test]
    fn ident_quotes_only_when_needed() {
        assert_eq!(ident("users"), "users");
        assert_eq!(ident("mrr_cents"), "mrr_cents");
        assert_eq!(ident("user"), "\"user\"");
        assert_eq!(ident("Order Items"), "\"Order Items\"");
        assert_eq!(ident("Users"), "\"Users\"");
        assert_eq!(ident("1st"), "\"1st\"");
        assert_eq!(ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(ident(""), "\"\"");
    }
}
