//! Connection settings and the environment safety model.

/// Which kind of database a connection talks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Engine {
    #[default]
    Postgres,
    MySql,
    Sqlite,
    Qdrant,
}

impl Engine {
    pub const ALL: [Engine; 4] = [Engine::Postgres, Engine::MySql, Engine::Sqlite, Engine::Qdrant];

    pub fn label(self) -> &'static str {
        match self {
            Engine::Postgres => "PostgreSQL",
            Engine::MySql => "MySQL",
            Engine::Sqlite => "SQLite",
            Engine::Qdrant => "Qdrant",
        }
    }

    /// Only PostgreSQL ships in the first beta.
    pub fn available(self) -> bool {
        self == Engine::Postgres
    }
}

/// Every connection carries an environment, which decides how careful
/// Strata is with it.
/// The default is prod: a connection Strata can't place is treated as the
/// dangerous kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Environment {
    Local,
    Staging,
    #[default]
    Prod,
}

impl Environment {
    pub const ALL: [Environment; 3] = [Environment::Local, Environment::Staging, Environment::Prod];

    pub fn label(self) -> &'static str {
        match self {
            Environment::Local => "Local",
            Environment::Staging => "Staging",
            Environment::Prod => "Prod",
        }
    }

    /// Lower-case tag shown next to connection names.
    pub fn tag(self) -> &'static str {
        match self {
            Environment::Local => "local",
            Environment::Staging => "staging",
            Environment::Prod => "prod",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Environment::Local => "Your machine. Anything goes, always as a draft.",
            Environment::Staging => "Shared with the team. Orange banner.",
            Environment::Prod => "Read-only by default, extra confirmation, never writable by agents.",
        }
    }

    /// Prod connections are always read-only from Strata's own UI.
    pub fn forces_read_only(self) -> bool {
        self == Environment::Prod
    }
}

/// Whether the session to Postgres is encrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SslMode {
    /// Never use TLS.
    Disable,
    /// TLS when the server offers it, plain otherwise. Someone on the
    /// network can force plain, so only fit for a server on this machine.
    Prefer,
    /// TLS, with the certificate checked against the system trust store
    /// and the host name (libpq's `verify-full`).
    Require,
}

impl SslMode {
    pub const ALL: [SslMode; 3] = [SslMode::Require, SslMode::Prefer, SslMode::Disable];

    /// The mode used when none is set: `prefer` for a server on this
    /// machine, `require` for any other.
    pub fn default_for(host: &str) -> SslMode {
        if is_local_host(host) { SslMode::Prefer } else { SslMode::Require }
    }

    /// As written in a URL or the connections file.
    pub fn tag(self) -> &'static str {
        match self {
            SslMode::Disable => "disable",
            SslMode::Prefer => "prefer",
            SslMode::Require => "require",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SslMode::Disable => "Off",
            SslMode::Prefer => "If offered",
            SslMode::Require => "Required",
        }
    }

    /// libpq's `sslmode` values. `allow` is read as `prefer`; `verify-ca`
    /// and `verify-full` as `require`, which always checks the certificate
    /// and the host name. `None` for anything else.
    pub fn parse(value: &str) -> Option<SslMode> {
        match value.trim().to_ascii_lowercase().as_str() {
            "disable" => Some(SslMode::Disable),
            "allow" | "prefer" => Some(SslMode::Prefer),
            "require" | "verify-ca" | "verify-full" => Some(SslMode::Require),
            _ => None,
        }
    }
}

/// `localhost`, a loopback address, or Docker's name for the host.
pub fn is_local_host(host: &str) -> bool {
    matches!(
        host.trim().to_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1" | "[::1]" | "host.docker.internal"
    )
}

