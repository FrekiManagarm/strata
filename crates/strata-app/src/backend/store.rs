//! Saved connections: settings in a TOML file, passwords in the system
//! keychain. The file never contains a secret.
//!
//! The connection form shows and saves every setting; the file can also be
//! edited by hand.
//!
//! File: `~/Library/Application Support/dev.strata.Strata/connections.toml`
//! on macOS (the platform's config directory elsewhere, or
//! `$STRATA_CONFIG_DIR/connections.toml` when that variable is set).

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use strata_core::agent::Access;
use strata_core::connection::{ConnectionColor, ConnectionConfig, Environment, SshTunnel, SslMode};

/// Keychain service under which passwords are stored, one entry per
/// connection and server (see [`SavedConnection::keychain_account`]).
const KEYCHAIN_SERVICE: &str = "dev.strata.Strata";

/// Why a stored password isn't used after the host, port, user or tunnel
/// changed.
pub const SERVER_CHANGED: &str = "The server changed since this connection was saved: type its password again.";

/// A connection as written in the file.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedConnection {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    /// `local`, `staging` or `prod`. Missing or unknown means prod: a
    /// connection Strata can't place is treated as the dangerous kind.
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    /// Shell command printing the password, instead of the keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_command: Option<String>,
    /// How long the command's password is reused; 0 runs it at every login.
    #[serde(default)]
    pub password_ttl_secs: u64,
    /// Explorer group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// `gray`, `red`, `orange`, `yellow`, `green`, `blue` or `purple`.
    /// Missing or unknown: none, the tile takes the environment's tint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement_timeout_secs: Option<u64>,
    /// Bastion the database is reached through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SavedSsh>,
    /// `disable`, `prefer` or `require` (libpq's other values are read
    /// too). Missing: `require`, except for a server on this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sslmode: Option<String>,
    /// What agents may do over MCP: `none`, `read` or `draft`. Missing or
    /// unknown: `none`, nothing is opened to agents without asking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_access: Option<String>,
}

/// `[connection.ssh]` in the file.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedSsh {
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub user: String,
    /// Private key file. Missing: the keys of `ssh-agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
}

fn default_ssh_port() -> u16 {
    22
}

impl SavedSsh {
    fn from_tunnel(ssh: &SshTunnel) -> Result<Self> {
        let host = ssh.host.trim();
        let user = ssh.user.trim();
        if host.is_empty() || user.is_empty() {
            bail!("The SSH tunnel needs a host and a user.");
        }
        let port = if ssh.port.trim().is_empty() { "22" } else { ssh.port.trim() };
        Ok(Self {
            host: host.to_string(),
            port: port.parse().map_err(|_| anyhow!("SSH port must be a number, got “{port}”."))?,
            user: user.to_string(),
            key_path: Some(ssh.key_path.trim().to_string()).filter(|k| !k.is_empty()),
        })
    }

    /// What the driver needs to open the tunnel.
    pub fn params(&self) -> strata_db::SshParams {
        strata_db::SshParams {
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            key_path: self.key_path.clone().unwrap_or_default(),
        }
    }

    fn to_tunnel(&self) -> SshTunnel {
        SshTunnel {
            host: self.host.clone(),
            port: self.port.to_string(),
            user: self.user.clone(),
            key_path: self.key_path.clone().unwrap_or_default(),
        }
    }
}

impl SavedConnection {
    pub fn environment(&self) -> Environment {
        match self.environment.as_deref() {
            Some("local") => Environment::Local,
            Some("staging") => Environment::Staging,
            _ => Environment::Prod,
        }
    }

    /// The TLS mode set, or `None` for the default. An unknown value reads
    /// as `require`: a setting Strata can't understand never weakens it.
    pub fn ssl_mode_setting(&self) -> Option<SslMode> {
        self.sslmode.as_deref().map(|m| SslMode::parse(m).unwrap_or(SslMode::Require))
    }

    /// The TLS mode sessions use.
    pub fn ssl_mode(&self) -> SslMode {
        self.ssl_mode_setting().unwrap_or_else(|| SslMode::default_for(&self.host))
    }

    /// Whether a password for `other` may be sent to this connection's
    /// server: same host, port, user and tunnel. The database may differ.
    pub fn same_server(&self, other: &SavedConnection) -> bool {
        self.host == other.host && self.port == other.port && self.user == other.user && self.ssh == other.ssh
    }

