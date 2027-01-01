use std::error::Error as _;
use std::fmt;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", PgMessage(.0))]
    Postgres(#[from] tokio_postgres::Error),
    #[error("TLS setup failed: {0}")]
    Tls(#[from] rustls::Error),
    /// Strata itself declined (unsupported statement, row count mismatch…).
    #[error("{0}")]
    Refused(String),
    /// Apply found a row changed or deleted since it was read: nothing
    /// was written.
    #[error("{0}")]
    Conflict(String),
    /// The connection broke while Apply was committing: Postgres may have
    /// stored everything, or nothing. Trying again could insert rows twice.
    #[error(
        "The connection was lost while saving ({0}). Postgres stored either all of the changes or none of them: check the table before applying again."
    )]
    Unknown(String),
    #[error("the database thread stopped")]
    Stopped,
}

/// Server errors the way psql prints them (`ERROR: …`, `DETAIL: …`,
/// `HINT: …`); client errors with their cause (`Connection refused`).
struct PgMessage<'a>(&'a tokio_postgres::Error);

impl fmt::Display for PgMessage<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(db) = self.0.as_db_error() {
            write!(f, "{}: {}", db.severity(), db.message())?;
            if let Some(detail) = db.detail() {
                write!(f, "\nDETAIL: {detail}")?;
            }
            if let Some(hint) = db.hint() {
                write!(f, "\nHINT: {hint}")?;
            }
            return Ok(());
        }
        write!(f, "{}", self.0)?;
        if let Some(source) = self.0.source() {
            write!(f, ": {source}")?;
        }
        Ok(())
    }
}