/// A color picked to tell connections apart in the rail and the explorer.
/// It tints the connection's tile; the environment keeps its own dot, so a
/// color never says whether a database is safe to write to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConnectionColor {
    Gray,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl ConnectionColor {
    pub const ALL: [ConnectionColor; 7] = [
        ConnectionColor::Gray,
        ConnectionColor::Red,
        ConnectionColor::Orange,
        ConnectionColor::Yellow,
        ConnectionColor::Green,
        ConnectionColor::Blue,
        ConnectionColor::Purple,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ConnectionColor::Gray => "Gray",
            ConnectionColor::Red => "Red",
            ConnectionColor::Orange => "Orange",
            ConnectionColor::Yellow => "Yellow",
            ConnectionColor::Green => "Green",
            ConnectionColor::Blue => "Blue",
            ConnectionColor::Purple => "Purple",
        }
    }

    /// How the color is written in `connections.toml`.
    pub fn tag(self) -> &'static str {
        match self {
            ConnectionColor::Gray => "gray",
            ConnectionColor::Red => "red",
            ConnectionColor::Orange => "orange",
            ConnectionColor::Yellow => "yellow",
            ConnectionColor::Green => "green",
            ConnectionColor::Blue => "blue",
            ConnectionColor::Purple => "purple",
        }
    }

    /// The color written as `tag`, ignoring case. Unknown: none.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let tag = tag.trim();
        Self::ALL.into_iter().find(|c| c.tag().eq_ignore_ascii_case(tag))
    }
}

/// A bastion the database is reached through.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SshTunnel {
    pub host: String,
    /// As typed. Empty: 22.
    pub port: String,
    pub user: String,
    /// Private key file. Empty: the keys of `ssh-agent`.
    pub key_path: String,
}

#[derive(Clone, Default, PartialEq)]
pub struct ConnectionConfig {
    pub engine: Engine,
    pub name: String,
    pub host: String,
    pub port: String,
    pub database: String,
    pub user: String,
    /// Kept in memory only until it is handed to the system keychain.
    pub password: String,
    pub environment: Environment,
    pub read_only: bool,
    /// Shell command printing the password, used instead of the keychain.
    /// Empty: none. May use `%HOSTNAME%`, `%PORT%` and `%USERNAME%`.
    pub password_command: String,
    /// How long the command's password is reused; 0 runs it at every login.
    pub password_ttl_secs: u64,
    /// Explorer group. Empty: none.
    pub project: String,
    /// Tint of its tile in the rail. `None`: the environment's.
    pub color: Option<ConnectionColor>,
    /// Server-side `statement_timeout`. `None`: no limit.
    pub statement_timeout_secs: Option<u64>,
    /// Reach the database through this bastion. `None`: directly.
    pub ssh: Option<SshTunnel>,
    /// `None`: [`SslMode::default_for`] the host.
    pub ssl_mode: Option<SslMode>,
}

/// Its `Debug` output never shows the password.
impl std::fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionConfig")
            .field("engine", &self.engine)
            .field("name", &self.name)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &redacted(&self.password))
            .field("environment", &self.environment)
            .field("read_only", &self.read_only)
            .field("password_command", &self.password_command)
            .field("password_ttl_secs", &self.password_ttl_secs)
            .field("project", &self.project)
            .field("statement_timeout_secs", &self.statement_timeout_secs)
            .field("ssh", &self.ssh)
            .field("ssl_mode", &self.ssl_mode)
            .finish()
    }
}

/// `""` or `<redacted>`, for `Debug` output.
fn redacted(secret: &str) -> &'static str {
    if secret.is_empty() { "" } else { "<redacted>" }
}

/// The fields a `postgres://` URL fills in. Its `Debug` output never shows
/// the password.
#[derive(Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub user: String,
    pub password: String,
    pub host: String,
    pub port: String,
    pub database: String,
    /// From `?sslmode=`, when set to a value Strata knows.
    pub ssl_mode: Option<SslMode>,
}

impl std::fmt::Debug for ParsedUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedUrl")
            .field("user", &self.user)
            .field("password", &redacted(&self.password))
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("ssl_mode", &self.ssl_mode)
            .finish()
    }
}

