//! UniFFI record and enum adapters for `goat2_client_core::domains::terminal`.

use goat2_client_core::domains::terminal::{
    TerminalChange, TerminalChangeBatch, TerminalCursor, TerminalDimensions, TerminalMetadata,
    TerminalMetadataPatch, TerminalResizeCommit, TerminalResizeOutcome, TerminalResizeState,
    TerminalSession, TerminalSessionInput, TerminalSnapshot, TerminalStatus,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalDimensions {
    pub cols: u16,
    pub rows: u16,
}

impl From<FfiTerminalDimensions> for TerminalDimensions {
    fn from(d: FfiTerminalDimensions) -> Self {
        Self {
            cols: d.cols,
            rows: d.rows,
        }
    }
}

impl From<TerminalDimensions> for FfiTerminalDimensions {
    fn from(d: TerminalDimensions) -> Self {
        Self {
            cols: d.cols,
            rows: d.rows,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTerminalStatus {
    Starting,
    Running,
    Reconnecting,
    Exited,
    Closed,
    Error,
}

impl From<FfiTerminalStatus> for TerminalStatus {
    fn from(s: FfiTerminalStatus) -> Self {
        match s {
            FfiTerminalStatus::Starting => Self::Starting,
            FfiTerminalStatus::Running => Self::Running,
            FfiTerminalStatus::Reconnecting => Self::Reconnecting,
            FfiTerminalStatus::Exited => Self::Exited,
            FfiTerminalStatus::Closed => Self::Closed,
            FfiTerminalStatus::Error => Self::Error,
        }
    }
}

impl From<TerminalStatus> for FfiTerminalStatus {
    fn from(s: TerminalStatus) -> Self {
        match s {
            TerminalStatus::Starting => Self::Starting,
            TerminalStatus::Running => Self::Running,
            TerminalStatus::Reconnecting => Self::Reconnecting,
            TerminalStatus::Exited => Self::Exited,
            TerminalStatus::Closed => Self::Closed,
            TerminalStatus::Error => Self::Error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalCursor {
    pub epoch: u64,
    pub byte_offset: u64,
}

impl From<FfiTerminalCursor> for TerminalCursor {
    fn from(c: FfiTerminalCursor) -> Self {
        Self {
            epoch: c.epoch,
            byte_offset: c.byte_offset,
        }
    }
}

impl From<TerminalCursor> for FfiTerminalCursor {
    fn from(c: TerminalCursor) -> Self {
        Self {
            epoch: c.epoch,
            byte_offset: c.byte_offset,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalMetadata {
    pub title: String,
    pub scrollback_lines: u32,
    pub scrollback_limit: u32,
    pub alt_screen: bool,
    pub bell_count: u64,
    pub last_output_at_ms: Option<u64>,
}

impl From<TerminalMetadata> for FfiTerminalMetadata {
    fn from(m: TerminalMetadata) -> Self {
        Self {
            title: m.title,
            scrollback_lines: m.scrollback_lines,
            scrollback_limit: m.scrollback_limit,
            alt_screen: m.alt_screen,
            bell_count: m.bell_count,
            last_output_at_ms: m.last_output_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalMetadataPatch {
    pub title: Option<String>,
    pub scrollback_lines: Option<u32>,
    pub scrollback_limit: Option<u32>,
    pub alt_screen: Option<bool>,
    pub bell_delta: u64,
    pub last_output_at_ms: Option<u64>,
    pub cursor: Option<FfiTerminalCursor>,
}

impl From<FfiTerminalMetadataPatch> for TerminalMetadataPatch {
    fn from(p: FfiTerminalMetadataPatch) -> Self {
        Self {
            title: p.title,
            scrollback_lines: p.scrollback_lines,
            scrollback_limit: p.scrollback_limit,
            alt_screen: p.alt_screen,
            bell_delta: p.bell_delta,
            last_output_at_ms: p.last_output_at_ms,
            cursor: p.cursor.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalResizeState {
    pub committed: FfiTerminalDimensions,
    pub pending: Option<FfiTerminalDimensions>,
    pub pending_since_ms: Option<u64>,
    pub debounce_until_ms: Option<u64>,
    pub last_flushed_ms: Option<u64>,
}

impl From<TerminalResizeState> for FfiTerminalResizeState {
    fn from(r: TerminalResizeState) -> Self {
        Self {
            committed: r.committed.into(),
            pending: r.pending.map(Into::into),
            pending_since_ms: r.pending_since_ms,
            debounce_until_ms: r.debounce_until_ms,
            last_flushed_ms: r.last_flushed_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTerminalResizeOutcome {
    Unchanged,
    Cancelled,
    Debounced { flush_at_ms: u64 },
}

impl From<TerminalResizeOutcome> for FfiTerminalResizeOutcome {
    fn from(o: TerminalResizeOutcome) -> Self {
        match o {
            TerminalResizeOutcome::Unchanged => Self::Unchanged,
            TerminalResizeOutcome::Cancelled => Self::Cancelled,
            TerminalResizeOutcome::Debounced { flush_at_ms } => Self::Debounced { flush_at_ms },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalResizeCommit {
    pub session_id: String,
    pub dimensions: FfiTerminalDimensions,
    pub reconnect_generation: u64,
}

impl From<TerminalResizeCommit> for FfiTerminalResizeCommit {
    fn from(c: TerminalResizeCommit) -> Self {
        Self {
            session_id: c.session_id,
            dimensions: c.dimensions.into(),
            reconnect_generation: c.reconnect_generation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalSessionInput {
    pub session_id: String,
    pub environment_id: String,
    pub thread_id: String,
    pub cwd: String,
    pub title: String,
    pub dimensions: FfiTerminalDimensions,
    pub status: FfiTerminalStatus,
    pub reconnect_generation: u64,
    pub scrollback_limit: Option<u32>,
}

impl From<FfiTerminalSessionInput> for TerminalSessionInput {
    fn from(i: FfiTerminalSessionInput) -> Self {
        Self {
            session_id: i.session_id,
            environment_id: i.environment_id,
            thread_id: i.thread_id,
            cwd: i.cwd,
            title: i.title,
            dimensions: i.dimensions.into(),
            status: i.status.into(),
            reconnect_generation: i.reconnect_generation,
            scrollback_limit: i.scrollback_limit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalSession {
    pub session_id: String,
    pub environment_id: String,
    pub thread_id: String,
    pub cwd: String,
    pub status: FfiTerminalStatus,
    pub exit_code: Option<i32>,
    pub dimensions: FfiTerminalDimensions,
    pub resize_state: FfiTerminalResizeState,
    pub metadata: FfiTerminalMetadata,
    pub reconnect_generation: u64,
    pub cursor: FfiTerminalCursor,
}

impl From<TerminalSession> for FfiTerminalSession {
    fn from(s: TerminalSession) -> Self {
        Self {
            session_id: s.session_id,
            environment_id: s.environment_id,
            thread_id: s.thread_id,
            cwd: s.cwd,
            status: s.status.into(),
            exit_code: s.exit_code,
            dimensions: s.dimensions.into(),
            resize_state: s.resize_state.into(),
            metadata: s.metadata.into(),
            reconnect_generation: s.reconnect_generation,
            cursor: s.cursor.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalSnapshot {
    pub revision: u64,
    pub active_session_id: Option<String>,
    pub resize_debounce_ms: u64,
    pub sessions: Vec<FfiTerminalSession>,
}

impl From<TerminalSnapshot> for FfiTerminalSnapshot {
    fn from(s: TerminalSnapshot) -> Self {
        Self {
            revision: s.revision,
            active_session_id: s.active_session_id,
            resize_debounce_ms: s.resize_debounce_ms,
            sessions: s.sessions.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTerminalChange {
    SessionUpserted {
        session_id: String,
        status: FfiTerminalStatus,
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
        status: FfiTerminalStatus,
        exit_code: Option<i32>,
    },
}

impl From<TerminalChange> for FfiTerminalChange {
    fn from(c: TerminalChange) -> Self {
        match c {
            TerminalChange::SessionUpserted {
                session_id,
                status,
                reconnect_generation,
            } => Self::SessionUpserted {
                session_id,
                status: status.into(),
                reconnect_generation,
            },
            TerminalChange::SessionRemoved { session_id } => Self::SessionRemoved { session_id },
            TerminalChange::ActiveSessionChanged { session_id } => {
                Self::ActiveSessionChanged { session_id }
            }
            TerminalChange::ResizeScheduled {
                session_id,
                cols,
                rows,
                flush_at_ms,
            } => Self::ResizeScheduled {
                session_id,
                cols,
                rows,
                flush_at_ms,
            },
            TerminalChange::ResizeCancelled { session_id } => Self::ResizeCancelled { session_id },
            TerminalChange::SessionResized {
                session_id,
                cols,
                rows,
            } => Self::SessionResized {
                session_id,
                cols,
                rows,
            },
            TerminalChange::MetadataUpdated {
                session_id,
                title,
                scrollback_lines,
                alt_screen,
            } => Self::MetadataUpdated {
                session_id,
                title,
                scrollback_lines,
                alt_screen,
            },
            TerminalChange::ReconnectStarted {
                session_id,
                reconnect_generation,
            } => Self::ReconnectStarted {
                session_id,
                reconnect_generation,
            },
            TerminalChange::Reconnected {
                session_id,
                reconnect_generation,
                epoch,
                byte_offset,
            } => Self::Reconnected {
                session_id,
                reconnect_generation,
                epoch,
                byte_offset,
            },
            TerminalChange::SessionStatusChanged {
                session_id,
                status,
                exit_code,
            } => Self::SessionStatusChanged {
                session_id,
                status: status.into(),
                exit_code,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiTerminalChange>,
    pub has_more: bool,
}

impl From<TerminalChangeBatch> for FfiTerminalChangeBatch {
    fn from(b: TerminalChangeBatch) -> Self {
        Self {
            from_revision: b.from_revision,
            revision: b.revision,
            changes: b.changes.into_iter().map(Into::into).collect(),
            has_more: b.has_more,
        }
    }
}
