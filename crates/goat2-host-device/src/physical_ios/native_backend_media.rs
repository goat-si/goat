//! Media capture, keep-awake, stream endpoint, and shared privacy-curtain / pause-resume helpers
//! for [`NativeRustIosBackend`].

use goat2_phone::{LockStateReport, PhoneError};
use serde_json::{Value, json};

use super::native_backend::{NativeRustIosBackend, native_unavailable};
use super::native_backend_map::map_phone_error;
use super::native_backend_uds::{
    UDS_CALL_TIMEOUT, combine_lock_state, fingerprint_diff, require_unlocked, screen_fingerprint,
};
use super::{PhysicalIosError, ScreenDiff, SidecarWsEndpoint, validate_udid};

fn decode_png_base64(value: Option<&Value>) -> Result<Vec<u8>, PhysicalIosError> {
    use base64::Engine as _;
    value
        .and_then(Value::as_str)
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .filter(|png| png.starts_with(b"\x89PNG\r\n\x1a\n"))
        .ok_or_else(|| PhysicalIosError::UpstreamError("screenshot unavailable".into()))
}

fn elements_clear_if_present(detail: &Value, required: bool) -> bool {
    match detail.get("elements") {
        Some(val) => val.as_array().is_some_and(|items| {
            items.iter().all(|it| {
                serde_json::from_value::<goat2_phone::ObservedElement>(it.clone())
                    .is_ok_and(|el| !el.is_secure)
            })
        }),
        None => !required,
    }
}

/// Privacy flags of a capture answer (`layers`: the top level and its `detail`, when present).
/// A privacy curtain withholds the picture (`privacy_curtain_active`, retryable; never
/// `control_disabled`, which is the person's setting); a secure screen or secure
/// field is the device saying it shows secrets (`device_locked`); a flag no layer clears is not
/// known (`lock_state_unknown`). Every outcome but `Ok` withholds agent pixels.
fn check_capture_flags(layers: &[&Value], elements_required: bool) -> Result<(), PhysicalIosError> {
    let raised = |k: &str| {
        layers
            .iter()
            .filter_map(|v| v.get(k))
            .any(|v| v.as_bool() != Some(false))
    };
    let cleared = |k: &str| {
        layers
            .iter()
            .filter_map(|v| v.get(k))
            .any(|v| v.as_bool() == Some(false))
    };
    if raised("privacyCurtainActive") {
        return Err(PhysicalIosError::PrivacyCurtainActive);
    }
    let elements_ok = layers
        .iter()
        .enumerate()
        .all(|(i, v)| elements_clear_if_present(v, elements_required && i == 0));
    if raised("secureScreenDetected") || !elements_ok {
        return Err(PhysicalIosError::DeviceLocked);
    }
    if !(cleared("privacyCurtainActive") && cleared("secureScreenDetected")) {
        return Err(PhysicalIosError::LockStateUnknown);
    }
    Ok(())
}

impl NativeRustIosBackend {
    /// Change against this device's previous observation, from the AX layout and foreground app
    /// (1.0 for a first observation).
    pub(super) fn screen_diff(
        &self,
        dev_id: &str,
        detail: &Value,
        h: f64,
        prev: Option<String>,
    ) -> ScreenDiff {
        let fp = screen_fingerprint(detail, h, 0.0);
        let before = self.update_fingerprint(dev_id, fp.clone());
        let diff_ratio = before.map_or(1.0, |b| fingerprint_diff(&b, &fp));
        ScreenDiff {
            changed: diff_ratio > 0.0,
            diff_ratio,
            previous_observation_id: prev,
        }
    }

    pub(super) async fn capture_observe_png(&self, dev_id: &str) -> Option<Vec<u8>> {
        let epoch = self.pixel_epoch(dev_id).ok()?;
        let png = self.capture_observe_png_raw(dev_id).await?;
        self.pixels_still_allowed(dev_id, epoch).then_some(png)
    }