/// Parse `postgres://user:password@host:port/db?params`.
/// Returns `None` when the URL is not in that shape.
pub fn parse_url(url: &str) -> Option<ParsedUrl> {
    let url = url.trim();
    let rest = url
        .strip_prefix("postgresql://")
        .or_else(|| url.strip_prefix("postgres://"))?;
    let (auth, host_part) = rest.rsplit_once('@')?;
    let (user, password) = auth.split_once(':').unwrap_or((auth, ""));
    let (host_port, db_part) = host_part.split_once('/')?;
    let (host, port) = host_port.split_once(':').unwrap_or((host_port, "5432"));
    let (database, query) = db_part.split_once('?').unwrap_or((db_part, ""));
    if user.is_empty() || host.is_empty() || database.is_empty() {
        return None;
    }
    let ssl_mode = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == "sslmode")
        .and_then(|(_, value)| SslMode::parse(value));
    Some(ParsedUrl {
        user: user.into(),
        password: password.into(),
        host: host.into(),
        port: port.into(),
        database: database.into(),
        ssl_mode,
    })
}

/// Guess the environment of a server from its host and database names.
/// `None` when nothing gives it away: callers treat that as prod.
pub fn guess_environment(host: &str, database: &str) -> Option<Environment> {
    let host = host.trim().to_lowercase();
    let both = format!("{host} {}", database.trim().to_lowercase());
    if is_local_host(&host) {
        Some(Environment::Local)
    } else if ["stag", "preprod", "dev."].iter().any(|k| both.contains(k)) {
        Some(Environment::Staging)
    } else if both.contains("prod") {
        Some(Environment::Prod)
    } else {
        None
    }
}

/// The value of `DATABASE_URL` in the text of a `.env` file, if set.
/// Accepts `export`, spaces around `=`, quotes and trailing comments.
pub fn database_url_from_env(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let (key, value) = line.split_once('=')?;
        if key.trim() != "DATABASE_URL" {
            return None;
        }
        let value = value.trim();
        let value = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split(q).next().unwrap_or_default(),
            _ => value.split(" #").next().unwrap_or_default().trim(),
        };
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// A PostgreSQL server found running on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalServer {
    /// Docker container name, or `localhost` for a bare open port.
    pub label: String,
    /// Port on this machine.
    pub port: u16,
    pub from_docker: bool,
}

/// The PostgreSQL containers in the output of
/// `docker ps --format '{{.Names}}\t{{.Image}}\t{{.Ports}}'`, by their
/// published host port. Containers that publish no port can't be reached
/// from Strata and are left out.
pub fn postgres_containers(docker_ps: &str) -> Vec<LocalServer> {
    let mut found: Vec<LocalServer> = vec![];
    for line in docker_ps.lines() {
        let mut cols = line.split('\t');
        let (Some(name), Some(image), Some(ports)) = (cols.next(), cols.next(), cols.next()) else {
            continue;
        };
        let image = image.to_lowercase();
        if !["postgres", "pgvector", "timescale", "postgis"].iter().any(|k| image.contains(k)) {
            continue;
        }
        // `0.0.0.0:5433->5432/tcp, [::]:5433->5432/tcp`
        let port = ports.split(',').find_map(|p| {
            let (host, inner) = p.trim().split_once("->")?;
            inner.starts_with("5432/").then_some(())?;
            host.rsplit(':').next()?.parse::<u16>().ok()
        });
        if let Some(port) = port
            && !found.iter().any(|f| f.port == port)
        {
            found.push(LocalServer {
                label: name.trim().to_string(),
                port,
                from_docker: true,
            });
        }
    }
    found
}

