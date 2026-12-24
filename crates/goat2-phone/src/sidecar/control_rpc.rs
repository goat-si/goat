//! Control-lock, emergency-stop, taint-clearing, video, and display RPCs on [`SidecarTransport`].

use serde_json::{Value, json};

use super::SidecarTransport;
use super::uds::{map_uds_error, phone_err_to_lock_denied, uds_err_to_lock_denied};
use crate::guards::{ControlLockDenied, ControlLockLease, ControlLockState, EmergencyStopReport};
use crate::protocol::{PhoneError, SnapshotId};

/// The sidecar refused a per-device resume because of what its `pause.json` holds: a global stop, or
/// a file it cannot read. Only its global resume ends that.
pub(crate) fn refused_by_stored_stop(err: &PhoneError) -> bool {
    match err {
        PhoneError::ControlLocked(message) | PhoneError::Transport(message) => {
            message.contains("pause.json")
        }
        _ => false,
    }
}

impl SidecarTransport {
    /// The daemon's own `lock_state` answer (`{lockState: "locked" | "unlocked" | "unknown"}`),
    /// bound to `expected_peer` and to `timeout`. It does not read the foreground app's
    /// accessibility tree, so it still answers while that app is hung (#6367). `Some(true)` is
    /// locked, `Some(false)` unlocked; any other answer, including a daemon without the method,
    /// is `None` (not known).
    pub(crate) async fn device_lock_state_bound(
        &self,
        device_id: &str,
        expected_peer: Option<super::UdsPeerIdentity>,
        timeout: std::time::Duration,
    ) -> Result<(Option<bool>, super::UdsPeerIdentity), PhoneError> {
        let (resp, peer) = self
            .call_raw_bound_with_timeout(
                "lock_state",
                json!({ "deviceId": device_id }),
                expected_peer,
                timeout,
            )
            .await?;
        if !resp.ok {
            return Ok((None, peer));
        }
        let locked = match resp
            .result
            .as_ref()
            .and_then(|v| v.get("lockState"))
            .and_then(Value::as_str)
        {
            Some("locked") => Some(true),
            Some("unlocked") => Some(false),
            _ => None,
        };
        Ok((locked, peer))
    }

    pub async fn claim_control(
        &self,
        device_id: &str,
        owner: &str,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let resp = self
            .call_raw(
                "claim_control",
                json!({ "deviceId": device_id, "owner": owner }),
            )
            .await
            .map_err(|e| phone_err_to_lock_denied(device_id, e))?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else if resp
            .error
            .as_ref()
            .is_some_and(|e| e.code == "method_not_found")
        {
            let fb = self
                .call_raw(
                    "control",
                    json!({ "action": "claim", "deviceId": device_id, "owner": owner }),
                )
                .await
                .map_err(|e| phone_err_to_lock_denied(device_id, e))?;
            if fb.ok {
                fb.result.unwrap_or(Value::Null)
            } else {
                return Err(uds_err_to_lock_denied(device_id, fb.error));
            }
        } else {
            return Err(uds_err_to_lock_denied(device_id, resp.error));
        };
        serde_json::from_value(val).map_err(|_| ControlLockDenied::ReadOnly {
            device_id: device_id.to_owned(),
        })
    }

    pub async fn release_control(
        &self,
        device_id: &str,
        owner: Option<&str>,
        expected_epoch: Option<u64>,
    ) -> Result<u64, ControlLockDenied> {
        if owner.is_some_and(|o| o.trim().is_empty()) {
            return Err(ControlLockDenied::InvalidOwner);
        }
        let mut params = json!({ "action": "release", "deviceId": device_id });
        if let Some(map) = params.as_object_mut() {
            if let Some(o) = owner {
                map.insert("owner".to_owned(), Value::String(o.to_owned()));
            }
            if let Some(ep) = expected_epoch {
                map.insert("controlEpoch".to_owned(), json!(ep));
            }
        }
        let resp = self
            .call_raw("control", params)
            .await
            .map_err(|e| phone_err_to_lock_denied(device_id, e))?;
        let val = if resp.ok {
            resp.result.unwrap_or(Value::Null)
        } else if owner.is_none()
            && expected_epoch.is_none()
            && resp.error.as_ref().is_some_and(|e| {
                matches!(
                    e.code.as_str(),
                    "method_not_found" | "unimplemented" | "invalid_argument"
                )
            })
        {
            // Only unscoped releases (no owner/epoch guard) may fall back to legacy `revoke`;
            // scoped releases require atomic daemon-side owner/epoch verification and fail closed
            // rather than risking a TOCTOU revoke of a newer owner's lease.
            return self
                .revoke_control(device_id)
                .await
                .map_err(|e| phone_err_to_lock_denied(device_id, e));
        } else {
            return Err(uds_err_to_lock_denied(device_id, resp.error));
        };
        Ok(val
            .get("controlEpoch")
            .and_then(Value::as_u64)
            .or_else(|| val.as_u64())
            .unwrap_or(0))
    }

    pub async fn grant_control(
        &self,
        device_id: &str,
        owner: &str,
    ) -> Result<ControlLockLease, PhoneError> {
        let val = self
            .call_with_fallback(
                "grant_control",
                json!({ "deviceId": device_id, "owner": owner }),
                "control",
                json!({ "action": "grant", "deviceId": device_id, "owner": owner }),
            )
            .await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid control lease: {e}")))
    }

