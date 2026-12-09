//! Shared setup for the tests that need a real Postgres.
//!
//! They are skipped unless `STRATA_TEST_DATABASE_URL` is set (see
//! `scripts/test-all.sh`, which starts a throwaway server). Each test file
//! works in its own schema so the files can run in parallel.
#![allow(dead_code)]

use strata_core::connection::{SslMode, parse_url};
use strata_db::{ConnectParams, Secret};

/// Connection to the test database, or `None` to skip.
pub fn params() -> Option<ConnectParams> {
    let url = std::env::var("STRATA_TEST_DATABASE_URL").ok()?;
    let p = parse_url(&url).expect("STRATA_TEST_DATABASE_URL is not a postgres:// URL");
    let ssl_mode = p.ssl_mode.unwrap_or(SslMode::default_for(&p.host));
    Some(ConnectParams {
        ssl_mode,
        name: "live".into(),
        host: p.host,
        port: p.port.parse().unwrap(),
        database: p.database,
        user: p.user,
        password: Secret::Plain(p.password),
        statement_timeout_secs: Some(30),
        ssh: None,
    })
}

/// Run `sql` over a plain, writable connection (fixtures, out-of-band
/// changes made "by someone else").
pub fn exec(p: &ConnectParams, sql: &str) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let Secret::Plain(password) = &p.password else { unreachable!() };
        let config = format!("host={} port={} dbname={} user={} password={password}", p.host, p.port, p.database, p.user);
        let (client, conn) = tokio_postgres::connect(&config, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(conn);
        client.batch_execute(sql).await.unwrap_or_else(|e| panic!("{sql}\n{e}"));
    });
}

/// The single value `sql` returns, as text.
pub fn value(p: &ConnectParams, sql: &str) -> Option<String> {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let Secret::Plain(password) = &p.password else { unreachable!() };
        let config = format!("host={} port={} dbname={} user={} password={password}", p.host, p.port, p.database, p.user);
        let (client, conn) = tokio_postgres::connect(&config, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(conn);
        let rows = client.simple_query(sql).await.unwrap_or_else(|e| panic!("{sql}\n{e}"));
        rows.into_iter().find_map(|m| match m {
            tokio_postgres::SimpleQueryMessage::Row(r) => Some(r.get(0).map(String::from)),
            _ => None,
        })?
    })
}

/// Drop and recreate `schema`, then run `fixtures` inside it.
pub fn fresh_schema(p: &ConnectParams, schema: &str, fixtures: &str) {
    exec(p, &format!("DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; SET search_path = {schema}; {fixtures}"));
}
