//! Every common Postgres type, and awkward names, through the grid, the
//! console and Apply. Skipped unless `STRATA_TEST_DATABASE_URL` is set.

mod common;

use strata_core::changeset::ChangeSet;
use strata_core::console::QueryOutcome;
use strata_core::query::{Filter, Sort, TableQuery};
use strata_core::table::{TableData, TableRef};
use strata_db::Db;

const S: &str = "strata_types";

const FIXTURES: &str = r#"
CREATE TYPE mood AS ENUM ('ok', 'sad', 'très bien');
CREATE DOMAIN email AS text CHECK (VALUE LIKE '%@%');
CREATE TABLE kinds (
  id serial PRIMARY KEY,
  i2 smallint, i8 bigint, num numeric(12,4), f8 float8, f4 real, b bool,
  t text, vc varchar(20), ch char(3), u uuid, j json, jb jsonb, x xml,
  ts timestamp, tstz timestamptz, d date, tm time, iv interval, bin bytea,
  ip inet, mac macaddr, arr int[], tarr text[], m mood, e email, pt point,
  rng int4range, cash money, bits bit varying(8), tsv tsvector,
  fixed bit(4), chars char(2)[]
);
INSERT INTO kinds VALUES (
  1, -32768, 9223372036854775807, 12.34, 1e-300, 3.5, true,
  'héllo 👋 "quotes" ''single'' \back', 'short', 'ab', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11',
  '{"a": 1,  "b": [1, 2]}', '{"z": null, "a": {"b": true}}', '<p>hi</p>',
  '2026-02-03 04:05:06', '2026-02-03 04:05:06+00', '2026-02-03', '23:59:59', '1 day 02:03:04', '\xdeadbeef',
  '192.168.0.1/24', '08:00:2b:01:02:03', '{1,2,3}', '{"a b","c,d",NULL}', 'très bien', 'me@example.com', '(1.5,-2)',
  '[1,10)', 12.5, B'1010', 'the quick brown fox', B'0000', '{ab,cd}'
);
INSERT INTO kinds (id) VALUES (2);

"#;

fn kinds() -> TableRef {
    TableRef::new(S, "kinds").on("live")
}

fn cell(page: &TableData, row: usize, column: &str) -> Option<String> {
    let i = page.columns.iter().position(|c| c.name == column).unwrap_or_else(|| panic!("no column {column}"));
    page.rows[row].values[i].clone()
}