    async fn capture_observe_png_raw(&self, dev_id: &str) -> Option<Vec<u8>> {
        #[cfg(test)]
        if let Some(hook) = self.test_observe_capture_hook() {
            return Some(hook(dev_id))
                .filter(|c| !c.secure_screen_detected && c.lock_state == LockStateReport::Unlocked)
                .and_then(|c| c.screenshot_png);
        }
        if self.uses_daemon_uds() {
            return self.daemon_capture_png(dev_id).await.ok();
        }
        if !self.direct_ios_driver() {
            return None;
        }
        self.adapter()
            .physical_ios_driver()
            .observe_capture(dev_id, true)
            .await
            .ok()
            .filter(|c| {
                !c.observation.secure_screen_detected && c.lock_state == LockStateReport::Unlocked
            })
            .and_then(|c| c.screenshot_png)
    }

    /// Returns `true` when the shared privacy curtain is raised globally or for `udid` (excluding
    /// transient RAII `acquire_device_hold` guards such as secret-fill, which continue to surface
    /// as `control_disabled` / PNG suppression at the backend boundary).
    pub(crate) fn native_is_privacy_curtain_active(&self, udid: &str) -> bool {
        let curtain = self.adapter().privacy_curtain();
        if curtain.is_global_curtain() {
            return true;
        }
        let non_hold = |id: &str| curtain.is_active(id) && curtain.active_hold_count(id) == 0;
        if non_hold(udid) {
            return true;
        }
        let upper = udid.to_ascii_uppercase();
        if upper != udid && non_hold(&upper) {
            return true;
        }
        self.mapped_device_id(&upper)
            .is_some_and(|mapped| non_hold(&mapped))
    }

    /// Raises the shared device privacy curtain and pauses the device on the adapter/daemon.
    pub(crate) async fn native_pause_device(&self, udid: &str) -> Result<(), PhysicalIosError> {
        let alive = self.daemon_alive().await;
        let dev_id = if alive {
            self.resolve_device_id(udid).await
        } else {
            self.cached_device_id(udid)
        };
        self.adapter().record_operator_pause(&dev_id);
        self.adapter()
            .privacy_curtain()
            .set_device_curtain(&dev_id, true);
        if !alive {
            return Ok(());
        }
        match self.adapter().pause(&dev_id).await {
            Ok(_) | Err(PhoneError::DeviceNotFound(_)) => Ok(()),
            Err(err) => Err(map_phone_error(err)),
        }
    }

    /// Clears this device's privacy curtain and resumes it on the adapter/daemon.
    ///
    /// When sharing a host-supervised [`NativeDaemon`] with `Goat2PhoneEngine`, only the
    /// per-device curtain and sidecar pause are cleared here; `Goat2PhoneEngine` owns global
    /// curtain demotion across all managed devices so resuming one physical iPhone never
    /// uncurtains other still-stopped simulators, emulators, or phones.
    pub(crate) async fn native_resume_device(&self, udid: &str) -> Result<(), PhysicalIosError> {
        let alive = self.daemon_alive().await;
        let dev_id = if alive {
            self.resolve_device_id(udid).await
        } else {
            self.cached_device_id(udid)
        };
        let shared = matches!(
            &self.link,
            Some(super::native_backend::DaemonLink::Supervised(d)) if d.is_shared()
        );
        if shared {
            self.adapter()
                .resume_shared_device(&dev_id, alive)
                .await
                .map_err(map_phone_error)?;
            if dev_id != udid {
                let curtain = self.adapter().privacy_curtain();
                curtain.set_device_curtain(udid, false);
            }
            return Ok(());
        }
        if !alive {
            self.adapter()
                .resume_shared_device(&dev_id, alive)
                .await
                .map_err(map_phone_error)?;
            let curtain = self.adapter().privacy_curtain();
            if dev_id != udid {
                curtain.set_device_curtain(udid, false);
            }
            if curtain.is_global_curtain() {
                // Demote global curtain onto any other tracked physical devices before clearing.
                for other in self.cached_device_ids() {
                    if !other.eq_ignore_ascii_case(&dev_id) && !other.eq_ignore_ascii_case(udid) {
                        curtain.set_device_curtain(&other, true);
                    }
                }
                curtain.set_global_curtain(false);
            }
            return Ok(());
        }
        self.adapter()
            .resume_device_best_effort(&dev_id)
            .await
            .map(|_| ())
            .map_err(map_phone_error)?;
        if dev_id != udid {
            self.adapter()
                .privacy_curtain()
                .set_device_curtain(udid, false);
        }
        Ok(())
    }

