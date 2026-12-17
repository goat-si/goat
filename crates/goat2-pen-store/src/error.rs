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

impl StoreError {
    pub(crate) fn json(file: &str, e: impl std::fmt::Display) -> Self {
        StoreError::Json {
            file: file.to_owned(),
            msg: e.to_string(),
        }
    }
}

/// The store's result.
pub type Result<T> = std::result::Result<T, StoreError>;
