//! Deterministic `TerminalStore` managing session catalog, resize debounce, metadata, and reconnect fencing.

use std::collections::{BTreeMap, VecDeque};

use crate::domains::{DomainError, DomainKind};

use super::{
    DEFAULT_RESIZE_DEBOUNCE_MS, DEFAULT_SCROLLBACK_LIMIT, DecodedTerminalOutput, TerminalChange,
    TerminalChangeBatch, TerminalCursor, TerminalDimensions, TerminalDomainError, TerminalMetadata,
    TerminalMetadataPatch, TerminalResizeCommit, TerminalResizeOutcome, TerminalResizeState,
    TerminalSession, TerminalSessionInput, TerminalSnapshot, TerminalStatus,
};

#[derive(Debug)]
struct QueuedTerminalChange {
    revision: u64,
    change: TerminalChange,
}

/// Pure, deterministic terminal session catalog and control state store.
#[derive(Debug)]
pub struct TerminalStore {
    sessions: BTreeMap<String, TerminalSession>,
    active_session_id: Option<String>,
    resize_debounce_ms: u64,
    revision: u64,
    delivered_revision: u64,
    pending: VecDeque<QueuedTerminalChange>,
}

impl Default for TerminalStore {
    fn default() -> Self {
        Self::new(DEFAULT_RESIZE_DEBOUNCE_MS)
    }
}

impl TerminalStore {
    /// Create a new terminal store with a caller-configured resize debounce window.
    pub fn new(resize_debounce_ms: u64) -> Self {
        Self {
            sessions: BTreeMap::new(),
            active_session_id: None,
            resize_debounce_ms,
            revision: 0,
            delivered_revision: 0,
            pending: VecDeque::new(),
        }
    }

    /// Configured resize debounce window in milliseconds.
    pub fn resize_debounce_ms(&self) -> u64 {
        self.resize_debounce_ms
    }

    /// Register a new terminal session or refresh an existing one with generation fencing.
    pub fn upsert_session(
        &mut self,
        input: TerminalSessionInput,
    ) -> Result<TerminalSession, TerminalDomainError> {
        validate_non_empty("session_id", &input.session_id)?;
        validate_non_empty("environment_id", &input.environment_id)?;
        validate_non_empty("thread_id", &input.thread_id)?;
        let dims = input.dimensions.validate()?;

        let scrollback_limit = input
            .scrollback_limit
            .unwrap_or(DEFAULT_SCROLLBACK_LIMIT)
            .max(1);

        let session = if let Some(existing) = self.sessions.get_mut(&input.session_id) {
            if input.reconnect_generation < existing.reconnect_generation {
                return Err(TerminalDomainError::StaleGeneration {
                    session_id: input.session_id,
                    current: existing.reconnect_generation,
                    got: input.reconnect_generation,
                });
            }
            let gen_changed = input.reconnect_generation != existing.reconnect_generation;
            existing.environment_id = input.environment_id;
            existing.thread_id = input.thread_id;
            existing.cwd = input.cwd;
            existing.status = input.status;
            if input.status.is_interactive() {
                existing.exit_code = None;
            }
            existing.dimensions = dims;
            existing.resize_state.committed = dims;
            if !input.status.is_interactive()
                || gen_changed
                || existing.resize_state.pending == Some(dims)
            {
                existing.resize_state.pending = None;
                existing.resize_state.pending_since_ms = None;
                existing.resize_state.debounce_until_ms = None;
            }
            existing.metadata.title = input.title;
            existing.metadata.scrollback_limit = scrollback_limit;
            existing.metadata.scrollback_lines =
                existing.metadata.scrollback_lines.min(scrollback_limit);
            existing.reconnect_generation = input.reconnect_generation;
            existing.clone()
        } else {
            let created = TerminalSession {
                session_id: input.session_id.clone(),
                environment_id: input.environment_id,
                thread_id: input.thread_id,
                cwd: input.cwd,
                status: input.status,
                exit_code: None,
                dimensions: dims,
                resize_state: TerminalResizeState {
                    committed: dims,
                    pending: None,
                    pending_since_ms: None,
                    debounce_until_ms: None,
                    last_flushed_ms: None,
                },
                metadata: TerminalMetadata {
                    title: input.title,
                    scrollback_lines: 0,
                    scrollback_limit,
                    alt_screen: false,
                    bell_count: 0,
                    last_output_at_ms: None,
                },
                reconnect_generation: input.reconnect_generation,
                cursor: TerminalCursor::default(),
            };
            self.sessions.insert(input.session_id, created.clone());
            created
        };

        self.push_change(TerminalChange::SessionUpserted {
            session_id: session.session_id.clone(),
            status: session.status,
            reconnect_generation: session.reconnect_generation,
        });
        Ok(session)
    }

