use rusqlite::ErrorCode;

/// Why a cache call did not do its work. Lifecycle refusals (`Paused`, `Suspended`, `StaleGeneration`,
/// `Interrupted`) are expected around app transitions; the caller drops or retries the work under the current
/// generation.
#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    /// The app is resigning active (`pause_writes`): optional writes and speculative reads are not admitted.
    #[error("cache is paused: optional work is not admitted while the app resigns active")]
    Paused,
    /// The cache is draining or closed for the background (`quiesce_and_close`): nothing is admitted.
    #[error("cache is suspended for the background")]
    Suspended,
    /// A connection failed to close during a drain (`Phase::Faulted`); this cache admits nothing any more.
    #[error("cache is faulted: a connection failed to close")]
    Faulted,
    /// The work was started under another lifecycle generation; it never commits.
    #[error("generation {submitted} is not the current generation {current}")]
    StaleGeneration { submitted: u64, current: u64 },
    /// The suspension deadline passed before the work finished; its transaction was rolled back.
    #[error("interrupted by the suspension deadline")]
    Interrupted,
    /// Another connection (another process) held the write lock for the whole retry budget.
    #[error("database stayed locked by another connection for {waited_ms} ms")]
    Busy { waited_ms: u64 },
    #[error("scope {scope}: expected cursor {expected}, stored cursor {actual}")]
    CursorMismatch {
        scope: String,
        expected: u64,
        actual: u64,
    },
    #[error("scope {scope}: delta seq {got} does not follow cursor {expected_prev}")]
    SeqGap {
        scope: String,
        expected_prev: u64,
        got: u64,
    },
    #[error("scope {scope} has no baseline")]
    UnknownScope { scope: String },
    #[error("invalid cache write: {0}")]
    InvalidInput(String),
    #[error("unsupported cache schema version {0}")]
    UnsupportedSchema(i64),
    #[error("journal mode is {0}, not the one this folder needs")]
    NotWal(String),
    #[error("locking mode is {0}, expected normal")]
    NotNormalLocking(String),
    #[error("the cache writer thread stopped")]
    WriterGone,
    #[error(transparent)]
    Sqlite(rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<rusqlite::Error> for CacheError {
    fn from(err: rusqlite::Error) -> Self {
        match err.sqlite_error_code() {
            Some(ErrorCode::OperationInterrupted) => CacheError::Interrupted,
            _ => CacheError::Sqlite(err),
        }
    }
}

pub(crate) fn is_busy(err: &CacheError) -> bool {
    matches!(err, CacheError::Sqlite(e) if matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)))
}
