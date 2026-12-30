//! OPT-7 streaming delta coalescer and memory-warning session eviction (`M1-E`).
//!
//! Foreground active thread sessions flush at [`DEFAULT_STREAM_COALESCE_MS`] (`48ms`), while
//! offscreen/background sessions apply backpressure at [`OFFSCREEN_BACKPRESSURE_MS`] (`250ms`).

use std::collections::BTreeMap;

use crate::activity::{
    ActivityError, DEFAULT_STREAM_COALESCE_MS, MAX_ACTIVITY_ITEMS, MAX_OPEN_THREAD_SESSIONS,
    OFFSCREEN_BACKPRESSURE_MS,
};
use crate::contracts::{ClientSurface, CoreContractError};
use crate::cursor::{byte_at_unit, utf16_len};

pub use super::session_types::{
    MAX_SESSION_BUFFER_BYTES, MemoryEvictionReport, SessionCoalesceDecision, SessionDeltaMeta,
    SessionDeltaPacket, TaggedDeltaInput, TaggedEnqueueOutcome, TaggedSessionDeltaPacket,
    ThreadSessionStats,
};

const MAX_ENV_EPOCH_ENTRIES: usize = 256;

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
    last_flushed_at_ms: Option<u64>,
    meta: Option<SessionDeltaMeta>,
    /// High-water mark `(item_id, stream_epoch, next_expected_offset_utf16)` retained across
    /// flushes so post-flush duplicate or overlapping chunks never corrupt text.
    last_watermark: Option<(String, u64, u64)>,
}

/// Pure deterministic thread session OPT-7 coalescer & memory pressure manager.
#[derive(Debug)]
pub struct ThreadSessionCoalescer {
    active_surface: ClientSurface,
    idle_fast_path: bool,
    tagged_foreground_window_ms: u64,
    sessions: BTreeMap<SessionKey, OpenSession>,
    touch_seq: u64,
    min_session_epochs: BTreeMap<SessionKey, (u64, u64)>,
    env_min_epochs: BTreeMap<String, (u64, u64)>,
    global_min_epoch: u64,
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
    /// Single-frame (~60 Hz) foreground streaming window used when upstream transport batching
    /// (`CoalescedFrameBatcher`) is active so two 48 ms coalescing windows never stack.
    pub const STREAMING_FOREGROUND_WINDOW_MS: u64 = 16;

    pub fn new() -> Self {
        Self {
            active_surface: ClientSurface::Workspace,
            idle_fast_path: false,
            tagged_foreground_window_ms: DEFAULT_STREAM_COALESCE_MS,
            sessions: BTreeMap::new(),
            touch_seq: 0,
            min_session_epochs: BTreeMap::new(),
            env_min_epochs: BTreeMap::new(),
            global_min_epoch: 0,
            deltas_in: 0,
            packets_flushed: 0,
            memory_evictions: 0,
        }
    }

    /// Foreground idle fast path: flushes the first tagged delta of a quiet foreground session
    /// immediately and anchors burst deadlines to `last_flushed_at_ms + window_ms`.
    pub fn with_idle_fast_path() -> Self {
        Self {
            idle_fast_path: true,
            ..Self::new()
        }
    }

    /// Configures the foreground coalescing window for tagged live-stream deltas (preserving
    /// `OFFSCREEN_BACKPRESSURE_MS` for offscreen threads and `DEFAULT_STREAM_COALESCE_MS` for
    /// untagged legacy `enqueue_delta` callers).
    pub fn with_streaming_window_ms(mut self, window_ms: u64) -> Self {
        self.tagged_foreground_window_ms = window_ms.min(OFFSCREEN_BACKPRESSURE_MS);
        self
    }

    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    fn min_epoch_for(&self, key: &SessionKey) -> u64 {
        let key_min = self.min_session_epochs.get(key).map_or(0, |(_, e)| *e);
        let env_min = self
            .env_min_epochs
            .get(&key.environment_id)
            .map_or(0, |(_, e)| *e);
        key_min.max(env_min).max(self.global_min_epoch)
    }

    fn record_session_min_epoch(&mut self, key: SessionKey, epoch: u64) {
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.min_session_epochs.get_mut(&key) {
            *entry_touch = touch;
            if epoch > *existing {
                *existing = epoch;
            }
            return;
        }
        if self.min_session_epochs.len() >= MAX_ACTIVITY_ITEMS
            && let Some(oldest) = self
                .min_session_epochs
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.min_session_epochs.remove(&oldest);
        }
        self.min_session_epochs.insert(key, (touch, epoch));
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
                last_flushed_at_ms: None,
                meta: None,
                last_watermark: None,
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

