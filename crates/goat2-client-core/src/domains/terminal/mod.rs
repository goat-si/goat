//! Interactive PTY terminal session catalog and control state (`M1-H1`).
//!
//! Owns session lifecycle, active selection, resize debounce scheduling, scrollback/title
//! metadata, and reconnect generation fencing while keeping raw VT rendering cleanly decoupled
//! for GhosttyKit / `libghostty-vt`.

mod binary_frame;
mod ergonomics;
mod store;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_binary_frame;

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use binary_frame::{
    DecodedTerminalOutput, StreamingUtf8Decoder, TERMINAL_BINARY_FLAG_GAP,
    TERMINAL_BINARY_FLAG_RESET, TERMINAL_BINARY_HEADER_LEN, TERMINAL_BINARY_MAGIC,
    TERMINAL_BINARY_MAX_FRAME_BYTES, TERMINAL_BINARY_VERSION_OUTPUT, TERMINAL_WS_BINARY_CAP,
    TerminalBinaryCodecError, decode_legacy_terminal_output_json, decode_terminal_output,
    encode_terminal_input_json, encode_terminal_output, is_terminal_binary_frame,
};
pub use ergonomics::{
    MAX_TERMINAL_FONT_PT, MIN_TERMINAL_FONT_PT, TERMINAL_FONT_STEP_PT, TerminalBarKey,
    terminal_key_bar, terminal_pinch_font_size,
};
pub use store::TerminalStore;

/// Minimum allowed terminal width in character cells.
pub const MIN_TERMINAL_COLS: u16 = 2;
/// Maximum allowed terminal width in character cells.
pub const MAX_TERMINAL_COLS: u16 = 500;
/// Minimum allowed terminal height in character cells.
pub const MIN_TERMINAL_ROWS: u16 = 1;
/// Maximum allowed terminal height in character cells.
pub const MAX_TERMINAL_ROWS: u16 = 200;
/// Default resize debounce window in monotonic milliseconds.
pub const DEFAULT_RESIZE_DEBOUNCE_MS: u64 = 75;
/// Default maximum scrollback line metadata ceiling.
pub const DEFAULT_SCROLLBACK_LIMIT: u32 = 10_000;
/// Overhead bytes charged per queued terminal change event during pull-drain batching.
pub const TERMINAL_CHANGE_OVERHEAD_BYTES: u64 = 64;

/// PTY terminal grid dimensions in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDimensions {
    pub cols: u16,
    pub rows: u16,
}

impl TerminalDimensions {
    /// Validate that grid dimensions fall within safe PTY bounds.
    pub fn validate(self) -> Result<Self, TerminalDomainError> {
        if !(MIN_TERMINAL_COLS..=MAX_TERMINAL_COLS).contains(&self.cols)
            || !(MIN_TERMINAL_ROWS..=MAX_TERMINAL_ROWS).contains(&self.rows)
        {
            return Err(TerminalDomainError::InvalidDimensions {
                cols: self.cols,
                rows: self.rows,
            });
        }
        Ok(self)
    }
}

/// Typed error surface for terminal session catalog and control operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TerminalDomainError {
    #[error("terminal dimensions {cols}x{rows} are invalid")]
    InvalidDimensions { cols: u16, rows: u16 },
    #[error("terminal session `{session_id}` is closed")]
    SessionClosed { session_id: String },
    #[error("terminal session `{session_id}` was not found")]
    SessionNotFound { session_id: String },
    #[error(
        "stale reconnect generation for terminal `{session_id}` (current {current}, got {got})"
    )]
    StaleGeneration {
        session_id: String,
        current: u64,
        got: u64,
    },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Lifecycle state of a tracked PTY terminal session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalStatus {
    Starting,
    Running,
    Reconnecting,
    Exited,
    Closed,
    Error,
}

impl TerminalStatus {
    /// Whether the session still accepts interactive resize/control operations.
    pub fn is_interactive(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Reconnecting)
    }
}

/// Output stream attach cursor tracked alongside reconnect generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalCursor {
    pub epoch: u64,
    pub byte_offset: u64,
}

/// Scrollback, title, and mode metadata kept decoupled from VT cell storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalMetadata {
    pub title: String,
    pub scrollback_lines: u32,
    pub scrollback_limit: u32,
    pub alt_screen: bool,
    pub bell_count: u64,
    pub last_output_at_ms: Option<u64>,
}