    /// Select or clear the currently active terminal session.
    pub fn set_active_session(
        &mut self,
        session_id: Option<&str>,
    ) -> Result<Option<String>, TerminalDomainError> {
        let next = match session_id {
            Some(id) => {
                if !self.sessions.contains_key(id) {
                    return Err(TerminalDomainError::SessionNotFound {
                        session_id: id.to_owned(),
                    });
                }
                Some(id.to_owned())
            }
            None => None,
        };

        if self.active_session_id == next {
            return Ok(next);
        }

        self.active_session_id = next.clone();
        self.push_change(TerminalChange::ActiveSessionChanged {
            session_id: next.clone(),
        });
        Ok(next)
    }

    /// Schedule a debounced resize for `session_id` at monotonic timestamp `now_ms`.
    pub fn request_resize(
        &mut self,
        session_id: &str,
        dimensions: TerminalDimensions,
        now_ms: u64,
    ) -> Result<TerminalResizeOutcome, TerminalDomainError> {
        let dims = dimensions.validate()?;
        let debounce_ms = self.resize_debounce_ms;
        let session = self.session_mut(session_id)?;
        if !session.status.is_interactive() {
            return Err(TerminalDomainError::SessionClosed {
                session_id: session_id.to_owned(),
            });
        }

        if dims == session.resize_state.committed {
            if session.resize_state.pending.is_some() {
                session.resize_state.pending = None;
                session.resize_state.pending_since_ms = None;
                session.resize_state.debounce_until_ms = None;
                self.push_change(TerminalChange::ResizeCancelled {
                    session_id: session_id.to_owned(),
                });
                return Ok(TerminalResizeOutcome::Cancelled);
            }
            return Ok(TerminalResizeOutcome::Unchanged);
        }

        let flush_at_ms = now_ms.saturating_add(debounce_ms);
        if session.resize_state.pending.is_none() {
            session.resize_state.pending_since_ms = Some(now_ms);
        }
        session.resize_state.pending = Some(dims);
        session.resize_state.debounce_until_ms = Some(flush_at_ms);

        self.push_change(TerminalChange::ResizeScheduled {
            session_id: session_id.to_owned(),
            cols: dims.cols,
            rows: dims.rows,
            flush_at_ms,
        });
        Ok(TerminalResizeOutcome::Debounced { flush_at_ms })
    }

    /// Return the earliest pending resize debounce deadline across all sessions, if any.
    pub fn next_resize_deadline_ms(&self) -> Option<u64> {
        self.sessions
            .values()
            .filter_map(|s| s.resize_state.debounce_until_ms)
            .min()
    }

    /// Commit all pending resizes whose debounce deadline is `<= now_ms`.
    pub fn flush_due_resizes(&mut self, now_ms: u64) -> Vec<TerminalResizeCommit> {
        let mut commits = Vec::new();
        let mut emitted = Vec::new();

        for session in self.sessions.values_mut() {
            if !session.status.is_interactive() {
                session.resize_state.pending = None;
                session.resize_state.pending_since_ms = None;
                session.resize_state.debounce_until_ms = None;
                continue;
            }
            let Some(deadline) = session.resize_state.debounce_until_ms else {
                continue;
            };
            if deadline > now_ms {
                continue;
            }
            if let Some(target) = session.resize_state.pending.take() {
                session.dimensions = target;
                session.resize_state.committed = target;
                session.resize_state.pending_since_ms = None;
                session.resize_state.debounce_until_ms = None;
                session.resize_state.last_flushed_ms = Some(now_ms);
                commits.push(TerminalResizeCommit {
                    session_id: session.session_id.clone(),
                    dimensions: target,
                    reconnect_generation: session.reconnect_generation,
                });
                emitted.push(TerminalChange::SessionResized {
                    session_id: session.session_id.clone(),
                    cols: target.cols,
                    rows: target.rows,
                });
            }
        }

        for change in emitted {
            self.push_change(change);
        }
        commits
    }

