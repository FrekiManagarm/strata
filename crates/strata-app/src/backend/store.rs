//! Saved connections: settings in a TOML file, passwords in the system
//! keychain. The file never contains a secret.
//!
//! The connection form fills the basic fields. `password_command`,
//! `password_ttl_secs`, `project` and `statement_timeout_secs` are set by
//! hand in the file for now, and saving from the form keeps them.
//!
//! File: `~/Library/Application Support/dev.strata.Strata/connections.toml`
//! on macOS (the platform's config directory elsewhere, or
//! `$STRATA_CONFIG_DIR/connections.toml` when that variable is set).

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use strata_core::connection::{ConnectionConfig, Environment};

/// Keychain service under which passwords are stored, one entry per
/// connection name.
const KEYCHAIN_SERVICE: &str = "dev.strata.Strata";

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement_timeout_secs: Option<u64>,
}

impl SavedConnection {
    pub fn environment(&self) -> Environment {
        match self.environment.as_deref() {
            Some("local") => Environment::Local,
            Some("staging") => Environment::Staging,
            _ => Environment::Prod,
        }
    }

    /// Prod is always read-only, whatever the file says.
    pub fn read_only(&self) -> bool {
        self.read_only || self.environment().forces_read_only()
    }

    pub fn from_config(config: &ConnectionConfig) -> Result<Self> {
        let name = config.name.trim();
        if name.is_empty() {
            bail!("Give the connection a name.");
        }
        let port = if config.port.trim().is_empty() { "5432" } else { config.port.trim() };
        Ok(Self {
            name: name.to_string(),
            host: config.host.trim().to_string(),
            port: port.parse().map_err(|_| anyhow!("Port must be a number, got “{port}”."))?,
            database: config.database.trim().to_string(),
            user: config.user.trim().to_string(),
            environment: Some(config.environment.tag().to_string()),
            read_only: config.read_only || config.environment.forces_read_only(),
            password_command: None,
            password_ttl_secs: 0,
            project: None,
            statement_timeout_secs: None,
        })
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default, rename = "connection")]
    connections: Vec<SavedConnection>,
}

pub struct Store {
    path: PathBuf,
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

    /// The store kept in `dir`.
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            path: dir.into().join("connections.toml"),
        }
    }

    pub fn list(&self) -> Result<Vec<SavedConnection>> {
        if !self.path.exists() {
            return Ok(vec![]);
        }
        let text = fs::read_to_string(&self.path).with_context(|| format!("reading {}", self.path.display()))?;
        let file: File = toml::from_str(&text).with_context(|| format!("parsing {}", self.path.display()))?;
        Ok(file.connections)
    }

    /// Add or replace (by name) a connection, and store its password in the
    /// keychain when one is given. Settings the form doesn't show are kept
    /// from the previous version of the connection.
    pub fn save(&self, mut connection: SavedConnection, password: &str) -> Result<()> {
        let mut connections = self.list()?;
        if let Some(old) = connections.iter().find(|c| c.name == connection.name) {
            keep_file_only_settings(&mut connection, old);
        }
        connections.retain(|c| c.name != connection.name);
        if !password.is_empty() {
            keychain_entry(&connection.name)?
                .set_password(password)
                .context("saving the password to the keychain")?;
        }
        connections.push(connection);
        let text = toml::to_string_pretty(&File { connections })?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Write then rename, so a crash never leaves a half-written file.
        let tmp = self.path.with_extension("toml.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    /// The password stored for `name`, or empty if there is none.
    pub fn password(&self, name: &str) -> Result<String> {
        match keychain_entry(name)?.get_password() {
            Ok(p) => Ok(p),
            Err(keyring::Error::NoEntry) => Ok(String::new()),
            Err(e) => Err(e).context("reading the password from the keychain"),
        }
    }
}

/// Copy into `new` the settings only the file can set.
fn keep_file_only_settings(new: &mut SavedConnection, old: &SavedConnection) {
    new.password_command = new.password_command.take().or_else(|| old.password_command.clone());
    if new.password_ttl_secs == 0 {
        new.password_ttl_secs = old.password_ttl_secs;
    }
    new.project = new.project.take().or_else(|| old.project.clone());
    new.statement_timeout_secs = new.statement_timeout_secs.or(old.statement_timeout_secs);
}

fn keychain_entry(name: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(KEYCHAIN_SERVICE, name).context("opening the system keychain")
}

#[cfg(test)]
mod tests {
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
    }

    #[test]
    fn saving_from_the_form_keeps_file_only_settings() {
        let old: SavedConnection = toml::from_str::<File>(
            r#"
            [[connection]]
            name = "prod"
            host = "db"
            port = 5432
            database = "app"
            user = "me"
            password_command = "op read op://db/pw"
            project = "Acme"
            statement_timeout_secs = 30
        "#,
        )
        .unwrap()
        .connections
        .remove(0);
        let mut new = SavedConnection { host: "db2".into(), password_command: None, project: None, statement_timeout_secs: None, ..old.clone() };
        keep_file_only_settings(&mut new, &old);
        assert_eq!(new.host, "db2");
        assert_eq!(new.password_command.as_deref(), Some("op read op://db/pw"));
        assert_eq!(new.project.as_deref(), Some("Acme"));
        assert_eq!(new.statement_timeout_secs, Some(30));
    }
}
