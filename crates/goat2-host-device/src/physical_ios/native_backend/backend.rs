//! [`PhysicalIosBackend`] trait implementation and lifecycle operations for
//! [`NativeRustIosBackend`].

use std::sync::atomic::Ordering;

use async_trait::async_trait;
use goat2_phone::{CommandTarget, CommandVerdict, PhoneCommand, PhoneError};
use serde_json::Value;

use super::super::native_backend_map::{map_phone_error, map_receipt_error};
use super::super::service_lease;
use super::super::{
    ForegroundState, InputSource, InstalledAppInfo, ObserveOptions, ObserveResult, Orientation,
    PairWifiResult, PhysicalDeviceInfo, PhysicalInputCommand, PhysicalIosBackend, PhysicalIosError,
    PhysicalLiveTouchEvent, PhysicalScreenshot, SidecarWsEndpoint, SpringBoardIconState,
    WaitAuthOptions, WaitAuthResult, WaitStableOptions, WaitStableResult,
};
use super::{DaemonLink, NativeRustIosBackend};

#[async_trait]
impl PhysicalIosBackend for NativeRustIosBackend {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        self.native_list_devices().await
    }

    async fn can_reclaim_stale_service_lease(&self, udid: &str) -> bool {
        self.native_can_reclaim_stale_service_lease(udid).await
    }

    async fn check_open_readiness(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.native_check_open_readiness(udid).await
    }

    async fn foreground_state(&self, udid: &str) -> Result<ForegroundState, PhysicalIosError> {
        self.native_foreground_state(udid).await
    }

    async fn operator_stream_endpoint(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.native_stream_endpoint(udid, format, InputSource::Operator)
            .await
    }

    async fn operator_screenshot(
        &self,
        udid: &str,
    ) -> Result<PhysicalScreenshot, PhysicalIosError> {
        self.native_operator_screenshot(udid).await
    }

    async fn input_foreground(
        &self,
        udid: &str,
        source: InputSource,
    ) -> Result<ForegroundState, PhysicalIosError> {
        self.native_input_foreground(udid, source).await
    }

    async fn screenshot_png(&self, udid: &str) -> Result<Vec<u8>, PhysicalIosError> {
        self.native_screenshot_png(udid).await
    }

    async fn observe(
        &self,
        udid: &str,
        options: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        self.native_observe(udid, options).await
    }

    async fn wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        self.native_wait_stable(udid, options).await
    }

    async fn wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        self.native_wait_auth(udid, options).await
    }

    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        self.native_pair_wifi(udid, wifi_host).await
    }

    async fn list_apps(&self, udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        self.native_list_apps(udid).await
    }

    async fn springboard_icons(
        &self,
        udid: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        self.native_springboard_icons(udid).await
    }

    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        self.send_input_for(
            udid,
            command,
            control_epoch,
            orientation,
            InputSource::Agent,
        )
        .await
    }

    async fn send_input_for(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.native_send_input_for(udid, command, control_epoch, orientation, source)
            .await
    }

    async fn send_live_touch(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        self.send_live_touch_for(udid, event, control_epoch, orientation, InputSource::Agent)
            .await
    }

    async fn send_live_touch_for(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.native_send_live_touch_for(udid, event, control_epoch, orientation, source)
            .await
    }

    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        self.launch_app_for(udid, bundle_id, control_epoch, InputSource::Agent)
            .await
    }

    async fn launch_app_for(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.native_launch_app_for(udid, bundle_id, control_epoch, source)
            .await
    }

    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError> {
        let dev_id = self.resolve_device_id(udid).await;
        service_lease::revoke(&self.fences, &dev_id, epoch);
        if !self.daemon_alive().await {
            return Ok(());
        }
        match self.adapter.revoke_control(&dev_id).await {
            Ok(_) | Err(PhoneError::DeviceNotFound(_)) => Ok(()),
            Err(err) => Err(map_phone_error(err)),
        }
    }

    async fn ax_elements(&self, udid: &str) -> Result<Value, PhysicalIosError> {
        self.native_ax_elements(udid).await
    }

    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError> {
        if !self.daemon_alive().await {
            return Ok(());
        }
        let dev_id = self.resolve_device_id(udid).await;
        service_lease::clear_contacts(&self.fences, &dev_id);
        let receipt = self
            .adapter
            .act(CommandTarget::new(&dev_id), PhoneCommand::ReleaseHid)
            .await;
        if receipt.verdict == CommandVerdict::Confirmed
            || receipt.error_code.as_deref() == Some("device_not_found")
        {
            Ok(())
        } else {
            map_receipt_error(&receipt)
        }
    }

    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> Result<(), PhysicalIosError> {
        if !self.daemon_alive().await {
            return Ok(());
        }
        let dev_id = self.resolve_device_id(udid).await;
        // On UDS-backed daemons, `daemon_stop_video` stops DisplayService video directly and
        // reports transport/daemon failures honestly (avoiding a duplicate `stop_video` RPC).
        if self.uds {
            self.daemon_stop_video(&dev_id).await?;
            return Ok(());
        }
        let target = (!stop_all).then_some(dev_id.as_str());
        match self.adapter.stop_streams(target).await {
            Ok(_) | Err(PhoneError::DeviceNotFound(_)) => Ok(()),
            Err(err) => Err(map_phone_error(err)),
        }
    }

    async fn close_tunnel(&self, udid: &str) -> Result<(), PhysicalIosError> {
        if !self.daemon_alive().await {
            return Ok(());
        }
        let dev_id = self.resolve_device_id(udid).await;
        // Every step runs even when an earlier one fails, and the first failure is reported so the
        // idle pass tries again. A device the daemon no longer knows has nothing left to release.
        let mut failed = None;
        let mut note = |res: Result<(), PhysicalIosError>| {
            if let Err(err) = res
                && err != PhysicalIosError::NotFound
            {
                failed.get_or_insert(err);
            }
        };
        if self.uds {
            note(self.daemon_keep_awake(&dev_id, false).await.map(|_| ()));
            note(self.daemon_stop_video(&dev_id).await);
        } else if self.direct_ios_driver {
            note(
                self.adapter
                    .physical_ios_driver()
                    .stop_keep_awake(&dev_id)
                    .await
                    .map(|_| ())
                    .map_err(map_phone_error),
            );
        } else {
            self.lock_state().keep_awake.remove(&dev_id);
        }
        note(
            self.adapter
                .stop_streams(Some(&dev_id))
                .await
                .map(|_| ())
                .map_err(map_phone_error),
        );
        failed.map_or(Ok(()), Err)
    }

    fn set_protected_apps(&self, apps: goat2_contracts::PhoneProtectedApps) {
        let toggles = self.adapter.guard_toggles();
        toggles.set_protected_apps(goat2_phone::ProtectedAppsConfig {
            added: apps.added,
            excluded: apps.excluded,
            ..Default::default()
        });
    }

    fn set_block_sensitive_apps(&self, enabled: bool) {
        self.block_sensitive_apps.store(enabled, Ordering::Release);
    }

    fn is_privacy_curtain_active(&self, udid: &str) -> bool {
        self.native_is_privacy_curtain_active(udid)
    }

    async fn pause_device(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.native_pause_device(udid).await
    }

    async fn resume_device(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.native_resume_device(udid).await
    }

    fn seal_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        service_lease::close(&self.fences);
        if !matches!(&self.link, Some(DaemonLink::Supervised(d)) if d.is_shared()) {
            self.adapter.privacy_curtain().set_global_curtain(true);
        }
    }

    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError> {
        let _ = self.adapter.stop_streams(None).await;
        self.input.clear();
        if let Some(DaemonLink::Supervised(daemon)) = &self.link
            && !daemon
                .stop_from_backend(self.shutting_down.load(Ordering::Acquire))
                .await
        {
            return Err(PhysicalIosError::SidecarUnavailable(
                "shared daemon active for screen.phone".into(),
            ));
        }
        Ok(())
    }

    async fn stream_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.stream_ws_endpoint_for_format(udid, "hvcc").await
    }

    async fn stream_ws_endpoint_for_format(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.native_stream_endpoint(udid, format, InputSource::Agent)
            .await
    }

    async fn input_ws_endpoint(&self, _udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Err(PhysicalIosError::SidecarUnavailable(
            "native-rust-ios handles live input in-process".into(),
        ))
    }

    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> Result<bool, PhysicalIosError> {
        if self.uds {
            if !enabled && !self.daemon_alive().await {
                // A stopped daemon already dropped every power assertion it held.
                return Ok(false);
            }
            if enabled {
                self.ready().await?;
            }
            let dev_id = self.resolve_device_id(udid).await;
            return self.daemon_keep_awake(&dev_id, enabled).await;
        }
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
        if self.direct_ios_driver {
            if enabled {
                self.adapter
                    .physical_ios_driver()
                    .start_keep_awake(&dev_id, None);
            } else {
                let _ = self
                    .adapter
                    .physical_ios_driver()
                    .stop_keep_awake(&dev_id)
                    .await;
            }
            return Ok(enabled);
        }
        let mut st = self.lock_state();
        if enabled {
            st.keep_awake.insert(dev_id);
        } else {
            st.keep_awake.remove(&dev_id);
        }
        Ok(enabled)
    }
}