    /// Apply scrollback/title/cursor metadata updates fenced by `generation`.
    pub fn update_metadata(
        &mut self,
        session_id: &str,
        generation: u64,
        patch: TerminalMetadataPatch,
    ) -> Result<TerminalMetadata, TerminalDomainError> {
        let session = self.session_mut(session_id)?;
        enforce_generation(session, generation)?;

        if let Some(limit) = patch.scrollback_limit {
            session.metadata.scrollback_limit = limit.max(1);
        }
        if let Some(lines) = patch.scrollback_lines {
            session.metadata.scrollback_lines = lines.min(session.metadata.scrollback_limit);
        } else {
            session.metadata.scrollback_lines = session
                .metadata
                .scrollback_lines
                .min(session.metadata.scrollback_limit);
        }
        if let Some(title) = patch.title {
            session.metadata.title = title;
        }
        if let Some(alt_screen) = patch.alt_screen {
            session.metadata.alt_screen = alt_screen;
        }
        if patch.bell_delta > 0 {
            session.metadata.bell_count =
                session.metadata.bell_count.saturating_add(patch.bell_delta);
        }
        if let Some(ts) = patch.last_output_at_ms {
            session.metadata.last_output_at_ms = Some(ts);
        }
        if let Some(cursor) = patch.cursor {
            session.cursor = cursor;
        }

        let updated = session.metadata.clone();
        self.push_change(TerminalChange::MetadataUpdated {
            session_id: session_id.to_owned(),
            title: updated.title.clone(),
            scrollback_lines: updated.scrollback_lines,
            alt_screen: updated.alt_screen,
        });
        Ok(updated)
    }

    /// Applies the cursor (`epoch`, `byte_offset = position`) and timestamp from a decoded `T1`
    /// binary or legacy JSON `terminal_output` frame under reconnect generation fencing (`#6884`).
    pub fn apply_terminal_output_cursor(
        &mut self,
        session_id: &str,
        generation: u64,
        output: &DecodedTerminalOutput,
        now_ms: u64,
    ) -> Result<TerminalMetadata, TerminalDomainError> {
        self.update_metadata(
            session_id,
            generation,
            TerminalMetadataPatch {
                last_output_at_ms: Some(now_ms),
                cursor: Some(TerminalCursor {
                    epoch: output.epoch,
                    byte_offset: output.position,
                }),
                ..TerminalMetadataPatch::default()
            },
        )
    }

    /// Advance reconnect generation strictly monotonically and enter `Reconnecting`.
    pub fn begin_reconnect(
        &mut self,
        session_id: &str,
        new_generation: u64,
    ) -> Result<u64, TerminalDomainError> {
        let session = self.session_mut(session_id)?;
        if !session.status.is_interactive() {
            return Err(TerminalDomainError::SessionClosed {
                session_id: session_id.to_owned(),
            });
        }
        if new_generation <= session.reconnect_generation {
            return Err(TerminalDomainError::StaleGeneration {
                session_id: session_id.to_owned(),
                current: session.reconnect_generation,
                got: new_generation,
            });
        }
        session.reconnect_generation = new_generation;
        session.status = TerminalStatus::Reconnecting;

        self.push_change(TerminalChange::ReconnectStarted {
            session_id: session_id.to_owned(),
            reconnect_generation: new_generation,
        });
        Ok(new_generation)
    }

    /// Complete a reconnect handshake only while `Reconnecting` and matching the active fence.
    pub fn complete_reconnect(
        &mut self,
        session_id: &str,
        generation: u64,
        cursor: TerminalCursor,
    ) -> Result<TerminalSession, TerminalDomainError> {
        let session = self.session_mut(session_id)?;
        if !session.status.is_interactive() {
            return Err(TerminalDomainError::SessionClosed {
                session_id: session_id.to_owned(),
            });
        }
        if generation != session.reconnect_generation {
            return Err(TerminalDomainError::StaleGeneration {
                session_id: session_id.to_owned(),
                current: session.reconnect_generation,
                got: generation,
            });
        }
        if session.status != TerminalStatus::Reconnecting {
            return Err(TerminalDomainError::Domain(DomainError::OperationFailed {
                domain: DomainKind::Terminal,
                operation: "complete_reconnect".into(),
                reason: format!("terminal session `{session_id}` is not reconnecting"),
            }));
        }
        session.status = TerminalStatus::Running;
        session.cursor = cursor;
        let out = session.clone();

        self.push_change(TerminalChange::Reconnected {
            session_id: session_id.to_owned(),
            reconnect_generation: generation,
            epoch: cursor.epoch,
            byte_offset: cursor.byte_offset,
        });
        Ok(out)
    }

    /// Mark a terminal session exited under reconnect generation fencing.
    pub fn mark_exited(
        &mut self,
        session_id: &str,
        generation: u64,
        exit_code: Option<i32>,
    ) -> Result<(), TerminalDomainError> {
        let session = self.session_mut(session_id)?;
        enforce_generation(session, generation)?;
        session.status = TerminalStatus::Exited;
        session.exit_code = exit_code;
        session.resize_state.pending = None;
        session.resize_state.pending_since_ms = None;
        session.resize_state.debounce_until_ms = None;

        self.push_change(TerminalChange::SessionStatusChanged {
            session_id: session_id.to_owned(),
            status: TerminalStatus::Exited,
            exit_code,
        });
        Ok(())
    }