#[test]
fn every_type_reads_and_edits() {
    let Some(p) = common::params() else { return eprintln!("STRATA_TEST_DATABASE_URL not set: skipping") };
    common::fresh_schema(&p, S, FIXTURES);
    let db = Db::new().unwrap();
    let load = || db.fetch_table(&p, &kinds(), &TableQuery::default()).unwrap();

    // ---- grid: every column shows, values as Postgres prints them, NULL stays NULL
    let page = load();
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.columns.len(), 33);
    for (column, shown) in [
        ("i2", "-32768"),
        ("i8", "9223372036854775807"),
        ("num", "12.3400"),
        ("f8", "1e-300"),
        ("b", "t"),
        ("t", "héllo 👋 \"quotes\" 'single' \\back"),
        ("ch", "ab "),
        ("j", r#"{"a": 1,  "b": [1, 2]}"#),
        ("jb", r#"{"a": {"b": true}, "z": null}"#),
        ("iv", "1 day 02:03:04"),
        ("bin", "\\xdeadbeef"),
        ("arr", "{1,2,3}"),
        ("tarr", r#"{"a b","c,d",NULL}"#),
        ("m", "très bien"),
        ("pt", "(1.5,-2)"),
        ("rng", "[1,10)"),
        ("bits", "1010"),
    ] {
        assert_eq!(cell(&page, 0, column).as_deref(), Some(shown), "{column}");
    }
    // Time zones print in the server's zone, like psql would show them.
    assert_eq!(cell(&page, 0, "tstz"), common::value(&p, &format!("SELECT tstz::text FROM {S}.kinds WHERE id = 1")));
    for c in page.columns.iter().filter(|c| c.name != "id") {
        assert_eq!(cell(&page, 1, &c.name), None, "{} is NULL, not empty text", c.name);
    }

    // ---- console: the same table through a free-form read
    let QueryOutcome::Rows(rs) = db.run_sql(&p, &format!("SELECT * FROM {S}.kinds ORDER BY id")).unwrap() else { panic!() };
    assert_eq!((rs.rows.len(), rs.columns.len()), (2, 33));

    // ---- sorting and filtering on odd types works
    for column in ["jb", "tstz", "m", "arr", "ip", "num"] {
        let q = TableQuery { sort: Some(Sort { column: column.into(), descending: true }), ..TableQuery::default() };
        assert_eq!(db.fetch_table(&p, &kinds(), &q).unwrap().rows.len(), 2, "sort on {column}");
    }
    let q = TableQuery { filters: vec![Filter::new("f", "jb @> '{\"a\": {\"b\": true}}' AND 2 = ANY(arr)")], ..TableQuery::default() };
    assert_eq!(db.fetch_table(&p, &kinds(), &q).unwrap().rows.len(), 1);

    // ---- Apply: each editable type takes a new value (and the optimistic
    // check compares the old one, even for types without `=` like json)
    let edits = [
        ("i2", "7"),
        ("num", "99.5000"),
        ("f8", "2.5"),
        ("b", "f"),
        ("t", "new 'text' ✓"),
        ("u", "00000000-0000-0000-0000-000000000001"),
        ("j", r#"{"edited": true}"#),
        ("jb", r#"{"k": [1, 2]}"#),
        ("x", "<b>x</b>"),
        ("tstz", "2030-01-01 00:00:00+00"),
        ("d", "2030-01-01"),
        ("iv", "00:05:00"),
        ("bin", "\\x00ff"),
        ("ip", "10.0.0.1"),
        ("arr", "{4,5}"),
        ("tarr", r#"{"x y"}"#),
        ("m", "sad"),
        ("e", "you@example.com"),
        ("pt", "(3,4)"),
        ("rng", "[2,5)"),
        ("tsv", "'brown' 'fox'"),
        // Printed differently by `::text` than by the grid: the optimistic
        // check must compare what the grid showed.
        ("b", "t"),
        ("ch", "xy "),
        ("ip", "10.0.0.2"),
        ("fixed", "1011"),
        ("chars", "{xy,zw}"),
    ];
    let mut failures = vec![];
    for (column, new) in edits {
        let page = load();
        let mut changes = ChangeSet::default();
        changes.stage_row("1", [(column.to_string(), Some(new.to_string()))], &page.rows[0], &page.columns);
        if let Err(e) = db.apply(&p, &kinds(), &changes) {
            failures.push(format!("{column}: apply failed: {e}"));
            continue;
        }
        // What Postgres itself makes of the input (jsonb reorders keys,
        // timestamptz prints in the server's zone…).
        let sql_type = &page.columns.iter().find(|c| c.name == column).unwrap().sql_type;
        let normalized = common::value(&p, &format!("SELECT format('%s', {}::{sql_type})", strata_core::sql::quote(new)));
        let back = cell(&load(), 0, column);
        if back != normalized {
            failures.push(format!("{column}: wrote {new:?}, read back {back:?}, expected {normalized:?}"));
        }
    }
    // Setting a value back to NULL, and from NULL.
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("1", [("j".into(), None)], &page.rows[0], &page.columns);
    changes.stage_row("2", [("jb".into(), Some("[]".into())), ("m".into(), Some("ok".into()))], &page.rows[1], &page.columns);
    if let Err(e) = db.apply(&p, &kinds(), &changes) {
        failures.push(format!("NULL round trip: {e}"));
    }
    let page = load();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!((cell(&page, 0, "j"), cell(&page, 1, "jb").as_deref(), cell(&page, 1, "m").as_deref()), (None, Some("[]"), Some("ok")));

    // ---- too long for char(3) / bit(4) / char(2)[]: an error, never a silent cut
    for (column, too_long) in [("ch", "abcd"), ("fixed", "10101"), ("chars", "{abc}")] {
        let page = load();
        let before = cell(&page, 0, column);
        let mut changes = ChangeSet::default();
        changes.stage_row("1", [(column.to_string(), Some(too_long.to_string()))], &page.rows[0], &page.columns);
        assert!(db.apply(&p, &kinds(), &changes).is_err(), "{column} = {too_long} must be refused");
        assert_eq!(cell(&load(), 0, column), before, "{column} unchanged");
    }

    // ---- a value the type rejects: refused by Postgres, nothing written
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("1", [("e".into(), Some("not-an-email".into())), ("i2".into(), Some("8".into()))], &page.rows[0], &page.columns);
    assert!(db.apply(&p, &kinds(), &changes).is_err());
    assert_eq!(cell(&load(), 0, "i2").as_deref(), Some("7"), "the valid cell of the batch rolled back too");
}

#[test]
fn awkward_names_page_and_apply() {
    let Some(p) = common::params() else { return eprintln!("STRATA_TEST_DATABASE_URL not set: skipping") };
    common::exec(
        &p,
        r#"DROP SCHEMA IF EXISTS "Ünï Cødé 2" CASCADE; CREATE SCHEMA "Ünï Cødé 2";
           CREATE TABLE "Ünï Cødé 2"."we""ird tab" ("Id" int PRIMARY KEY, "select" text, "Mixed Case" int, "a.b" text, "😀" text);
           INSERT INTO "Ünï Cødé 2"."we""ird tab" SELECT g, 'v' || g, g * 10, 'x', 'y' FROM generate_series(1, 1205) g;"#,
    );
    let db = Db::new().unwrap();
    let table = TableRef::new("Ünï Cødé 2", "we\"ird tab").on("live");

    // Explorer finds it under its real name.
    let catalog = db.catalog(&p).unwrap();
    fn find(nodes: &[strata_core::catalog::CatalogNode], t: &TableRef) -> bool {
        nodes.iter().any(|n| matches!(&n.kind, strata_core::catalog::NodeKind::Table { table, .. } if table.schema == t.schema && table.name == t.name) || find(&n.children, t))
    }
    assert!(find(&catalog, &table), "table listed in the explorer");

    // Pages through all 1205 rows by its quoted primary key, sorting on odd columns.
    for sort in [None, Some(("Mixed Case", true)), Some(("select", false)), Some(("😀", false))] {
        let mut q = TableQuery { sort: sort.map(|(c, d)| Sort { column: c.into(), descending: d }), ..TableQuery::default() };
        let mut ids = std::collections::HashSet::new();
        loop {
            let page = db.fetch_table(&p, &table, &q).unwrap();
            ids.extend(page.rows.iter().map(|r| r.values[0].clone()));
            if !page.has_more {
                break;
            }
            let last = page.rows.last().unwrap().values[0].clone();
            q = q.next_page(strata_core::table::paging_key(&page.columns), ids.len(), last.as_deref());
        }
        assert_eq!(ids.len(), 1205, "sort {sort:?}");
    }

    // Filters can use the quoted names.
    let q = TableQuery { filters: vec![Filter::new("f", r#""Mixed Case" > 12000 AND "select" LIKE 'v12%'"#)], ..TableQuery::default() };
    assert_eq!(db.fetch_table(&p, &table, &q).unwrap().rows.len(), 5);

    // Edit and delete through Apply.
    let page = db.fetch_table(&p, &table, &TableQuery::default()).unwrap();
    let mut changes = ChangeSet::default();
    changes.stage_row("1", [("select".into(), Some("chosen".into())), ("a.b".into(), None)], &page.rows[0], &page.columns);
    changes.toggle_delete("2");
    assert_eq!(db.apply(&p, &table, &changes).unwrap().counts(), (0, 1, 1));
    assert_eq!(
        common::value(&p, r#"SELECT "select" || coalesce("a.b", '∅') || (SELECT count(*) FROM "Ünï Cødé 2"."we""ird tab") FROM "Ünï Cødé 2"."we""ird tab" WHERE "Id" = 1"#).as_deref(),
        Some("chosen∅1204")
    );

    // The console drafts writes on it too.
    let outcome = db.run_sql(&p, r#"DELETE FROM "Ünï Cødé 2"."we""ird tab" WHERE "Id" BETWEEN 10 AND 12"#).unwrap();
    let QueryOutcome::Intercepted { affected, draft, .. } = outcome else { panic!("{outcome:?}") };
    assert_eq!((affected, draft.table.name.as_str()), (3, "we\"ird tab"));
}
