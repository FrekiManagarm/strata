//! Saved connections: settings in a TOML file, passwords in the system
//! keychain. The file never contains a secret.
//!
//! File: `~/Library/Application Support/dev.strata.Strata/connections.toml`
//! on macOS (the platform's config directory elsewhere).

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::domain::connection::{ConnectionColor, ConnectionConfig, Environment};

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
    /// Icon tint in the explorer (`gray`, `red`, … see [`ConnectionColor`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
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

    pub fn color(&self) -> Option<ConnectionColor> {
        self.color.as_deref().and_then(ConnectionColor::from_tag)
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
        let seconds = |label: &str, raw: &str| -> Result<Option<u64>> {
            let raw = raw.trim().trim_end_matches('s').trim();
            if raw.is_empty() {
                return Ok(None);
            }
            raw.parse()
                .map(Some)
                .map_err(|_| anyhow!("{label} must be a number of seconds, got “{raw}”."))
        };
        let non_empty = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        Ok(Self {
            name: name.to_string(),
            host: config.host.trim().to_string(),
            port: port.parse().map_err(|_| anyhow!("Port must be a number, got “{port}”."))?,
            database: config.database.trim().to_string(),
            user: config.user.trim().to_string(),
            environment: Some(config.environment.tag().to_string()),
            read_only: config.read_only || config.environment.forces_read_only(),
            password_command: non_empty(&config.password_command),
            password_ttl_secs: seconds("Expires after", &config.password_ttl)?.unwrap_or(0),
            color: config.color.map(|c| c.tag().to_string()),
            project: non_empty(&config.project),
            statement_timeout_secs: seconds("Statement timeout", &config.statement_timeout)?.filter(|s| *s > 0),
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
    /// The store in the user's config directory.
    pub fn open() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("dev", "strata", "Strata")
            .ok_or_else(|| anyhow!("no home directory to keep connections in"))?;
        Ok(Self {
            path: dirs.config_dir().join("connections.toml"),
        })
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
    /// keychain when one is given.
    pub fn save(&self, connection: SavedConnection, password: &str) -> Result<()> {
        let mut connections = self.list()?;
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
        assert_eq!(dev.color(), None);
    }
}
