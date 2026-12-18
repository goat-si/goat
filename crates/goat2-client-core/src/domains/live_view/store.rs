//! Pure deterministic reducer for Live View sessions, fail-closed privacy curtain, and telemetry.

use std::collections::{BTreeMap, VecDeque};

use crate::contracts::{DEFAULT_DRAIN_BATCH_BYTES, RpcRequestSpec};
use crate::domains::live_view::types::{
    ControlLease, ControlLeaseHolder, LiveViewAccessMode, LiveViewChange, LiveViewChangeBatch,
    LiveViewDomainError, LiveViewFrameTelemetryInput, LiveViewSession, LiveViewSessionStatus,
    LiveViewTargetKind, LiveViewTelemetry, PrivacyCurtainReason, PrivacyCurtainState,
};
use crate::domains::live_view::validation::{compute_fps_x10, validate_frame_dimensions};

/// Sliding window size for deterministic FPS estimation.
const FPS_WINDOW_SAMPLES: usize = 30;
/// Maximum retained undrained change events.
const MAX_PENDING_CHANGES: usize = 2_048;
/// Maximum UTF-8 bytes allowed for a session identifier.
const MAX_SESSION_ID_BYTES: usize = 1_024;
/// Maximum revoked lease IDs tracked per session; evictions advance `min_lease_granted_at_ms`.
pub(super) const MAX_REVOKED_LEASES: usize = 64;

#[derive(Debug, Clone)]
pub(super) struct SessionEntry {
    pub(super) session: LiveViewSession,
    pub(super) frame_timestamps_ms: VecDeque<u64>,
    pub(super) has_privacy_watermark: bool,
    pub(super) privacy_watermark_seq: u64,
    /// Revoked lease IDs mapped to their `granted_at_ms`. When capacity is reached, the oldest
    /// `granted_at_ms` entry is evicted and `min_lease_granted_at_ms` advances strictly past it,
    /// so no evicted revoked lease can ever be replayed.
    pub(super) revoked_lease_ids: BTreeMap<String, u64>,
    pub(super) min_lease_granted_at_ms: u64,
}

impl SessionEntry {
    pub(super) fn record_revoked_lease_id(&mut self, lease_id: &str, granted_at_ms: u64) {
        let trimmed = lease_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(existing) = self.revoked_lease_ids.get_mut(trimmed) {
            *existing = (*existing).max(granted_at_ms);
            return;
        }
        if self.revoked_lease_ids.len() >= MAX_REVOKED_LEASES
            && let Some((oldest_id, oldest_granted)) = self
                .revoked_lease_ids
                .iter()
                .min_by(|(id_a, g_a), (id_b, g_b)| g_a.cmp(g_b).then_with(|| id_a.cmp(id_b)))
                .map(|(id, g)| (id.clone(), *g))
        {
            self.revoked_lease_ids.remove(&oldest_id);
            self.min_lease_granted_at_ms = self
                .min_lease_granted_at_ms
                .max(oldest_granted.saturating_add(1));
        }
        self.revoked_lease_ids
            .insert(trimmed.to_owned(), granted_at_ms);
    }

    pub(super) fn revoke_current_lease(&mut self) -> bool {
        let had_lease = self.session.control_lease.holder != ControlLeaseHolder::None;
        let granted_at_ms = self.session.control_lease.granted_at_ms;
        if let Some(id) = self.session.control_lease.lease_id.take() {
            self.record_revoked_lease_id(&id, granted_at_ms);
        }
        if had_lease {
            self.min_lease_granted_at_ms = self.min_lease_granted_at_ms.max(granted_at_ms);
        }
        self.session.control_lease = ControlLease::default();
        had_lease
    }

    pub(super) fn is_lease_revoked(&self, lease_id: &str, granted_at_ms: u64) -> bool {
        granted_at_ms < self.min_lease_granted_at_ms
            || self.revoked_lease_ids.contains_key(lease_id.trim())
    }
}

