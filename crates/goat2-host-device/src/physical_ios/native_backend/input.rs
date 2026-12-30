//! Input lease acquisition, HID command dispatch, live touch forwarding, and app launch for
//! [`NativeRustIosBackend`].

use std::sync::Arc;

use goat2_phone::{
    CommandTarget, DigitizerEdge, Goat2PhoneAdapter, LiveInputEvent, PhoneCommand, SwipeMotion,
    SwipeRequest,
};

use super::super::native_backend_map::{
    edge_swipe_request, map_live_effect, map_phone_error, map_receipt_error, to_live_input_event,
};
use super::super::native_daemon::DaemonWsEndpoint;
use super::super::native_input::DaemonInputChannels;
use super::super::service_lease::{SERVICE_OWNER, ServiceInput};
use super::super::{
    InputSource, Orientation, PhysicalInputCommand, PhysicalIosBackend, PhysicalIosError,
    PhysicalLiveTouchEvent, normalize_physical_button_name, normalize_physical_input_command,
    transform_hid_point, validate_bundle_id,
};
use super::NativeRustIosBackend;

/// How long a physical coordinate tap holds the touch down before lifting it. iOS HID drops a
/// touch whose begin and end arrive back to back as a no-op; matches `PHONE_TAP_DWELL`.
const PHYSICAL_TAP_DWELL: std::time::Duration = std::time::Duration::from_millis(80);

/// Sends one live input event over the daemon `/input` WebSocket when present, else through the
/// in-process adapter.
async fn dispatch_live_event(
    adapter: &Goat2PhoneAdapter,
    input: &DaemonInputChannels,
    ep: Option<&DaemonWsEndpoint>,
    dev_id: &str,
    adapter_epoch: u64,
    event: LiveInputEvent,
) -> Result<(), PhysicalIosError> {
    match ep {
        Some(ep) => map_live_effect(input.send(ep, dev_id, adapter_epoch, &event).await),
        None => map_live_effect(adapter.send_live_input(dev_id, adapter_epoch, event).await),
    }
}

impl NativeRustIosBackend {
    /// One live input event: the daemon's `/input` WebSocket when there is one (the daemon has
    /// no UDS `live_input`), else the adapter (in-process drivers).
    async fn send_live(
        &self,
        dev_id: &str,
        adapter_epoch: u64,
        event: LiveInputEvent,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        if source == InputSource::Agent && self.adapter.privacy_curtain().is_active(dev_id) {
            return Err(PhysicalIosError::ControlDisabled);
        }
        let ep = self.ws_endpoint().await?;
        dispatch_live_event(
            &self.adapter,
            &self.input,
            ep.as_ref(),
            dev_id,
            adapter_epoch,
            event,
        )
        .await
    }

