//! [PhoneDriver] over a companion phone's [AndroidBridgeSession], so `screen.phone()` drives it with
//! the engine, control leases and refusals every phone gets.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_phone::{
    ActionEffect, BoundingBox, DeviceCapabilities, DeviceDescriptor, DisconnectCause,
    DriverCommand, ElementRef, FillSecretMode, LiveInputEvent, LockStateReport, Observation,
    ObservedElement, Orientation, PhoneDriver, PhoneError, Platform, SecretValue, SnapshotId,
};

use super::android_bridge_client::BridgeError;
use super::android_bridge_protocol::{BridgeText, ObserveResult};
use super::android_bridge_session::{AndroidBridgeSession, ScreenRef};

/// A finger that moved less than this between down and up is a tap or a long press, in pixels.
const TAP_SLOP_PX: f64 = 8.0;
/// A finger held at least this long is a long press.
const LONG_PRESS: Duration = Duration::from_millis(450);

/// A touch that went down on this host and was not sent yet: the bridge only knows whole gestures.
#[derive(Debug, Clone, Copy)]
struct HeldTouch {
    contact_id: u8,
    epoch: u64,
    /// How often the phone was paused when the finger went down.
    pauses: u64,
    from: (f64, f64),
    since: Instant,
    /// When the finger first left its place.
    moved_at: Option<Instant>,
}

/// What a finger did between down and up.
#[derive(Debug, PartialEq)]
enum Gesture {
    Tap,
    /// Also a long press, which is a swipe that stays in place.
    Swipe {
        to: (f64, f64),
        hold: Duration,
        duration: Duration,
    },
}

impl HeldTouch {
    fn gesture(&self, to: (f64, f64), now: Instant) -> Gesture {
        let time = now.duration_since(self.since);
        if distance(self.from, to) < TAP_SLOP_PX {
            return if time < LONG_PRESS {
                Gesture::Tap
            } else {
                Gesture::Swipe {
                    to: self.from,
                    hold: Duration::ZERO,
                    duration: time,
                }
            };
        }
        // A finger that rested long enough first drags what it picked up. A shorter rest is part of the swipe.
        let hold = self
            .moved_at
            .map(|at| at.duration_since(self.since))
            .filter(|rest| *rest >= LONG_PRESS)
            .unwrap_or_default();
        Gesture::Swipe {
            to,
            hold,
            duration: time - hold,
        }
    }
}

fn distance(from: (f64, f64), to: (f64, f64)) -> f64 {
    (to.0 - from.0).abs().max((to.1 - from.1).abs())
}

pub struct AndroidBridgeDriver {
    descriptor: DeviceDescriptor,
    session: Arc<AndroidBridgeSession>,
    held: StdMutex<Option<HeldTouch>>,
}

/// The engine's name for a refusal the phone or the session gave.
fn engine_code(code: &str) -> &str {
    match code {
        "sensitive_app_blocked" => "hard_denied_app",
        "secure_screen" => "secure_screen_active",
        "password_field_protected" => "secure_field_requires_fill_secret",
        "element_not_found" => "target_node_not_found",
        "app_not_found" => "launch_rejected",
        // The phone's own limit for reading a screen. The engine's word for running out of time is about its caller.
        "deadline_exceeded" => "ax_timeout",
        other => other,
    }
}

/// A refusal keeps its reason; anything that may have reached the phone is an unknown effect, which
/// makes the engine ask for a new observation before the next input.
fn outcome(result: Result<(), BridgeError>) -> Result<ActionEffect, PhoneError> {
    match result {
        Ok(()) => Ok(ActionEffect::Done),
        Err(err) if err.maybe_sent => Ok(ActionEffect::Unknown),
        Err(err) => Err(refusal(&err)),
    }
}

