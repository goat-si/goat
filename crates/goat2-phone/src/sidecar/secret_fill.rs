//! Two-phase `0600` UDS secret-fill RPCs (`prepare_fill_secret` + `commit_fill_secret`)
//! synced with `AI-4` (`agent-iphone`).
//!
//! Security invariants:
//! - `prepare_fill_secret` validates snapshot, control epoch, target field, and foreground app
//!   WITHOUT receiving any secret plaintext.
//! - `commit_fill_secret` transmits plaintext strictly over the local `0600` UID-verified UDS
//!   socket and never logs `text`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{SidecarTransport, command_params, input_params};
use crate::protocol::{
    BatchActionReceipt, BatchActionRequest, CommandReceipt, CommandTarget, FillSecretMode,
    PhoneCommand, PhoneError,
};

/// Capability flags advertised by the attached `agent-iphone` sidecar's `status` endpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SidecarCapabilities {
    /// Sidecar enforces `expectedForegroundBundle` atomically on-device before HID dispatch.
    pub foreground_binding: bool,
    /// Sidecar enforces foreground, lock state, secure-screen, and privacy curtain checks
    /// atomically on-device right before HID dispatch, allowing the host to skip a separate
    /// pre-mutation `observe` roundtrip when a valid unlocked non-secure observation is cached.
    pub dispatch_security_guard: bool,
    /// Sidecar accepts `motion` and `edge` directly on atomic `PhoneCommand::Swipe` RPCs.
    pub atomic_swipe_motion_edge: bool,
    /// Sidecar atomically screens swipe trajectories against live secure elements on-device
    /// right before dispatch.
    pub atomic_swipe_secure_screening: bool,
    /// Sidecar atomically screens secondary sensitive surfaces (split-screen, Recents,
    /// notification shade, secure overlays) on-device right before dispatch.
    pub atomic_surface_leak_guard: bool,
    /// Sidecar supports `observe { background: true }` without advancing or evicting its
    /// interactive snapshot ring.
    pub background_observe: bool,
    /// Sidecar supports the atomic `tap_point` RPC (`capabilities.tapPoint`).
    pub tap_point: bool,
    /// Sidecar supports the lightweight `probe_foreground` RPC without a full AX dump
    /// (`capabilities.probeForeground`).
    pub probe_foreground: bool,
    /// Sidecar dispatches modifier key chords (such as `cmd+v`) natively as HID key chords on iOS
    /// Simulator instead of falling back to literal text paste (`capabilities.keyChords`, #6589).
    pub key_chords: bool,
}

/// Result of `prepare_fill_secret` confirming the device is ready to accept a host-resolved secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareFillSecretResult {
    pub prepared: bool,
    pub prepare_token: String,
    #[serde(default)]
    pub expires_at_ms: u64,
    #[serde(default)]
    pub observed_snapshot_id: Option<String>,
    #[serde(default)]
    pub control_epoch: Option<u64>,
}

fn fill_secret_mode_str(mode: FillSecretMode) -> &'static str {
    match mode {
        FillSecretMode::Keypad => "keypad",
        FillSecretMode::AxPress => "ax_press",
        FillSecretMode::Text => "text",
    }
}

impl SidecarTransport {
    /// Phase 1: validates device readiness, snapshot, control epoch, foreground app, and optional
    /// target ref BEFORE the host resolves any `SecretRef`.
    pub async fn prepare_fill_secret(
        &self,
        target: &CommandTarget,
        observed_snapshot_id: &str,
        ref_id: Option<&str>,
        expected_foreground_bundle: Option<&str>,
        mode: FillSecretMode,
    ) -> Result<PrepareFillSecretResult, PhoneError> {
        self.prepare_fill_secret_bound(
            target,
            observed_snapshot_id,
            ref_id,
            expected_foreground_bundle,
            mode,
            None,
        )
        .await
    }

    pub(crate) async fn prepare_fill_secret_bound(
        &self,
        target: &CommandTarget,
        observed_snapshot_id: &str,
        ref_id: Option<&str>,
        expected_foreground_bundle: Option<&str>,
        mode: FillSecretMode,
        expected_peer: Option<super::UdsPeerIdentity>,
    ) -> Result<PrepareFillSecretResult, PhoneError> {
        let mut params = input_params(target)?;
        if let Some(map) = params.as_object_mut() {
            map.insert(
                "observedSnapshotId".to_owned(),
                Value::String(observed_snapshot_id.to_owned()),
            );
            map.insert(
                "mode".to_owned(),
                Value::String(fill_secret_mode_str(mode).to_owned()),
            );
            if let Some(r) = ref_id {
                map.insert("refId".to_owned(), Value::String(r.to_owned()));
            }
            if let Some(fg) = expected_foreground_bundle {
                map.insert(
                    "expectedForegroundBundle".to_owned(),
                    Value::String(fg.to_owned()),
                );
            }
        }
        let val = self
            .call_fill_result_bound("prepare_fill_secret", params, expected_peer)
            .await?;
        serde_json::from_value(val).map_err(|e| {
            PhoneError::Transport(format!("invalid prepare_fill_secret response: {e}"))
        })
    }

