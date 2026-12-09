//! Passwords from a shell command (`op read …`, `aws rds generate-db-auth-token …`).

use std::time::Duration;

use tokio::process::Command;

use crate::{Error, Result};

/// The command is stopped after this long.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Placeholders a command may use, and the variable [`run`] sets for each.
const PLACEHOLDERS: [(&str, &str); 3] = [
    ("%HOSTNAME%", "STRATA_HOSTNAME"),
    ("%PORT%", "STRATA_PORT"),
    ("%USERNAME%", "STRATA_USERNAME"),
];

/// `command` with `%HOSTNAME%`, `%PORT%` and `%USERNAME%` replaced by
/// references to environment variables that [`run`] sets. The values never
/// become part of the script: a host such as `$(rm -rf ~)` stays data.
///
/// Each reference is double-quoted, so the value is never split into words
/// or expanded as a glob. How depends on where the placeholder sits:
/// outside quotes it gets its own (`"${VAR}"`), inside the template's
/// double quotes it already has them (`${VAR}`), and inside single quotes
/// those are closed around it (`'"${VAR}"'`).
pub fn expand(command: &str) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Quote {
        None,
        Single,
        Double,
    }
    let mut out = String::with_capacity(command.len());
    let mut quote = Quote::None;
    let mut rest = command;
    while let Some(c) = rest.chars().next() {
        if let Some((placeholder, var)) = PLACEHOLDERS.iter().find(|(p, _)| rest.starts_with(p)) {
            out.push_str(&match quote {
                Quote::None => format!("\"${{{var}}}\""),
                Quote::Double => format!("${{{var}}}"),
                Quote::Single => format!("'\"${{{var}}}\"'"),
            });
            rest = &rest[placeholder.len()..];
            continue;
        }
        let mut len = c.len_utf8();
        match (quote, c) {
            (Quote::None, '\'') => quote = Quote::Single,
            (Quote::Single, '\'') => quote = Quote::None,
            (Quote::None, '"') => quote = Quote::Double,
            (Quote::Double, '"') => quote = Quote::None,
            // An escaped character is copied with its backslash: `\"`
            // neither opens nor closes quotes.
            (Quote::None | Quote::Double, '\\') => len += rest[1..].chars().next().map_or(0, char::len_utf8),
            _ => {}
        }
        out.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    out
}

/// Most of the command's error output shown: it may echo secrets.
const STDERR_SHOWN: usize = 300;

/// Run the command through the user's login shell (apps started from the
/// Dock don't inherit the terminal's `PATH`) and return its output, trimmed.
pub async fn run(command: &str, host: &str, port: u16, user: &str) -> Result<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let script = expand(command);
    let child = Command::new(shell)
        .arg("-lc")
        .arg(&script)
        .env("STRATA_HOSTNAME", host)
        .env("STRATA_PORT", port.to_string())
        .env("STRATA_USERNAME", user)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TIMEOUT, child)
        .await
        .map_err(|_| Error::Refused(format!("The password command didn't finish within {}s.", TIMEOUT.as_secs())))?
        .map_err(|e| Error::Refused(format!("Couldn't run the password command: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let first_line = stderr.trim().lines().next().unwrap_or_default();
        let mut shown: String = first_line.chars().take(STDERR_SHOWN).collect();
        if shown.len() < stderr.trim().len() {
            shown.push('…');
        }
        return Err(Error::Refused(format!("The password command failed ({}): {shown}", output.status)));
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
    fn placeholders_become_variables() {
        assert_eq!(
            expand("vault read db/%HOSTNAME%/%USERNAME% -p %PORT%"),
            r#"vault read db/"${STRATA_HOSTNAME}"/"${STRATA_USERNAME}" -p "${STRATA_PORT}""#
        );
        assert_eq!(expand(r#"op read "db/%HOSTNAME%x""#), r#"op read "db/${STRATA_HOSTNAME}x""#);
        assert_eq!(expand("echo 'db/%HOSTNAME%'"), r#"echo 'db/'"${STRATA_HOSTNAME}"''"#);
        assert_eq!(expand(r#"echo \"%PORT%"#), r#"echo \""${STRATA_PORT}""#);
    }

    #[test]
    fn values_never_run_as_code() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let echo = |template: &str, host: &str| rt.block_on(run(template, host, 5432, "o'brien")).unwrap();
        assert_eq!(echo("printf '%s' %HOSTNAME%", "x; echo pwned"), "x; echo pwned");
        // Even inside the template's own double quotes.
        assert_eq!(echo(r#"printf '%s' "db/%HOSTNAME%""#, "$(echo pwned)"), "db/$(echo pwned)");
        assert_eq!(echo("printf '%s@%s' %USERNAME% %PORT%", "h"), "o'brien@5432");
        // Never split into words or expanded as a glob, quoted or not.
        for template in ["printf '%s' %HOSTNAME%", r#"printf '%s' "%HOSTNAME%""#, "printf '%s' '%HOSTNAME%'"] {
            assert_eq!(echo(template, "a  b *"), "a  b *", "{template}");
        }
    }

    #[test]
    fn runs_and_trims() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(rt.block_on(run("echo ' s3cret '", "h", 1, "u")).unwrap(), "s3cret");
        assert!(rt.block_on(run("exit 3", "h", 1, "u")).is_err());
        assert!(rt.block_on(run("true", "h", 1, "u")).is_err(), "empty output is an error");
    }
}