fn refusal(err: &BridgeError) -> PhoneError {
    if let Some(cause) = err.cause {
        return PhoneError::Disconnected { cause };
    }
    match err.code.as_str() {
        "paused" | "control_lost" => {
            PhoneError::ControlLocked(format!("the phone's control ended ({})", err.code))
        }
        "disconnected" => PhoneError::Disconnected {
            cause: DisconnectCause::LinkDropped,
        },
        "revoked" => PhoneError::Disconnected {
            cause: DisconnectCause::RevokedOnPhone,
        },
        "busy" | "timeout" => PhoneError::Busy {
            code: "device_busy".to_owned(),
            reason: "the companion phone did not answer in time".to_owned(),
        },
        "stale_snapshot" | "no_active_snapshot" => PhoneError::StaleSnapshot {
            expected: "a new observation".to_owned(),
            got: "an earlier one".to_owned(),
        },
        "invalid_params" | "invalid_request" | "unsupported_key" | "request_too_large" => {
            PhoneError::InvalidArgument(err.code.clone())
        }
        "unknown_op" => PhoneError::Unimplemented("the companion app is older".to_owned()),
        code => PhoneError::PolicyDenied {
            code: engine_code(code).to_owned(),
            reason: format!("refused by the companion phone checks ({code})"),
        },
    }
}

fn screen_ref(target: &ElementRef) -> ScreenRef<'_> {
    ScreenRef {
        snapshot_id: target.snapshot_id.as_str(),
        ref_id: &target.ref_id,
    }
}

fn unsupported(what: &str) -> PhoneError {
    PhoneError::Unimplemented(format!("{what} is not supported on a companion phone"))
}

impl AndroidBridgeDriver {
    pub fn new(descriptor: DeviceDescriptor, session: Arc<AndroidBridgeSession>) -> Self {
        Self {
            descriptor,
            session,
            held: StdMutex::new(None),
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Option<HeldTouch>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn observation(&self, screen: ObserveResult) -> Result<Observation, PhoneError> {
        let snapshot_id = SnapshotId::new(screen.snapshot_id)?;
        let mut elements = Vec::with_capacity(screen.nodes.len());
        for node in screen.nodes {
            let text = node.text.filter(|t| !t.is_empty());
            let name = node.content_desc.filter(|t| !t.is_empty());
            let (label, value) = if node.editable {
                (name.unwrap_or_default(), text)
            } else {
                (text.or(name).unwrap_or_default(), None)
            };
            elements.push(ObservedElement {
                element_ref: ElementRef::new(snapshot_id.clone(), node.ref_id)?,
                role: node.role,
                label,
                value: value.filter(|_| !node.password_field),
                bounds: BoundingBox {
                    x: node.bounds.x,
                    y: node.bounds.y,
                    width: node.bounds.width,
                    height: node.bounds.height,
                },
                enabled: node.enabled,
                is_secure: node.password_field,
            });
        }
        Ok(Observation {
            device_id: self.descriptor.device_id.clone(),
            snapshot_id,
            platform: Platform::PhysicalAndroid,
            orientation: match screen.orientation.as_deref() {
                Some("landscape") => Orientation::LandscapeLeft,
                _ => Orientation::Portrait,
            },
            foreground_bundle: screen.package_name,
            locked: screen.locked,
            secure_screen_detected: screen.secure_screen,
            has_password_field: elements.iter().any(|e| e.is_secure),
            masked_regions: Vec::new(),
            viewport_width: Some(f64::from(screen.width)),
            viewport_height: Some(f64::from(screen.height)),
            keyboard_summary: None,
            elements,
        })
    }

    async fn lift(&self, held: HeldTouch, to: (f64, f64)) -> Result<ActionEffect, PhoneError> {
        if self.session.pauses() != held.pauses {
            // The finger went down before a pause. Lifting it now must not play the gesture after the resume.
            return Ok(ActionEffect::NotSent);
        }
        outcome(match held.gesture(to, Instant::now()) {
            Gesture::Tap => {
                self.session
                    .tap_point(held.from.0, held.from.1, held.epoch)
                    .await
            }
            Gesture::Swipe { to, hold, duration } => {
                self.session
                    .swipe(held.from, to, hold, duration, held.epoch)
                    .await
            }
        })
    }
}

#[async_trait]
impl PhoneDriver for AndroidBridgeDriver {
    fn platform(&self) -> Platform {
        Platform::PhysicalAndroid
    }

    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            platform: Platform::PhysicalAndroid,
            supports_ax_tree: true,
            supports_hevc_stream: false,
            supports_hid_input: true,
            supports_lock_state: true,
            supports_zero_touch_secret: true,
            implemented: true,
        }
    }

