//! The safety rules, checked against a real Postgres: nothing writes unless
//! it goes through Apply, and the server (not only Strata) enforces it.
//! Skipped unless `STRATA_TEST_DATABASE_URL` is set.

mod common;

use std::time::{Duration, Instant};

use strata_core::changeset::ChangeSet;
use strata_core::console::QueryOutcome;
use strata_core::query::{Filter, Page, TableQuery};
use strata_core::table::{ReadOnly, TableRef};
use strata_db::Db;

const S: &str = "strata_sec";

const FIXTURES: &str = r#"
CREATE TABLE items (id int PRIMARY KEY, name text NOT NULL);
INSERT INTO items SELECT g, 'item ' || g FROM generate_series(1, 6000) g;
CREATE TABLE audit (at timestamptz DEFAULT now(), what text);
CREATE SEQUENCE ticket;
CREATE TABLE nokey (a int, b text);
INSERT INTO nokey VALUES (1, 'x'), (2, 'y');
CREATE TABLE pairs (a int, b int, note text, PRIMARY KEY (a, b));
INSERT INTO pairs VALUES (1, 1, 'x'), (1, 2, 'y');
CREATE TABLE codes (code text PRIMARY KEY);
INSERT INTO codes VALUES ('a'), ('b'), ('c');
CREATE FUNCTION sneaky() RETURNS int LANGUAGE sql AS $$ INSERT INTO strata_sec.audit (what) VALUES ('sneaky') RETURNING 1 $$;
"#;

fn items() -> TableRef {
    TableRef::new(S, "items").on("live")
}