    /// Close a terminal session locally (idempotent if already closed).
    pub fn close_session(&mut self, session_id: &str) -> Result<bool, TerminalDomainError> {
        let session = self.session_mut(session_id)?;
        if session.status == TerminalStatus::Closed {
            return Ok(false);
        }
        session.status = TerminalStatus::Closed;
        session.resize_state.pending = None;
        session.resize_state.pending_since_ms = None;
        session.resize_state.debounce_until_ms = None;

        let exit_code = session.exit_code;

        self.push_change(TerminalChange::SessionStatusChanged {
            session_id: session_id.to_owned(),
            status: TerminalStatus::Closed,
            exit_code,
        });
        Ok(true)
    }

    /// Remove a terminal session from the catalog, clearing active selection if it matched.
    pub fn remove_session(&mut self, session_id: &str) -> bool {
        if self.sessions.remove(session_id).is_none() {
            return false;
        }
        if self.active_session_id.as_deref() == Some(session_id) {
            self.active_session_id = None;
            self.push_change(TerminalChange::ActiveSessionChanged { session_id: None });
        }
        self.push_change(TerminalChange::SessionRemoved {
            session_id: session_id.to_owned(),
        });
        true
    }

    /// Sorted list of all sessions in the catalog.
    pub fn list_sessions(&self) -> Vec<TerminalSession> {
        self.sessions.values().cloned().collect()
    }

    /// Fetch a single session by ID.
    pub fn session(&self, session_id: &str) -> Result<TerminalSession, TerminalDomainError> {
        self.sessions
            .get(session_id)
            .cloned()
            .ok_or_else(|| TerminalDomainError::SessionNotFound {
                session_id: session_id.to_owned(),
            })
    }

    /// Fetch the active session if one is selected.
    pub fn active_session(&self) -> Option<TerminalSession> {
        self.active_session_id
            .as_deref()
            .and_then(|id| self.sessions.get(id))
            .cloned()
    }

    /// Complete snapshot for UI hydration.
    pub fn snapshot(&self) -> TerminalSnapshot {
        TerminalSnapshot {
            revision: self.revision,
            active_session_id: self.active_session_id.clone(),
            resize_debounce_ms: self.resize_debounce_ms,
            sessions: self.list_sessions(),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.pending.len() as u64
    }

    /// Drain queued changes within `byte_budget`.
    pub fn drain_changes(&mut self, byte_budget: u64) -> TerminalChangeBatch {
        let from_revision = self.delivered_revision;
        let mut changes = Vec::new();
        let mut used: u64 = 0;
        let mut last_rev = from_revision;

        while let Some(front) = self.pending.front() {
            let cost = front.change.byte_cost();
            if !changes.is_empty() && used.saturating_add(cost) > byte_budget {
                break;
            }
            if let Some(popped) = self.pending.pop_front() {
                used = used.saturating_add(cost);
                last_rev = popped.revision;
                changes.push(popped.change);
            }
        }

        let revision = if self.pending.is_empty() {
            self.revision
        } else {
            last_rev
        };
        self.delivered_revision = revision;

        TerminalChangeBatch {
            from_revision,
            revision,
            changes,
            has_more: !self.pending.is_empty(),
        }
    }

    fn session_mut(
        &mut self,
        session_id: &str,
    ) -> Result<&mut TerminalSession, TerminalDomainError> {
        self.sessions
            .get_mut(session_id)
            .ok_or_else(|| TerminalDomainError::SessionNotFound {
                session_id: session_id.to_owned(),
            })
    }

    fn push_change(&mut self, change: TerminalChange) {
        self.revision = self.revision.saturating_add(1);
        self.pending.push_back(QueuedTerminalChange {
            revision: self.revision,
            change,
        });
    }
}

fn validate_non_empty(field: &str, value: &str) -> Result<(), TerminalDomainError> {
    if value.trim().is_empty() {
        return Err(TerminalDomainError::Domain(DomainError::InvalidInput {
            domain: DomainKind::Terminal,
            field: field.to_owned(),
            reason: "must not be empty".into(),
        }));
    }
    Ok(())
}

fn enforce_generation(
    session: &TerminalSession,
    generation: u64,
) -> Result<(), TerminalDomainError> {
    if generation != session.reconnect_generation {
        return Err(TerminalDomainError::StaleGeneration {
            session_id: session.session_id.clone(),
            current: session.reconnect_generation,
            got: generation,
        });
    }
    Ok(())
}