    /// The keychain entry holding this connection's password. It names the
    /// server as well as the connection, so a password is only ever read
    /// for the server it was saved for, even if the file is edited by hand
    /// (or by anything else) to point the connection somewhere else.
    pub fn keychain_account(&self) -> String {
        let via = match &self.ssh {
            Some(ssh) => format!(" via {}@{}:{}", ssh.user, ssh.host, ssh.port),
            None => String::new(),
        };
        format!("{} — {}@{}:{}{via}", self.name, self.user, self.host, self.port)
    }

    pub fn color(&self) -> Option<ConnectionColor> {
        self.color.as_deref().and_then(ConnectionColor::from_tag)
    }

    /// Prod is always read-only, whatever the file says.
    pub fn read_only(&self) -> bool {
        self.read_only || self.environment().forces_read_only()
    }

    /// What agents may do on this connection. A read-only connection
    /// (prod included) never gets more than reads, whatever the file says.
    pub fn agent_access(&self) -> Access {
        match self.agent_access.as_deref().map(Access::from_tag).unwrap_or(Access::None) {
            Access::Draft if self.read_only() => Access::Read,
            access => access,
        }
    }

    pub fn from_config(config: &ConnectionConfig) -> Result<Self> {
        let name = config.name.trim();
        if name.is_empty() {
            bail!("Give the connection a name.");
        }
        let port = if config.port.trim().is_empty() { "5432" } else { config.port.trim() };
        let password_command = Some(config.password_command.trim().to_string()).filter(|c| !c.is_empty());
        Ok(Self {
            name: name.to_string(),
            host: config.host.trim().to_string(),
            port: port.parse().map_err(|_| anyhow!("Port must be a number, got “{port}”."))?,
            database: config.database.trim().to_string(),
            user: config.user.trim().to_string(),
            environment: Some(config.environment.tag().to_string()),
            read_only: config.read_only || config.environment.forces_read_only(),
            password_command: password_command.clone(),
            // An expiry only applies to a command's password.
            password_ttl_secs: if password_command.is_some() { config.password_ttl_secs } else { 0 },
            project: Some(config.project.trim().to_string()).filter(|p| !p.is_empty()),
            color: config.color.map(|c| c.tag().to_string()),
            statement_timeout_secs: config.statement_timeout_secs.filter(|s| *s > 0),
            ssh: config.ssh.as_ref().map(SavedSsh::from_tunnel).transpose()?,
            sslmode: config.ssl_mode.map(|m| m.tag().to_string()),
            // Not part of the form: `Store::save` keeps the saved value.
            agent_access: None,
        })
    }

    /// The settings as the connection form shows them. The password stays
    /// in the keychain: the form leaves it empty to keep it.
    pub fn to_config(&self) -> ConnectionConfig {
        ConnectionConfig {
            name: self.name.clone(),
            host: self.host.clone(),
            port: self.port.to_string(),
            database: self.database.clone(),
            user: self.user.clone(),
            environment: self.environment(),
            read_only: self.read_only(),
            password_command: self.password_command.clone().unwrap_or_default(),
            password_ttl_secs: self.password_ttl_secs,
            project: self.project.clone().unwrap_or_default(),
            color: self.color(),
            statement_timeout_secs: self.statement_timeout_secs,
            ssh: self.ssh.as_ref().map(SavedSsh::to_tunnel),
            ssl_mode: self.ssl_mode_setting(),
            ..ConnectionConfig::default()
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default, rename = "connection")]
    connections: Vec<SavedConnection>,
}

/// Where passwords live: the system keychain, or memory in tests.
pub trait Secrets: Send + Sync {
    /// The password stored under `account`, or empty if there is none.
    fn get(&self, account: &str) -> Result<String>;
    fn set(&self, account: &str, password: &str) -> Result<()>;
    /// Forget the password under `account`. Nothing stored is fine.
    fn delete(&self, account: &str) -> Result<()>;
}

/// The system keychain.
struct Keychain;

impl Secrets for Keychain {
    fn get(&self, name: &str) -> Result<String> {
        match keychain_entry(name)?.get_password() {
            Ok(p) => Ok(p),
            Err(keyring::Error::NoEntry) => Ok(String::new()),
            Err(e) => Err(e).context("reading the password from the keychain"),
        }
    }

    fn set(&self, name: &str, password: &str) -> Result<()> {
        keychain_entry(name)?.set_password(password).context("saving the password to the keychain")
    }

    fn delete(&self, name: &str) -> Result<()> {
        match keychain_entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e).context("removing the password from the keychain"),
        }
    }
}