    async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        Ok(vec![self.descriptor.clone()])
    }

    async fn lock_state(&self, _device_id: &str) -> Result<LockStateReport, PhoneError> {
        let health = self.session.health().await.map_err(|e| refusal(&e))?;
        Ok(match health.locked {
            Some(true) => LockStateReport::Locked,
            Some(false) => LockStateReport::Unlocked,
            None => LockStateReport::Unknown,
        })
    }

    async fn observe(&self, _device_id: &str) -> Result<Observation, PhoneError> {
        let screen = self.session.observe().await.map_err(|e| refusal(&e))?;
        self.observation(screen)
    }

    async fn peek_observation(&self, _device_id: &str) -> Result<Observation, PhoneError> {
        let screen = self.session.peek_screen().await.map_err(|e| refusal(&e))?;
        self.observation(screen)
    }

    async fn send_command(
        &self,
        _device_id: &str,
        command: DriverCommand,
        epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        let session = &self.session;
        outcome(match command {
            DriverCommand::Tap { target } => session.tap_ref(&screen_ref(&target), epoch).await,
            DriverCommand::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
                ..
            } => {
                session
                    .swipe(
                        (f64::from(start_x), f64::from(start_y)),
                        (f64::from(end_x), f64::from(end_y)),
                        Duration::ZERO,
                        Duration::from_millis(duration_ms),
                        epoch,
                    )
                    .await
            }
            DriverCommand::Pinch {
                center_x,
                center_y,
                scale,
                span_pt,
                duration_ms,
            } => {
                session
                    .pinch(
                        (center_x, center_y),
                        scale,
                        span_pt,
                        Duration::from_millis(duration_ms),
                        epoch,
                    )
                    .await
            }
            DriverCommand::Rotate {
                center_x,
                center_y,
                angle_radians,
                radius_pt,
                duration_ms,
            } => {
                session
                    .rotate(
                        (center_x, center_y),
                        angle_radians,
                        radius_pt,
                        Duration::from_millis(duration_ms),
                        epoch,
                    )
                    .await
            }
            DriverCommand::FillText { target, text } => {
                session
                    .type_text(Some(screen_ref(&target)), BridgeText::new(text), epoch)
                    .await
            }
            DriverCommand::PressKey { key } => session.press(&key, epoch).await,
            DriverCommand::PressButton { button } => session.press(&button, epoch).await,
            DriverCommand::OpenApp { bundle_id } => session.open_app(&bundle_id, epoch).await,
            DriverCommand::OpenUrl { url } => session.open_url(&url, epoch).await,
            other => return Err(unsupported(other.method_name())),
        })
    }

    async fn resolve_url_handler(
        &self,
        _device_id: &str,
        url: &str,
    ) -> Result<Option<String>, PhoneError> {
        self.session
            .resolve_url(url)
            .await
            .map(Some)
            .map_err(|e| refusal(&e))
    }

    async fn release_hid(&self, _device_id: &str) -> Result<(), PhoneError> {
        self.held().take();
        Ok(())
    }

    async fn fill_secret(
        &self,
        device_id: &str,
        mode: FillSecretMode,
        snapshot_id: &SnapshotId,
        secret: &SecretValue,
        epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        self.fill_secret_at(device_id, mode, snapshot_id, None, secret, epoch)
            .await
    }

    async fn fill_secret_at(
        &self,
        _device_id: &str,
        _mode: FillSecretMode,
        snapshot_id: &SnapshotId,
        ref_id: Option<&str>,
        secret: &SecretValue,
        epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        let text = BridgeText::new(secret.expose_for_driver());
        let target = ref_id.map(|ref_id| ScreenRef {
            snapshot_id: snapshot_id.as_str(),
            ref_id,
        });
        outcome(self.session.fill_secret(target, text, epoch).await)
    }

    fn fence_control(&self, _device_id: &str, live_epoch: Option<u64>) {
        self.session.set_live_epoch(live_epoch);
        let mut held = self.held();
        if held.is_some_and(|h| Some(h.epoch) != live_epoch) {
            *held = None;
        }
    }

    fn disconnect_cause(&self) -> Option<DisconnectCause> {
        self.session.cause()
    }

    fn emergency_stopped(&self, _device_id: &str) {
        self.session.raise_pause();
    }

    async fn capture_screen_image(&self, _device_id: &str) -> Result<Option<Vec<u8>>, PhoneError> {
        self.session
            .screenshot()
            .await
            .map(|(_, _, jpeg)| Some(jpeg))
            .map_err(|e| refusal(&e))
    }

    async fn send_live_input(
        &self,
        _device_id: &str,
        event: LiveInputEvent,
        epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        match event {
            LiveInputEvent::TouchBegin {
                contact_id, x, y, ..
            } => {
                let pauses = self.session.pauses();
                // Refusals show up here, before the caller believes a finger is down.
                self.session
                    .check_point(x, y, epoch)
                    .await
                    .map_err(|e| refusal(&e))?;
                *self.held() = Some(HeldTouch {
                    contact_id,
                    epoch,
                    pauses,
                    from: (x, y),
                    since: Instant::now(),
                    moved_at: None,
                });
                Ok(ActionEffect::Done)
            }
            LiveInputEvent::TouchMove { contact_id, x, y } => {
                let mut held = self.held();
                Ok(match held.as_mut().filter(|h| h.contact_id == contact_id) {
                    Some(held) => {
                        if held.moved_at.is_none() && distance(held.from, (x, y)) >= TAP_SLOP_PX {
                            held.moved_at = Some(Instant::now());
                        }
                        ActionEffect::Done
                    }
                    None => ActionEffect::NotSent,
                })
            }
            LiveInputEvent::TouchEnd { contact_id, x, y } => {
                let held = self
                    .held()
                    .take()
                    .filter(|h| h.contact_id == contact_id && h.epoch == epoch);
                match held {
                    Some(held) => self.lift(held, (x, y)).await,
                    None => Ok(ActionEffect::NotSent),
                }
            }
            LiveInputEvent::TouchCancel { .. } => {
                self.held().take();
                Ok(ActionEffect::Done)
            }
            LiveInputEvent::Button { button } => outcome(self.session.press(&button, epoch).await),
            LiveInputEvent::Text { text } => outcome(
                self.session
                    .type_text(None, BridgeText::new(text), epoch)
                    .await,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rest_before_a_drag_is_the_hold_and_the_time_after_it_is_the_move() {
        let since = Instant::now();
        let at = |ms| since + Duration::from_millis(ms);
        let held = |moved_at: Option<u64>| HeldTouch {
            contact_id: 1,
            epoch: 1,
            pauses: 0,
            from: (100.0, 900.0),
            since,
            moved_at: moved_at.map(at),
        };
        let far = (100.0, 400.0);
        let swipe = |to, hold, duration| Gesture::Swipe {
            to,
            hold: Duration::from_millis(hold),
            duration: Duration::from_millis(duration),
        };
        assert_eq!(held(None).gesture((103.0, 900.0), at(449)), Gesture::Tap);
        assert_eq!(
            held(None).gesture((103.0, 900.0), at(700)),
            swipe((100.0, 900.0), 0, 700)
        );
        assert_eq!(held(Some(650)).gesture(far, at(950)), swipe(far, 650, 300));
        assert_eq!(held(Some(450)).gesture(far, at(950)), swipe(far, 450, 500));
        assert_eq!(held(Some(449)).gesture(far, at(950)), swipe(far, 0, 950));
        assert_eq!(held(None).gesture(far, at(200)), swipe(far, 0, 200));
    }
}