impl Default for TerminalMetadata {
    fn default() -> Self {
        Self {
            title: String::new(),
            scrollback_lines: 0,
            scrollback_limit: DEFAULT_SCROLLBACK_LIMIT,
            alt_screen: false,
            bell_count: 0,
            last_output_at_ms: None,
        }
    }
}

/// Partial metadata update applied under reconnect generation fencing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalMetadataPatch {
    pub title: Option<String>,
    pub scrollback_lines: Option<u32>,
    pub scrollback_limit: Option<u32>,
    pub alt_screen: Option<bool>,
    pub bell_delta: u64,
    pub last_output_at_ms: Option<u64>,
    pub cursor: Option<TerminalCursor>,
}

/// Deterministic resize debounce state for a single terminal session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResizeState {
    pub committed: TerminalDimensions,
    pub pending: Option<TerminalDimensions>,
    pub pending_since_ms: Option<u64>,
    pub debounce_until_ms: Option<u64>,
    pub last_flushed_ms: Option<u64>,
}

/// Result of requesting a resize on a terminal session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminalResizeOutcome {
    Unchanged,
    Cancelled,
    Debounced { flush_at_ms: u64 },
}

/// A resize that has matured past its debounce deadline and should be sent over RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResizeCommit {
    pub session_id: String,
    pub dimensions: TerminalDimensions,
    pub reconnect_generation: u64,
}

/// Input descriptor used to register or refresh a terminal session in the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSessionInput {
    pub session_id: String,
    pub environment_id: String,
    pub thread_id: String,
    pub cwd: String,
    pub title: String,
    pub dimensions: TerminalDimensions,
    pub status: TerminalStatus,
    pub reconnect_generation: u64,
    pub scrollback_limit: Option<u32>,
}

/// Projected state of one terminal session in the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSession {
    pub session_id: String,
    pub environment_id: String,
    pub thread_id: String,
    pub cwd: String,
    pub status: TerminalStatus,
    pub exit_code: Option<i32>,
    pub dimensions: TerminalDimensions,
    pub resize_state: TerminalResizeState,
    pub metadata: TerminalMetadata,
    pub reconnect_generation: u64,
    pub cursor: TerminalCursor,
}

/// Complete terminal catalog snapshot for initial UI hydration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSnapshot {
    pub revision: u64,
    pub active_session_id: Option<String>,
    pub resize_debounce_ms: u64,
    pub sessions: Vec<TerminalSession>,
}

/// Incremental change emitted by [`TerminalStore`] for pull-drain subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminalChange {
    SessionUpserted {
        session_id: String,
        status: TerminalStatus,
        reconnect_generation: u64,
    },
    SessionRemoved {
        session_id: String,
    },
    ActiveSessionChanged {
        session_id: Option<String>,
    },
    ResizeScheduled {
        session_id: String,
        cols: u16,
        rows: u16,
        flush_at_ms: u64,
    },
    ResizeCancelled {
        session_id: String,
    },
    SessionResized {
        session_id: String,
        cols: u16,
        rows: u16,
    },
    MetadataUpdated {
        session_id: String,
        title: String,
        scrollback_lines: u32,
        alt_screen: bool,
    },
    ReconnectStarted {
        session_id: String,
        reconnect_generation: u64,
    },
    Reconnected {
        session_id: String,
        reconnect_generation: u64,
        epoch: u64,
        byte_offset: u64,
    },
    SessionStatusChanged {
        session_id: String,
        status: TerminalStatus,
        exit_code: Option<i32>,
    },
}

impl TerminalChange {
    pub(crate) fn byte_cost(&self) -> u64 {
        let extra = match self {
            Self::SessionUpserted { session_id, .. }
            | Self::SessionRemoved { session_id }
            | Self::ResizeScheduled { session_id, .. }
            | Self::ResizeCancelled { session_id }
            | Self::SessionResized { session_id, .. }
            | Self::ReconnectStarted { session_id, .. }
            | Self::Reconnected { session_id, .. }
            | Self::SessionStatusChanged { session_id, .. } => session_id.len() as u64,
            Self::ActiveSessionChanged { session_id } => {
                session_id.as_ref().map_or(0, |s| s.len() as u64)
            }
            Self::MetadataUpdated {
                session_id, title, ..
            } => (session_id.len() + title.len()) as u64,
        };
        TERMINAL_CHANGE_OVERHEAD_BYTES.saturating_add(extra)
    }
}

/// Byte-budgeted batch returned by [`TerminalStore::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<TerminalChange>,
    pub has_more: bool,
}
