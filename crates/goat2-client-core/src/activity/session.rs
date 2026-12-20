//! OPT-7 streaming delta coalescer and memory-warning session eviction (`M1-E`).
//!
//! Foreground active thread sessions flush at [`DEFAULT_STREAM_COALESCE_MS`] (`48ms`), while
//! offscreen/background sessions apply backpressure at [`OFFSCREEN_BACKPRESSURE_MS`] (`250ms`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::activity::{
    ActivityError, DEFAULT_STREAM_COALESCE_MS, MAX_OPEN_THREAD_SESSIONS, OFFSCREEN_BACKPRESSURE_MS,
};
use crate::contracts::{ClientSurface, CoreContractError};

/// Maximum buffered delta bytes per session before forcing an immediate flush.
pub const MAX_SESSION_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct SessionKey {
    environment_id: String,
    thread_id: String,
}

#[derive(Debug, Clone)]
struct OpenSession {
    buffered_deltas: Vec<String>,
    buffered_bytes: usize,
    first_buffered_at_ms: Option<u64>,
    last_touched_at_ms: u64,
}

/// Coalesced batch of deltas ready to forward to a thread session UI surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDeltaPacket {
    pub environment_id: String,
    pub thread_id: String,
    pub deltas: Vec<String>,
    pub total_bytes: u64,
    pub coalesce_window_ms: u64,
}

/// Decision returned when pushing a streaming delta into [`ThreadSessionCoalescer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCoalesceDecision {
    pub flushed: Option<SessionDeltaPacket>,
    pub next_flush_at_ms: Option<u64>,
    pub effective_window_ms: u64,
}

/// Report returned when evicting offscreen thread sessions under OS memory pressure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEvictionReport {
    pub evicted_thread_ids: Vec<String>,
    pub retained_session_count: u32,
    pub freed_buffered_bytes: u64,
}

/// Telemetry counters for [`ThreadSessionCoalescer`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSessionStats {
    pub open_sessions: u32,
    pub deltas_in: u64,
    pub packets_flushed: u64,
    pub memory_evictions: u64,
}

/// Pure deterministic thread session OPT-7 coalescer & memory pressure manager.
#[derive(Debug)]
pub struct ThreadSessionCoalescer {
    active_surface: ClientSurface,
    sessions: BTreeMap<SessionKey, OpenSession>,
    deltas_in: u64,
    packets_flushed: u64,
    memory_evictions: u64,
}

impl Default for ThreadSessionCoalescer {
    fn default() -> Self {
        Self::new()
    }
}

impl ThreadSessionCoalescer {
    pub fn new() -> Self {
        Self {
            active_surface: ClientSurface::Workspace,
            sessions: BTreeMap::new(),
            deltas_in: 0,
            packets_flushed: 0,
            memory_evictions: 0,
        }
    }

    pub fn active_surface(&self) -> &ClientSurface {
        &self.active_surface
    }

    pub fn set_active_surface(&mut self, surface: ClientSurface) {
        self.active_surface = surface;
    }