    /// The daemon's `/stream?deviceId=` socket. It sends self-describing GHEV v1 frames (the
    /// HVCC-length-prefixed flag says which framing a frame carries) and the web client decodes
    /// either framing, so `hvcc` and `annexb` viewers share it; there is no MJPEG there.
    pub(crate) async fn native_stream_endpoint(
        &self,
        udid: &str,
        format: &'static str,
        source: super::InputSource,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        if !matches!(format, "hvcc" | "annexb") {
            return Err(PhysicalIosError::InvalidInput(
                "Unsupported stream format".into(),
            ));
        }
        let canonical = validate_udid(udid)?;
        let Some(ep) = self.ws_endpoint().await? else {
            return Err(native_unavailable("live video"));
        };
        let dev_id = self.resolve_stream_device_id(&canonical).await?;
        let hevc = self.adapter().supports_hevc_stream(&dev_id).await;
        if source == super::InputSource::Agent {
            self.pixel_epoch(&dev_id)?;
        }
        if hevc == Some(false) {
            return Err(PhysicalIosError::SidecarUnavailable(
                super::HEVC_UNAVAILABLE.into(),
            ));
        }
        Ok(SidecarWsEndpoint {
            url: ep.stream_url(&dev_id),
            bearer_token: ep.token,
            wifi_host: None,
            tailnet_port: None,
        })
    }