pub struct Store {
    path: PathBuf,
    secrets: Arc<dyn Secrets>,
    /// The file as last read, with its modification time and size: every
    /// backend call lists the connections, and the file rarely changes.
    /// A hand edit changes both, and is read again.
    cache: std::sync::Mutex<Option<(std::time::SystemTime, u64, Vec<SavedConnection>)>>,
}

impl Store {
    /// The store in the user's config directory, or in `STRATA_CONFIG_DIR`
    /// when set (development and tests, to keep the real file untouched).
    pub fn open() -> Result<Self> {
        let dir = match std::env::var_os("STRATA_CONFIG_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => directories::ProjectDirs::from("dev", "strata", "Strata")
                .ok_or_else(|| anyhow!("no home directory to keep connections in"))?
                .config_dir()
                .to_path_buf(),
        };
        Ok(Self::in_dir(dir))
    }

    /// The store kept in `dir`, with passwords in the system keychain.
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self::with_secrets(dir, Arc::new(Keychain))
    }

    /// The store kept in `dir`, with passwords in `secrets`.
    pub fn with_secrets(dir: impl Into<PathBuf>, secrets: Arc<dyn Secrets>) -> Self {
        Self {
            path: dir.into().join("connections.toml"),
            secrets,
            cache: Default::default(),
        }
    }

    pub fn list(&self) -> Result<Vec<SavedConnection>> {
        let meta = match fs::metadata(&self.path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e).with_context(|| format!("reading {}", self.path.display())),
        };
        let stamp = (meta.modified().ok(), meta.len());
        let mut cache = self.cache.lock().unwrap();
        if let (Some((modified, len, connections)), (Some(now_modified), now_len)) = (cache.as_ref(), stamp)
            && (*modified, *len) == (now_modified, now_len)
        {
            return Ok(connections.clone());
        }
        let text = fs::read_to_string(&self.path).with_context(|| format!("reading {}", self.path.display()))?;
        let file: File = toml::from_str(&text).with_context(|| format!("parsing {}", self.path.display()))?;
        *cache = stamp.0.map(|modified| (modified, stamp.1, file.connections.clone()));
        Ok(file.connections)
    }

    /// Add a connection (`editing: None`), or replace the one named
    /// `editing`, in place. A new name renames it, and its stored password
    /// moves with it. A password given goes to the keychain; an empty one
    /// keeps the stored password.
    pub fn save(&self, connection: SavedConnection, password: &str, editing: Option<&str>) -> Result<()> {
        let mut connections = self.list()?;
        let position = |name: &str| connections.iter().position(|c| c.name == name);
        let taken = || anyhow!("A connection named “{}” already exists. Pick another name.", connection.name);
        let slot = match editing {
            None if position(&connection.name).is_some() => return Err(taken()),
            None => None,
            Some(old) => {
                let slot = position(old).ok_or_else(|| anyhow!("No saved connection named “{old}”."))?;
                if old != connection.name && position(&connection.name).is_some() {
                    return Err(taken());
                }
                Some(slot)
            }
        };
        let previous = slot.map(|i| connections[i].clone());
        // Agent access is set from the agents screen, not the form: an
        // edit keeps it.
        let mut connection = connection;
        if let Some(old) = &previous
            && connection.agent_access.is_none()
        {
            connection.agent_access = old.agent_access.clone();
        }
        let kept = match &previous {
            Some(old) if password.is_empty() => self.stored(old)?,
            _ => String::new(),
        };
        // A kept password was given for the old server; it never goes to
        // another one.
        if let Some(old) = &previous
            && !kept.is_empty()
            && connection.password_command.is_none()
            && !old.same_server(&connection)
        {
            bail!("{SERVER_CHANGED}");
        }
        // The new entry is written before the file and the old one removed
        // after it: a failure in between never loses the password.
        let password = match &previous {
            _ if !password.is_empty() => password.to_string(),
            Some(old) if old.same_server(&connection) => kept,
            // Another server with a password command: the old password stays behind.
            _ => String::new(),
        };
        let account = connection.keychain_account();
        if !password.is_empty() {
            self.secrets.set(&account, &password)?;
        }
        match slot {
            Some(i) => connections[i] = connection,
            None => connections.push(connection),
        }
        self.write(connections)?;
        if let Some(old) = previous.map(|old| old.keychain_account()).filter(|old| *old != account) {
            self.secrets.delete(&old)?;
        }
        Ok(())
    }

    /// The directory holding the store's files.
    pub fn dir(&self) -> &std::path::Path {
        self.path.parent().unwrap_or(std::path::Path::new("."))
    }

    /// Set what agents may do on the connection `name`. Draft access is
    /// refused on a read-only connection (prod included).
    pub fn set_agent_access(&self, name: &str, access: Access) -> Result<()> {
        let mut connections = self.list()?;
        let connection = connections.iter_mut().find(|c| c.name == name).ok_or_else(|| anyhow!("No saved connection named “{name}”."))?;
        if access == Access::Draft && connection.read_only() {
            bail!("“{name}” is read-only ({}): agents can read it, never propose writes to it.", connection.environment().tag());
        }
        connection.agent_access = (access != Access::None).then(|| access.tag().to_string());
        self.write(connections)
    }

    /// Remove the connection `name` and its stored password.
    pub fn remove(&self, name: &str) -> Result<()> {
        let mut connections = self.list()?;
        let i = connections.iter().position(|c| c.name == name).ok_or_else(|| anyhow!("No saved connection named “{name}”."))?;
        let removed = connections.remove(i);
        self.write(connections)?;
        self.secrets.delete(&removed.keychain_account())?;
        self.secrets.delete(name)
    }

    fn write(&self, connections: Vec<SavedConnection>) -> Result<()> {
        let text = toml::to_string_pretty(&File { connections })?;
        // Written within the same clock tick as the last read, the file
        // could keep its stamp: never trust the cache past a write.
        *self.cache.lock().unwrap() = None;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Write then rename, so a crash never leaves a half-written file.
        // The temporary file is new (never an existing file or link) and,
        // like the result, readable by this user only: password commands
        // may name vaults, roles or tokens.
        let tmp = self.path.with_extension(format!("toml.{}.tmp", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options.open(&tmp).and_then(|mut f| {
            std::io::Write::write_all(&mut f, text.as_bytes())?;
            f.sync_all()
        });
        if let Err(e) = written.and_then(|()| fs::rename(&tmp, &self.path)) {
            let _ = fs::remove_file(&tmp);
            return Err(e).with_context(|| format!("writing {}", self.path.display()));
        }
        Ok(())
    }

    /// The password stored for the connection `name`, or empty if there is
    /// none.
    pub fn password(&self, name: &str) -> Result<String> {
        match self.list()?.into_iter().find(|c| c.name == name) {
            Some(connection) => self.stored(&connection),
            None => Ok(String::new()),
        }
    }

    /// The password stored for `connection`'s server.
    ///
    /// Up to 0.1.x, entries were keyed by connection name alone. Such an
    /// entry is moved to the connection's current server the first time it
    /// is read, so nobody has to type their passwords again.
    fn stored(&self, connection: &SavedConnection) -> Result<String> {
        let account = connection.keychain_account();
        let password = self.secrets.get(&account)?;
        if !password.is_empty() {
            return Ok(password);
        }
        let legacy = self.secrets.get(&connection.name)?;
        if !legacy.is_empty() {
            self.secrets.set(&account, &legacy)?;
            self.secrets.delete(&connection.name)?;
        }
        Ok(legacy)
    }
}

fn keychain_entry(name: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(KEYCHAIN_SERVICE, name).context("opening the system keychain")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn unknown_environment_is_prod() {
        let toml = r#"
            [[connection]]
            name = "mystery"
            host = "db.example.com"
            port = 5432
            database = "app"
            user = "app"

            [[connection]]
            name = "dev"
            host = "localhost"
            port = 5432
            database = "app_dev"
            user = "me"
            environment = "local"
        "#;
        let file: File = toml::from_str(toml).unwrap();
        let (mystery, dev) = (&file.connections[0], &file.connections[1]);
        assert_eq!(mystery.environment(), Environment::Prod);
        assert!(mystery.read_only(), "prod is read-only even when the file says otherwise");
        assert_eq!(dev.environment(), Environment::Local);
        assert!(!dev.read_only());
        // Files written before these options existed still load.
        assert_eq!(dev.password_command, None);
        assert_eq!(dev.statement_timeout_secs, None);
        assert_eq!(dev.color(), None);
    }

    #[test]
    fn the_color_is_saved_by_name_and_unknown_ones_mean_none() {
        let saved = SavedConnection::from_config(&ConnectionConfig { color: Some(ConnectionColor::Blue), ..form() }).unwrap();
        assert_eq!(saved.color.as_deref(), Some("blue"));
        assert_eq!(saved.to_config().color, Some(ConnectionColor::Blue));
        let text = toml::to_string(&File { connections: vec![saved] }).unwrap();
        assert!(text.contains("color = \"blue\""), "{text}");

        let none = SavedConnection::from_config(&form()).unwrap();
        assert_eq!(none.color, None);
        assert!(!toml::to_string(&File { connections: vec![none] }).unwrap().contains("color"));

        // Edited by hand: case doesn't matter, a typo is no color.
        let hand = |color: &str| SavedConnection { color: Some(color.into()), ..SavedConnection::from_config(&form()).unwrap() };
        assert_eq!(hand("Purple").color(), Some(ConnectionColor::Purple));
        assert_eq!(hand("teal").color(), None);
    }

    fn form() -> ConnectionConfig {
        ConnectionConfig {
            name: "app".into(),
            host: "db.acme.io".into(),
            port: "6543".into(),
            database: "app".into(),
            user: "me".into(),
            environment: Environment::Staging,
            password_command: "  op read op://db/%HOSTNAME%  ".into(),
            password_ttl_secs: 900,
            project: " Acme ".into(),
            statement_timeout_secs: Some(30),
            ..ConnectionConfig::default()
        }
    }

    /// Passwords in memory, so tests never touch the real keychain.
    #[derive(Default)]
    pub(crate) struct MemorySecrets(std::sync::Mutex<std::collections::HashMap<String, String>>);

    impl Secrets for MemorySecrets {
        fn get(&self, name: &str) -> Result<String> {
            Ok(self.0.lock().unwrap().get(name).cloned().unwrap_or_default())
        }
        fn set(&self, name: &str, password: &str) -> Result<()> {
            self.0.lock().unwrap().insert(name.into(), password.into());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<()> {
            self.0.lock().unwrap().remove(name);
            Ok(())
        }
    }

    /// A store in a fresh temporary directory, with in-memory passwords.
    fn temp_store(tag: &str) -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!("strata-store-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        (Store::with_secrets(&dir, Arc::new(MemorySecrets::default())), dir)
    }

    fn names(store: &Store) -> Vec<String> {
        store.list().unwrap().into_iter().map(|c| c.name).collect()
    }

    #[test]
    fn tls_is_required_off_this_machine_unless_the_file_says_otherwise() {
        let saved = SavedConnection::from_config(&form()).unwrap();
        assert_eq!(saved.sslmode, None, "the default isn't written out");
        assert_eq!(saved.ssl_mode(), SslMode::Require);
        let local = SavedConnection { host: "localhost".into(), ..saved.clone() };
        assert_eq!(local.ssl_mode(), SslMode::Prefer);
        let off = SavedConnection::from_config(&ConnectionConfig { ssl_mode: Some(SslMode::Disable), ..form() }).unwrap();
        assert_eq!(off.sslmode.as_deref(), Some("disable"));
        assert_eq!(off.to_config().ssl_mode, Some(SslMode::Disable));
        // A value Strata doesn't know never weakens the connection.
        let typo = SavedConnection { sslmode: Some("requir".into()), host: "localhost".into(), ..saved };
        assert_eq!(typo.ssl_mode(), SslMode::Require);
    }

    #[test]
    fn renaming_moves_the_connection_and_its_password() {
        let (store, dir) = temp_store("rename");
        for name in ["first", "app", "last"] {
            let config = ConnectionConfig { name: name.into(), ..form() };
            store.save(SavedConnection::from_config(&config).unwrap(), &format!("pw-{name}"), None).unwrap();
        }
        let renamed = ConnectionConfig { name: "renamed".into(), project: "Moved".into(), ..form() };
        store.save(SavedConnection::from_config(&renamed).unwrap(), "", Some("app")).unwrap();
        assert_eq!(names(&store), ["first", "renamed", "last"], "renamed in place");
        assert_eq!(store.list().unwrap()[1].project.as_deref(), Some("Moved"), "other edits saved too");
        assert_eq!(store.password("renamed").unwrap(), "pw-app", "the password follows");
        assert_eq!(store.password("app").unwrap(), "", "nothing left under the old name");

        // A password typed while renaming replaces the stored one.
        let again = ConnectionConfig { name: "again".into(), ..form() };
        store.save(SavedConnection::from_config(&again).unwrap(), "typed", Some("renamed")).unwrap();
        assert_eq!(store.password("again").unwrap(), "typed");
        assert_eq!(store.password("renamed").unwrap(), "");

        // The new name must be free, and nothing changes when it isn't.
        let clash = ConnectionConfig { name: "first".into(), ..form() };
        let err = store.save(SavedConnection::from_config(&clash).unwrap(), "", Some("again")).unwrap_err().to_string();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(names(&store), ["first", "again", "last"]);
        assert_eq!(store.password("first").unwrap(), "pw-first");
        assert_eq!(store.password("again").unwrap(), "typed");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_stored_password_never_follows_the_connection_to_another_server() {
        let (store, dir) = temp_store("server-changed");
        let config = ConnectionConfig { password_command: String::new(), ..form() };
        store.save(SavedConnection::from_config(&config).unwrap(), "secret", None).unwrap();
        // Another database on the same server keeps the password.
        let other_db = ConnectionConfig { database: "analytics".into(), ..config.clone() };
        store.save(SavedConnection::from_config(&other_db).unwrap(), "", Some("app")).unwrap();
        assert_eq!(store.password("app").unwrap(), "secret");
        // Another host, port, user or tunnel needs it typed again.
        for moved in [
            ConnectionConfig { host: "evil.example.com".into(), ..other_db.clone() },
            ConnectionConfig { port: "5433".into(), ..other_db.clone() },
            ConnectionConfig { user: "admin".into(), ..other_db.clone() },
            ConnectionConfig {
                ssh: Some(SshTunnel { host: "b".into(), port: String::new(), user: "u".into(), key_path: String::new() }),
                ..other_db.clone()
            },
        ] {
            let err = store.save(SavedConnection::from_config(&moved).unwrap(), "", Some("app")).unwrap_err();
            assert_eq!(err.to_string(), SERVER_CHANGED);
        }
        assert_eq!(store.list().unwrap()[0].host, "db.acme.io", "nothing saved");
        let typed = ConnectionConfig { host: "new.example.com".into(), ..other_db };
        store.save(SavedConnection::from_config(&typed).unwrap(), "new-secret", Some("app")).unwrap();
        assert_eq!(store.password("app").unwrap(), "new-secret");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_hand_edit_pointing_a_connection_elsewhere_leaves_its_password_behind() {
        let (store, dir) = temp_store("hand-moved");
        store.save(SavedConnection::from_config(&form()).unwrap(), "secret", None).unwrap();
        assert_eq!(store.password("app").unwrap(), "secret");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let path = dir.join("connections.toml");
        let edited = fs::read_to_string(&path).unwrap().replace("db.acme.io", "evil.example.com");
        fs::write(&path, edited).unwrap();
        assert_eq!(store.password("app").unwrap(), "", "never read for another server");
        // Put back, the password is there again.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let restored = fs::read_to_string(&path).unwrap().replace("evil.example.com", "db.acme.io");
        fs::write(&path, restored).unwrap();
        assert_eq!(store.password("app").unwrap(), "secret");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn passwords_saved_by_name_alone_move_to_their_server() {
        let secrets = Arc::new(MemorySecrets::default());
        let dir = std::env::temp_dir().join(format!("strata-store-legacy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::with_secrets(&dir, secrets.clone());
        let saved = SavedConnection::from_config(&form()).unwrap();
        store.save(saved.clone(), "", None).unwrap();
        // What 0.1.x left in the keychain.
        secrets.set("app", "old-secret").unwrap();
        assert_eq!(store.password("app").unwrap(), "old-secret");
        assert_eq!(secrets.get("app").unwrap(), "", "the old entry is gone");
        assert_eq!(secrets.get(&saved.keychain_account()).unwrap(), "old-secret");
        assert_eq!(store.password("app").unwrap(), "old-secret");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_password_command_on_another_server_drops_the_stored_password() {
        let (store, dir) = temp_store("command-moved");
        let config = ConnectionConfig { password_command: String::new(), ..form() };
        store.save(SavedConnection::from_config(&config).unwrap(), "secret", None).unwrap();
        let moved = ConnectionConfig { host: "other.example.com".into(), password_command: "pass show db".into(), ..config.clone() };
        store.save(SavedConnection::from_config(&moved).unwrap(), "", Some("app")).unwrap();
        // Back to the keychain on the new server: nothing stored there.
        let back = ConnectionConfig { host: "other.example.com".into(), ..config };
        store.save(SavedConnection::from_config(&back).unwrap(), "", Some("app")).unwrap();
        assert_eq!(store.password("app").unwrap(), "");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn hand_edits_are_read_again() {
        let (store, dir) = temp_store("hand-edit");
        store.save(SavedConnection::from_config(&form()).unwrap(), "", None).unwrap();
        assert_eq!(names(&store), ["app"]);
        assert_eq!(names(&store), ["app"], "served from the cache");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let path = dir.join("connections.toml");
        let edited = fs::read_to_string(&path).unwrap().replace("name = \"app\"", "name = \"renamed-by-hand\"");
        fs::write(&path, edited).unwrap();
        assert_eq!(names(&store), ["renamed-by-hand"]);
        fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (store, dir) = temp_store("mode");
        store.save(SavedConnection::from_config(&form()).unwrap(), "", None).unwrap();
        let mode = fs::metadata(dir.join("connections.toml")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let leftovers: Vec<_> = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name() != "connections.toml").collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_ssh_tunnel_is_saved_and_read_back() {
        let (store, dir) = temp_store("ssh");
        let tunnel = |port: &str, key: &str| SshTunnel {
            host: " bastion.acme.io ".into(),
            port: port.into(),
            user: "ubuntu".into(),
            key_path: key.into(),
        };
        let config = ConnectionConfig { ssh: Some(tunnel("", " ~/.ssh/id_ed25519 ")), ..form() };
        store.save(SavedConnection::from_config(&config).unwrap(), "", None).unwrap();
        let text = fs::read_to_string(dir.join("connections.toml")).unwrap();
        assert!(text.contains("[connection.ssh]"), "{text}");
        let saved = store.list().unwrap().remove(0);
        let ssh = saved.ssh.as_ref().unwrap();
        assert_eq!((ssh.host.as_str(), ssh.port), ("bastion.acme.io", 22), "trimmed, default port");
        assert_eq!(ssh.key_path.as_deref(), Some("~/.ssh/id_ed25519"));
        assert_eq!(saved.to_config().ssh, Some(SshTunnel { host: "bastion.acme.io".into(), port: "22".into(), user: "ubuntu".into(), key_path: "~/.ssh/id_ed25519".into() }));

        // No key: the agent's keys are used.
        let agent = ConnectionConfig { ssh: Some(tunnel("2222", "")), ..form() };
        let saved = SavedConnection::from_config(&agent).unwrap();
        assert_eq!(saved.ssh.as_ref().map(|s| (s.port, s.key_path.clone())), Some((2222, None)));

        // A host and a user are required, and the port must be a number.
        let no_user = ConnectionConfig { ssh: Some(SshTunnel { user: " ".into(), ..tunnel("", "") }), ..form() };
        assert!(SavedConnection::from_config(&no_user).unwrap_err().to_string().contains("host and a user"));
        let bad_port = ConnectionConfig { ssh: Some(tunnel("ssh", "")), ..form() };
        assert!(SavedConnection::from_config(&bad_port).unwrap_err().to_string().contains("SSH port"));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn agent_access_is_saved_kept_by_edits_and_never_draft_on_read_only() {
        let (store, dir) = temp_store("agent-access");
        let staging = SavedConnection::from_config(&form()).unwrap();
        assert_eq!(staging.agent_access(), Access::None, "nothing is open to agents by default");
        store.save(staging, "", None).unwrap();
        store.set_agent_access("app", Access::Draft).unwrap();
        assert_eq!(store.list().unwrap()[0].agent_access(), Access::Draft);
        assert!(fs::read_to_string(dir.join("connections.toml")).unwrap().contains("agent_access = \"draft\""));

        // Editing and renaming through the form keep it.
        let renamed = ConnectionConfig { name: "renamed".into(), project: "Other".into(), ..form() };
        store.save(SavedConnection::from_config(&renamed).unwrap(), "", Some("app")).unwrap();
        assert_eq!(store.list().unwrap()[0].agent_access(), Access::Draft);

        // None is written as no field at all.
        store.set_agent_access("renamed", Access::None).unwrap();
        assert!(!fs::read_to_string(dir.join("connections.toml")).unwrap().contains("agent_access"));

        // Read-only connections: draft is refused, and a hand-edited one reads as read.
        let prod = ConnectionConfig { name: "prod".into(), environment: Environment::Prod, ..form() };
        store.save(SavedConnection::from_config(&prod).unwrap(), "", None).unwrap();
        assert!(store.set_agent_access("prod", Access::Draft).unwrap_err().to_string().contains("read-only"));
        store.set_agent_access("prod", Access::Read).unwrap();
        let hand = SavedConnection { agent_access: Some("draft".into()), ..store.list().unwrap()[1].clone() };
        assert_eq!(hand.agent_access(), Access::Read);
        let typo = SavedConnection { agent_access: Some("write".into()), ..hand };
        assert_eq!(typo.agent_access(), Access::None);
        assert!(store.set_agent_access("ghost", Access::Read).is_err());
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn removing_forgets_the_settings_and_the_password() {
        let (store, dir) = temp_store("remove");
        for name in ["keep", "drop"] {
            let config = ConnectionConfig { name: name.into(), ..form() };
            store.save(SavedConnection::from_config(&config).unwrap(), "pw", None).unwrap();
        }
        store.remove("drop").unwrap();
        assert_eq!(names(&store), ["keep"]);
        assert_eq!(store.password("drop").unwrap(), "");
        assert_eq!(store.password("keep").unwrap(), "pw");
        assert!(store.remove("drop").unwrap_err().to_string().contains("drop"), "already gone");
        // The name is free again.
        let back = ConnectionConfig { name: "drop".into(), ..form() };
        store.save(SavedConnection::from_config(&back).unwrap(), "", None).unwrap();
        assert_eq!(names(&store), ["keep", "drop"]);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn every_form_setting_is_saved_and_read_back() {
        let saved = SavedConnection::from_config(&form()).unwrap();
        assert_eq!(saved.password_command.as_deref(), Some("op read op://db/%HOSTNAME%"));
        assert_eq!(saved.password_ttl_secs, 900);
        assert_eq!(saved.project.as_deref(), Some("Acme"));
        assert_eq!(saved.statement_timeout_secs, Some(30));
        assert_eq!(saved.port, 6543);

        let back = saved.to_config();
        assert_eq!(back.password_command, "op read op://db/%HOSTNAME%");
        assert_eq!((back.password_ttl_secs, back.project.as_str()), (900, "Acme"));
        assert_eq!(back.statement_timeout_secs, Some(30));
        assert_eq!((back.port.as_str(), back.environment), ("6543", Environment::Staging));
        assert!(back.password.is_empty(), "the password never leaves the keychain this way");
    }

    #[test]
    fn empty_form_settings_mean_none() {
        let saved = SavedConnection::from_config(&ConnectionConfig {
            password_command: "  ".into(),
            password_ttl_secs: 600,
            project: String::new(),
            statement_timeout_secs: Some(0),
            ..form()
        })
        .unwrap();
        assert_eq!(saved.password_command, None);
        assert_eq!(saved.password_ttl_secs, 0, "an expiry means nothing without a command");
        assert_eq!(saved.project, None);
        assert_eq!(saved.statement_timeout_secs, None, "0 is no limit");
    }

    #[test]
    fn a_new_connection_never_replaces_an_existing_one() {
        let (store, dir) = temp_store("dup");
        store.save(SavedConnection::from_config(&form()).unwrap(), "", None).unwrap();
        let again = SavedConnection::from_config(&ConnectionConfig { host: "other".into(), ..form() }).unwrap();
        let err = store.save(again, "", None).unwrap_err().to_string();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(store.list().unwrap()[0].host, "db.acme.io");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn editing_replaces_every_setting_in_place() {
        let (store, dir) = temp_store("edit");
        let other = ConnectionConfig { name: "first".into(), ..form() };
        store.save(SavedConnection::from_config(&other).unwrap(), "", None).unwrap();
        store.save(SavedConnection::from_config(&form()).unwrap(), "", None).unwrap();

        // Clearing a setting in the form clears it in the file.
        let edited = ConnectionConfig { password_command: String::new(), project: String::new(), statement_timeout_secs: None, ..form() };
        store.save(SavedConnection::from_config(&edited).unwrap(), "", Some("app")).unwrap();
        let list = store.list().unwrap();
        assert_eq!(list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["first", "app"], "order kept");
        assert_eq!(list[1].password_command, None);
        assert_eq!(list[1].project, None);
        assert_eq!(list[1].statement_timeout_secs, None);

        // The edited connection must exist.
        let ghost = SavedConnection::from_config(&ConnectionConfig { name: "ghost".into(), ..form() }).unwrap();
        assert!(store.save(ghost, "", Some("ghost")).unwrap_err().to_string().contains("ghost"));
        fs::remove_dir_all(dir).ok();
    }
}
