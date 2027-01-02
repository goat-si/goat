use std::io;

/// Errors returned by the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("card index: {0}")]
    Index(#[from] rusqlite::Error),
    #[error("card index open failed: {source} ({diagnostic})")]
    IndexOpen {
        #[source]
        source: rusqlite::Error,
        diagnostic: Box<crate::sqlite_open_diag::SqliteOpenDiagnostic>,
    },
    #[error("sqlite migration preflight: {0}")]
    MigrationPreflight(#[from] crate::sqlite_space::MigrationPreflightError),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the data directory is locked by another store")]
    Locked,
    #[error("thread {0} does not exist")]
    ThreadMissing(String),
    #[error("thread {0} already exists")]
    ThreadExists(String),
    #[error("invalid thread id {0:?}: use 1-128 of A-Z a-z 0-9 . _ - and do not start with a dot")]
    InvalidThreadId(String),
    #[error("thread {thread}: corrupt log: {detail}")]
    CorruptLog { thread: String, detail: String },
    #[error(
        "thread {thread}: line {seq} has type {kind:?} and v {v}, which this build cannot fold"
    )]
    UnsupportedEvent {
        thread: String,
        seq: u64,
        kind: String,
        v: u64,
    },
    #[error("payload too large: {0}")]
    PayloadTooLarge(String),
    #[error("invalid event: {0}")]
    InvalidEvent(String),
    #[error("invalid cursor: {0}")]
    InvalidCursor(String),
    #[error("invalid page limit {0} (1..=512)")]
    InvalidLimit(u32),
    #[error("invalid blob path {0:?}")]
    InvalidBlobPath(String),
    #[error(
        "thread {thread}: a write failed ({detail}); the thread accepts no writes until the store is reopened"
    )]
    Poisoned { thread: String, detail: String },
}

pub type Result<T> = std::result::Result<T, StoreError>;

impl StoreError {
    /// Wraps a SQLite open error with a non-mutating `statfs` + `W_OK` diagnostic probe when the
    /// underlying SQLite error is `CANTOPEN` or `IOERR`.
    pub fn index_open(path: &std::path::Path, source: rusqlite::Error) -> Self {
        if crate::sqlite_open_diag::is_open_storage_error(&source) {
            let diagnostic = crate::sqlite_open_diag::probe_sqlite_open_failure(path, &source);
            Self::IndexOpen {
                source,
                diagnostic: Box::new(diagnostic),
            }
        } else {
            Self::Index(source)
        }
    }

    /// Structured storage diagnostic metadata attached when opening the card index failed with
    /// `SQLITE_CANTOPEN` or `SQLITE_IOERR`.
    pub fn sqlite_open_diagnostic(&self) -> Option<&crate::sqlite_open_diag::SqliteOpenDiagnostic> {
        match self {
            Self::IndexOpen { diagnostic, .. } => Some(diagnostic),
            _ => None,
        }
    }

    /// The store refused a write before it touched the thread: an event broke a rule (a value
    /// this build does not know, a line over the size limit, a transition the fold forbids).
    /// Nothing was written, the thread's health is unchanged and the next valid write succeeds.
    /// Every other error from a write may leave its outcome unknown (I/O, index, a poisoned or
    /// quarantined log).
    pub fn is_refused_write(&self) -> bool {
        matches!(self, Self::InvalidEvent(_) | Self::PayloadTooLarge(_))
    }
}