/// What a successful connection test reports.
#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub version: String,
    pub public_tables: u32,
    pub latency_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_url() {
        let p = parse_url("postgres://bob:s3cret@db.local:6543/app?sslmode=require").unwrap();
        assert_eq!(
            p,
            ParsedUrl {
                user: "bob".into(),
                password: "s3cret".into(),
                host: "db.local".into(),
                port: "6543".into(),
                database: "app".into(),
                ssl_mode: Some(SslMode::Require),
            }
        );
    }

    #[test]
    fn sslmode_follows_the_url_and_defaults_to_require_off_this_machine() {
        let mode = |url: &str| parse_url(url).unwrap().ssl_mode;
        assert_eq!(mode("postgres://a@h/db"), None);
        assert_eq!(mode("postgres://a@h/db?application_name=x&sslmode=disable"), Some(SslMode::Disable));
        assert_eq!(mode("postgres://a@h/db?sslmode=verify-full"), Some(SslMode::Require));
        assert_eq!(mode("postgres://a@h/db?sslmode=bogus"), None);
        assert_eq!(SslMode::default_for("db.example.com"), SslMode::Require);
        assert_eq!(SslMode::default_for("localhost"), SslMode::Prefer);
        assert_eq!(SslMode::default_for("127.0.0.1"), SslMode::Prefer);
    }

    #[test]
    fn debug_output_hides_passwords() {
        let hidden = "never-shown";
        let p = parse_url(&format!("postgres://bob:{hidden}@db.local/app")).unwrap();
        let config = ConnectionConfig { password: hidden.into(), ..Default::default() };
        for shown in [format!("{p:?}"), format!("{config:?}")] {
            assert!(!shown.contains(hidden) && shown.contains("<redacted>"), "{shown}");
        }
    }

    #[test]
    fn defaults_port_and_password() {
        let p = parse_url("postgresql://bob@localhost/app").unwrap();
        assert_eq!(p.port, "5432");
        assert_eq!(p.password, "");
    }

    #[test]
    fn guesses_environment_from_names() {
        assert_eq!(guess_environment("localhost", "app_dev"), Some(Environment::Local));
        assert_eq!(guess_environment("127.0.0.1", "prod_copy"), Some(Environment::Local));
        assert_eq!(guess_environment("db.staging.acme.io", "app"), Some(Environment::Staging));
        assert_eq!(guess_environment("pg-prod-eu.acme.io", "app"), Some(Environment::Prod));
        assert_eq!(guess_environment("db.acme.io", "app"), None);
    }

    #[test]
    fn reads_database_url_from_env_files() {
        let env = "# comment\nPORT=3000\nexport DATABASE_URL=\"postgres://a:b@h:5432/db\" # main\n";
        assert_eq!(database_url_from_env(env).as_deref(), Some("postgres://a:b@h:5432/db"));
        assert_eq!(
            database_url_from_env("DATABASE_URL = postgres://a@h/db # x").as_deref(),
            Some("postgres://a@h/db")
        );
        assert_eq!(database_url_from_env("DATABASE_URL=\nOTHER=1"), None);
        assert_eq!(database_url_from_env("SHADOW_DATABASE_URL=postgres://a@h/db"), None);
    }

    #[test]
    fn finds_postgres_containers() {
        let ps = "app-db-1\tpostgres:16\t0.0.0.0:5432->5432/tcp, [::]:5432->5432/tcp\n\
                  vec\tpgvector/pgvector:pg17\t0.0.0.0:5433->5432/tcp\n\
                  cache\tredis:7\t0.0.0.0:6379->6379/tcp\n\
                  hidden\tpostgres:16\t5432/tcp\n";
        assert_eq!(
            postgres_containers(ps),
            vec![
                LocalServer { label: "app-db-1".into(), port: 5432, from_docker: true },
                LocalServer { label: "vec".into(), port: 5433, from_docker: true },
            ]
        );
        assert!(postgres_containers("").is_empty());
    }

    #[test]
    fn rejects_other_shapes() {
        assert!(parse_url("mysql://a@b/c").is_none());
        assert!(parse_url("postgres://localhost/app").is_none());
    }
}