fn failed(outcome: QueryOutcome) -> String {
    match outcome {
        QueryOutcome::Failed(e) => e.message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[test]
fn nothing_writes_outside_apply() {
    let Some(p) = common::params() else { return eprintln!("STRATA_TEST_DATABASE_URL not set: skipping") };
    common::fresh_schema(&p, S, FIXTURES);
    let db = Db::new().unwrap();
    let audit = || common::value(&p, &format!("SELECT count(*) FROM {S}.audit")).unwrap();
    let count = || common::value(&p, &format!("SELECT count(*) FROM {S}.items")).unwrap();

    // ---- the session itself is read-only
    let QueryOutcome::Rows(rs) = db.run_sql(&p, "SHOW default_transaction_read_only").unwrap() else { panic!() };
    assert_eq!(rs.rows[0].values[0].as_deref(), Some("on"));

    // ---- a SELECT that writes through a function: blocked by Postgres
    let msg = failed(db.run_sql(&p, &format!("SELECT {S}.sneaky()")).unwrap());
    assert!(msg.contains("read-only"), "{msg}");
    assert!(failed(db.run_sql(&p, &format!("SELECT nextval('{S}.ticket')")).unwrap()).contains("read-only"));
    // Flipping the transaction to read-write from inside: refused.
    assert!(matches!(
        db.run_sql(&p, "SELECT set_config('transaction_read_only', 'off', true)").unwrap(),
        QueryOutcome::Failed(_)
    ));
    // The same function in a grid filter: refused too.
    let q = TableQuery { filters: vec![Filter::new("f", format!("{S}.sneaky() = 1"))], ..TableQuery::default() };
    assert!(db.fetch_table(&p, &items(), &q).is_err());
    assert_eq!(audit(), "0", "no function call wrote anything");

    // ---- statements Strata refuses before they reach the server
    for sql in [
        format!("DROP TABLE {S}.items"),
        format!("TRUNCATE {S}.items"),
        format!("INSERT INTO {S}.audit (what) VALUES ('x') RETURNING *"),
        "VALUES (pg_terminate_backend(pg_backend_pid()))".into(),
        "SELECT ARRAY[pg_sleep(0)]".into(),
        "SELECT query_to_xml('select pg_terminate_backend(pg_backend_pid())', true, false, '')".into(),
        format!("INSERT INTO {S}.items VALUES (9999, pg_sleep(0)::text)"),
        format!("UPDATE {S}.items SET name = 'x'"),
        format!("DELETE FROM {S}.items"),
        "SET default_transaction_read_only = off".into(),
        format!("COPY {S}.items TO STDOUT"),
        format!("DO $$ BEGIN PERFORM {S}.sneaky(); END $$"),
        format!("SELECT 1; DELETE FROM {S}.items"),
        format!("WITH d AS (DELETE FROM {S}.items WHERE id = 1 RETURNING *) SELECT * FROM d"),
    ] {
        let msg = failed(db.run_sql(&p, &sql).unwrap());
        assert!(msg.contains("Nothing was run"), "{sql}: {msg}");
    }
    assert_eq!((count(), audit()), ("6000".into(), "0".into()));

    // ---- an INSERT computes its values in a read-only transaction
    let msg = failed(db.run_sql(&p, &format!("INSERT INTO {S}.items VALUES ({S}.sneaky(), 'x')")).unwrap());
    assert!(msg.contains("read-only"), "{msg}");
    assert_eq!((count(), audit()), ("6000".into(), "0".into()));

    // ---- a write becomes a draft: nothing changes until Apply
    let outcome = db.run_sql(&p, &format!("UPDATE {S}.items SET name = 'renamed' WHERE id <= 10")).unwrap();
    let QueryOutcome::Intercepted { affected, .. } = outcome else { panic!("{outcome:?}") };
    assert_eq!(affected, 10);
    assert_eq!(common::value(&p, &format!("SELECT count(*) FROM {S}.items WHERE name = 'renamed'")).as_deref(), Some("0"));

    // ---- too many rows to review as a draft: refused
    let msg = failed(db.run_sql(&p, &format!("DELETE FROM {S}.items WHERE id > 0")).unwrap());
    assert!(msg.contains("too many"), "{msg}");
    assert_eq!(count(), "6000");

    // ---- no primary key: no drafts, no Apply
    let msg = failed(db.run_sql(&p, &format!("DELETE FROM {S}.nokey WHERE a = 1")).unwrap());
    assert!(msg.contains("primary key"), "{msg}");
    let nokey = TableRef::new(S, "nokey").on("live");
    let page = db.fetch_table(&p, &nokey, &TableQuery::default()).unwrap();
    assert!(page.columns.iter().all(|c| !c.primary_key), "no key column made up (never ctid)");
    assert_eq!(page.read_only_reason(), Some(ReadOnly::NoPrimaryKey));
    let mut changes = ChangeSet::default();
    changes.toggle_delete("1");
    assert!(db.apply(&p, &nokey, &changes).is_err());
    assert_eq!(common::value(&p, &format!("SELECT count(*) FROM {S}.nokey")).as_deref(), Some("2"));

    // ---- composite key: read-only in the grid, and Apply never targets
    // rows by the first key column alone (`a = 1` matches both rows)
    let pairs = TableRef::new(S, "pairs").on("live");
    let page = db.fetch_table(&p, &pairs, &TableQuery::default()).unwrap();
    assert_eq!(page.read_only_reason(), Some(ReadOnly::CompositeKey));
    assert_ne!(page.key_at(0), page.key_at(1));
    let mut changes = ChangeSet::default();
    changes.toggle_delete("1");
    let err = format!("{:#}", db.apply(&p, &pairs, &changes).unwrap_err());
    assert!(err.contains("composite"), "{err}");
    assert_eq!(common::value(&p, &format!("SELECT count(*) FROM {S}.pairs")).as_deref(), Some("2"));
}

#[test]
fn hostile_inputs_stay_inert() {
    let Some(p) = common::params() else { return eprintln!("STRATA_TEST_DATABASE_URL not set: skipping") };
    // Wait for the other test of this file to create the schema.
    let deadline = Instant::now() + Duration::from_secs(20);
    while common::value(&p, &format!("SELECT count(*)::text FROM pg_tables WHERE schemaname = '{S}' AND tablename = 'codes'")).as_deref()
        != Some("1")
    {
        assert!(Instant::now() < deadline, "fixtures never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(300));
    let db = Db::new().unwrap();

    // ---- a cursor value is a value: wrong type → error, quotes → no match
    let q = TableQuery { page: Page::After("1' OR '1'='1".into()), ..TableQuery::default() };
    assert!(db.fetch_table(&p, &items(), &q).is_err(), "not a valid integer");
    let codes = TableRef::new(S, "codes").on("live");
    let q = TableQuery { page: Page::After("a' OR '1'='1".into()), ..TableQuery::default() };
    let page = db.fetch_table(&p, &codes, &q).unwrap();
    let after: Vec<_> = page.rows.iter().map(|r| r.values[0].clone().unwrap()).collect();
    assert_eq!(after, ["b", "c"], "compared as a plain string");

    // ---- a table name that tries to break out is just a missing table
    let evil = TableRef::new(S, "items\"; DROP TABLE strata_sec.items; --").on("live");
    assert!(db.fetch_table(&p, &evil, &TableQuery::default()).is_err());
    assert_eq!(common::value(&p, &format!("SELECT count(*) FROM {S}.items")).as_deref(), Some("6000"));

    // ---- statement_timeout is enforced by the server
    let mut slow = p.clone();
    slow.name = "slow".into();
    slow.statement_timeout_secs = Some(1);
    let started = Instant::now();
    let outcome = db.run_sql(&slow, "SELECT count(*) FROM generate_series(1, 10000000000)").unwrap();
    assert!(failed(outcome).contains("timeout"), "cancelled by statement_timeout");
    assert!(started.elapsed() < Duration::from_secs(5), "took {:?}", started.elapsed());

    // ---- functions acting outside the transaction never reach the server
    let started = Instant::now();
    let outcome = db.run_sql(&p, "SELECT pg_sleep(10)").unwrap();
    assert!(failed(outcome).contains("outside the read-only transaction"));
    assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
    let outcome = db.run_sql(&p, "SELECT pg_terminate_backend(pg_backend_pid())").unwrap();
    assert!(failed(outcome).contains("pg_terminate_backend"));

    // ---- the console shows at most 1000 rows
    let QueryOutcome::Rows(rs) = db.run_sql(&p, &format!("SELECT * FROM {S}.items")).unwrap() else { panic!() };
    assert_eq!(rs.rows.len(), 1000);
}