    /// Phase 2: delivers resolved secret text to the prepared token over the local `0600` UDS
    /// socket. Never logs `text`.
    pub async fn commit_fill_secret(
        &self,
        target: &CommandTarget,
        prepare_token: &str,
        text: &str,
        mode: FillSecretMode,
    ) -> Result<CommandReceipt, PhoneError> {
        self.commit_fill_secret_bound(target, prepare_token, text, mode, None)
            .await
    }

    pub(crate) async fn commit_fill_secret_bound(
        &self,
        target: &CommandTarget,
        prepare_token: &str,
        text: &str,
        mode: FillSecretMode,
        expected_peer: Option<super::UdsPeerIdentity>,
    ) -> Result<CommandReceipt, PhoneError> {
        let mut params = input_params(target)?;
        if let Some(map) = params.as_object_mut() {
            map.insert(
                "prepareToken".to_owned(),
                Value::String(prepare_token.to_owned()),
            );
            map.insert("text".to_owned(), Value::String(text.to_owned()));
            map.insert(
                "mode".to_owned(),
                Value::String(fill_secret_mode_str(mode).to_owned()),
            );
        }
        let val = self
            .call_fill_result_bound("commit_fill_secret", params, expected_peer)
            .await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid commit_fill_secret receipt: {e}")))
    }

    /// Sends one `act` RPC with optional `expectedForegroundBundle` so the sidecar enforces
    /// foreground binding atomically on-device right at dispatch time (`P1-3`).
    pub async fn act_with_foreground(
        &self,
        target: &CommandTarget,
        command: &PhoneCommand,
        expected_foreground_bundle: Option<&str>,
    ) -> Result<CommandReceipt, PhoneError> {
        self.act_with_foreground_bound(target, command, expected_foreground_bundle, None)
            .await
    }

    pub(crate) async fn act_with_foreground_bound(
        &self,
        target: &CommandTarget,
        command: &PhoneCommand,
        expected_foreground_bundle: Option<&str>,
        expected_peer: Option<super::UdsPeerIdentity>,
    ) -> Result<CommandReceipt, PhoneError> {
        let mut params = command_params(target, std::slice::from_ref(command))?;
        if let Some(map) = params.as_object_mut() {
            map.insert(
                "command".to_owned(),
                serde_json::to_value(command).map_err(|e| {
                    PhoneError::InvalidArgument(format!("serialize phone command: {e}"))
                })?,
            );
            if let Some(fg) = expected_foreground_bundle {
                map.insert(
                    "expectedForegroundBundle".to_owned(),
                    Value::String(fg.to_owned()),
                );
            }
        }
        let val = if matches!(command, PhoneCommand::FillSecret { .. }) {
            self.call_fill_result_bound("act", params, expected_peer)
                .await?
        } else {
            self.call_result_bound("act", params, expected_peer).await?
        };
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid act receipt: {e}")))
    }

    /// Sends one `batch` RPC with optional `expectedForegroundBundle` for on-device enforcement.
    pub async fn batch_with_foreground(
        &self,
        target: &CommandTarget,
        batch: &BatchActionRequest,
        expected_foreground_bundle: Option<&str>,
    ) -> Result<BatchActionReceipt, PhoneError> {
        self.batch_with_foreground_bound(target, batch, expected_foreground_bundle, None)
            .await
    }

    pub(crate) async fn batch_with_foreground_bound(
        &self,
        target: &CommandTarget,
        batch: &BatchActionRequest,
        expected_foreground_bundle: Option<&str>,
        expected_peer: Option<super::UdsPeerIdentity>,
    ) -> Result<BatchActionReceipt, PhoneError> {
        let mut params = command_params(target, &batch.steps)?;
        if let Some(map) = params.as_object_mut() {
            map.insert(
                "batch".to_owned(),
                serde_json::to_value(batch).map_err(|e| {
                    PhoneError::InvalidArgument(format!("serialize batch request: {e}"))
                })?,
            );
            if let Some(fg) = expected_foreground_bundle {
                map.insert(
                    "expectedForegroundBundle".to_owned(),
                    Value::String(fg.to_owned()),
                );
            }
        }
        let val = self
            .call_result_bound("batch", params, expected_peer)
            .await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid batch receipt: {e}")))
    }

