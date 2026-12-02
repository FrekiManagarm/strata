//! Passwords from a shell command (`op read …`, `aws rds generate-db-auth-token …`).

use std::time::Duration;

use tokio::process::Command;

use crate::{Error, Result};

/// The command is stopped after this long.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Single-quote `value` for a POSIX shell, so a host like `x; rm -rf ~`
/// stays one harmless argument.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// `command` with `%HOSTNAME%`, `%PORT%` and `%USERNAME%` replaced by
/// shell-quoted values.
pub fn expand(command: &str, host: &str, port: u16, user: &str) -> String {
    command
        .replace("%HOSTNAME%", &shell_quote(host))
        .replace("%PORT%", &shell_quote(&port.to_string()))
        .replace("%USERNAME%", &shell_quote(user))
}

/// Run the command through the user's login shell (apps started from the
/// Dock don't inherit the terminal's `PATH`) and return its output, trimmed.
pub async fn run(command: &str, host: &str, port: u16, user: &str) -> Result<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let script = expand(command, host, port, user);
    let child = Command::new(shell)
        .arg("-lc")
        .arg(&script)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TIMEOUT, child)
        .await
        .map_err(|_| Error::Refused(format!("The password command didn't finish within {}s.", TIMEOUT.as_secs())))?
        .map_err(|e| Error::Refused(format!("Couldn't run the password command: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Refused(format!(
            "The password command failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }
    let password = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if password.is_empty() {
        return Err(Error::Refused("The password command printed nothing.".into()));
    }
    Ok(password)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_quoted() {
        assert_eq!(
            expand("vault read db/%HOSTNAME%/%USERNAME% -p %PORT%", "x; rm -rf ~", 5432, "o'brien"),
            r"vault read db/'x; rm -rf ~'/'o'\''brien' -p '5432'"
        );
    }

    #[test]
    fn runs_and_trims() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(rt.block_on(run("echo ' s3cret '", "h", 1, "u")).unwrap(), "s3cret");
        assert!(rt.block_on(run("exit 3", "h", 1, "u")).is_err());
        assert!(rt.block_on(run("true", "h", 1, "u")).is_err(), "empty output is an error");
    }
}
