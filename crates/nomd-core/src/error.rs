use rusqlite::ErrorCode;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Sqlite(rusqlite::Error),

    #[error(
        "database schema version {found} is newer than this nomd supports ({supported}); upgrade nomd"
    )]
    SchemaTooNew { found: i64, supported: i64 },

    #[error("item {0} not found")]
    NotFound(i64),

    /// The operation was refused: by a validation in the core or by a
    /// constraint/trigger in the database.
    #[error("{0}")]
    Invalid(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        // Constraint failures (CHECK, triggers' RAISE) are refusals, not crashes.
        if let rusqlite::Error::SqliteFailure(f, Some(msg)) = &e
            && f.code == ErrorCode::ConstraintViolation
        {
            return Error::Invalid(msg.clone());
        }
        Error::Sqlite(e)
    }
}

impl Error {
    pub(crate) fn invalid(msg: impl Into<String>) -> Self {
        Error::Invalid(msg.into())
    }
}
