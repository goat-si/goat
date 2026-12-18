//! Pure deterministic reducer for Live View sessions, fail-closed privacy curtain, leases, and input clamping.

use std::collections::{BTreeMap, VecDeque};

use serde_json::json;

use crate::contracts::{DEFAULT_DRAIN_BATCH_BYTES, RpcRequestSpec};
use crate::domains::live_view::types::{
    ControlLease, ControlLeaseHolder, LiveViewAccessMode, LiveViewChange, LiveViewChangeBatch,
    LiveViewDomainError, LiveViewFrameTelemetryInput, LiveViewInputAction, LiveViewSession,
    LiveViewSessionStatus, LiveViewTargetKind, LiveViewTelemetry, PrivacyCurtainReason,
    PrivacyCurtainState, ValidatedLiveViewInput,
};
use crate::domains::live_view::validation::{
    compute_fps_x10, validate_and_clamp_action, validate_frame_dimensions,
};

/// Sliding window size for deterministic FPS estimation.
const FPS_WINDOW_SAMPLES: usize = 30;
/// Maximum retained undrained change events.
const MAX_PENDING_CHANGES: usize = 2_048;

#[derive(Debug, Clone)]
struct SessionEntry {
    session: LiveViewSession,
    frame_timestamps_ms: VecDeque<u64>,
}

/// Deterministic store for Phone, Desktop, and Browser live view stream sessions.
#[derive(Debug, Clone)]
pub struct LiveViewStore {
    environment_id: String,
    sessions: BTreeMap<String, SessionEntry>,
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
        if session_id.trim().is_empty() || target_id.trim().is_empty() {
            return Err(LiveViewDomainError::InvalidFrameMetadata {
                reason: "session_id and target_id must be non-empty".into(),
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
            },
        );
        self.push_change(LiveViewChange::SessionOpened {
            session_id,
            target_kind,
        });
        Ok(session)
    }

    /// Transition session lifecycle status (e.g. `Streaming`, `Paused`, `Stopped`).
    /// Stopping or pausing clears any local operator lease and redacts frames when stopped.
    pub fn set_session_status(
        &mut self,
        session_id: &str,
        status: LiveViewSessionStatus,
    ) -> Result<(), LiveViewDomainError> {
        let Some(entry) = self.sessions.get_mut(session_id) else {
            return Err(LiveViewDomainError::SessionNotFound {
                session_id: session_id.to_owned(),
            });
        };
        entry.session.status = status;
        if matches!(
            status,
            LiveViewSessionStatus::Stopped | LiveViewSessionStatus::Error
        ) {
            entry.session.control_lease = ControlLease::default();
            entry.session.telemetry.frame_redacted = true;
            entry.frame_timestamps_ms.clear();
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
        let (cleared_lease, engaged_curtain) = {
            let Some(entry) = self.sessions.get_mut(session_id) else {
                return Err(LiveViewDomainError::SessionNotFound {
                    session_id: session_id.to_owned(),
                });
            };
            entry.session.access_mode = mode;
            let cleared_lease = mode != LiveViewAccessMode::Control
                && entry.session.control_lease.holder == ControlLeaseHolder::LocalOperator;
            if cleared_lease {
                entry.session.control_lease = ControlLease::default();
            }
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
            (cleared_lease, engaged_curtain)
        };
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
        }
        self.push_change(LiveViewChange::PrivacyCurtainChanged {
            session_id: session_id.to_owned(),
            curtain: effective,
        });
        Ok(())
    }

