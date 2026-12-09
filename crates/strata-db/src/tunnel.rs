//! SSH tunnels: reach a database through a bastion host.
//!
//! The session to Postgres runs inside a `direct-tcpip` channel of an SSH
//! connection. No local port is opened: the channel is handed straight to
//! `tokio-postgres` as its socket.
//!
//! - The bastion's host key must already be in `~/.ssh/known_hosts`, as
//!   `ssh` would have written it. An unknown or changed key is refused.
//! - Authentication uses the private key file when one is set, then the
//!   keys of the running `ssh-agent`. Keys protected by a passphrase work
//!   through the agent (`ssh-add`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::{self, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelStream, Disconnect};

use crate::{Error, Result};

/// How to reach the bastion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Private key file. Empty: only the agent's keys are tried.
    pub key_path: String,
}

/// An open tunnel. The SSH connection lives as long as this value.
pub struct Tunnel {
    handle: Handle<HostCheck>,
}

pub type TunnelStream = ChannelStream<client::Msg>;

impl Tunnel {
    /// Connect and authenticate to the bastion.
    pub async fn open(ssh: &SshParams) -> Result<Self> {
        let config = Arc::new(client::Config {
            inactivity_timeout: None,
            keepalive_interval: Some(Duration::from_secs(30)),
            nodelay: true,
            ..Default::default()
        });
        let check = HostCheck {
            host: ssh.host.clone(),
            port: ssh.port,
        };
        let connecting = client::connect(config, (ssh.host.as_str(), ssh.port), check);
        let mut handle = match tokio::time::timeout(Duration::from_secs(8), connecting).await {
            Err(_) => return Err(refused(format!("timed out reaching the SSH host {}:{}", ssh.host, ssh.port))),
            Ok(Err(HostError::Refused(why))) => return Err(refused(why)),
            Ok(Err(HostError::Ssh(e))) => {
                return Err(refused(format!("couldn't reach the SSH host {}:{}: {e}", ssh.host, ssh.port)));
            }
            Ok(Ok(handle)) => handle,
        };
        // A server that stops answering mid-login must not hang the
        // connection for good.
        match tokio::time::timeout(Duration::from_secs(20), authenticate(&mut handle, ssh)).await {
            Err(_) => return Err(refused(format!("timed out logging in to the SSH host {}:{}", ssh.host, ssh.port))),
            Ok(result) => result?,
        }
        Ok(Self { handle })
    }

    /// A channel to `host:port` as seen from the bastion.
    pub async fn stream(&self, host: &str, port: u16) -> Result<TunnelStream> {
        let channel = self
            .handle
            .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
            .await
            .map_err(|e| refused(format!("the SSH host couldn't reach {host}:{port}: {e}")))?;
        Ok(channel.into_stream())
    }

    pub async fn close(&self) {
        let _ = self.handle.disconnect(Disconnect::ByApplication, "", "en").await;
    }
}

fn refused(why: String) -> Error {
    Error::Refused(format!("SSH tunnel: {why}"))
}

/// Try the key file, then the agent.
async fn authenticate(handle: &mut Handle<HostCheck>, ssh: &SshParams) -> Result<()> {
    let user = ssh.user.as_str();
    let ssh_err = |e: russh::Error| refused(format!("authentication failed: {e}"));
    let mut key_problem = None;
    if !ssh.key_path.trim().is_empty() {
        let path = expand_home(ssh.key_path.trim());
        match keys::load_secret_key(&path, None) {
            Ok(key) => {
                let hash = handle.best_supported_rsa_hash().await.map_err(ssh_err)?.flatten();
                let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                if handle.authenticate_publickey(user, key).await.map_err(ssh_err)?.success() {
                    return Ok(());
                }
                key_problem = Some(format!("{} was not accepted for {user}", path.display()));
            }
            Err(keys::Error::KeyIsEncrypted) => {
                key_problem = Some(format!(
                    "{} is protected by a passphrase; add it to the agent with `ssh-add`",
                    path.display()
                ));
            }
            Err(e) => key_problem = Some(format!("couldn't read {}: {e}", path.display())),
        }
    }
    if try_agent(handle, user).await? {
        return Ok(());
    }
    Err(refused(match key_problem {
        Some(problem) => problem,
        None => format!("no key from ssh-agent was accepted for {user}; set a private key"),
    }))
}

/// Offer each key of the agent in turn. `false`: no agent, or none worked.
#[cfg(unix)]
async fn try_agent(handle: &mut Handle<HostCheck>, user: &str) -> Result<bool> {
    let Ok(mut agent) = keys::agent::client::AgentClient::connect_env().await else {
        return Ok(false);
    };
    let Ok(identities) = agent.request_identities().await else {
        return Ok(false);
    };
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(|e| refused(format!("authentication failed: {e}")))?
        .flatten();
    for identity in identities {
        let key = identity.public_key().into_owned();
        if let Ok(result) = handle.authenticate_publickey_with(user, key, hash, &mut agent).await
            && result.success()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(not(unix))]
async fn try_agent(_handle: &mut Handle<HostCheck>, _user: &str) -> Result<bool> {
    Ok(false)
}

/// `~/x` → `$HOME/x`.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Accepts the bastion only if its key is in `~/.ssh/known_hosts`.
struct HostCheck {
    host: String,
    port: u16,
}

#[derive(Debug)]
enum HostError {
    Refused(String),
    Ssh(russh::Error),
}

impl From<russh::Error> for HostError {
    fn from(e: russh::Error) -> Self {
        HostError::Ssh(e)
    }
}

impl client::Handler for HostCheck {
    type Error = HostError;

    async fn check_server_key(&mut self, server: &PublicKeyOrCertificate) -> Result<bool, HostError> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = server else {
            return Err(HostError::Refused("host certificates aren't supported".into()));
        };
        let target = if self.port == 22 { self.host.clone() } else { format!("[{}]:{}", self.host, self.port) };
        let refusal = match keys::check_known_hosts(&self.host, self.port, key) {
            Ok(true) => return Ok(true),
            Ok(false) => format!(
                "{target} isn't in ~/.ssh/known_hosts (key {}). Connect once with `ssh` to check and trust it.",
                key.fingerprint(Default::default())
            ),
            Err(keys::Error::KeyChanged { line }) => format!(
                "the host key of {target} doesn't match line {line} of ~/.ssh/known_hosts. \
                 Someone may be intercepting the connection; check with your admin before updating it."
            ),
            Err(e) => format!("couldn't check ~/.ssh/known_hosts: {e}"),
        };
        Err(HostError::Refused(refusal))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_is_expanded() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(expand_home("~/.ssh/id_ed25519"), home.join(".ssh/id_ed25519"));
        assert_eq!(expand_home("/etc/key"), PathBuf::from("/etc/key"));
    }

    #[tokio::test]
    async fn an_unreachable_bastion_is_reported() {
        let ssh = SshParams {
            host: "127.0.0.1".into(),
            port: 1,
            user: "nobody".into(),
            key_path: String::new(),
        };
        let err = Tunnel::open(&ssh).await.err().expect("nothing listens on port 1");
        assert!(err.to_string().starts_with("SSH tunnel: couldn't reach the SSH host 127.0.0.1:1"), "{err}");
    }
}
