//! Foreground state, observation, screenshots, accessibility elements, and stability/auth waits
//! for [`NativeRustIosBackend`].

use std::sync::atomic::Ordering;

use base64::Engine as _;
use goat2_phone::{CommandTarget, CommandVerdict, CurtainEpoch, LockStateReport, PhoneCommand};
use serde_json::{Value, json};

use super::super::native_backend_map::{
    elements_from_detail, foreground_from_detail, lock_known_unlocked, map_observe_receipt_error,
    map_phone_error, map_receipt_error, orientation_from_detail,
};
use super::super::native_backend_uds::UDS_CALL_TIMEOUT;
use super::super::{
    ForegroundState, InputSource, ObserveOptions, ObserveResult, Orientation, PhysicalIosBackend,
    PhysicalIosError, PhysicalScreenshot, ScreenGeometry, WaitAuthOptions, WaitAuthResult,
    WaitStableOptions, WaitStableResult,
};
use super::NativeRustIosBackend;

impl NativeRustIosBackend {
    fn record_receipt_developer_mode(
        &self,
        udid: &str,
        result: Result<(), PhysicalIosError>,
    ) -> Result<(), PhysicalIosError> {
        match result {
            Ok(()) => {
                self.record_developer_mode(udid, true);
                Ok(())
            }
            Err(err) => {
                if matches!(err, PhysicalIosError::DeveloperModeDisabled) {
                    self.record_developer_mode(udid, false);
                }
                Err(err)
            }
        }
    }

    fn verify_pixels_allowed(
        &self,
        dev_id: &str,
        epoch: CurtainEpoch,
    ) -> Result<(), PhysicalIosError> {
        // The curtain may have moved while the capture was in flight: never release it then.
        if !self.pixels_still_allowed(dev_id, epoch) {
            return Err(self.withheld_pixels_error(dev_id));
        }
        Ok(())
    }

