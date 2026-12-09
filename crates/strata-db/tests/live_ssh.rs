//! The SSH tunnel against a real `sshd` and a real Postgres.
//!
//! Skipped unless both `STRATA_TEST_DATABASE_URL` and `STRATA_TEST_SSH`
//! are set. `scripts/test-all.sh` starts a throwaway `sshd` for it when
//! one is installed. `STRATA_TEST_SSH` is `user@host:port`;
//! `STRATA_TEST_SSH_KEY` is a private key the server accepts, and
//! `STRATA_TEST_SSH_HOST_KEY` the server's public host key file.
//!
//! The tunnel reads `~/.ssh/known_hosts`, so this test points `HOME` at a
//! temporary directory: it is alone in its binary for that reason.

mod common;

use std::path::PathBuf;

use strata_db::{Db, SshParams};

struct Setup {
    ssh: SshParams,
    host_key: String,
    home: PathBuf,
}

fn setup() -> Option<Setup> {
    let target = std::env::var("STRATA_TEST_SSH").ok()?;
    let (user, address) = target.split_once('@').expect("STRATA_TEST_SSH is user@host:port");
    let (host, port) = address.rsplit_once(':').expect("STRATA_TEST_SSH is user@host:port");
    let key = std::env::var("STRATA_TEST_SSH_KEY").expect("STRATA_TEST_SSH_KEY");
    let host_key_file = std::env::var("STRATA_TEST_SSH_HOST_KEY").expect("STRATA_TEST_SSH_HOST_KEY");
    let host_key = std::fs::read_to_string(host_key_file).unwrap();
    let host_key = host_key.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    let home = std::env::temp_dir().join(format!("strata-ssh-home-{}", std::process::id()));
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    // SAFETY: set before any thread of this test binary reads the
    // environment (the database runtime is started afterwards).
    unsafe { std::env::set_var("HOME", &home) };
    Some(Setup {
        ssh: SshParams { host: host.into(), port: port.parse().unwrap(), user: user.into(), key_path: key },
        host_key,
        home,
    })
}

#[test]
fn the_tunnel_reaches_postgres_and_checks_the_bastion() {
    let (Some(p), Some(s)) = (common::params(), setup()) else {
        eprintln!("skipped: STRATA_TEST_DATABASE_URL and STRATA_TEST_SSH are needed");
        return;
    };
    let known_hosts = s.home.join(".ssh/known_hosts");
    let entry = |key: &str| format!("[{}]:{} {key}\n", s.ssh.host, s.ssh.port);
    let db = Db::new().unwrap();
    let through = |ssh: SshParams| strata_db::ConnectParams { name: "ssh".into(), ssh: Some(ssh), ..p.clone() };

    // An unknown bastion is refused, with its fingerprint.
    std::fs::write(&known_hosts, "").unwrap();
    let err = db.test(&through(s.ssh.clone())).unwrap_err().to_string();
    assert!(err.contains("isn't in ~/.ssh/known_hosts") && err.contains("SHA256:"), "{err}");

    // A known one: the session runs through the tunnel.
    std::fs::write(&known_hosts, entry(&s.host_key)).unwrap();
    let info = db.test(&through(s.ssh.clone())).unwrap();
    assert!(info.version.starts_with("PostgreSQL "), "{}", info.version);

    // A statement running through the tunnel can be cancelled through it.
    common::assert_cancels(&db, &strata_db::ConnectParams { statement_timeout_secs: None, ..through(s.ssh.clone()) });

    // A key the server doesn't accept, or one that isn't there.
    let stranger = SshParams { user: "nobody-strata".into(), ..s.ssh.clone() };
    let err = db.test(&through(stranger)).unwrap_err().to_string();
    assert!(err.starts_with("SSH tunnel:") && err.contains("nobody-strata"), "{err}");
    let missing = SshParams { key_path: "~/.ssh/missing".into(), ..s.ssh.clone() };
    let err = db.test(&through(missing)).unwrap_err().to_string();
    assert!(err.contains("couldn't read") && err.contains(".ssh/missing"), "{err}");

    // The database must be reachable from the bastion.
    let nowhere = strata_db::ConnectParams { port: 1, ..through(s.ssh.clone()) };
    let err = db.test(&nowhere).unwrap_err().to_string();
    assert!(err.contains("couldn't reach") && err.contains(":1"), "{err}");

    // A different key of the same type for that host is refused outright.
    // The client key is ed25519 like the host key, so it stands in.
    let other = std::fs::read_to_string(format!("{}.pub", s.ssh.key_path)).unwrap();
    let other = other.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    std::fs::write(&known_hosts, entry(&other)).unwrap();
    let err = db.test(&through(s.ssh.clone())).unwrap_err().to_string();
    assert!(err.contains("doesn't match line 1"), "{err}");

    std::fs::remove_dir_all(&s.home).ok();
}