    pub fn open_session(
        &mut self,
        environment_id: impl Into<String>,
        thread_id: impl Into<String>,
        now_ms: u64,
    ) -> Result<bool, ActivityError> {
        let environment_id = environment_id.into();
        let thread_id = thread_id.into();
        if environment_id.trim().is_empty() || thread_id.trim().is_empty() {
            return Err(ActivityError::Contract(CoreContractError::InvalidInput {
                field: "session_key".into(),
                reason: "environment_id and thread_id must not be empty".into(),
            }));
        }
        let key = SessionKey {
            environment_id,
            thread_id,
        };
        if let Some(existing) = self.sessions.get_mut(&key) {
            existing.last_touched_at_ms = now_ms;
            return Ok(false);
        }
        if self.sessions.len() >= MAX_OPEN_THREAD_SESSIONS {
            return Err(ActivityError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "open_thread_sessions".into(),
                    limit: MAX_OPEN_THREAD_SESSIONS as u64,
                },
            ));
        }
        self.sessions.insert(
            key,
            OpenSession {
                buffered_deltas: Vec::new(),
                buffered_bytes: 0,
                first_buffered_at_ms: None,
                last_touched_at_ms: now_ms,
            },
        );
        Ok(true)
    }

    pub fn close_session(&mut self, environment_id: &str, thread_id: &str) -> bool {
        let key = SessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        self.sessions.remove(&key).is_some()
    }

    /// Return the effective OPT-7 coalescing window for `(environment_id, thread_id)`.
    pub fn coalesce_window_ms(&self, environment_id: &str, thread_id: &str) -> u64 {
        if self.is_foreground_session(environment_id, thread_id) {
            DEFAULT_STREAM_COALESCE_MS
        } else {
            OFFSCREEN_BACKPRESSURE_MS
        }
    }

    /// Buffer a streaming delta for an open session; flushes immediately if the per-session
    /// byte cap is reached or the coalescing window has already elapsed.
    pub fn enqueue_delta(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        delta: String,
        now_ms: u64,
    ) -> Result<SessionCoalesceDecision, ActivityError> {
        let key = SessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        let window_ms = self.coalesce_window_ms(environment_id, thread_id);
        let Some(session) = self.sessions.get_mut(&key) else {
            return Err(ActivityError::SessionNotOpen {
                thread_id: thread_id.to_owned(),
            });
        };

        self.deltas_in = self.deltas_in.saturating_add(1);
        session.last_touched_at_ms = now_ms;
        let first_at = *session.first_buffered_at_ms.get_or_insert(now_ms);
        session.buffered_bytes = session.buffered_bytes.saturating_add(delta.len());
        session.buffered_deltas.push(delta);

        let deadline = first_at.saturating_add(window_ms);
        if session.buffered_bytes >= MAX_SESSION_BUFFER_BYTES || now_ms >= deadline {
            let packet = drain_session_packet(&key, session, window_ms);
            self.packets_flushed = self.packets_flushed.saturating_add(1);
            Ok(SessionCoalesceDecision {
                flushed: Some(packet),
                next_flush_at_ms: None,
                effective_window_ms: window_ms,
            })
        } else {
            Ok(SessionCoalesceDecision {
                flushed: None,
                next_flush_at_ms: Some(deadline),
                effective_window_ms: window_ms,
            })
        }
    }

    /// Flush every open session whose OPT-7 coalescing window has expired at `now_ms`.
    pub fn flush_due(&mut self, now_ms: u64) -> Vec<SessionDeltaPacket> {
        let mut flushed = Vec::new();
        let active_surface = self.active_surface.clone();
        for (key, session) in &mut self.sessions {
            let Some(first_at) = session.first_buffered_at_ms else {
                continue;
            };
            let window_ms =
                if is_surface_match(&active_surface, &key.environment_id, &key.thread_id) {
                    DEFAULT_STREAM_COALESCE_MS
                } else {
                    OFFSCREEN_BACKPRESSURE_MS
                };
            if now_ms >= first_at.saturating_add(window_ms) {
                flushed.push(drain_session_packet(key, session, window_ms));
                self.packets_flushed = self.packets_flushed.saturating_add(1);
            }
        }
        flushed
    }

    /// Immediately drain any buffered deltas for a single `(environment_id, thread_id)` session
    /// without waiting for its coalescing deadline or disturbing any other open session.
    pub fn drain_session(
        &mut self,
        environment_id: &str,
        thread_id: &str,
    ) -> Option<SessionDeltaPacket> {
        let key = SessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        let window_ms = self.coalesce_window_ms(environment_id, thread_id);
        let session = self.sessions.get_mut(&key)?;
        session.first_buffered_at_ms?;
        let packet = drain_session_packet(&key, session, window_ms);
        self.packets_flushed = self.packets_flushed.saturating_add(1);
        Some(packet)
    }

    /// Return the earliest pending flush deadline across all open sessions.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.sessions
            .iter()
            .filter_map(|(key, session)| {
                let first_at = session.first_buffered_at_ms?;
                let window_ms = self.coalesce_window_ms(&key.environment_id, &key.thread_id);
                Some(first_at.saturating_add(window_ms))
            })
            .min()
    }

    /// Evict offscreen sessions on OS memory warning. Retains the active foreground session
    /// when `keep_active_surface` is true.
    pub fn evict_on_memory_warning(&mut self, keep_active_surface: bool) -> MemoryEvictionReport {
        let mut evicted_thread_ids = Vec::new();
        let mut freed_buffered_bytes = 0u64;
        let active_surface = self.active_surface.clone();

        self.sessions.retain(|key, session| {
            let keep = keep_active_surface
                && is_surface_match(&active_surface, &key.environment_id, &key.thread_id);
            if !keep {
                evicted_thread_ids.push(key.thread_id.clone());
                freed_buffered_bytes =
                    freed_buffered_bytes.saturating_add(session.buffered_bytes as u64);
            }
            keep
        });

        self.memory_evictions = self
            .memory_evictions
            .saturating_add(evicted_thread_ids.len() as u64);

        MemoryEvictionReport {
            evicted_thread_ids,
            retained_session_count: self.sessions.len() as u32,
            freed_buffered_bytes,
        }
    }

    pub fn stats(&self) -> ThreadSessionStats {
        ThreadSessionStats {
            open_sessions: self.sessions.len() as u32,
            deltas_in: self.deltas_in,
            packets_flushed: self.packets_flushed,
            memory_evictions: self.memory_evictions,
        }
    }

    fn is_foreground_session(&self, environment_id: &str, thread_id: &str) -> bool {
        is_surface_match(&self.active_surface, environment_id, thread_id)
    }
}

fn is_surface_match(surface: &ClientSurface, environment_id: &str, thread_id: &str) -> bool {
    match surface {
        ClientSurface::Thread {
            environment_id: env,
            thread_id: thr,
        }
        | ClientSurface::Review {
            environment_id: env,
            thread_id: thr,
        }
        | ClientSurface::Terminal {
            environment_id: env,
            thread_id: thr,
            ..
        } => env == environment_id && thr == thread_id,
        ClientSurface::Bot {
            environment_id: env,
            bot_id,
        } => env == environment_id && bot_id == thread_id,
        ClientSurface::Workspace | ClientSurface::Background => false,
    }
}

fn drain_session_packet(
    key: &SessionKey,
    session: &mut OpenSession,
    window_ms: u64,
) -> SessionDeltaPacket {
    let deltas = std::mem::take(&mut session.buffered_deltas);
    let total_bytes = session.buffered_bytes as u64;
    session.buffered_bytes = 0;
    session.first_buffered_at_ms = None;
    SessionDeltaPacket {
        environment_id: key.environment_id.clone(),
        thread_id: key.thread_id.clone(),
        deltas,
        total_bytes,
        coalesce_window_ms: window_ms,
    }
}