    /// The daemon lease for the person's input (see [`super::super::service_lease`]). The returned
    /// [`ServiceInput`] must live until the input is done.
    async fn ensure_adapter_control(
        &self,
        udid: &str,
        service_epoch: u64,
        source: InputSource,
    ) -> Result<(String, u64, ServiceInput), PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let input = ServiceInput::begin(self.adapter.clone(), self.fences.clone(), &dev_id);
        // The person can answer a pending authentication challenge, and an unknown challenge
        // outcome holds agents only: the person sees the screen and may keep going.
        if match source {
            InputSource::Agent => self.auth_refuses_mutation(&dev_id),
            InputSource::Operator => false,
        } {
            return Err(PhysicalIosError::ControlDisabled);
        }
        // After an unknown outcome both callers wait for HID release and a fresh observation.
        if self.input.is_tainted(&dev_id) {
            self.recover_live_input(&dev_id).await?;
            self.input.clear_taint(&dev_id);
            return Err(PhysicalIosError::StaleScreen);
        }
        let cached = input.fence();
        if service_epoch < cached.revoked_service_epoch {
            return Err(PhysicalIosError::DevicePaused);
        }
        if source == InputSource::Agent && self.adapter.privacy_curtain().is_active(&dev_id) {
            return Err(PhysicalIosError::ControlDisabled);
        }
        if let Some(lock) = self.adapter.lock_state(&dev_id).await {
            if lock.paused {
                return Err(PhysicalIosError::DevicePaused);
            }
            // Reuse the cached lease only while the daemon still reports it as the service's.
            if cached.granted_service_epoch == Some(service_epoch)
                && lock.allow_control
                && lock.owner.as_deref() == Some(SERVICE_OWNER)
                && lock.control_epoch == cached.adapter_epoch
            {
                return Ok((dev_id, cached.adapter_epoch, input));
            }
        }
        let lease = self
            .adapter
            .grant_control(&dev_id, SERVICE_OWNER)
            .await
            .map_err(map_phone_error)?;
        // A revocation that landed meanwhile: the new lease is released in the background.
        if !input.record_grant(service_epoch, lease.control_epoch) {
            return Err(PhysicalIosError::DevicePaused);
        }
        Ok((dev_id, lease.control_epoch, input))
    }

    /// Operator HID commands use the daemon lease directly. They never run an agent's
    /// foreground, taint or privacy state machine and never lift its curtain.
    async fn operator_hid(
        &self,
        target: &CommandTarget,
        command: PhoneCommand,
    ) -> Result<(), PhysicalIosError> {
        let receipt = self
            .adapter
            .sidecar_transport()
            .act_with_foreground(target, &command, None)
            .await
            .map_err(map_phone_error)?;
        map_receipt_error(&receipt)
    }

    async fn dispatch_hid_command(
        &self,
        target: CommandTarget,
        command: PhoneCommand,
        operator_hid: bool,
    ) -> Result<(), PhysicalIosError> {
        if operator_hid {
            return self.operator_hid(&target, command).await;
        }
        map_receipt_error(&self.adapter.act(target, command).await)
    }

    async fn dispatch_swipe(
        &self,
        dev_id: &str,
        adapter_epoch: u64,
        req: SwipeRequest,
        operator_hid: bool,
    ) -> Result<(), PhysicalIosError> {
        let target = CommandTarget::with_epoch(dev_id, adapter_epoch);
        if self.direct_ios_driver && !operator_hid {
            return map_receipt_error(&self.adapter.swipe_with_options(target, req).await);
        }
        let command = PhoneCommand::Swipe {
            start_x: req.start_x.round() as i32,
            start_y: req.start_y.round() as i32,
            end_x: req.end_x.round() as i32,
            end_y: req.end_y.round() as i32,
            duration_ms: req.duration_ms.clamp(60, 5_000),
            motion: req.motion,
            edge: req.edge,
        };
        self.dispatch_hid_command(target, command, operator_hid)
            .await
    }

    async fn send_tap_with_dwell(
        &self,
        dev_id: &str,
        adapter_epoch: u64,
        lx: f64,
        ly: f64,
        source: InputSource,
        lease: ServiceInput,
    ) -> Result<(), PhysicalIosError> {
        let ep = self.ws_endpoint().await?;
        let begin = LiveInputEvent::TouchBegin {
            contact_id: 1,
            x: lx,
            y: ly,
            edge: DigitizerEdge::None,
        };
        if source == InputSource::Agent && self.adapter.privacy_curtain().is_active(dev_id) {
            return Err(PhysicalIosError::ControlDisabled);
        }
        dispatch_live_event(
            &self.adapter,
            &self.input,
            ep.as_ref(),
            dev_id,
            adapter_epoch,
            begin,
        )
        .await?;
        // TouchBegin already landed on the wire. Hold, then lift, in a spawned task so
        // cancelling the caller during the dwell still lifts the touch instead of leaving
        // it down on the device while holding the service lease alive until lift completes.
        let adapter = Arc::clone(&self.adapter);
        let input_channels = Arc::clone(&self.input);
        let lift_dev_id = dev_id.to_owned();
        let end = LiveInputEvent::TouchEnd {
            contact_id: 1,
            x: lx,
            y: ly,
        };
        tokio::spawn(async move {
            let _keep_lease = lease;
            tokio::time::sleep(PHYSICAL_TAP_DWELL).await;
            dispatch_live_event(
                &adapter,
                &input_channels,
                ep.as_ref(),
                &lift_dev_id,
                adapter_epoch,
                end,
            )
            .await
        })
        .await
        .map_err(|_| PhysicalIosError::UpstreamError("tap release task terminated".into()))?
    }

    pub(super) async fn native_send_input_for(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        let (dev_id, adapter_epoch, input) = self
            .ensure_adapter_control(udid, control_epoch, source)
            .await?;
        let (w, h) = self.viewport_for(&dev_id).oriented_points(orientation);
        let target = CommandTarget::with_epoch(&dev_id, adapter_epoch);
        let last_snap = self.lock_state().last_snapshots.get(&dev_id).cloned();

        let operator_hid = source == InputSource::Operator && self.uds;
        match normalize_physical_input_command(command) {
            PhysicalInputCommand::Tap { x, y } => {
                transform_hid_point(x, y, Orientation::Portrait)?;
                self.send_tap_with_dwell(&dev_id, adapter_epoch, x * w, y * h, source, input)
                    .await
            }
            PhysicalInputCommand::TapRef { ref_id } => {
                let cmd = PhoneCommand::Tap {
                    ref_id,
                    snapshot_id: last_snap,
                };
                map_receipt_error(&self.adapter.act(target, cmd).await)
            }
            PhysicalInputCommand::Swipe {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                transform_hid_point(x1, y1, Orientation::Portrait)?;
                transform_hid_point(x2, y2, Orientation::Portrait)?;
                let req = SwipeRequest {
                    start_x: x1 * w,
                    start_y: y1 * h,
                    end_x: x2 * w,
                    end_y: y2 * h,
                    duration_ms,
                    motion: SwipeMotion::Flick,
                    edge: DigitizerEdge::None,
                };
                if operator_hid {
                    return self.dispatch_swipe(&dev_id, adapter_epoch, req, true).await;
                }
                map_receipt_error(&self.adapter.swipe_with_options(target, req).await)
            }
            PhysicalInputCommand::TypeText { text, .. } => {
                self.send_live(
                    &dev_id,
                    adapter_epoch,
                    LiveInputEvent::Text { text },
                    source,
                )
                .await
            }
            PhysicalInputCommand::KeyPress { key, .. } => {
                self.dispatch_hid_command(target, PhoneCommand::PressKey { key }, operator_hid)
                    .await
            }
            PhysicalInputCommand::Button { name } => {
                let canonical = normalize_physical_button_name(&name)
                    .ok_or_else(|| PhysicalIosError::InvalidInput("unsupported button".into()))?;
                if let Some(req) = edge_swipe_request(canonical, w, h) {
                    return self
                        .dispatch_swipe(&dev_id, adapter_epoch, req, operator_hid)
                        .await;
                }
                let button = match canonical {
                    "volume-up" => "volume_up",
                    "volume-down" => "volume_down",
                    other => other,
                };
                let cmd = PhoneCommand::Button {
                    button: button.to_owned(),
                };
                self.dispatch_hid_command(target, cmd, operator_hid).await
            }
            PhysicalInputCommand::LaunchApp { bundle_id } => {
                self.launch_app(udid, &bundle_id, control_epoch).await
            }
            PhysicalInputCommand::AxPress { ref_id, .. } => {
                let ref_id = ref_id.ok_or_else(|| {
                    PhysicalIosError::InvalidInput("ax_press requires refId in native mode".into())
                })?;
                let cmd = PhoneCommand::Tap {
                    ref_id,
                    snapshot_id: last_snap,
                };
                map_receipt_error(&self.adapter.act(target, cmd).await)
            }
        }
    }

    pub(super) async fn native_send_live_touch_for(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        event.validate()?;
        let (dev_id, adapter_epoch, input) = self
            .ensure_adapter_control(udid, control_epoch, source)
            .await?;
        let (w, h) = self.viewport_for(&dev_id).oriented_points(orientation);
        let live_event = to_live_input_event(event.clone(), w, h)?;
        input.before_touch(&event);
        let sent = self
            .send_live(&dev_id, adapter_epoch, live_event, source)
            .await;
        input.after_touch(&event, sent.is_ok());
        sent
    }

    pub(super) async fn native_launch_app_for(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        let canonical = validate_bundle_id(bundle_id)?;
        let (dev_id, adapter_epoch, _input) = self
            .ensure_adapter_control(udid, control_epoch, source)
            .await?;
        let target = CommandTarget::with_epoch(&dev_id, adapter_epoch);
        let cmd = PhoneCommand::OpenApp {
            bundle_id: canonical,
        };
        map_receipt_error(&self.adapter.act(target, cmd).await)
    }
}
