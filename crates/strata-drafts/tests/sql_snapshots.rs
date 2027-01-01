//! Snapshots of every statement Strata generates. A change in generated SQL
//! shows up as a reviewable diff in `tests/snapshots/`.
//!
//! Update after an intended change: `INSTA_UPDATE=always cargo test -p strata-drafts --test sql_snapshots`,
//! then review the `.snap` diff before committing.

use strata_core::changeset::ChangeSet;
use strata_core::query::{Filter, Page, Sort, TableQuery};
use strata_core::sql;
use strata_core::table::{Column, ColumnKind, Row, TableRef};
use strata_drafts::{Analysis, analyze, apply_statements};

fn columns() -> Vec<Column> {
    let col = |name: &str, ty: &str, sql_type: &str, kind: ColumnKind| {
        let mut c = Column::new(name, ty, kind).editable();
        c.sql_type = sql_type.into();
        c
    };
    let mut id = col("id", "int8", "bigint", ColumnKind::Number);
    id.primary_key = true;
    id.editable = false;
    vec![
        id,
        col("email", "text", "text", ColumnKind::Text),
        col("plan", "plan_t", "public.plan_t", ColumnKind::Enum(vec!["free".into(), "pro".into()])),
        col("metadata", "jsonb", "jsonb", ColumnKind::Json),
        col("Created At", "timestamptz", "timestamp with time zone", ColumnKind::Timestamp),
    ]
}

fn row(id: &str) -> Row {
    Row {
        values: vec![
            Some(id.into()),
            Some(format!("user{id}@example.com")),
            Some("free".into()),
            None,
            Some("2026-01-01 00:00:00+00".into()),
        ],
    }
}

#[test]
fn grid_queries() {
    let users = TableRef::new("public", "users");
    let odd = TableRef::new("Sales Team", "order");
    let cols = columns();
    let key = Some(&cols[0]);
    let filters = vec![Filter::new("a", "plan = 'pro' OR plan = 'team'"), Filter::new("b", "metadata ? 'source'")];
    let sort = |column: &str, descending: bool| Some(Sort { column: column.into(), descending });

    let cases: Vec<(&str, &TableRef, TableQuery, Option<&Column>)> = vec![
        ("first page, no sort", &users, TableQuery::default(), key),
        ("first page, filters", &users, TableQuery { filters: filters.clone(), ..TableQuery::default() }, key),
        ("keyset after 500", &users, TableQuery { page: Page::After("500".into()), ..TableQuery::default() }, key),
        (
            "keyset desc after 42, filters",
            &users,
            TableQuery { filters: filters.clone(), sort: sort("id", true), page: Page::After("42".into()), ..TableQuery::default() },
            key,
        ),
        ("offset, sort on another column", &users, TableQuery { sort: sort("Created At", true), page: Page::Offset(1000), ..TableQuery::default() }, key),
        ("no primary key", &users, TableQuery { page: Page::Offset(500), ..TableQuery::default() }, None),
        ("odd names", &odd, TableQuery { sort: sort("user", false), ..TableQuery::default() }, None),
    ];
    let mut out = String::new();
    for (name, table, q, key) in cases {
        out.push_str(&format!("-- {name}\n-- shown: {}\n{}\n\n", q.to_sql(table), q.page_sql(table, key)));
    }
    insta::assert_snapshot!(out);
}

#[test]
fn apply_dialog_and_apply_statements() {
    let table = TableRef::new("public", "users");
    let cols = columns();
    let mut changes = ChangeSet::default();
    changes.stage_row(
        "7",
        [
            ("plan".to_string(), Some("pro".to_string())),
            ("metadata".to_string(), Some(r#"{"source": "ads", "it's": true}"#.to_string())),
            ("Created At".to_string(), None),
        ],
        &row("7"),
        &cols,
    );
    changes.stage_row("8", [("email".to_string(), Some("o'brien@example.com".to_string()))], &row("8"), &cols);
    changes.toggle_delete("9");
    changes.toggle_delete("10");

    let shown = sql::transaction(&changes.to_sql(&table, &cols, &cols[0]));
    let run: Vec<String> = apply_statements(&table, &cols, &changes)
        .unwrap()
        .into_iter()
        .map(|s| format!("{}\n  params: {:?}  (key {})", s.sql, s.params, s.key))
        .collect();
    insta::assert_snapshot!(format!("-- shown in the Apply dialog\n{shown}\n\n-- run by Apply\n{}", run.join("\n")));
}

#[test]
fn new_rows() {
    let table = TableRef::new("Sales Team", "order");
    let cols = columns();
    let mut changes = ChangeSet::default();
    changes.add_row(Default::default());
    changes.add_row(
        [
            ("plan".to_string(), Some("pro".to_string())),
            ("Created At".to_string(), None),
            ("email".to_string(), Some("o'brien@example.com".to_string())),
            ("metadata".to_string(), Some(r#"{"a": 1}"#.to_string())),
        ]
        .into(),
    );
    changes.toggle_delete("9");
    changes.stage_row("8", [("plan".to_string(), Some("pro".to_string()))], &row("8"), &cols);

    let shown = sql::transaction(&changes.to_sql(&table, &cols, &cols[0]));
    let run: Vec<String> = apply_statements(&table, &cols, &changes)
        .unwrap()
        .into_iter()
        .map(|s| format!("{:?}: {}\n  params: {:?}", s.kind, s.sql, s.params))
        .collect();
    assert!(!run.concat().contains("new-"), "a provisional key never reaches SQL");
    insta::assert_snapshot!(format!("-- shown in the Apply dialog\n{shown}\n\n-- run by Apply\n{}", run.join("\n")));

    // A provisional key in an update, a column that is gone, or one Postgres computes.
    let mut update = ChangeSet::default();
    let key = changes.new_rows()[0].key.clone();
    update.stage_diff(&key, [("plan".to_string(), None, Some("pro".to_string()))]);
    assert!(apply_statements(&table, &cols, &update).unwrap_err().contains("isn't stored yet"));
    let mut gone = ChangeSet::default();
    gone.add_row([("dropped".to_string(), None)].into());
    assert!(apply_statements(&table, &cols, &gone).unwrap_err().contains("no column dropped"));
    let mut computed = cols.clone();
    computed.iter_mut().find(|c| c.name == "email").unwrap().generated = true;
    assert!(apply_statements(&table, &computed, &changes).unwrap_err().contains("computes email"));
}

#[test]
fn console_write_previews() {
    let writes = [
        "UPDATE users SET plan = 'free' WHERE email LIKE 'test%'",
        "update public.users set plan = 'pro', mrr_cents = mrr_cents * 2 where id in (1, 2, 3);",
        "UPDATE users u SET plan = o.plan FROM orgs o WHERE u.org_id = o.id AND o.name = 'Acme'",
        "DELETE FROM users WHERE last_seen_at < now() - interval '1 year'",
        r#"DELETE FROM "Sales Team"."order" WHERE "user" IS NULL"#,
        "DELETE FROM users USING bans WHERE users.id = bans.user_id",
    ];
    let mut out = String::new();
    for sql in writes {
        match analyze(sql).unwrap() {
            Analysis::Write(plan) => out.push_str(&format!(
                "-- {sql}\n-- {:?} on {} setting {:?}\n{}\n\n",
                plan.kind, plan.relation, plan.set_columns, plan.preview_sql
            )),
            other => panic!("{sql}: expected a write, got {other:?}"),
        }
    }
    insta::assert_snapshot!(out);
}
