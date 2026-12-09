//! Opening sessions: TLS, timeouts and the read-only default.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::ClientConfig;
use rustls_platform_verifier::ConfigVerifierExt;
use strata_core::connection::{ServerInfo, SslMode};
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::{CancelToken, Client, Config};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::tunnel::{Tunnel, TunnelStream};
use crate::{ConnectParams, Error, Result};

/// Stops the statement a session is running, from outside the session
/// (Postgres's cancel request, over a connection of its own).
pub struct Canceller {
    token: CancelToken,
    /// The session's tunnel: the cancel request goes through it too.
    tunnel: Option<Arc<Tunnel>>,
    host: String,
    port: u16,
}

impl Canceller {
    pub async fn cancel(&self) -> Result<()> {
        let mut tls = MakeRustlsConnect::new(ClientConfig::with_platform_verifier()?);
        match &self.tunnel {
            None => self.token.cancel_query(tls).await?,
            Some(tunnel) => {
                let stream: TunnelStream = tunnel.stream(&self.host, self.port).await?;
                let tls = <MakeRustlsConnect as MakeTlsConnect<TunnelStream>>::make_tls_connect(&mut tls, &self.host)
                    .map_err(|e| Error::Refused(format!("invalid host name {}: {e}", self.host)))?;
                self.token.cancel_query_raw(stream, tls).await?;
            }
        }
        Ok(())
    }
}

/// Open a session, through the SSH tunnel when there is one. TLS follows
/// `params.ssl_mode`; certificates are always checked against the system
/// trust store, with the host name.
pub async fn connect(params: &ConnectParams, password: &str) -> Result<(Client, Canceller)> {
    let mut config = Config::new();
    config
        .host(&params.host)
        .port(params.port)
        .dbname(&params.database)
        .user(&params.user)
        .password(password)
        .application_name("strata")
        .connect_timeout(Duration::from_secs(8))
        .ssl_mode(match params.ssl_mode {
            SslMode::Disable => tokio_postgres::config::SslMode::Disable,
            SslMode::Prefer => tokio_postgres::config::SslMode::Prefer,
            SslMode::Require => tokio_postgres::config::SslMode::Require,
        });
    let mut tls = MakeRustlsConnect::new(ClientConfig::with_platform_verifier()?);
    let name = params.name.clone();
    // The connection object does the actual I/O; it lives on the runtime
    // until the client is dropped or the server goes away, and the tunnel
    // with it.
    let (client, tunnel) = match &params.ssh {
        None => {
            let (client, connection) = config.connect(tls).await?;
            tokio::spawn(async move {
                if let Err(e) = connection.await {
                    tracing::warn!(connection = %name, "session closed: {e}");
                }
            });
            (client, None)
        }
        Some(ssh) => {
            let tunnel = Arc::new(Tunnel::open(ssh).await?);
            let stream: TunnelStream = tunnel.stream(&params.host, params.port).await?;
            let tls = <MakeRustlsConnect as MakeTlsConnect<TunnelStream>>::make_tls_connect(&mut tls, &params.host)
                .map_err(|e| Error::Refused(format!("invalid host name {}: {e}", params.host)))?;
            // `connect_timeout` only covers opening a socket, which the
            // tunnel does instead: bound the Postgres login the same way.
            let (client, connection) = tokio::time::timeout(Duration::from_secs(8), config.connect_raw(stream, tls))
                .await
                .map_err(|_| Error::Refused(format!("timed out logging in to {}:{} through the SSH tunnel", params.host, params.port)))??;
            let closing = tunnel.clone();
            tokio::spawn(async move {
                if let Err(e) = connection.await {
                    tracing::warn!(connection = %name, "session closed: {e}");
                }
                closing.close().await;
            });
            (client, Some(tunnel))
        }
    };
    // Anything not explicitly started as READ WRITE is read-only. Set after
    // connecting rather than as a startup option, which poolers such as
    // PgBouncer reject.
    // Strata quotes strings the standard way ('it''s', backslashes kept
    // as is): make sure the server reads them that way too.
    let mut setup = "SET default_transaction_read_only = on; SET idle_in_transaction_session_timeout = '60s'; \
                     SET standard_conforming_strings = on;"
        .to_string();
    // Enforced by the server for every statement of the session, Apply
    // included (a timeout there rolls the whole transaction back).
    if let Some(secs) = params.statement_timeout_secs.filter(|s| *s > 0) {
        setup.push_str(&format!(" SET statement_timeout = '{secs}s';"));
    }
    client.batch_execute(&setup).await?;
    let canceller = Canceller {
        token: client.cancel_token(),
        tunnel,
        host: params.host.clone(),
        port: params.port,
    };
    Ok((client, canceller))
}

/// Connect once and describe the server, for the connection dialog.
pub async fn test(params: &ConnectParams, password: &str) -> Result<ServerInfo> {
    let (client, _) = connect(params, password).await?;
    let started = Instant::now();
    let version: String = client.query_one("SHOW server_version", &[]).await?.get(0);
    let latency_ms = started.elapsed().as_millis() as u64;
    let public_tables: i64 = client
        .query_one("SELECT count(*) FROM pg_catalog.pg_tables WHERE schemaname = 'public'", &[])
        .await?
        .get(0);
    // `17.2 (Debian 17.2-1.pgdg120+1)` → `PostgreSQL 17.2`
    let short = version.split_whitespace().next().unwrap_or(&version);
    Ok(ServerInfo {
        version: format!("PostgreSQL {short}"),
        public_tables: public_tables as u32,
        latency_ms,
    })
}