    pub(super) async fn native_foreground_state(
        &self,
        udid: &str,
    ) -> Result<ForegroundState, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        self.record_receipt_developer_mode(udid, map_receipt_error(&receipt))?;
        if let Some(snap) = receipt.snapshot_id.clone() {
            self.lock_state()
                .last_snapshots
                .insert(dev_id.clone(), snap);
        }
        self.foreground_for_input(&dev_id, &receipt.detail).await
    }

    pub(super) async fn native_operator_screenshot(
        &self,
        udid: &str,
    ) -> Result<PhysicalScreenshot, PhysicalIosError> {
        self.ready().await?;
        if !self.uds {
            return self.screenshot_png(udid).await.map(|png| (png, None));
        }
        let dev_id = self.resolve_device_id(udid).await;
        let shot = self.daemon_operator_capture(&dev_id).await?;
        self.ensure_not_shutting_down()?;
        Ok(shot)
    }

    pub(super) async fn native_input_foreground(
        &self,
        udid: &str,
        source: InputSource,
    ) -> Result<ForegroundState, PhysicalIosError> {
        if source == InputSource::Agent || !self.uds {
            return self.foreground_state(udid).await;
        }
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        // The agent adapter curtains observations. Only request the call and bundle hints here.
        let receipt = self
            .uds_call("observe", json!({"deviceId": dev_id}), UDS_CALL_TIMEOUT)
            .await?;
        let receipt = serde_json::from_value::<goat2_phone::CommandReceipt>(receipt)
            .map_err(|_| PhysicalIosError::UpstreamError("invalid foreground receipt".into()))?;
        // A screen refusal can still carry call and bundle hints. Leave all other
        // refusals intact, including a paused device or a stale lease.
        if !matches!(
            receipt.error_code.as_deref(),
            Some(
                "device_locked"
                    | "secure_screen_active"
                    | "lock_state_unknown"
                    | "privacy_curtain_active"
            )
        ) {
            map_receipt_error(&receipt)?;
        }
        Ok(foreground_from_detail(&receipt.detail))
    }

    pub(super) async fn native_screenshot_png(
        &self,
        udid: &str,
    ) -> Result<Vec<u8>, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let epoch = self.pixel_epoch(&dev_id)?;
        if self.uds {
            let png = self.daemon_capture_png(&dev_id).await?;
            self.verify_pixels_allowed(&dev_id, epoch)?;
            return Ok(png);
        }
        if self.direct_ios_driver {
            let cap = self
                .adapter
                .physical_ios_driver()
                .observe_capture(&dev_id, true)
                .await
                .map_err(map_phone_error)?;
            if cap.lock_state == LockStateReport::Locked || cap.observation.secure_screen_detected {
                return Err(PhysicalIosError::DeviceLocked);
            }
            if cap.lock_state != LockStateReport::Unlocked {
                return Err(PhysicalIosError::LockStateUnknown);
            }
            let png = cap
                .screenshot_png
                .ok_or_else(|| PhysicalIosError::UpstreamError("screenshot unavailable".into()))?;
            self.verify_pixels_allowed(&dev_id, epoch)?;
            return Ok(png);
        }
        if self.foreground_state(udid).await?.locked {
            return Err(PhysicalIosError::DeviceLocked);
        }
        Err(PhysicalIosError::UpstreamError(
            "screenshot capture unavailable for custom driver".into(),
        ))
    }

    pub(super) async fn native_observe(
        &self,
        udid: &str,
        options: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        self.record_receipt_developer_mode(udid, map_observe_receipt_error(&receipt))?;
        let (prev_obs, observation_id) = {
            let mut st = self.lock_state();
            let prev = st
                .last_snapshots
                .get(&dev_id)
                .map(|s| s.as_str().to_owned());
            let obs_id = match receipt.snapshot_id.clone() {
                Some(snap) => {
                    st.last_snapshots.insert(dev_id.clone(), snap.clone());
                    snap.0
                }
                None => format!(
                    "obs-native-{}",
                    self.obs_seq.fetch_add(1, Ordering::Relaxed) + 1
                ),
            };
            (prev, obs_id)
        };
        let fg = self.foreground_fail_closed(&dev_id, &receipt.detail).await;
        let orientation = orientation_from_detail(&receipt.detail);
        let viewport = self.viewport_for(&dev_id);
        let (point_width, point_height) = viewport.oriented_points(orientation);
        let secure_screen_detected = receipt
            .detail
            .get("secureScreenDetected")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let allow_image = options.include_image
            && !fg.locked
            && lock_known_unlocked(&receipt.detail)
            && !self.adapter.privacy_curtain().is_active(&dev_id)
            && !secure_screen_detected;
        let image_png_base64 = if allow_image {
            self.capture_observe_png(&dev_id)
                .await
                .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
        } else {
            None
        };
        Ok(ObserveResult {
            observation_id,
            geometry: ScreenGeometry {
                width: (point_width * viewport.scale).round().max(1.0) as u32,
                height: (point_height * viewport.scale).round().max(1.0) as u32,
                point_width,
                point_height,
                scale: viewport.scale,
                scale_estimated: false,
                orientation,
                device_class: viewport.device_class,
            },
            screen_diff: self.screen_diff(&dev_id, &receipt.detail, point_height, prev_obs),
            elements: elements_from_detail(&receipt.detail, point_width, point_height),
            ocr_available: true,
            incoming_call_detected: fg.incoming_call_detected,
            top_banner_detected: fg.top_banner_detected,
            foreground_bundle_id: fg.bundle_id,
            locked: fg.locked,
            image_png_base64,
        })
    }

    pub(super) async fn native_wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        if self.uds {
            let (_, point_height) = self
                .viewport_for(&dev_id)
                .oriented_points(Orientation::Portrait);
            return self
                .daemon_wait_stable(&dev_id, point_height, options)
                .await;
        }
        let started = std::time::Instant::now();
        let receipt = self
            .adapter
            .act(
                CommandTarget::new(&dev_id),
                PhoneCommand::WaitStable {
                    stable_ms: options.stable_ms,
                    timeout_ms: options.timeout_ms,
                    ignore: Default::default(),
                },
            )
            .await;
        Ok(WaitStableResult {
            settled: receipt.verdict == CommandVerdict::Confirmed,
            elapsed_ms: started.elapsed().as_millis() as u64,
            frames_checked: 1,
            final_diff_ratio: 0.0,
        })
    }

    pub(super) async fn native_wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        if self.uds {
            let (_, point_height) = self
                .viewport_for(&dev_id)
                .oriented_points(Orientation::Portrait);
            return self.daemon_wait_auth(&dev_id, point_height, options).await;
        }
        let _ = self
            .adapter
            .begin_wait_auth(
                &dev_id,
                "Authentication required on device",
                options.timeout_ms,
            )
            .await
            .map_err(map_phone_error)?;
        let fg = self.foreground_state(udid).await?;
        Ok(WaitAuthResult {
            settled: !fg.locked,
            elapsed_ms: 0,
            locked: fg.locked,
            non_status_bar_diff_ratio: 0.0,
        })
    }

    pub(super) async fn native_ax_elements(&self, udid: &str) -> Result<Value, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        map_receipt_error(&receipt)?;
        let elems = receipt.detail.get("elements").cloned().unwrap_or(json!([]));
        Ok(json!({ "elements": elems }))
    }
}
