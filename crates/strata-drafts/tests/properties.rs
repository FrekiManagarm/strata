//! Property tests: generated inputs, checked against the real Postgres
//! parser (`pg_query`) rather than against our own expectations.

use pg_query::NodeEnum;
use proptest::prelude::*;
use strata_core::query::{Filter, Page, TableQuery};
use strata_core::sql::{ident, quote};
use strata_core::table::{Column, ColumnKind, TableRef};
use strata_drafts::{Analysis, analyze, check_condition};

/// `n` cases, or `PROPTEST_CASES` when set (for long fuzzing runs).
fn cases(n: u32) -> ProptestConfig {
    ProptestConfig::with_cases(std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(n))
}

/// Identifiers Postgres accepts: no NUL, at most 63 bytes (NAMEDATALEN - 1).
fn identifier() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z_][a-z0-9_]{0,20}",
        "[A-Za-z0-9 _\"'.;()-]{1,20}",
        any::<String>(),
        Just("user".to_string()),
        Just("select".to_string()),
        Just("Order Items".to_string()),
    ]
    .prop_filter("valid identifier", |s| !s.is_empty() && !s.contains('\0') && s.len() <= 63)
}

/// The single `SELECT` statement `sql` parses to.
fn select(sql: &str) -> pg_query::protobuf::SelectStmt {
    let parsed = pg_query::parse(sql, 0).unwrap_or_else(|e| panic!("{sql}: {e}"));
    assert_eq!(parsed.protobuf.stmts.len(), 1, "{sql}");
    match parsed.protobuf.stmts[0].stmt.as_ref().and_then(|n| n.node.clone()) {
        Some(NodeEnum::SelectStmt(s)) => *s,
        other => panic!("{sql}: not a SELECT: {other:?}"),
    }
}

proptest! {
    #![proptest_config(cases(512))]

    /// Whatever the table is called, the SQL names exactly that table.
    #[test]
    fn quoted_table_names_round_trip(schema in identifier(), name in identifier()) {
        let table = TableRef::new(schema.clone(), name.clone());
        let s = select(&format!("SELECT * FROM {}", table.sql()));
        prop_assert_eq!(s.from_clause.len(), 1);
        match s.from_clause[0].node.as_ref() {
            Some(NodeEnum::RangeVar(rv)) => {
                prop_assert_eq!(&rv.schemaname, &schema);
                prop_assert_eq!(&rv.relname, &name);
            }
            other => prop_assert!(false, "not a table: {other:?}"),
        }
    }

    /// Whatever the column is called, it stays one column reference.
    #[test]
    fn quoted_column_names_round_trip(name in identifier()) {
        let s = select(&format!("SELECT {} FROM t", ident(&name)));
        let Some(NodeEnum::ResTarget(target)) = s.target_list[0].node.as_ref() else { panic!() };
        let Some(NodeEnum::ColumnRef(col)) = target.val.as_ref().and_then(|v| v.node.as_ref()) else {
            panic!("{name}: not a column ref")
        };
        let Some(NodeEnum::String(part)) = col.fields[0].node.as_ref() else { panic!() };
        prop_assert_eq!(col.fields.len(), 1);
        prop_assert_eq!(&part.sval, &name);
    }

    /// Whatever the text, a quoted literal is that exact string constant.
    #[test]
    fn quoted_literals_round_trip(text in any::<String>().prop_filter("no NUL", |s| !s.contains('\0'))) {
        let s = select(&format!("SELECT {}", quote(&text)));
        let Some(NodeEnum::ResTarget(target)) = s.target_list[0].node.as_ref() else { panic!() };
        let Some(NodeEnum::AConst(c)) = target.val.as_ref().and_then(|v| v.node.as_ref()) else {
            panic!("not a constant")
        };
        let Some(pg_query::protobuf::a_const::Val::Sval(sval)) = c.val.as_ref() else { panic!("not a string") };
        prop_assert_eq!(&sval.sval, &text);
    }

    /// A keyset cursor value can't turn into anything but one comparison.
    #[test]
    fn cursor_values_stay_values(last in any::<String>().prop_filter("no NUL", |s| !s.contains('\0'))) {
        let mut key = Column::new("code", "text", ColumnKind::Text).primary_key();
        key.sql_type = "text".into();
        let q = TableQuery { page: Page::After(last), ..TableQuery::default() };
        let sql = q.page_sql(&TableRef::new("public", "t"), Some(&key));
        let s = select(&sql);
        prop_assert_eq!(s.from_clause.len(), 1);
        prop_assert!(s.larg.is_none() && s.rarg.is_none());
        prop_assert!(matches!(analyze(&sql), Ok(Analysis::Read { .. })), "{}", sql);
    }
}

/// SQL fragments an attacker (or a clumsy paste) would combine.
fn fragment() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "true", "1", "id", "plan", "'x'", "'it''s'", "=", ">", "<>", "AND", "OR", "NOT", "(", ")", "( ", " )",
        ";", "--", "/*", "*/", "UNION", "UNION ALL", "SELECT", "SELECT 1", "FROM", "FROM users", "WHERE",
        "ORDER BY 1", "LIMIT 1", "OFFSET 1", "FOR UPDATE", "GROUP BY 1", "HAVING", "INTO", "WITH",
        "DELETE FROM users", "UPDATE users SET plan = 'x'", "INSERT INTO users DEFAULT VALUES", "RETURNING id",
        "IN", "EXISTS", "$$", "$x$", "E'\\''", "\"", "\"id\"", ",", "*", "::text", "IS NULL", "LIKE '%'",
    ])
}

proptest! {
    #![proptest_config(cases(4096))]

    /// Fuzz `check_condition`: whatever it accepts, the grid query built
    /// around it is one plain read of the one table, nothing else.
    #[test]
    fn accepted_filters_keep_the_grid_query_plain(parts in prop::collection::vec(fragment(), 1..12)) {
        let condition = parts.join(" ");
        if check_condition(&condition).is_err() {
            return Ok(());
        }
        let mut key = Column::new("id", "int8", ColumnKind::Number).primary_key();
        key.sql_type = "bigint".into();
        let q = TableQuery { filters: vec![Filter::new("f", condition.clone())], page: Page::After("5".into()), ..TableQuery::default() };
        let sql = q.page_sql(&TableRef::new("public", "users"), Some(&key));
        let parsed = pg_query::parse(&sql, 0).unwrap_or_else(|e| panic!("accepted {condition:?} but the page query fails: {e}"));
        prop_assert_eq!(parsed.protobuf.stmts.len(), 1, "{}", sql);
        prop_assert!(parsed.dml_tables().is_empty(), "{}", sql);
        let s = select(&sql);
        prop_assert!(s.larg.is_none() && s.rarg.is_none(), "set operation: {}", sql);
        prop_assert_eq!(s.from_clause.len(), 1, "{}", sql);
        prop_assert!(matches!(s.from_clause[0].node.as_ref(), Some(NodeEnum::RangeVar(rv)) if rv.relname == "users"), "{}", sql);
        prop_assert!(s.limit_count.is_some() && s.locking_clause.is_empty() && s.into_clause.is_none(), "{}", sql);
        prop_assert!(matches!(analyze(&sql), Ok(Analysis::Read { .. })), "{}", sql);
    }
}
