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

    /// A text that the start of every session reads whole was refused: with
    /// it the start would go past its budget
    /// ([`START_BUDGET`](crate::context::START_BUDGET), #172).
    #[error("{0}")]
    PastStartBudget(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// Git did not answer about a repository that is there (#341).
    #[error(transparent)]
    Git(#[from] crate::git::Failed),

    /// The caller gave up on the operation ([`crate::Store::set_interrupt`],
    /// #314): it stopped before its next write.
    #[error("cancelled: the call was cancelled, and it stopped before its next write")]
    Cancelled,
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        if let rusqlite::Error::SqliteFailure(f, _) = &e
            && f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_COMMITHOOK
        {
            // The only commit hook is `Store::atomically`'s.
            return Error::undone_atomically();
        }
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

    /// A write refused inside [`crate::Store::atomically`] after SQLite
    /// undid its whole transaction by itself (an interrupt, a full disk, a
    /// trigger's `RAISE(ROLLBACK)`; reviews of 52bda82 and 64b70c2), or
    /// after a rollback of part of it failed, which dooms all of it (review
    /// of cdc5fd9): [`rusqlite::ffi::SQLITE_ABORT_ROLLBACK`], whether the
    /// Store refused it before it began or its commit hook refused to
    /// commit it.
    pub(crate) fn undone_atomically() -> Self {
        Error::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT_ROLLBACK),
            Some(
                "the database undid this operation's whole transaction, or could not undo a \
                 part of it (an interrupt, a full disk, no memory left): nothing it wrote \
                 stays, and it writes nothing more"
                    .to_owned(),
            ),
        ))
    }

    /// Whether it is SQLite's `SQLITE_READONLY` ("attempt to write a
    /// readonly database"), any of its extended codes: a write the file, or
    /// what holds it, does not allow, as in the sandbox of Codex's agent
    /// (#663).
    pub fn is_read_only(&self) -> bool {
        matches!(self, Error::Sqlite(e) if e.sqlite_error_code() == Some(ErrorCode::ReadOnly))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Actor, Kind, NewItem, Store};

    /// #663: a write the database refuses as read-only is told apart, with
    /// SQLite's extended codes; another failure of SQLite's, or of nomd's,
    /// is not.
    #[test]
    fn a_write_refused_as_read_only_is_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        Store::open(&db, Actor::default())
            .unwrap()
            .create_item(NewItem::new(Kind::Task, "A"))
            .unwrap();
        let mut read_only = Store::open_read_only(&db).unwrap();
        let refused = read_only
            .create_item(NewItem::new(Kind::Task, "B"))
            .unwrap_err();
        assert!(refused.is_read_only(), "{refused}");
        let sqlite = |code| {
            Error::from(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                None,
            ))
        };
        assert!(sqlite(rusqlite::ffi::SQLITE_READONLY_DBMOVED).is_read_only());
        assert!(!sqlite(rusqlite::ffi::SQLITE_BUSY).is_read_only());
        assert!(!read_only.get_item(9).unwrap_err().is_read_only());
        assert!(!Error::NotFound(9).is_read_only());
    }
}
