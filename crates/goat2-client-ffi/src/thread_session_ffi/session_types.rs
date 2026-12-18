//! Flat UniFFI session/coalescing DTOs for `thread_session_ffi`.

use goat2_client_core::activity::{
    MemoryEvictionReport, SessionCoalesceDecision, SessionDeltaPacket, ThreadSessionStats,
};
use goat2_client_core::contracts::ClientSurface;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiClientSurface {
    Workspace,
    Thread {
        environment_id: String,
        thread_id: String,
    },
    Bot {
        environment_id: String,
        bot_id: String,
    },
    Terminal {
        environment_id: String,
        thread_id: String,
        session_id: String,
    },
    Review {
        environment_id: String,
        thread_id: String,
    },
    Background,
}

impl From<FfiClientSurface> for ClientSurface {
    fn from(v: FfiClientSurface) -> Self {
        match v {
            FfiClientSurface::Workspace => Self::Workspace,
            FfiClientSurface::Thread {
                environment_id,
                thread_id,
            } => Self::Thread {
                environment_id,
                thread_id,
            },
            FfiClientSurface::Bot {
                environment_id,
                bot_id,
            } => Self::Bot {
                environment_id,
                bot_id,
            },
            FfiClientSurface::Terminal {
                environment_id,
                thread_id,
                session_id,
            } => Self::Terminal {
                environment_id,
                thread_id,
                session_id,
            },
            FfiClientSurface::Review {
                environment_id,
                thread_id,
            } => Self::Review {
                environment_id,
                thread_id,
            },
            FfiClientSurface::Background => Self::Background,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSessionDeltaPacket {
    pub environment_id: String,
    pub thread_id: String,
    pub deltas: Vec<String>,
    pub total_bytes: u64,
    pub coalesce_window_ms: u64,
}

impl From<SessionDeltaPacket> for FfiSessionDeltaPacket {
    fn from(v: SessionDeltaPacket) -> Self {
        Self {
            environment_id: v.environment_id,
            thread_id: v.thread_id,
            deltas: v.deltas,
            total_bytes: v.total_bytes,
            coalesce_window_ms: v.coalesce_window_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSessionCoalesceDecision {
    pub flushed: Option<FfiSessionDeltaPacket>,
    pub next_flush_at_ms: Option<u64>,
    pub effective_window_ms: u64,
}

impl From<SessionCoalesceDecision> for FfiSessionCoalesceDecision {
    fn from(v: SessionCoalesceDecision) -> Self {
        Self {
            flushed: v.flushed.map(Into::into),
            next_flush_at_ms: v.next_flush_at_ms,
            effective_window_ms: v.effective_window_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMemoryEvictionReport {
    pub evicted_thread_ids: Vec<String>,
    pub retained_session_count: u32,
    pub freed_buffered_bytes: u64,
}

impl From<MemoryEvictionReport> for FfiMemoryEvictionReport {
    fn from(v: MemoryEvictionReport) -> Self {
        Self {
            evicted_thread_ids: v.evicted_thread_ids,
            retained_session_count: v.retained_session_count,
            freed_buffered_bytes: v.freed_buffered_bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadSessionStats {
    pub open_sessions: u32,
    pub deltas_in: u64,
    pub packets_flushed: u64,
    pub memory_evictions: u64,
}

impl From<ThreadSessionStats> for FfiThreadSessionStats {
    fn from(v: ThreadSessionStats) -> Self {
        Self {
            open_sessions: v.open_sessions,
            deltas_in: v.deltas_in,
            packets_flushed: v.packets_flushed,
            memory_evictions: v.memory_evictions,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivityHandleStats {
    pub listener_failures: u64,
    pub pending_changes: u64,
    pub revision: u64,
    pub item_count: u32,
    pub open_sessions: u32,
}
