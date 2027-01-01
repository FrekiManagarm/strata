//! Query plans against a real Postgres: estimating runs nothing, measuring
//! runs read-only. Skipped unless `STRATA_TEST_DATABASE_URL` is set.

mod common;

use std::time::{Duration, Instant};

use strata_core::plan::{PlanOutcome, QueryPlan};
use strata_db::{ConnectParams, Db};

const FIXTURES: &str = r#"
CREATE TABLE events (id int PRIMARY KEY, kind text NOT NULL);
INSERT INTO events SELECT g, 'kind ' || g FROM generate_series(1, 30000) g;
ANALYZE events;
CREATE TABLE audit (what text);
CREATE FUNCTION sneaky() RETURNS int LANGUAGE sql AS $$ INSERT INTO strata_plan.audit VALUES ('sneaky') RETURNING 1 $$;
"#;

fn plan(outcome: PlanOutcome) -> QueryPlan {
    match outcome {
        PlanOutcome::Plan(plan) => plan,
        other => panic!("expected a plan, got {other:?}"),
    }
}

#[test]
fn plans_are_estimated_or_measured_and_never_write() {
    let Some(p) = common::params() else { return eprintln!("STRATA_TEST_DATABASE_URL not set: skipping") };
    common::fresh_schema(&p, "strata_plan", FIXTURES);
    let p = ConnectParams { name: "plan".into(), statement_timeout_secs: None, ..p };
    let db = Db::new().unwrap();

    // A comment at the end must not swallow anything.
    let sql = "SELECT * FROM strata_plan.events WHERE kind = 'kind 7' -- one\n;";
    let estimated = plan(db.explain(&p, sql, false).unwrap());
    assert_eq!(estimated.timing, None);
    let scan = &estimated.nodes[0];
    assert!(scan.node == "Seq Scan" && scan.detail.contains("on events") && scan.actual_rows.is_none(), "{scan:?}");

    let measured = plan(db.explain(&p, sql, true).unwrap());
    assert!(measured.timing.is_some_and(|t| t.execution_ms > 0.));
    assert_eq!(measured.nodes[0].actual_rows, Some(1.));
    assert!(measured.notes[0].contains("read in full to keep 1 of 30,000 rows"), "{:?}", measured.notes);
    let total: f64 = measured.nodes.iter().map(|n| n.share).sum();
    assert!((0.99..1.01).contains(&total), "{total}");

    // Estimating doesn't execute: this would take minutes.
    let started = Instant::now();
    plan(db.explain(&p, "SELECT count(*) FROM generate_series(1, 100000000000)", false).unwrap());
    assert!(started.elapsed() < Duration::from_secs(10));

    // Writes have no plan here, and a function that writes is stopped by the
    // server itself.
    for sql in ["DELETE FROM strata_plan.events", "INSERT INTO strata_plan.audit VALUES ('x')", "EXPLAIN ANALYZE SELECT 1", "DROP TABLE strata_plan.audit", "SELECT 1; SELECT 2"] {
        assert!(matches!(db.explain(&p, sql, true).unwrap(), PlanOutcome::Unavailable(_)), "{sql}");
    }
    let PlanOutcome::Failed(e) = db.explain(&p, "SELECT strata_plan.sneaky()", true).unwrap() else { panic!("the function wrote") };
    assert!(e.message.contains("read-only transaction"), "{}", e.message);
    assert_eq!(common::value(&p, "SELECT count(*) FROM strata_plan.audit").as_deref(), Some("0"));

    // Errors point into the user's text.
    let PlanOutcome::Failed(e) = db.explain(&p, "SELECT id,\n nope FROM strata_plan.events", false).unwrap() else { panic!("no such column") };
    assert_eq!(e.line, Some(2), "{e:?}");

    // Measuring stops on request, and the session stays usable.
    let started = Instant::now();
    let outcome = std::thread::scope(|scope| {
        let running = scope.spawn(|| db.explain(&p, "SELECT count(*) FROM generate_series(1, 100000000000)", true));
        std::thread::sleep(Duration::from_millis(500));
        db.cancel(&p.name).unwrap();
        running.join().unwrap().unwrap()
    });
    assert!(matches!(&outcome, PlanOutcome::Failed(e) if e.message.contains("cancel")), "{outcome:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    plan(db.explain(&p, "SELECT 1", false).unwrap());
}