    /// Keep-awake through the daemon without ever minting a control lease on a read-only device.
    /// Attaches `controlEpoch` when an unpaused control lease already exists and otherwise asks
    /// for `readOnly` keep-awake (the daemon refuses a start with neither as
    /// `missing_control_epoch`); tolerates `method_not_found`/`unimplemented` gracefully for
    /// older sidecar releases.
    pub(crate) async fn daemon_keep_awake(
        &self,
        dev_id: &str,
        enabled: bool,
    ) -> Result<bool, PhysicalIosError> {
        let params = if !enabled {
            json!({ "deviceId": dev_id, "action": "stop" })
        } else {
            let lock = self.adapter().lock_state(dev_id).await;
            // The idle sweep revalidates keep-awake regularly, so this read also settles a
            // service lease whose release retries ran out; keep-awake is not tied to a lease
            // that is being released.
            let releasing = lock
                .as_ref()
                .is_some_and(|lock| self.reconcile_service_lease(dev_id, lock));
            match lock {
                Some(lock) if lock.allow_control && !lock.paused && !releasing => json!({
                    "deviceId": dev_id,
                    "action": "start",
                    "controlEpoch": lock.control_epoch,
                }),
                _ => json!({ "deviceId": dev_id, "action": "start", "readOnly": true }),
            }
        };
        let Some(v) = self
            .uds_call_optional("keep_awake", params, UDS_CALL_TIMEOUT)
            .await?
        else {
            return Ok(false);
        };
        Ok(if enabled {
            v.get("keepAwakeActive").and_then(Value::as_bool) == Some(true)
        } else {
            v.get("keepAwakeActive")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
    }

    /// Read the OS capture directly for the operator. Do not put it in an agent observation
    /// or change the shared curtain. A daemon that sends no picture can still report a lock.
    pub(super) async fn daemon_operator_capture(
        &self,
        dev_id: &str,
    ) -> Result<super::PhysicalScreenshot, PhysicalIosError> {
        let (shot, lock) = tokio::join!(
            self.uds_call_optional("screenshot", json!({"deviceId": dev_id}), UDS_CALL_TIMEOUT),
            self.physical_lock_state(dev_id),
        );
        let reply = match shot? {
            Some(reply) => reply,
            None => {
                let receipt = self
                    .uds_call(
                        "observe",
                        json!({
                            "deviceId": dev_id, "includeImage": true, "includeScreenshot": true,
                        }),
                        UDS_CALL_TIMEOUT,
                    )
                    .await?;
                if receipt["verdict"] != "confirmed" {
                    return Err(match receipt["errorCode"].as_str() {
                        Some("device_locked" | "secure_screen_active") => {
                            PhysicalIosError::DeviceLocked
                        }
                        Some("lock_state_unknown") => PhysicalIosError::LockStateUnknown,
                        Some("privacy_curtain_active") => PhysicalIosError::PrivacyCurtainActive,
                        _ => PhysicalIosError::UpstreamError("observation not confirmed".into()),
                    });
                }
                receipt
            }
        };
        let layers: Vec<_> = std::iter::once(&reply).chain(reply.get("detail")).collect();
        let status = if layers
            .iter()
            .any(|layer| combine_lock_state(layer, lock) == LockStateReport::Locked)
        {
            Some("device_locked")
        } else if layers.iter().any(|layer| {
            layer["banners"]
                .as_array()
                .is_some_and(|items| items.iter().any(|b| b == "lock_state_unknown"))
        }) {
            // Some daemons raise a curtain when the lock probe fails. Do not claim a lock.
            Some("secure_state_unknown")
        } else if self.adapter().privacy_curtain().is_active(dev_id)
            || layers.iter().any(|layer| {
                layer["secureScreenDetected"] == true
                    || layer["privacyCurtainActive"] == true
                    || layer["hasPasswordField"] == true
                    || !elements_clear_if_present(layer, false)
            })
        {
            Some("secure_screen_active")
        } else if check_capture_flags(&layers, false).is_err()
            || !layers
                .iter()
                .any(|layer| combine_lock_state(layer, lock) == LockStateReport::Unlocked)
        {
            Some("secure_state_unknown")
        } else {
            None
        };
        let b64 = layers
            .iter()
            .flat_map(|layer| [layer.get("pngBase64"), layer.get("screenshotBase64")])
            .flatten()
            .find(|v| !v.is_null());
        if b64.is_none() {
            // A curtain with no other finding holds the picture back; it does not say the phone is
            // locked. Any lock, password field or secure element keeps the lock answer.
            let curtain_raised = self.adapter().privacy_curtain().is_active(dev_id)
                || layers.iter().any(|l| l["privacyCurtainActive"] == true);
            let secure_found = layers.iter().any(|l| {
                l["secureScreenDetected"] == true
                    || l["hasPasswordField"] == true
                    || !elements_clear_if_present(l, false)
            });
            match status {
                Some("secure_screen_active") if curtain_raised && !secure_found => {
                    return Err(PhysicalIosError::PrivacyCurtainActive);
                }
                Some("device_locked" | "secure_screen_active") => {
                    return Err(PhysicalIosError::DeviceLocked);
                }
                Some("secure_state_unknown") => return Err(PhysicalIosError::LockStateUnknown),
                _ => {}
            }
        }
        Ok((decode_png_base64(b64)?, status))
    }

    /// Screenshot from the daemon: tries the lightweight `screenshot` RPC concurrently with
    /// `lock_state`, falling back to `observe` (`includeImage`/`includeScreenshot`) when the
    /// daemon returns `method_not_found`/`unimplemented`. Always fails closed on privacy curtain,
    /// lock state, secure screen, or malformed/secure elements; only a real lock signal reads as
    /// `device_locked` (see [`require_unlocked`] and [`check_capture_flags`]).
    pub(crate) async fn daemon_capture_png(
        &self,
        dev_id: &str,
    ) -> Result<Vec<u8>, PhysicalIosError> {
        if self.adapter().privacy_curtain().is_active(dev_id) {
            return Err(PhysicalIosError::PrivacyCurtainActive);
        }
        let (shot_res, daemon_lock) = tokio::join!(
            self.uds_call_optional(
                "screenshot",
                json!({ "deviceId": dev_id }),
                UDS_CALL_TIMEOUT,
            ),
            self.physical_lock_state(dev_id),
        );
        if let Some(resp) = shot_res? {
            let detail = resp.get("detail").filter(|v| v.is_object());
            let has_lock_banner = |v: &Value| {
                v.get("banners").is_some_and(|b| match b.as_array() {
                    Some(arr) => arr
                        .iter()
                        .any(|item| item.as_str() == Some("device_locked")),
                    None => true,
                })
            };
            let has_lock_unknown_banner = |v: &Value| {
                v.get("banners")
                    .and_then(Value::as_array)
                    .is_some_and(|arr| {
                        arr.iter()
                            .any(|item| item.as_str() == Some("lock_state_unknown"))
                    })
            };
            if has_lock_banner(&resp) || detail.is_some_and(has_lock_banner) {
                return Err(PhysicalIosError::DeviceLocked);
            }
            if has_lock_unknown_banner(&resp) || detail.is_some_and(has_lock_unknown_banner) {
                if daemon_lock == LockStateReport::Locked {
                    return Err(PhysicalIosError::DeviceLocked);
                }
                return Err(PhysicalIosError::LockStateUnknown);
            }
            // Fail closed on any conflict between top-level and `detail` flags: neither layer may
            // assert `true` or a non-boolean value, and at least one must explicitly prove `false`.
            let layers: Vec<&Value> = std::iter::once(&resp).chain(detail).collect();
            check_capture_flags(&layers, false)?;
            // Every layer that reports `locked` must agree with the daemon; a locked anywhere
            // wins, and an answer with no lock field at all is not known unlocked.
            let mut states: Vec<LockStateReport> = layers
                .iter()
                .filter(|v| v.get("locked").is_some())
                .map(|v| combine_lock_state(v, daemon_lock))
                .collect();
            if states.is_empty() {
                states.push(combine_lock_state(&Value::Null, daemon_lock));
            }
            if let Some(locked) = states.iter().find(|s| **s == LockStateReport::Locked) {
                require_unlocked(*locked)?;
            }
            for state in states {
                require_unlocked(state)?;
            }
            let b64 = resp
                .get("pngBase64")
                .or_else(|| resp.get("screenshotBase64"))
                .or_else(|| detail.and_then(|d| d.get("pngBase64")))
                .or_else(|| detail.and_then(|d| d.get("screenshotBase64")));
            return decode_png_base64(b64);
        }

        require_unlocked(daemon_lock)?;
        let receipt = self
            .uds_call(
                "observe",
                json!({ "deviceId": dev_id, "includeImage": true, "includeScreenshot": true }),
                UDS_CALL_TIMEOUT,
            )
            .await?;
        if receipt.get("verdict").and_then(Value::as_str) != Some("confirmed") {
            // An older daemon without `screenshot`: a curtain refusal is still the curtain (#6351).
            return Err(match receipt.get("errorCode").and_then(Value::as_str) {
                Some("privacy_curtain_active") => PhysicalIosError::PrivacyCurtainActive,
                _ => PhysicalIosError::UpstreamError("observation not confirmed".into()),
            });
        }
        let mut detail = receipt.get("detail").cloned().unwrap_or(Value::Null);
        let b64 = detail
            .as_object_mut()
            .and_then(|o| o.remove("screenshotBase64"));
        check_capture_flags(&[&detail], true)?;
        require_unlocked(combine_lock_state(&detail, daemon_lock))?;
        decode_png_base64(b64.as_ref())
    }

    /// Stops the daemon's DisplayService video for one device. Only a device the daemon no
    /// longer knows counts as having nothing to stop; any other failure is reported.
    pub(crate) async fn daemon_stop_video(&self, dev_id: &str) -> Result<(), PhysicalIosError> {
        match self
            .uds_call(
                "stop_video",
                json!({ "deviceId": dev_id }),
                UDS_CALL_TIMEOUT,
            )
            .await
        {
            Ok(_) | Err(PhysicalIosError::NotFound) => Ok(()),
            Err(err) => Err(err),
        }
    }
}
