//! Operator control lease and validated input dispatch for [`crate::domains::live_view::LiveViewStore`].

use serde_json::json;

use crate::contracts::RpcRequestSpec;
use crate::domains::live_view::store::LiveViewStore;
use crate::domains::live_view::types::{
    ControlLease, ControlLeaseHolder, LiveViewAccessMode, LiveViewChange, LiveViewDomainError,
    LiveViewInputAction, LiveViewSessionStatus, PrivacyCurtainState, ValidatedLiveViewInput,
};
use crate::domains::live_view::validation::validate_and_clamp_action;

impl LiveViewStore {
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
    /// Grants to `LocalOperator` require an active `Streaming` session, `Control` access mode,
    /// clear privacy curtain, and a non-empty, non-revoked `lease_id`.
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
        if lease.holder == ControlLeaseHolder::LocalOperator {
            if entry.session.status != LiveViewSessionStatus::Streaming {
                return Err(LiveViewDomainError::SessionInactive {
                    session_id: session_id.to_owned(),
                });
            }
            if entry.session.access_mode != LiveViewAccessMode::Control {
                return Err(LiveViewDomainError::AccessModeDenied {
                    session_id: session_id.to_owned(),
                    mode: entry.session.access_mode,
                });
            }
            if let PrivacyCurtainState::Engaged { reason } = entry.session.privacy_curtain {
                return Err(LiveViewDomainError::PrivacyCurtainActive {
                    session_id: session_id.to_owned(),
                    reason,
                });
            }
            let Some(trimmed_id) = lease
                .lease_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                return Err(LiveViewDomainError::InvalidFrameMetadata {
                    reason: "local operator control lease requires a non-empty lease_id".into(),
                });
            };
            if entry.is_lease_revoked(trimmed_id, lease.granted_at_ms) {
                return Err(LiveViewDomainError::LeaseExpired {
                    session_id: session_id.to_owned(),
                });
            }
        }
        // Revoke any superseded prior lease (e.g. host transferring control to Agent/None/new lease)
        // and advance the monotonic grant floor so delayed replays of superseded grants are refused.
        let replacing_different_lease = entry.session.control_lease.holder
            != ControlLeaseHolder::None
            && (entry.session.control_lease.holder != lease.holder
                || entry.session.control_lease.lease_id != lease.lease_id);
        if replacing_different_lease {
            entry.revoke_current_lease();
        }
        if lease.holder != ControlLeaseHolder::None {
            entry.min_lease_granted_at_ms = entry.min_lease_granted_at_ms.max(lease.granted_at_ms);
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
        entry.revoke_current_lease();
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
                if let Some(entry) = self.sessions.get_mut(session_id) {
                    entry.revoke_current_lease();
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
            let Some(valid_lease_id) = session
                .control_lease
                .lease_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
            else {
                return Err(LiveViewDomainError::ControlLeaseRequired {
                    session_id: session_id.to_owned(),
                    holder: ControlLeaseHolder::None,
                });
            };
            (
                session.target_kind,
                session.telemetry.viewport_width,
                session.telemetry.viewport_height,
                valid_lease_id,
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
}
