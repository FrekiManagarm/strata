//! Apply against a real Postgres while "someone else" writes too.
//! Skipped unless `STRATA_TEST_DATABASE_URL` is set.

mod common;

use strata_core::changeset::ChangeSet;
use strata_core::query::TableQuery;
use strata_core::table::TableRef;
use strata_db::Db;

const S: &str = "strata_conc";

fn accounts() -> TableRef {
    TableRef::new(S, "accounts").on("live")
}

#[test]
fn concurrent_changes_are_never_overwritten() {
    let Some(p) = common::params() else { return eprintln!("STRATA_TEST_DATABASE_URL not set: skipping") };
    let db = Db::new().unwrap();
    let reset = || {
        common::fresh_schema(
            &p,
            S,
            "CREATE TABLE accounts (id int PRIMARY KEY, plan text NOT NULL, note text, seats int NOT NULL DEFAULT 1);
             INSERT INTO accounts VALUES (1, 'free', NULL, 1), (2, 'free', 'vip', 1), (3, 'pro', NULL, 5);",
        )
    };
    let load = || db.fetch_table(&p, &accounts(), &TableQuery::default()).unwrap();
    let plan_of = |id: i32| common::value(&p, &format!("SELECT plan FROM {S}.accounts WHERE id = {id}"));

    // ---- someone changed the same cell after we loaded it: refused, theirs kept
    reset();
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("1", [("plan".into(), Some("pro".into()))], &page.rows[0], &page.columns);
    common::exec(&p, &format!("UPDATE {S}.accounts SET plan = 'team' WHERE id = 1"));
    let err = db.apply(&p, &accounts(), &changes).unwrap_err().to_string();
    assert!(err.contains("changed"), "{err}");
    assert_eq!(plan_of(1).as_deref(), Some("team"), "their change survives");

    // ---- NULL old values compare correctly (IS NOT DISTINCT FROM)
    reset();
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("1", [("note".into(), Some("hello".into()))], &page.rows[0], &page.columns);
    assert_eq!(db.apply(&p, &accounts(), &changes).unwrap().counts(), (0, 1, 0), "NULL → value applies");
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("1", [("note".into(), None)], &page.rows[0], &page.columns);
    common::exec(&p, &format!("UPDATE {S}.accounts SET note = 'theirs' WHERE id = 1"));
    assert!(db.apply(&p, &accounts(), &changes).is_err(), "value changed under us");
    assert_eq!(common::value(&p, &format!("SELECT note FROM {S}.accounts WHERE id = 1")).as_deref(), Some("theirs"));

    // ---- a change to another column of the row doesn't block ours
    reset();
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("2", [("plan".into(), Some("pro".into()))], &page.rows[1], &page.columns);
    common::exec(&p, &format!("UPDATE {S}.accounts SET seats = 9 WHERE id = 2"));
    assert_eq!(db.apply(&p, &accounts(), &changes).unwrap().counts(), (0, 1, 0));
    assert_eq!(common::value(&p, &format!("SELECT plan || ',' || seats FROM {S}.accounts WHERE id = 2")).as_deref(), Some("pro,9"));

    // ---- one conflict rolls back the whole batch
    reset();
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("1", [("plan".into(), Some("team".into()))], &page.rows[0], &page.columns);
    changes.stage_row("3", [("plan".into(), Some("free".into()))], &page.rows[2], &page.columns);
    changes.toggle_delete("2");
    common::exec(&p, &format!("UPDATE {S}.accounts SET plan = 'enterprise' WHERE id = 3"));
    assert!(db.apply(&p, &accounts(), &changes).is_err());
    assert_eq!(plan_of(1).as_deref(), Some("free"), "row 1 rolled back");
    assert_eq!(common::value(&p, &format!("SELECT count(*) FROM {S}.accounts")).as_deref(), Some("3"), "row 2 not deleted");

    // ---- a row deleted meanwhile
    reset();
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("3", [("plan".into(), Some("free".into()))], &page.rows[2], &page.columns);
    common::exec(&p, &format!("DELETE FROM {S}.accounts WHERE id = 3"));
    assert!(db.apply(&p, &accounts(), &changes).is_err());

    // ---- and the happy path still works
    reset();
    let page = load();
    let mut changes = ChangeSet::default();
    changes.stage_row("1", [("plan".into(), Some("pro".into())), ("seats".into(), Some("3".into()))], &page.rows[0], &page.columns);
    changes.toggle_delete("2");
    assert_eq!(db.apply(&p, &accounts(), &changes).unwrap().counts(), (0, 1, 1));
    assert_eq!(common::value(&p, &format!("SELECT plan || ',' || seats FROM {S}.accounts WHERE id = 1")).as_deref(), Some("pro,3"));
}

/// Changes to several tables run in one transaction, and a conflict in
/// any of them is reported as such and writes nothing.
#[test]
fn changes_to_several_tables_apply_together_or_not_at_all() {
    let Some(p) = common::params() else { return eprintln!("STRATA_TEST_DATABASE_URL not set: skipping") };
    let db = Db::new().unwrap();
    let schema = "strata_conc_many";
    let reset = || {
        common::fresh_schema(
            &p,
            schema,
            "CREATE TABLE a (id int PRIMARY KEY, v text); CREATE TABLE b (id text PRIMARY KEY, v text);
             INSERT INTO a VALUES (1, 'x'), (2, 'y'); INSERT INTO b VALUES ('k', NULL);",
        )
    };
    let (a, b) = (TableRef::new(schema, "a").on("live"), TableRef::new(schema, "b").on("live"));
    let batch = || {
        let mut on_a = ChangeSet::default();
        on_a.stage_diff("1", [("v".into(), Some("x".into()), Some("x2".into()))]);
        on_a.toggle_delete("2");
        let mut on_b = ChangeSet::default();
        on_b.stage_diff("k", [("v".into(), None, Some("set".into()))]);
        vec![(a.clone(), on_a), (b.clone(), on_b)]
    };

    reset();
    common::exec(&p, &format!("UPDATE {schema}.b SET v = 'theirs'"));
    let err = db.apply_all(&p, &batch()).unwrap_err();
    assert!(matches!(err, strata_db::Error::Conflict(_)), "{err}");
    assert_eq!(common::value(&p, &format!("SELECT string_agg(v, ',' ORDER BY id) FROM {schema}.a")).as_deref(), Some("x,y"), "a untouched");

    reset();
    assert_eq!(db.apply_all(&p, &batch()).unwrap().counts(), (0, 2, 1));
    assert_eq!(common::value(&p, &format!("SELECT v FROM {schema}.a")).as_deref(), Some("x2"));
    assert_eq!(common::value(&p, &format!("SELECT v FROM {schema}.b")).as_deref(), Some("set"));
}

/// A long statement stops on request, and the session stays usable.
#[test]
fn a_running_statement_can_be_cancelled() {
    let Some(p) = common::params() else { return eprintln!("STRATA_TEST_DATABASE_URL not set: skipping") };
    let p = strata_db::ConnectParams { name: "cancel".into(), statement_timeout_secs: None, ..p };
    common::assert_cancels(&Db::new().unwrap(), &p);
}