    pub async fn revoke_control(&self, device_id: &str) -> Result<u64, PhoneError> {
        let val = self
            .call_with_fallback(
                "revoke_control",
                json!({ "deviceId": device_id }),
                "control",
                json!({ "action": "revoke", "deviceId": device_id }),
            )
            .await?;
        Ok(val
            .get("controlEpoch")
            .and_then(Value::as_u64)
            .or_else(|| val.as_u64())
            .unwrap_or(0))
    }

    pub async fn pause(&self, device_id: &str) -> Result<u64, PhoneError> {
        let val = self
            .call_result(
                "control",
                json!({ "action": "pause", "deviceId": device_id }),
            )
            .await?;
        Ok(val.get("controlEpoch").and_then(Value::as_u64).unwrap_or(0))
    }

    /// Ends every pause and stop the sidecar stored, for all devices. It also forgets their taint.
    pub(crate) async fn resume_everything(&self) -> Result<(), PhoneError> {
        if self.call_optional("resume", json!({}), false).await? {
            return Ok(());
        }
        Err(PhoneError::Unimplemented(
            "the phone sidecar cannot end a global stop".to_owned(),
        ))
    }

    /// Whether the sidecar holds the device as tainted. False when it cannot say.
    pub(crate) async fn is_tainted(&self, device_id: &str) -> Result<bool, PhoneError> {
        let params = json!({ "action": "tainted", "deviceId": device_id });
        match self.call_result("control", params).await {
            Ok(val) => Ok(val.get("tainted").and_then(Value::as_bool) == Some(true)),
            Err(
                PhoneError::Unimplemented(_)
                | PhoneError::InvalidArgument(_)
                | PhoneError::DeviceNotFound(_),
            ) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Resumes a device, unless a global stop holds it.
    pub(crate) async fn resume_unless_stopped(&self, device_id: &str) -> Result<u64, PhoneError> {
        let val = self
            .call_result(
                "control",
                json!({ "action": "resume", "deviceId": device_id }),
            )
            .await?;
        Ok(val.get("controlEpoch").and_then(Value::as_u64).unwrap_or(0))
    }

    async fn call_optional(
        &self,
        method: &str,
        params: Value,
        tolerate_invalid_arg: bool,
    ) -> Result<bool, PhoneError> {
        let resp = self.call_raw(method, params).await?;
        if resp.ok {
            return Ok(true);
        }
        if resp.error.as_ref().is_some_and(|e| {
            matches!(e.code.as_str(), "method_not_found" | "unimplemented")
                || (tolerate_invalid_arg && e.code == "invalid_argument")
        }) {
            return Ok(false);
        }
        Err(map_uds_error(resp.error))
    }

    pub async fn resume_all(&self) -> Result<bool, PhoneError> {
        // The released sidecar has no `resume_all` action. Its `resume` without a device is the only
        // call that ends a global stop.
        if self
            .call_optional("control", json!({ "action": "resume_all" }), true)
            .await?
        {
            return Ok(true);
        }
        self.call_optional("resume", json!({}), true).await
    }

    pub async fn clear_taint(
        &self,
        device_id: &str,
        snapshot_id: &SnapshotId,
    ) -> Result<bool, PhoneError> {
        self.call_optional(
            "clear_taint",
            json!({ "deviceId": device_id, "snapshotId": snapshot_id.as_str() }),
            false,
        )
        .await
    }

    pub async fn lock_state(&self, device_id: &str) -> Result<ControlLockState, PhoneError> {
        let val = self
            .call_result(
                "control",
                json!({ "action": "status", "deviceId": device_id }),
            )
            .await?;
        serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid lock_state: {e}")))
    }

    pub async fn emergency_stop_device(
        &self,
        device_id: &str,
    ) -> Result<EmergencyStopReport, PhoneError> {
        let started = std::time::Instant::now();
        let val = self
            .call_with_fallback(
                "emergency_stop_device",
                json!({ "deviceId": device_id }),
                "control",
                json!({ "action": "pause", "deviceId": device_id }),
            )
            .await?;
        if let Ok(report) = serde_json::from_value::<EmergencyStopReport>(val.clone()) {
            return Ok(report);
        }
        Ok(EmergencyStopReport {
            stopped_devices: val
                .get("stoppedDevices")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(1),
            elapsed_ms: val
                .get("elapsedMs")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| started.elapsed().as_millis() as u64),
            privacy_curtain_active: val
                .get("privacyCurtainActive")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            errors: Vec::new(),
        })
    }

    pub async fn emergency_stop_all(&self) -> Result<EmergencyStopReport, PhoneError> {
        let val = self
            .call_with_fallback("emergency_stop_all", json!({}), "estop", json!({}))
            .await?;
        if let Ok(report) = serde_json::from_value::<EmergencyStopReport>(val.clone()) {
            return Ok(report);
        }
        let stopped_devices = val
            .get("stoppedDevices")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        Ok(EmergencyStopReport {
            stopped_devices,
            elapsed_ms: val.get("elapsedMs").and_then(Value::as_u64).unwrap_or(0),
            privacy_curtain_active: val
                .get("privacyCurtainActive")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            errors: Vec::new(),
        })
    }

    pub async fn stop_video(&self, device_id: &str) -> Result<bool, PhoneError> {
        self.call_optional("stop_video", json!({ "deviceId": device_id }), false)
            .await
    }

    pub async fn list_displays(&self, device_id: &str) -> Result<Value, PhoneError> {
        self.call_result("list_displays", json!({ "deviceId": device_id }))
            .await
    }

    pub async fn set_display_id(
        &self,
        device_id: &str,
        display_id: u32,
    ) -> Result<Value, PhoneError> {
        self.call_result(
            "set_display_id",
            json!({ "deviceId": device_id, "displayId": display_id }),
        )
        .await
    }
}