    /// Sends one `live_input` event with optional `expectedForegroundBundle` so the sidecar
    /// enforces Tier-A foreground binding atomically per event/gesture on-device (`P1-3`).
    pub async fn live_input_with_foreground(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: &crate::protocol::LiveInputEvent,
        expected_foreground_bundle: Option<&str>,
    ) -> Result<crate::protocol::ActionEffect, PhoneError> {
        self.live_input_with_foreground_bound(
            device_id,
            control_epoch,
            event,
            expected_foreground_bundle,
            None,
        )
        .await
    }

    pub(crate) async fn live_input_with_foreground_bound(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: &crate::protocol::LiveInputEvent,
        expected_foreground_bundle: Option<&str>,
        expected_peer: Option<super::UdsPeerIdentity>,
    ) -> Result<crate::protocol::ActionEffect, PhoneError> {
        let mut params = json!({
            "deviceId": device_id,
            "controlEpoch": control_epoch,
            "event": event,
        });
        if let Some(fg) = expected_foreground_bundle
            && let Some(map) = params.as_object_mut()
        {
            map.insert(
                "expectedForegroundBundle".to_owned(),
                Value::String(fg.to_owned()),
            );
        }
        let val = self
            .call_result_bound("live_input", params, expected_peer)
            .await?;
        if let Some(eff) = val.get("effect") {
            serde_json::from_value(eff.clone())
                .map_err(|e| PhoneError::Transport(format!("invalid live_input effect: {e}")))
        } else {
            serde_json::from_value(val)
                .map_err(|e| PhoneError::Transport(format!("invalid live_input response: {e}")))
        }
    }

