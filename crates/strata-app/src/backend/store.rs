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
            statement_timeout_secs: config.statement_timeout_secs.filter(|s| *s > 0),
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
            statement_timeout_secs: self.statement_timeout_secs,
            ..ConnectionConfig::default()
        }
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

    /// Add a connection (`editing: None`), or replace the one named
    /// `editing`, in place. Its password goes to the keychain when one is
    /// given; an empty one keeps the stored password.
    pub fn save(&self, connection: SavedConnection, password: &str, editing: Option<&str>) -> Result<()> {
        let mut connections = self.list()?;
        let existing = connections.iter().position(|c| c.name == connection.name);
        let slot = match (editing, existing) {
            (None, Some(_)) => bail!("A connection named “{}” already exists. Pick another name.", connection.name),
            (None, None) => None,
            (Some(old), _) if old != connection.name => bail!("Renaming a connection isn't supported yet."),
            (Some(old), None) => bail!("No saved connection named “{old}”."),
            (Some(_), Some(i)) => Some(i),
        };
        if !password.is_empty() {
            keychain_entry(&connection.name)?
                .set_password(password)
                .context("saving the password to the keychain")?;
        }
        match slot {
            Some(i) => connections[i] = connection,
            None => connections.push(connection),
        }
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

    /// A store in a fresh temporary directory.
    fn temp_store(tag: &str) -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!("strata-store-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        (Store::in_dir(&dir), dir)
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

        // Renaming isn't supported, and the edited connection must exist.
        let renamed = SavedConnection::from_config(&ConnectionConfig { name: "renamed".into(), ..form() }).unwrap();
        assert!(store.save(renamed, "", Some("app")).unwrap_err().to_string().contains("Renaming"));
        let ghost = SavedConnection::from_config(&ConnectionConfig { name: "ghost".into(), ..form() }).unwrap();
        assert!(store.save(ghost, "", Some("ghost")).unwrap_err().to_string().contains("ghost"));
        fs::remove_dir_all(dir).ok();
    }
}