/// Deterministic store for Phone, Desktop, and Browser live view stream sessions.
#[derive(Debug, Clone)]
pub struct LiveViewStore {
    environment_id: String,
    pub(super) sessions: BTreeMap<String, SessionEntry>,
    changes: VecDeque<(u64, LiveViewChange)>,
    revision: u64,
    delivered_revision: u64,
}

impl LiveViewStore {
    pub fn new(environment_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            sessions: BTreeMap::new(),
            changes: VecDeque::new(),
            revision: 0,
            delivered_revision: 0,
        }
    }

    pub fn environment_id(&self) -> &str {
        &self.environment_id
    }

    pub fn session(&self, session_id: &str) -> Option<&LiveViewSession> {
        self.sessions.get(session_id).map(|e| &e.session)
    }

    pub fn sessions(&self) -> Vec<LiveViewSession> {
        self.sessions.values().map(|e| e.session.clone()).collect()
    }

    /// Open a live view session. Fails closed with privacy curtain engaged (`AwaitingVerification`)
    /// until the host delivers an explicitly verified clear state.
    pub fn open_session(
        &mut self,
        session_id: impl Into<String>,
        target_kind: LiveViewTargetKind,
        target_id: impl Into<String>,
        access_mode: LiveViewAccessMode,
    ) -> Result<LiveViewSession, LiveViewDomainError> {
        let session_id = session_id.into();
        let target_id = target_id.into();
        if session_id.trim().is_empty()
            || session_id.len() > MAX_SESSION_ID_BYTES
            || target_id.trim().is_empty()
        {
            return Err(LiveViewDomainError::InvalidFrameMetadata {
                reason: "session_id (1..=1024 bytes) and target_id must be non-empty".into(),
            });
        }
        let initial_curtain = if access_mode == LiveViewAccessMode::Off {
            PrivacyCurtainState::Engaged {
                reason: PrivacyCurtainReason::AccessOff,
            }
        } else {
            PrivacyCurtainState::Engaged {
                reason: PrivacyCurtainReason::AwaitingVerification,
            }
        };
        let session = LiveViewSession {
            session_id: session_id.clone(),
            environment_id: self.environment_id.clone(),
            target_kind,
            target_id,
            access_mode,
            status: LiveViewSessionStatus::Connecting,
            privacy_curtain: initial_curtain,
            control_lease: ControlLease::default(),
            telemetry: LiveViewTelemetry {
                frame_redacted: true,
                ..LiveViewTelemetry::default()
            },
        };
        self.sessions.insert(
            session_id.clone(),
            SessionEntry {
                session: session.clone(),
                frame_timestamps_ms: VecDeque::new(),
                has_privacy_watermark: false,
                privacy_watermark_seq: 0,
                revoked_lease_ids: BTreeMap::new(),
                min_lease_granted_at_ms: 0,
            },
        );
        self.push_change(LiveViewChange::SessionOpened {
            session_id,
            target_kind,
        });
        Ok(session)
    }

    /// Transition session lifecycle status (e.g. `Streaming`, `Paused`, `Stopped`).
    /// Relinquishing streaming (`Paused`, `Stopped`, `Error`, `Connecting`) clears any active
    /// operator control lease; `Stopped` and `Error` also redact frames and clear FPS history.
    pub fn set_session_status(
        &mut self,
        session_id: &str,
        status: LiveViewSessionStatus,
    ) -> Result<(), LiveViewDomainError> {
        let cleared_lease = {
            let Some(entry) = self.sessions.get_mut(session_id) else {
                return Err(LiveViewDomainError::SessionNotFound {
                    session_id: session_id.to_owned(),
                });
            };
            entry.session.status = status;
            let cleared_lease = if status != LiveViewSessionStatus::Streaming {
                entry.revoke_current_lease()
            } else {
                false
            };
            if matches!(
                status,
                LiveViewSessionStatus::Stopped | LiveViewSessionStatus::Error
            ) {
                entry.session.telemetry.frame_redacted = true;
                entry.frame_timestamps_ms.clear();
            }
            cleared_lease
        };
        if cleared_lease {
            self.push_change(LiveViewChange::ControlLeaseChanged {
                session_id: session_id.to_owned(),
                holder: ControlLeaseHolder::None,
                expires_at_ms: 0,
            });
        }
        self.push_change(LiveViewChange::SessionStatusChanged {
            session_id: session_id.to_owned(),
            status,
        });
        Ok(())
    }

    /// Update remote access ceiling (`Off` / `ViewOnly` / `Control`), enforcing immediate fail-closed downgrade.
    pub fn set_access_mode(
        &mut self,
        session_id: &str,
        mode: LiveViewAccessMode,
    ) -> Result<(), LiveViewDomainError> {
        let (mode_changed, cleared_lease, engaged_curtain) = {
            let Some(entry) = self.sessions.get_mut(session_id) else {
                return Err(LiveViewDomainError::SessionNotFound {
                    session_id: session_id.to_owned(),
                });
            };
            let mode_changed = entry.session.access_mode != mode;
            entry.session.access_mode = mode;
            let cleared_lease = if mode != LiveViewAccessMode::Control
                && entry.session.control_lease.holder == ControlLeaseHolder::LocalOperator
            {
                entry.revoke_current_lease()
            } else {
                false
            };
            let engaged_curtain = if mode == LiveViewAccessMode::Off {
                let curtain = PrivacyCurtainState::Engaged {
                    reason: PrivacyCurtainReason::AccessOff,
                };
                entry.session.privacy_curtain = curtain;
                entry.session.telemetry.frame_redacted = true;
                Some(curtain)
            } else {
                None
            };
            (mode_changed, cleared_lease, engaged_curtain)
        };
        if mode_changed {
            self.push_change(LiveViewChange::AccessModeChanged {
                session_id: session_id.to_owned(),
                mode,
            });
        }
        if cleared_lease {
            self.push_change(LiveViewChange::ControlLeaseChanged {
                session_id: session_id.to_owned(),
                holder: ControlLeaseHolder::None,
                expires_at_ms: 0,
            });
        }
        if let Some(curtain) = engaged_curtain {
            self.push_change(LiveViewChange::PrivacyCurtainChanged {
                session_id: session_id.to_owned(),
                curtain,
            });
        }
        Ok(())
    }

    /// Explicitly update the privacy curtain state. Clearing is refused when `access_mode == Off`.
    pub fn set_privacy_curtain(
        &mut self,
        session_id: &str,
        state: PrivacyCurtainState,
    ) -> Result<(), LiveViewDomainError> {
        let Some(entry) = self.sessions.get_mut(session_id) else {
            return Err(LiveViewDomainError::SessionNotFound {
                session_id: session_id.to_owned(),
            });
        };
        let effective = if entry.session.access_mode == LiveViewAccessMode::Off {
            PrivacyCurtainState::Engaged {
                reason: PrivacyCurtainReason::AccessOff,
            }
        } else {
            state
        };
        entry.session.privacy_curtain = effective;
        if !effective.is_clear() {
            entry.session.telemetry.frame_redacted = true;
            if entry.session.telemetry.frames_received > 0 {
                entry.has_privacy_watermark = true;
                entry.privacy_watermark_seq = entry
                    .privacy_watermark_seq
                    .max(entry.session.telemetry.last_frame_seq);
            }
        }
        self.push_change(LiveViewChange::PrivacyCurtainChanged {
            session_id: session_id.to_owned(),
            curtain: effective,
        });
        Ok(())
    }

    /// Ingest incoming frame telemetry. Fails closed whenever `curtain_engaged` is `None` or `Some(true)`,
    /// or when `access_mode == Off`, even if frame dimensions are invalid. Stale frames are dropped
    /// and can NEVER relax an active privacy curtain or clear `frame_redacted`.
    pub fn ingest_frame_telemetry(
        &mut self,
        session_id: &str,
        frame: LiveViewFrameTelemetryInput,
    ) -> Result<LiveViewTelemetry, LiveViewDomainError> {
        let (prev_watermark_seq, restrictive_curtain) = {
            let Some(entry) = self.sessions.get_mut(session_id) else {
                return Err(LiveViewDomainError::SessionNotFound {
                    session_id: session_id.to_owned(),
                });
            };
            if matches!(
                entry.session.status,
                LiveViewSessionStatus::Stopped | LiveViewSessionStatus::Error
            ) {
                return Err(LiveViewDomainError::SessionInactive {
                    session_id: session_id.to_owned(),
                });
            }
            let prev_watermark = entry
                .has_privacy_watermark
                .then_some(entry.privacy_watermark_seq);
            let incoming_curtain = effective_curtain(entry.session.access_mode, &frame);
            let changed_curtain = if !incoming_curtain.is_clear() {
                entry.session.telemetry.frame_redacted = true;
                entry.has_privacy_watermark = true;
                entry.privacy_watermark_seq = entry.privacy_watermark_seq.max(frame.seq);
                if entry.session.privacy_curtain != incoming_curtain {
                    entry.session.privacy_curtain = incoming_curtain;
                    Some(incoming_curtain)
                } else {
                    None
                }
            } else {
                None
            };
            (prev_watermark, changed_curtain)
        };
        if let Some(curtain) = restrictive_curtain {
            self.push_change(LiveViewChange::PrivacyCurtainChanged {
                session_id: session_id.to_owned(),
                curtain,
            });
        }

        validate_frame_dimensions(&frame)?;

        let (curtain_changed, next_curtain, snapshot) = {
            let Some(entry) = self.sessions.get_mut(session_id) else {
                return Err(LiveViewDomainError::SessionNotFound {
                    session_id: session_id.to_owned(),
                });
            };
            let seq_stale = (entry.session.telemetry.frames_received > 0
                && frame.seq <= entry.session.telemetry.last_frame_seq)
                || prev_watermark_seq.is_some_and(|w| frame.seq <= w);
            if seq_stale {
                entry.session.telemetry.frames_dropped =
                    entry.session.telemetry.frames_dropped.saturating_add(1);
                (
                    false,
                    entry.session.privacy_curtain,
                    entry.session.telemetry.clone(),
                )
            } else {
                let next_curtain = effective_curtain(entry.session.access_mode, &frame);
                let changed = entry.session.privacy_curtain != next_curtain;
                entry.session.privacy_curtain = next_curtain;
                entry.has_privacy_watermark = true;
                entry.privacy_watermark_seq = entry.privacy_watermark_seq.max(frame.seq);
                if entry.session.status == LiveViewSessionStatus::Connecting {
                    entry.session.status = LiveViewSessionStatus::Streaming;
                }
                entry.session.telemetry.frame_width = frame.frame_width;
                entry.session.telemetry.frame_height = frame.frame_height;
                entry.session.telemetry.viewport_width = frame.viewport_width;
                entry.session.telemetry.viewport_height = frame.viewport_height;
                entry.session.telemetry.last_frame_seq = frame.seq;
                entry.session.telemetry.frames_received =
                    entry.session.telemetry.frames_received.saturating_add(1);
                entry.session.telemetry.last_frame_age_ms = frame.age_ms;
                entry.session.telemetry.last_frame_at_ms = frame.captured_at_ms;
                if entry.frame_timestamps_ms.len() >= FPS_WINDOW_SAMPLES {
                    entry.frame_timestamps_ms.pop_front();
                }
                entry.frame_timestamps_ms.push_back(frame.captured_at_ms);
                entry.session.telemetry.estimated_fps_x10 =
                    compute_fps_x10(&entry.frame_timestamps_ms);
                entry.session.telemetry.frame_redacted = !next_curtain.is_clear();
                (changed, next_curtain, entry.session.telemetry.clone())
            }
        };

        if curtain_changed {
            self.push_change(LiveViewChange::PrivacyCurtainChanged {
                session_id: session_id.to_owned(),
                curtain: next_curtain,
            });
        }
        self.push_change(LiveViewChange::TelemetryUpdated {
            session_id: session_id.to_owned(),
            last_frame_seq: snapshot.last_frame_seq,
            estimated_fps_x10: snapshot.estimated_fps_x10,
            frame_redacted: snapshot.frame_redacted,
        });
        Ok(snapshot)
    }

    /// Close and forget a live view session.
    pub fn close_session(&mut self, session_id: &str) -> bool {
        let removed = self.sessions.remove(session_id).is_some();
        if removed {
            self.push_change(LiveViewChange::SessionClosed {
                session_id: session_id.to_owned(),
            });
        }
        removed
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    /// Drain queued changes within `byte_budget` (`0` defaults to `DEFAULT_DRAIN_BATCH_BYTES`).
    pub fn drain_changes(&mut self, byte_budget: u64) -> LiveViewChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let from_revision = self.delivered_revision;
        let mut drained = Vec::new();
        let mut used = 0u64;
        while let Some((_, front)) = self.changes.front() {
            let cost = front.byte_cost();
            if !drained.is_empty() && used.saturating_add(cost) > budget {
                break;
            }
            if let Some((rev, change)) = self.changes.pop_front() {
                used = used.saturating_add(cost);
                self.delivered_revision = rev;
                drained.push(change);
            }
        }
        LiveViewChangeBatch {
            from_revision,
            revision: self.delivered_revision,
            changes: drained,
            has_more: !self.changes.is_empty(),
        }
    }

    pub(super) fn require_streaming_control_clear(
        &self,
        session_id: &str,
    ) -> Result<&LiveViewSession, LiveViewDomainError> {
        let Some(entry) = self.sessions.get(session_id) else {
            return Err(LiveViewDomainError::SessionNotFound {
                session_id: session_id.to_owned(),
            });
        };
        let session = &entry.session;
        if session.status != LiveViewSessionStatus::Streaming {
            return Err(LiveViewDomainError::SessionInactive {
                session_id: session_id.to_owned(),
            });
        }
        if session.access_mode != LiveViewAccessMode::Control {
            return Err(LiveViewDomainError::AccessModeDenied {
                session_id: session_id.to_owned(),
                mode: session.access_mode,
            });
        }
        if let PrivacyCurtainState::Engaged { reason } = session.privacy_curtain {
            return Err(LiveViewDomainError::PrivacyCurtainActive {
                session_id: session_id.to_owned(),
                reason,
            });
        }
        Ok(session)
    }

    pub(super) fn rpc(&self, method: &str, params: serde_json::Value) -> RpcRequestSpec {
        RpcRequestSpec {
            environment_id: self.environment_id.clone(),
            method: method.to_owned(),
            params_json: params.to_string(),
            timeout_ms: None,
        }
    }

    pub(super) fn push_change(&mut self, change: LiveViewChange) {
        self.revision = self.revision.saturating_add(1);
        if self.changes.len() >= MAX_PENDING_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back((self.revision, change));
    }
}

fn effective_curtain(
    access_mode: LiveViewAccessMode,
    frame: &LiveViewFrameTelemetryInput,
) -> PrivacyCurtainState {
    if access_mode == LiveViewAccessMode::Off {
        return PrivacyCurtainState::Engaged {
            reason: PrivacyCurtainReason::AccessOff,
        };
    }
    match frame.curtain_engaged {
        Some(false) => PrivacyCurtainState::Clear,
        Some(true) | None => PrivacyCurtainState::Engaged {
            reason: frame
                .curtain_reason
                .unwrap_or(PrivacyCurtainReason::Unknown),
        },
    }
}