    /// Probes the sidecar's `status` endpoint (falling back to `ping`) and returns both the
    /// advertised capabilities and the exact peer socket identity that answered the probe.
    pub(crate) async fn probe_capabilities_with_identity(
        &self,
    ) -> Result<(SidecarCapabilities, super::uds::UdsPeerIdentity), PhoneError> {
        let (resp, mut peer_id) = self.call_raw_with_identity("status", json!({})).await?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else if resp
            .error
            .as_ref()
            .is_some_and(|e| e.code == "method_not_found")
        {
            let (ping_resp, ping_peer) = self.call_raw_with_identity("ping", json!({})).await?;
            if ping_peer != peer_id {
                return Err(PhoneError::Transport(
                    "sidecar identity changed between status and ping probe".to_owned(),
                ));
            }
            peer_id = ping_peer;
            if ping_resp.ok {
                ping_resp.result.unwrap_or(Value::Null)
            } else {
                return Err(super::uds::map_uds_error(ping_resp.error));
            }
        } else {
            return Err(super::uds::map_uds_error(resp.error));
        };
        let caps = val.get("capabilities");
        let fg_cap = caps
            .and_then(|c| c.get("foregroundBinding"))
            .and_then(Value::as_bool);
        let fg_top = val
            .get("foregroundBindingSupported")
            .and_then(Value::as_bool);
        let dispatch_security_guard = caps
            .and_then(|c| {
                c.get("dispatchSecurityGuard")
                    .or_else(|| c.get("atomicDispatchGuard"))
            })
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let atomic_swipe = caps
            .and_then(|c| c.get("atomicSwipeMotionEdge"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let atomic_swipe_secure_screening = caps
            .and_then(|c| c.get("atomicSwipeSecureScreening"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let atomic_surface_leak_guard = caps
            .and_then(|c| {
                c.get("atomicSurfaceLeakGuard")
                    .or_else(|| c.get("atomic_surface_leak_guard"))
            })
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let background_observe = caps
            .and_then(|c| c.get("backgroundObserve"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let tap_point = caps
            .and_then(|c| c.get("tapPoint"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let probe_foreground = caps
            .and_then(|c| c.get("probeForeground"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let key_chords = caps
            .and_then(|c| c.get("keyChords"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok((
            SidecarCapabilities {
                foreground_binding: fg_cap.or(fg_top).unwrap_or(false),
                dispatch_security_guard,
                atomic_swipe_motion_edge: atomic_swipe,
                atomic_swipe_secure_screening,
                atomic_surface_leak_guard,
                background_observe,
                tap_point,
                probe_foreground,
                key_chords,
            },
            peer_id,
        ))
    }

    /// Probes the sidecar's `status` endpoint for advertised capability flags
    /// (`capabilities.foregroundBinding`, `capabilities.dispatchSecurityGuard`,
    /// `capabilities.atomicSwipeMotionEdge`, `capabilities.backgroundObserve`).
    pub async fn probe_capabilities(&self) -> Result<SidecarCapabilities, PhoneError> {
        Ok(self.probe_capabilities_with_identity().await?.0)
    }

    /// Probes the sidecar's `status` endpoint for explicit `capabilities.foregroundBinding: true`
    /// support so the host knows whether on-device `expectedForegroundBundle` enforcement is active.
    pub async fn supports_foreground_binding(&self) -> Result<bool, PhoneError> {
        Ok(self.probe_capabilities().await?.foreground_binding)
    }

    /// Lightweight `probe_foreground` RPC returning foreground bundle, lock state, secure-screen,
    /// and privacy curtain flags plus the raw wire payload without walking the full AX tree.
    pub(crate) async fn probe_foreground_with_identity(
        &self,
        device_id: &str,
    ) -> Result<
        (
            crate::protocol::ForegroundProbe,
            Value,
            super::uds::UdsPeerIdentity,
        ),
        PhoneError,
    > {
        let (resp, peer_id) = self
            .call_raw_bound("probe_foreground", json!({ "deviceId": device_id }), None)
            .await?;
        if !resp.ok {
            return Err(super::uds::map_read_uds_error(resp.error));
        }
        let val = resp.result.unwrap_or(Value::Null);
        let probe: crate::protocol::ForegroundProbe =
            serde_json::from_value(val.clone()).map_err(|e| {
                PhoneError::Transport(format!("invalid probe_foreground response: {e}"))
            })?;
        Ok((probe, val, peer_id))
    }

    /// Atomic `tap_point` RPC with optional `holdMs` and `expectedForegroundBundle`.
    pub(crate) async fn tap_point_bound(
        &self,
        target: &CommandTarget,
        x: f64,
        y: f64,
        hold_ms: Option<u64>,
        expected_foreground_bundle: Option<&str>,
        expected_peer: Option<super::uds::UdsPeerIdentity>,
    ) -> Result<CommandReceipt, PhoneError> {
        let mut params = input_params(target)?;
        if let Some(map) = params.as_object_mut() {
            map.insert("x".to_owned(), json!(x));
            map.insert("y".to_owned(), json!(y));
            if let Some(ms) = hold_ms {
                map.insert("holdMs".to_owned(), json!(ms));
            }
            if let Some(fg) = expected_foreground_bundle {
                map.insert(
                    "expectedForegroundBundle".to_owned(),
                    Value::String(fg.to_owned()),
                );
            }
        }
        let val = self
            .call_result_bound("tap_point", params, expected_peer)
            .await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid tap_point receipt: {e}")))
    }

    /// Sends one `scroll_until_visible` RPC with optional `expectedForegroundBundle`.
    pub(crate) async fn scroll_until_visible_bound(
        &self,
        target: &CommandTarget,
        options: &crate::protocol::ScrollUntilVisibleOptions,
        expected_foreground_bundle: Option<&str>,
        expected_peer: Option<super::uds::UdsPeerIdentity>,
    ) -> Result<CommandReceipt, PhoneError> {
        let mut params = input_params(target)?;
        if let Some(map) = params.as_object_mut() {
            map.insert(
                "options".to_owned(),
                serde_json::to_value(options).map_err(|e| {
                    PhoneError::InvalidArgument(format!(
                        "serialize scroll_until_visible options: {e}"
                    ))
                })?,
            );
            if let Some(fg) = expected_foreground_bundle {
                map.insert(
                    "expectedForegroundBundle".to_owned(),
                    Value::String(fg.to_owned()),
                );
            }
        }
        let val = self
            .call_result_bound("scroll_until_visible", params, expected_peer)
            .await?;
        serde_json::from_value(val).map_err(|e| {
            PhoneError::Transport(format!("invalid scroll_until_visible receipt: {e}"))
        })
    }
}

/// Scrubs any accidental echo of secret bytes from a receipt's detail object.
pub(crate) fn scrub_receipt_secret(receipt: &mut CommandReceipt, secret_text: &str) {
    if secret_text.is_empty() {
        return;
    }
    if let Ok(serialized) = serde_json::to_string(&receipt.detail)
        && serialized.contains(secret_text)
    {
        receipt.detail = json!({
            "method": "fill_secret",
            "redacted": true,
        });
    }
}
