//! The store's error type.

use std::io;

/// A data home error.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0}")]
    Io(#[from] io::Error),
    /// A JSON file that does not decode as Go would read it (`state: <name>: <error>`).
    #[error("state: {file}: {msg}")]
    Json { file: String, msg: String },
    /// Another process holds the lock (`state.ErrLocked`).
    #[error("state: locked by another process")]
    Locked,
    /// A refusal Go makes in the same place (other channel's folder, unmarked node, corrupt identity, ...).
    #[error("{0}")]
    Refused(String),
    /// A mesh rule refused the change.
    #[error("{0}")]
    Mesh(#[from] goat2_pen_proto::mesh::MeshError),
}

/// Strips arbitrary input member names from nested `strictjson` diagnostics so malformed JSON whose keys contain
/// sensitive data cannot echo those keys into `StoreError` or `Refusal`.
pub(crate) fn sanitize_json_msg(msg: &str) -> String {
    if msg.contains("duplicate member ") {
        "duplicate member".to_owned()
    } else if msg.contains("unknown member ") {
        "unknown member".to_owned()
    } else if msg.contains("only by case") {
        "member name case collision".to_owned()
    } else {
        msg.to_owned()
    }
}

impl StoreError {
    pub(crate) fn json(file: &str, e: impl std::fmt::Display) -> Self {
        StoreError::Json {
            file: file.to_owned(),
            msg: sanitize_json_msg(&e.to_string()),
        }
    }
}

/// The store's result.
pub type Result<T> = std::result::Result<T, StoreError>;