    /// Ingest incoming frame telemetry. Fails closed whenever `curtain_engaged` is `None` or `Some(true)`,
    /// or when `access_mode == Off`. Tracks dropped out-of-order frames and rolling FPS.
    pub fn ingest_frame_telemetry(
        &mut self,
        session_id: &str,
        frame: LiveViewFrameTelemetryInput,
    ) -> Result<LiveViewTelemetry, LiveViewDomainError> {
        validate_frame_dimensions(&frame)?;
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

        // Fail-closed privacy check: only explicit `Some(false)` with access_mode != Off clears curtain.
        let next_curtain = if entry.session.access_mode == LiveViewAccessMode::Off {
            PrivacyCurtainState::Engaged {
                reason: PrivacyCurtainReason::AccessOff,
            }
        } else {
            match frame.curtain_engaged {
                Some(false) => PrivacyCurtainState::Clear,
                Some(true) => PrivacyCurtainState::Engaged {
                    reason: frame
                        .curtain_reason
                        .unwrap_or(PrivacyCurtainReason::Unknown),
                },
                None => PrivacyCurtainState::Engaged {
                    reason: frame
                        .curtain_reason
                        .unwrap_or(PrivacyCurtainReason::Unknown),
                },
            }
        };

        let curtain_changed = entry.session.privacy_curtain != next_curtain;
        entry.session.privacy_curtain = next_curtain;
        if entry.session.status == LiveViewSessionStatus::Connecting {
            entry.session.status = LiveViewSessionStatus::Streaming;
        }

        let seq_stale = entry.session.telemetry.frames_received > 0
            && frame.seq <= entry.session.telemetry.last_frame_seq;
        if seq_stale {
            entry.session.telemetry.frames_dropped =
                entry.session.telemetry.frames_dropped.saturating_add(1);
        } else {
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
            entry.session.telemetry.estimated_fps_x10 = compute_fps_x10(&entry.frame_timestamps_ms);
        }
        entry.session.telemetry.frame_redacted = !next_curtain.is_clear();

        let snapshot = entry.session.telemetry.clone();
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

    /// Build a `live_view.control.acquire` RPC request, rejecting if inactive, view-only/off, or curtained.
    pub fn build_acquire_control_request(
        &self,
        session_id: &str,
    ) -> Result<RpcRequestSpec, LiveViewDomainError> {
        let session = self.require_streaming_control_clear(session_id)?;
        Ok(self.rpc(
            "live_view.control.acquire",
            json!({
                "sessionId": session.session_id,
                "targetKind": session.target_kind,
                "targetId": session.target_id,
            }),
        ))
    }

    /// Apply a host-issued operator control lease state update.
    pub fn apply_control_lease(
        &mut self,
        session_id: &str,
        lease: ControlLease,
    ) -> Result<(), LiveViewDomainError> {
        let Some(entry) = self.sessions.get_mut(session_id) else {
            return Err(LiveViewDomainError::SessionNotFound {
                session_id: session_id.to_owned(),
            });
        };
        if lease.holder != ControlLeaseHolder::None && lease.expires_at_ms <= lease.granted_at_ms {
            return Err(LiveViewDomainError::InvalidFrameMetadata {
                reason: "control lease expires_at_ms must be greater than granted_at_ms".into(),
            });
        }
        let holder = lease.holder;
        let expires_at_ms = lease.expires_at_ms;
        entry.session.control_lease = lease;
        self.push_change(LiveViewChange::ControlLeaseChanged {
            session_id: session_id.to_owned(),
            holder,
            expires_at_ms,
        });
        Ok(())
    }

    /// Release local operator control and return the `live_view.control.release` RPC request.
    pub fn build_release_control_request(
        &mut self,
        session_id: &str,
    ) -> Result<RpcRequestSpec, LiveViewDomainError> {
        let Some(entry) = self.sessions.get_mut(session_id) else {
            return Err(LiveViewDomainError::SessionNotFound {
                session_id: session_id.to_owned(),
            });
        };
        let lease_id = entry.session.control_lease.lease_id.clone();
        entry.session.control_lease = ControlLease::default();
        self.push_change(LiveViewChange::ControlLeaseChanged {
            session_id: session_id.to_owned(),
            holder: ControlLeaseHolder::None,
            expires_at_ms: 0,
        });
        Ok(self.rpc(
            "live_view.control.release",
            json!({
                "sessionId": session_id,
                "leaseId": lease_id,
            }),
        ))
    }

    /// Validate an interactive input action against session status, access mode, privacy curtain,
    /// active non-expired operator lease, target capabilities, and viewport coordinate bounds.
    pub fn prepare_input_action(
        &mut self,
        session_id: &str,
        action: LiveViewInputAction,
        now_ms: u64,
    ) -> Result<ValidatedLiveViewInput, LiveViewDomainError> {
        let (target_kind, viewport_w, viewport_h, lease_id) = {
            let session = self.require_streaming_control_clear(session_id)?;
            if session.control_lease.holder != ControlLeaseHolder::LocalOperator {
                return Err(LiveViewDomainError::ControlLeaseRequired {
                    session_id: session_id.to_owned(),
                    holder: session.control_lease.holder,
                });
            }
            if now_ms < session.control_lease.granted_at_ms
                || now_ms >= session.control_lease.expires_at_ms
            {
                // Auto-expire stale lease before returning error.
                if let Some(entry) = self.sessions.get_mut(session_id) {
                    entry.session.control_lease = ControlLease::default();
                }
                self.push_change(LiveViewChange::ControlLeaseChanged {
                    session_id: session_id.to_owned(),
                    holder: ControlLeaseHolder::None,
                    expires_at_ms: 0,
                });
                return Err(LiveViewDomainError::LeaseExpired {
                    session_id: session_id.to_owned(),
                });
            }
            (
                session.target_kind,
                session.telemetry.viewport_width,
                session.telemetry.viewport_height,
                session.control_lease.lease_id.clone(),
            )
        };

        let (clamped_action, was_clamped) =
            validate_and_clamp_action(target_kind, viewport_w, viewport_h, action)?;
        let request = self.rpc(
            "live_view.input",
            json!({
                "sessionId": session_id,
                "leaseId": lease_id,
                "action": clamped_action,
            }),
        );
        Ok(ValidatedLiveViewInput {
            session_id: session_id.to_owned(),
            clamped_action,
            was_clamped,
            request,
        })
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

    fn require_streaming_control_clear(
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

    fn rpc(&self, method: &str, params: serde_json::Value) -> RpcRequestSpec {
        RpcRequestSpec {
            environment_id: self.environment_id.clone(),
            method: method.to_owned(),
            params_json: params.to_string(),
            timeout_ms: None,
        }
    }

    fn push_change(&mut self, change: LiveViewChange) {
        self.revision = self.revision.saturating_add(1);
        if self.changes.len() >= MAX_PENDING_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back((self.revision, change));
    }
}