    fn tagged_window_ms(&self, environment_id: &str, thread_id: &str) -> u64 {
        if self.is_foreground_session(environment_id, thread_id) {
            self.tagged_foreground_window_ms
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
        let is_fg = self.is_foreground_session(environment_id, thread_id);
        let window_ms = self.coalesce_window_ms(environment_id, thread_id);
        let idle_fast_path = self.idle_fast_path;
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

        let deadline = effective_deadline_ms(
            idle_fast_path,
            is_fg,
            first_at,
            session.last_flushed_at_ms,
            window_ms,
        );
        if session.buffered_bytes >= MAX_SESSION_BUFFER_BYTES || now_ms >= deadline {
            let packet = drain_session_packet(&key, session, window_ms);
            session.last_flushed_at_ms = Some(now_ms);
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
        let (active_surface, idle_fast_path) = (self.active_surface.clone(), self.idle_fast_path);
        for (key, session) in &mut self.sessions {
            let Some(window_ms) = due_window_ms(
                &active_surface,
                idle_fast_path,
                DEFAULT_STREAM_COALESCE_MS,
                key,
                session,
                now_ms,
            ) else {
                continue;
            };
            flushed.push(drain_session_packet(key, session, window_ms));
            session.last_flushed_at_ms = Some(now_ms);
            self.packets_flushed = self.packets_flushed.saturating_add(1);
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

    /// Atomically enqueue a tagged streaming delta under the single coalescer lock, handling
    /// epoch fencing, item-switch flushing, `replace: true`, and empty `is_final: true` without
    /// any split-lock metadata map.
    pub fn enqueue_tagged_delta(
        &mut self,
        input: TaggedDeltaInput,
        now_ms: u64,
    ) -> Result<TaggedEnqueueOutcome, ActivityError> {
        if input.environment_id.trim().is_empty() || input.thread_id.trim().is_empty() {
            return Err(ActivityError::Contract(CoreContractError::InvalidInput {
                field: "session_key".into(),
                reason: "environment_id and thread_id must not be empty".into(),
            }));
        }
        let key = SessionKey {
            environment_id: input.environment_id.clone(),
            thread_id: input.thread_id.clone(),
        };
        if input.stream_epoch < self.min_epoch_for(&key) {
            return Ok(TaggedEnqueueOutcome {
                rejected_stale_epoch: true,
                ..TaggedEnqueueOutcome::default()
            });
        }

        if !self.sessions.contains_key(&key) {
            if self.sessions.len() >= MAX_OPEN_THREAD_SESSIONS {
                let _ = self.evict_on_memory_warning(true);
            }
            if self.sessions.len() >= MAX_OPEN_THREAD_SESSIONS
                && let Some(oldest) = self
                    .sessions
                    .iter()
                    .min_by_key(|(_, s)| s.last_touched_at_ms)
                    .map(|(k, _)| k.clone())
            {
                self.sessions.remove(&oldest);
            }
            self.sessions.insert(
                key.clone(),
                OpenSession {
                    buffered_deltas: Vec::new(),
                    buffered_bytes: 0,
                    first_buffered_at_ms: None,
                    last_touched_at_ms: now_ms,
                    last_flushed_at_ms: None,
                    meta: None,
                    last_watermark: None,
                },
            );
        }

        let is_fg = self.is_foreground_session(&input.environment_id, &input.thread_id);
        let window_ms = self.tagged_window_ms(&input.environment_id, &input.thread_id);
        let idle_fast_path = self.idle_fast_path;
        let Some(session) = self.sessions.get_mut(&key) else {
            return Ok(TaggedEnqueueOutcome::default());
        };
        session.last_touched_at_ms = now_ms;

        // Check existing buffered state and cross-flush watermark atomically under this lock.
        let mut outcome = TaggedEnqueueOutcome::default();
        if session.first_buffered_at_ms.is_some() {
            match session.meta.as_ref() {
                Some(existing) if existing.stream_epoch > input.stream_epoch => {
                    return Ok(TaggedEnqueueOutcome {
                        rejected_stale_epoch: true,
                        ..TaggedEnqueueOutcome::default()
                    });
                }
                Some(existing) if existing.stream_epoch < input.stream_epoch => {
                    clear_session_buffer(session);
                }
                None => {
                    clear_session_buffer(session);
                }
                Some(existing) if existing.item_id != input.item_id => {
                    outcome.switched_out = drain_tagged_packet(&key, session, window_ms);
                    if outcome.switched_out.is_some() {
                        session.last_flushed_at_ms = Some(now_ms);
                        self.packets_flushed = self.packets_flushed.saturating_add(1);
                    }
                    session.last_watermark = None;
                }
                Some(_) => {}
            }
        } else if let Some((ref wm_item, wm_epoch, _)) = session.last_watermark {
            if wm_epoch > input.stream_epoch {
                return Ok(TaggedEnqueueOutcome {
                    rejected_stale_epoch: true,
                    ..TaggedEnqueueOutcome::default()
                });
            }
            if wm_item != &input.item_id || wm_epoch < input.stream_epoch {
                session.last_watermark = None;
            }
        }

        // Replace frames supersede any remaining buffered chunks of the same item and are emitted
        // immediately by the caller; advance the watermark to the replaced end offset so an
        // immediate duplicate delta after replace is also deduplicated.
        if input.replace {
            clear_session_buffer(session);
            let replaced_end = input.offset_utf16.saturating_add(utf16_len(&input.text));
            session.last_watermark = Some((input.item_id, input.stream_epoch, replaced_end));
            return Ok(outcome);
        }

        let expected_offset = session
            .meta
            .as_ref()
            .map(|m| m.next_expected_offset_utf16)
            .or_else(|| {
                session
                    .last_watermark
                    .as_ref()
                    .filter(|(item, epoch, _)| {
                        item == &input.item_id && *epoch == input.stream_epoch
                    })
                    .map(|(_, _, next)| *next)
            });

        // Empty frames: flush buffered chunks of the same item if `is_final: true`.
        if input.text.is_empty() {
            if input.is_final && session.first_buffered_at_ms.is_some() {
                if expected_offset.is_none_or(|exp| input.offset_utf16 <= exp) {
                    if let Some(meta) = session.meta.as_mut() {
                        meta.is_final = true;
                    }
                    outcome.flushed = drain_tagged_packet(&key, session, window_ms);
                    if outcome.flushed.is_some() {
                        session.last_flushed_at_ms = Some(now_ms);
                        self.packets_flushed = self.packets_flushed.saturating_add(1);
                    }
                } else {
                    outcome.switched_out = drain_tagged_packet(&key, session, window_ms);
                    if outcome.switched_out.is_some() {
                        session.last_flushed_at_ms = Some(now_ms);
                        self.packets_flushed = self.packets_flushed.saturating_add(1);
                    }
                }
            }
            return Ok(outcome);
        }

        // Enforce UTF-16 offset contiguity so duplicate, overlapping, or gapped chunks never
        // concatenate corrupt text.
        let input_units = utf16_len(&input.text);
        let input_end = input.offset_utf16.saturating_add(input_units);
        let (effective_offset, effective_text) = match expected_offset {
            Some(expected) if input_end <= expected => {
                // Pure duplicate / already-covered offset range: drop text without duplicating.
                if input.is_final {
                    if session.first_buffered_at_ms.is_some() {
                        if let Some(meta) = session.meta.as_mut() {
                            meta.is_final = true;
                        }
                        outcome.flushed = drain_tagged_packet(&key, session, window_ms);
                        if outcome.flushed.is_some() {
                            session.last_flushed_at_ms = Some(now_ms);
                            self.packets_flushed = self.packets_flushed.saturating_add(1);
                        }
                    } else {
                        outcome.flushed = Some(TaggedSessionDeltaPacket {
                            packet: SessionDeltaPacket {
                                environment_id: key.environment_id.clone(),
                                thread_id: key.thread_id.clone(),
                                deltas: Vec::new(),
                                total_bytes: 0,
                                coalesce_window_ms: window_ms,
                            },
                            meta: SessionDeltaMeta {
                                item_id: input.item_id,
                                first_offset_utf16: expected,
                                next_expected_offset_utf16: expected,
                                stream_kind: input.stream_kind,
                                stream_epoch: input.stream_epoch,
                                is_final: true,
                            },
                        });
                        session.last_flushed_at_ms = Some(now_ms);
                        self.packets_flushed = self.packets_flushed.saturating_add(1);
                    }
                }
                return Ok(outcome);
            }
            Some(expected) if input.offset_utf16 < expected => {
                // Partial overlap extending past `expected`: trim only when the overlap boundary
                // lands cleanly on a UTF-16 char boundary and matches any still-buffered tail.
                let overlap_units = expected - input.offset_utf16;
                let clean_trim = byte_at_unit(&input.text, overlap_units).and_then(|split_byte| {
                    let overlap_prefix = &input.text[..split_byte];
                    let matches_buffered = match session.meta.as_ref() {
                        Some(meta) if input.offset_utf16 >= meta.first_offset_utf16 => {
                            buffered_ends_with(&session.buffered_deltas, overlap_prefix)
                        }
                        Some(meta) => {
                            let lead_units = meta.first_offset_utf16 - input.offset_utf16;
                            byte_at_unit(overlap_prefix, lead_units).is_some_and(|lead_byte| {
                                let buffered_overlap = &overlap_prefix[lead_byte..];
                                buffered_overlap.len() == session.buffered_bytes
                                    && buffered_ends_with(
                                        &session.buffered_deltas,
                                        buffered_overlap,
                                    )
                            })
                        }
                        None => true,
                    };
                    matches_buffered.then_some(split_byte)
                });
                if let Some(split_byte) = clean_trim {
                    (expected, input.text[split_byte..].to_owned())
                } else {
                    // Conflicting rewrite or mid-surrogate overlap: never merge into the buffered
                    // range; flush existing buffer first and emit this chunk at its true offset.
                    if session.first_buffered_at_ms.is_some() {
                        outcome.switched_out = drain_tagged_packet(&key, session, window_ms);
                        if outcome.switched_out.is_some() {
                            session.last_flushed_at_ms = Some(now_ms);
                            self.packets_flushed = self.packets_flushed.saturating_add(1);
                        }
                    }
                    (input.offset_utf16, input.text)
                }
            }
            Some(expected) if input.offset_utf16 > expected => {
                // Non-contiguous gap: flush earlier range at its true offset before buffering gap.
                if session.first_buffered_at_ms.is_some() {
                    outcome.switched_out = drain_tagged_packet(&key, session, window_ms);
                    if outcome.switched_out.is_some() {
                        session.last_flushed_at_ms = Some(now_ms);
                        self.packets_flushed = self.packets_flushed.saturating_add(1);
                    }
                }
                (input.offset_utf16, input.text)
            }
            _ => (input.offset_utf16, input.text),
        };

        let effective_units = utf16_len(&effective_text);
        let next_expected = effective_offset.saturating_add(effective_units);
        self.deltas_in = self.deltas_in.saturating_add(1);
        let was_empty = session.first_buffered_at_ms.is_none();
        let first_at = *session.first_buffered_at_ms.get_or_insert(now_ms);
        session.buffered_bytes = session.buffered_bytes.saturating_add(effective_text.len());
        session.buffered_deltas.push(effective_text);
        if let Some(meta) = session.meta.as_mut() {
            meta.next_expected_offset_utf16 = next_expected;
            meta.is_final |= input.is_final;
            if meta.stream_kind.is_none() {
                meta.stream_kind = input.stream_kind;
            }
        } else {
            session.meta = Some(SessionDeltaMeta {
                item_id: input.item_id.clone(),
                first_offset_utf16: effective_offset,
                next_expected_offset_utf16: next_expected,
                stream_kind: input.stream_kind,
                stream_epoch: input.stream_epoch,
                is_final: input.is_final,
            });
        }
        session.last_watermark = Some((input.item_id, input.stream_epoch, next_expected));

        let (deadline, idle_now) = session_flush_schedule(
            idle_fast_path,
            is_fg,
            was_empty,
            first_at,
            session.last_flushed_at_ms,
            now_ms,
            window_ms,
        );
        if input.is_final
            || idle_now
            || session.buffered_bytes >= MAX_SESSION_BUFFER_BYTES
            || now_ms >= deadline
        {
            outcome.flushed = drain_tagged_packet(&key, session, window_ms);
            if outcome.flushed.is_some() {
                session.last_flushed_at_ms = Some(now_ms);
                self.packets_flushed = self.packets_flushed.saturating_add(1);
            }
        }
        Ok(outcome)
    }

    /// Flush every due session whose buffered deltas carry atomic [`SessionDeltaMeta`].
    pub fn flush_due_tagged(&mut self, now_ms: u64) -> Vec<TaggedSessionDeltaPacket> {
        let mut flushed = Vec::new();
        let (active_surface, idle_fast_path, fg_window) = (
            self.active_surface.clone(),
            self.idle_fast_path,
            self.tagged_foreground_window_ms,
        );
        for (key, session) in &mut self.sessions {
            let Some(window_ms) = due_window_ms(
                &active_surface,
                idle_fast_path,
                fg_window,
                key,
                session,
                now_ms,
            ) else {
                continue;
            };
            if let Some(tagged) = drain_tagged_packet(key, session, window_ms) {
                session.last_flushed_at_ms = Some(now_ms);
                flushed.push(tagged);
                self.packets_flushed = self.packets_flushed.saturating_add(1);
            } else {
                clear_session_buffer(session);
            }
        }
        flushed
    }

    /// Atomically drain buffered tagged deltas for `(environment_id, thread_id)` when `predicate`
    /// matches the buffered metadata. Optionally fences the session at `fence_epoch` (recording
    /// `min_epoch` and clearing any untagged/older buffer) in the SAME lock acquisition.
    pub fn drain_tagged_session_if(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        fence_epoch: Option<u64>,
        predicate: impl FnOnce(&SessionDeltaMeta) -> bool,
    ) -> Option<TaggedSessionDeltaPacket> {
        let key = SessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        if let Some(fence) = fence_epoch {
            self.record_session_min_epoch(key.clone(), fence);
        }
        let window_ms = self.tagged_window_ms(environment_id, thread_id);
        let session = self.sessions.get_mut(&key)?;
        session.first_buffered_at_ms?;
        let matches = match session.meta.as_ref() {
            Some(meta) => {
                fence_epoch.is_none_or(|fence| meta.stream_epoch < fence) && predicate(meta)
            }
            None => {
                if fence_epoch.is_some() {
                    clear_session_buffer(session);
                }
                false
            }
        };
        if !matches {
            return None;
        }
        let tagged = drain_tagged_packet(&key, session, window_ms)?;
        self.packets_flushed = self.packets_flushed.saturating_add(1);
        Some(tagged)
    }

    /// Fence `(environment_id, thread_id)` at `epoch`, discarding any buffered deltas from
    /// `< epoch` while preserving newer `>= epoch` deltas.
    pub fn fence_session_epoch(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        epoch: u64,
        close_if_stale: bool,
    ) {
        let key = SessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        self.record_session_min_epoch(key.clone(), epoch);
        if let Some(session) = self.sessions.get_mut(&key)
            && fence_open_session(session, epoch)
            && close_if_stale
        {
            self.sessions.remove(&key);
        }
    }

    /// Fence every session in `environment_id` at `epoch`, discarding buffered deltas from `< epoch`.
    pub fn fence_environment_epoch(&mut self, environment_id: &str, epoch: u64) {
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.env_min_epochs.get_mut(environment_id) {
            *entry_touch = touch;
            *existing = (*existing).max(epoch);
        } else {
            if self.env_min_epochs.len() >= MAX_ENV_EPOCH_ENTRIES
                && let Some(oldest) = self
                    .env_min_epochs
                    .iter()
                    .min_by_key(|(_, (t, _))| *t)
                    .map(|(k, _)| k.clone())
            {
                self.env_min_epochs.remove(&oldest);
            }
            self.env_min_epochs
                .insert(environment_id.to_owned(), (touch, epoch));
        }
        self.min_session_epochs
            .retain(|k, (_, e)| !(k.environment_id == environment_id && *e < epoch));
        for (key, session) in &mut self.sessions {
            if key.environment_id == environment_id {
                fence_open_session(session, epoch);
            }
        }
    }

    /// Fence every session globally at `epoch`, discarding buffered deltas from `< epoch`.
    pub fn fence_global_epoch(&mut self, epoch: u64) {
        self.global_min_epoch = self.global_min_epoch.max(epoch);
        self.min_session_epochs.retain(|_, (_, e)| *e >= epoch);
        self.env_min_epochs.retain(|_, (_, e)| *e >= epoch);
        for session in self.sessions.values_mut() {
            fence_open_session(session, epoch);
        }
    }

    /// Return the earliest pending flush deadline across all open sessions.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.sessions
            .iter()
            .filter_map(|(key, session)| {
                let first_at = session.first_buffered_at_ms?;
                let is_fg = self.is_foreground_session(&key.environment_id, &key.thread_id);
                let window_ms = if session.meta.is_some() {
                    self.tagged_window_ms(&key.environment_id, &key.thread_id)
                } else {
                    self.coalesce_window_ms(&key.environment_id, &key.thread_id)
                };
                Some(effective_deadline_ms(
                    self.idle_fast_path,
                    is_fg,
                    first_at,
                    session.last_flushed_at_ms,
                    window_ms,
                ))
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

fn effective_deadline_ms(
    idle_fast_path: bool,
    is_fg: bool,
    first_at: u64,
    last_flushed_at: Option<u64>,
    window_ms: u64,
) -> u64 {
    let base = first_at.saturating_add(window_ms);
    match last_flushed_at.filter(|_| idle_fast_path && is_fg) {
        Some(last) => last.saturating_add(window_ms).min(base),
        None => base,
    }
}

fn session_flush_schedule(
    idle_fast_path: bool,
    is_fg: bool,
    was_empty: bool,
    first_at: u64,
    last_flushed_at: Option<u64>,
    now_ms: u64,
    window_ms: u64,
) -> (u64, bool) {
    let deadline =
        effective_deadline_ms(idle_fast_path, is_fg, first_at, last_flushed_at, window_ms);
    let idle_now = idle_fast_path
        && is_fg
        && was_empty
        && last_flushed_at.is_none_or(|last| now_ms.saturating_sub(last) >= window_ms);
    (deadline, idle_now)
}

fn due_window_ms(
    active_surface: &ClientSurface,
    idle_fast_path: bool,
    fg_window_ms: u64,
    key: &SessionKey,
    session: &OpenSession,
    now_ms: u64,
) -> Option<u64> {
    let first_at = session.first_buffered_at_ms?;
    let is_fg = is_surface_match(active_surface, &key.environment_id, &key.thread_id);
    let window_ms = if is_fg {
        fg_window_ms
    } else {
        OFFSCREEN_BACKPRESSURE_MS
    };
    let deadline = effective_deadline_ms(
        idle_fast_path,
        is_fg,
        first_at,
        session.last_flushed_at_ms,
        window_ms,
    );
    (now_ms >= deadline).then_some(window_ms)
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

fn buffered_ends_with(deltas: &[String], suffix: &str) -> bool {
    let mut remaining = suffix.as_bytes();
    for chunk in deltas.iter().rev() {
        if remaining.is_empty() {
            return true;
        }
        let bytes = chunk.as_bytes();
        if bytes.len() >= remaining.len() {
            return &bytes[bytes.len() - remaining.len()..] == remaining;
        }
        let split = remaining.len() - bytes.len();
        if &remaining[split..] != bytes {
            return false;
        }
        remaining = &remaining[..split];
    }
    remaining.is_empty()
}

fn fence_open_session(session: &mut OpenSession, epoch: u64) -> bool {
    if session
        .last_watermark
        .as_ref()
        .is_some_and(|(_, wm_epoch, _)| *wm_epoch < epoch)
    {
        session.last_watermark = None;
    }
    let stale = session
        .meta
        .as_ref()
        .is_none_or(|meta| meta.stream_epoch < epoch);
    if stale {
        clear_session_buffer(session);
    }
    stale
}

fn clear_session_buffer(session: &mut OpenSession) {
    session.buffered_deltas.clear();
    session.buffered_bytes = 0;
    session.first_buffered_at_ms = None;
    session.meta = None;
    session.last_watermark = None;
}

fn drain_tagged_packet(
    key: &SessionKey,
    session: &mut OpenSession,
    window_ms: u64,
) -> Option<TaggedSessionDeltaPacket> {
    let meta = session.meta.take()?;
    session.last_watermark = Some((
        meta.item_id.clone(),
        meta.stream_epoch,
        meta.next_expected_offset_utf16,
    ));
    let deltas = std::mem::take(&mut session.buffered_deltas);
    let total_bytes = session.buffered_bytes as u64;
    session.buffered_bytes = 0;
    session.first_buffered_at_ms = None;
    Some(TaggedSessionDeltaPacket {
        packet: SessionDeltaPacket {
            environment_id: key.environment_id.clone(),
            thread_id: key.thread_id.clone(),
            deltas,
            total_bytes,
            coalesce_window_ms: window_ms,
        },
        meta,
    })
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
    session.meta = None;
    session.last_watermark = None;
    SessionDeltaPacket {
        environment_id: key.environment_id.clone(),
        thread_id: key.thread_id.clone(),
        deltas,
        total_bytes,
        coalesce_window_ms: window_ms,
    }
}
