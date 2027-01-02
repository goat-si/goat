//! The guarded session of one connected Android companion phone. It is the only holder of the raw
//! client, so every operation passes the checks here, whatever the phone checks itself.
//!
//! Before each input the session takes a fresh observation of its own and refuses when the phone is
//! locked, the app is protected or no longer the one the caller saw, the screen is secure, or the
//! target is (or may be) a password field.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use goat2_phone::{DenylistPolicyGuard, DisconnectCause, PhoneGuardToggles};
use sha2::{Digest, Sha256};

use super::android_bridge_client::{
    AndroidBridgeClient, BridgeError, ControlPass, FenceLevel, FenceMark, FrameSink, FrameStream,
};
use super::android_bridge_protocol::{
    ANDROID_BRIDGE_PROTOCOL, BridgeCommand, BridgeEvent, BridgeEventKind, BridgeNode,
    BridgeNotification, BridgeText, ControlAction, ControlStateResult, HealthResult,
    MAX_TYPE_CHARS, NotificationReplyResult, NotificationsResult, ObserveResult, ReplyStatus,
    ResolveUrlResult, ScreenshotResult,
};
use super::android_bridge_replies::{ReplyLedger, ReplyStep};
use super::phone_relay::{RELAY_FRAME_MAX_BYTES, relay_jpeg};

const READ_DEADLINE: Duration = Duration::from_secs(10);
const INPUT_DEADLINE: Duration = Duration::from_secs(15);
const PICTURE_DEADLINE: Duration = Duration::from_secs(15);
const CONTROL_DEADLINE: Duration = Duration::from_secs(5);
/// How far an element may have moved between two observations and still be the same one, in pixels.
const SAME_PLACE_PX: f64 = 2.0;

/// Longest swipe the phone accepts, and the longest hold before one.
const MAX_SWIPE_MS: u64 = 3_000;
const MAX_HOLD_MS: u64 = 3_000;

/// Keys an agent may press. None of them types a character.
const KEYS: &[(&str, &str)] = &[
    ("home", "home"),
    ("back", "back"),
    ("escape", "back"),
    ("recents", "recents"),
    ("app_switcher", "recents"),
    ("enter", "enter"),
    ("return", "enter"),
];

/// An element of the observation `snapshot_id`.
#[derive(Debug, Clone, Copy)]
pub struct ScreenRef<'a> {
    pub snapshot_id: &'a str,
    pub ref_id: &'a str,
}

/// A reply to a notification of the phone.
#[derive(Debug, Clone)]
pub struct AndroidNotificationReply {
    pub key: String,
    /// The conversation as the caller saw it. The reply is refused once it changed.
    pub identity_hash: String,
    pub text: BridgeText,
    /// Names this reply: sending it again with the same id never posts it twice.
    pub operation_id: String,
}

struct ListedNotification {
    identity_hash: String,
    package_name: String,
    can_reply: bool,
}

type Notifications = Arc<StdMutex<HashMap<String, ListedNotification>>>;

pub struct AndroidBridgeSession {
    client: AndroidBridgeClient,
    guard: DenylistPolicyGuard,
    /// The screen the caller acts on: the last one handed out by [Self::observe].
    seen: StdMutex<Option<ObserveResult>>,
    notifications: Notifications,
    replies: ReplyLedger,
    /// One check-and-send at a time.
    input: tokio::sync::Mutex<()>,
    /// The phone engine has this session's driver, so its stops reach this session.
    registered: AtomicBool,
}

fn locked<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// A changed or removed notification is no longer the one the caller saw. An event that does not
/// name one clears them all.
fn forget_changed(notifications: &Notifications, event: &BridgeEvent) {
    if !matches!(
        event.event,
        BridgeEventKind::NotificationPosted | BridgeEventKind::NotificationRemoved
    ) {
        return;
    }
    let field = |name: &str| event.payload.get(name).and_then(serde_json::Value::as_str);
    let mut listed = locked(notifications);
    match field("key") {
        None => listed.clear(),
        Some(key) => {
            let same = event.event == BridgeEventKind::NotificationPosted
                && listed
                    .get(key)
                    .is_some_and(|n| Some(n.identity_hash.as_str()) == field("identityHash"));
            if !same {
                listed.remove(key);
            }
        }
    }
}

fn same_element(seen: &BridgeNode, now: &BridgeNode) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() <= SAME_PLACE_PX;
    seen.role == now.role
        && seen.password_field == now.password_field
        && seen.editable == now.editable
        && near(seen.bounds.x, now.bounds.x)
        && near(seen.bounds.y, now.bounds.y)
        && near(seen.bounds.width, now.bounds.width)
        && near(seen.bounds.height, now.bounds.height)
        && (seen.editable || (seen.text == now.text && seen.content_desc == now.content_desc))
}

impl AndroidBridgeSession {
    /// Starts the stream's tasks. `toggles` are the person's Phone Use guard choices, and `replies`
    /// what this phone was already told on earlier connections.
    pub fn start(
        sink: FrameSink,
        stream: FrameStream,
        toggles: Arc<PhoneGuardToggles>,
        replies: ReplyLedger,
    ) -> Self {
        let notifications = Notifications::default();
        let on_event = {
            let notifications = notifications.clone();
            Arc::new(move |event: &BridgeEvent| forget_changed(&notifications, event))
        };
        Self {
            client: AndroidBridgeClient::start(sink, stream, on_event),
            guard: DenylistPolicyGuard::default_sensitive().gated_by(toggles),
            seen: StdMutex::new(None),
            notifications,
            replies,
            input: tokio::sync::Mutex::new(()),
            registered: AtomicBool::new(false),
        }
    }

    pub fn close(&self, cause: DisconnectCause) {
        self.client.close(cause);
    }

    /// The reason this host is about to end the connection for. It counts over what the phone makes of it.
    pub fn will_end(&self, cause: DisconnectCause) {
        self.client.will_end(cause);
    }

    /// Why the connection ended. None while it stands.
    pub fn cause(&self) -> Option<DisconnectCause> {
        self.client.cause()
    }

    pub fn level(&self) -> FenceLevel {
        self.client.level()
    }

    pub fn is_revoked(&self) -> bool {
        self.client.is_revoked()
    }

    pub fn is_paused(&self) -> bool {
        self.client.is_paused()
    }

    pub async fn level_changed(&self, last: FenceMark) -> FenceMark {
        self.client.level_changed(last).await
    }

    pub fn raise_pause(&self) {
        self.client.raise_pause();
    }

    pub fn set_live_epoch(&self, epoch: Option<u64>) {
        self.client.set_live_epoch(epoch);
    }

    pub async fn health(&self) -> Result<HealthResult, BridgeError> {
        let health = self.client.health(CONTROL_DEADLINE).await?;
        if health.protocol != ANDROID_BRIDGE_PROTOCOL {
            return Err(BridgeError::refused("protocol_mismatch"));
        }
        // Without it the phone cannot tell an input from before a pause, so it may not be controlled.
        if health.pause_epoch.is_none() {
            return Err(BridgeError::refused("protocol_mismatch"));
        }
        Ok(health)
    }

    /// Tells the phone about a pause made on this host. The host's own fence is already up.
    pub async fn send_pause(&self) -> Result<ControlStateResult, BridgeError> {
        self.control(ControlAction::Pause).await
    }

    pub async fn send_revoke_all(&self) -> Result<ControlStateResult, BridgeError> {
        self.control(ControlAction::RevokeAll).await
    }

    async fn control(&self, action: ControlAction) -> Result<ControlStateResult, BridgeError> {
        self.client
            .call(
                BridgeCommand::ControlState { action },
                None,
                CONTROL_DEADLINE,
            )
            .await
    }

    pub fn set_registered(&self) {
        self.registered.store(true, Ordering::SeqCst);
    }

    pub fn is_registered(&self) -> bool {
        self.registered.load(Ordering::SeqCst)
    }

    pub fn pauses(&self) -> u64 {
        self.client.pauses()
    }

    /// Asks the phone to resume; nothing is open again before [Self::finish_resume].
    pub async fn ask_resume(&self) -> Result<(), BridgeError> {
        self.client.ask_resume(CONTROL_DEADLINE).await
    }

    pub fn finish_resume(&self, pauses: u64) -> bool {
        self.client.finish_resume(pauses)
    }

    fn is_protected(&self, package: Option<&str>) -> bool {
        package.is_some_and(|p| self.guard.is_denied(p))
    }

    async fn read_screen(&self) -> Result<ObserveResult, BridgeError> {
        let raw: ObserveResult = self
            .client
            .call(BridgeCommand::Observe {}, None, READ_DEADLINE)
            .await?;
        raw.sanitized()
            .ok_or_else(|| BridgeError::refused("invalid_response"))
    }

    /// The phone's screen for a caller. A protected app is named but none of its content is
    /// returned.
    pub async fn observe(&self) -> Result<ObserveResult, BridgeError> {
        let mut screen = self.read_screen().await?;
        if self.is_protected(screen.package_name.as_deref()) {
            screen.nodes.clear();
        }
        *locked(&self.seen) = Some(screen.clone());
        Ok(screen)
    }

    /// Reads the live screen without overwriting `self.seen`, so pre-dispatch foreground and
    /// security checks never invalidate a caller's active snapshot refs.
    pub async fn peek_screen(&self) -> Result<ObserveResult, BridgeError> {
        let mut screen = self.read_screen().await?;
        if self.is_protected(screen.package_name.as_deref()) {
            screen.nodes.clear();
        }
        Ok(screen)
    }

    fn check_unlocked(screen: &ObserveResult) -> Result<(), BridgeError> {
        match screen.locked {
            Some(false) => Ok(()),
            Some(true) => Err(BridgeError::refused("device_locked")),
            None => Err(BridgeError::refused("device_lock_state_unknown")),
        }
    }

    fn check_screen(&self, screen: &ObserveResult) -> Result<(), BridgeError> {
        Self::check_unlocked(screen)?;
        if screen.secure_screen {
            return Err(BridgeError::refused("secure_screen_active"));
        }
        if screen.package_name.is_none() {
            return Err(BridgeError::refused("foreground_app_unknown"));
        }
        if self.is_protected(screen.package_name.as_deref()) {
            return Err(BridgeError::refused("hard_denied_app"));
        }
        Ok(())
    }

    /// A new observation that passed every screen check and still shows the app the caller saw.
    /// `snapshot` is the observation a caller's ref belongs to: another caller may have looked since,
    /// and the same ref then names another element.
    async fn fresh_screen(
        &self,
        snapshot: Option<&str>,
        pass: ControlPass,
    ) -> Result<(ObserveResult, ObserveResult), BridgeError> {
        self.client.check_control(pass)?;
        let seen = locked(&self.seen)
            .clone()
            .ok_or_else(|| BridgeError::refused("no_active_snapshot"))?;
        if snapshot.is_some_and(|s| s != seen.snapshot_id) {
            return Err(BridgeError::refused("stale_snapshot"));
        }
        let now = self.read_screen().await?;
        self.check_screen(&now)?;
        if now.package_name != seen.package_name {
            return Err(BridgeError::refused("foreground_changed"));
        }
        Ok((seen, now))
    }

    /// The caller's element `ref_id` on the new screen.
    fn same_node<'a>(
        seen: &ObserveResult,
        now: &'a ObserveResult,
        ref_id: &str,
    ) -> Result<&'a BridgeNode, BridgeError> {
        let wanted = seen
            .node(ref_id)
            .ok_or_else(|| BridgeError::refused("target_node_not_found"))?;
        let mut matches = now.nodes.iter().filter(|n| same_element(wanted, n));
        match (matches.next(), matches.next()) {
            (Some(node), None) => Ok(node),
            (Some(_), Some(_)) => Err(BridgeError::refused("ambiguous_selector")),
            (None, _) => Err(BridgeError::refused("stale_node").retryable()),
        }
    }

    async fn act(&self, command: BridgeCommand, pass: ControlPass) -> Result<(), BridgeError> {
        self.client
            .call_raw(command, Some(pass), INPUT_DEADLINE)
            .await
            .map(|_| ())
    }

    pub async fn tap_ref(&self, target: &ScreenRef<'_>, epoch: u64) -> Result<(), BridgeError> {
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let (seen, now) = self.fresh_screen(Some(target.snapshot_id), pass).await?;
        let bounds = Self::same_node(&seen, &now, target.ref_id)?.bounds;
        let (x, y) = (
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        );
        self.send_tap(&now, x, y, pass).await
    }

    pub async fn tap_point(&self, x: f64, y: f64, epoch: u64) -> Result<(), BridgeError> {
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let (_, now) = self.fresh_screen(None, pass).await?;
        self.send_tap(&now, x, y, pass).await
    }

    async fn send_tap(
        &self,
        now: &ObserveResult,
        x: f64,
        y: f64,
        pass: ControlPass,
    ) -> Result<(), BridgeError> {
        Self::check_path(now, (x, y), (x, y))?;
        self.act(
            BridgeCommand::Tap {
                x,
                y,
                snapshot_id: Some(now.snapshot_id.clone()),
            },
            pass,
        )
        .await
    }

    /// Refuses points off the screen and paths over a password field.
    fn check_path(
        now: &ObserveResult,
        from: (f64, f64),
        to: (f64, f64),
    ) -> Result<(), BridgeError> {
        let on_screen = |(x, y): (f64, f64)| {
            (0.0..=f64::from(now.width)).contains(&x) && (0.0..=f64::from(now.height)).contains(&y)
        };
        if !on_screen(from) || !on_screen(to) {
            return Err(BridgeError::refused("invalid_params"));
        }
        let blocked = |n: &BridgeNode| n.password_field && n.bounds.crossed_by(from, to);
        if now.nodes.iter().any(blocked) {
            return Err(BridgeError::refused("secure_element_blocked"));
        }
        Ok(())
    }

    /// The checks of a tap or swipe that starts at this point, without sending anything.
    pub async fn check_point(&self, x: f64, y: f64, epoch: u64) -> Result<(), BridgeError> {
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let (_, now) = self.fresh_screen(None, pass).await?;
        Self::check_path(&now, (x, y), (x, y))
    }

    /// The finger stays at `from` for `hold` first, and then moves to `to` in `duration`.
    pub async fn swipe(
        &self,
        from: (f64, f64),
        to: (f64, f64),
        hold: Duration,
        duration: Duration,
        epoch: u64,
    ) -> Result<(), BridgeError> {
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let (_, now) = self.fresh_screen(None, pass).await?;
        Self::check_path(&now, from, to)?;
        let ms = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        self.act(
            BridgeCommand::Swipe {
                x1: from.0,
                y1: from.1,
                x2: to.0,
                y2: to.1,
                duration_ms: ms(duration).clamp(50, MAX_SWIPE_MS),
                hold_ms: (!hold.is_zero()).then(|| ms(hold).min(MAX_HOLD_MS)),
            },
            pass,
        )
        .await
    }

    /// Two-finger pinch around `center`. Validates center and both finger paths before dispatch.
    pub async fn pinch(
        &self,
        center: (f64, f64),
        scale: f64,
        span_pt: Option<f64>,
        duration: Duration,
        epoch: u64,
    ) -> Result<(), BridgeError> {
        if !center.0.is_finite()
            || !center.1.is_finite()
            || !scale.is_finite()
            || scale <= 0.0
            || span_pt.is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            return Err(BridgeError::refused("invalid_params"));
        }
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let (_, now) = self.fresh_screen(None, pass).await?;
        Self::check_path(&now, center, center)?;
        let default_span = (f64::from(now.width.min(now.height)) * 0.25).clamp(40.0, 240.0);
        let r0 = span_pt.unwrap_or(default_span) * 0.5;
        let r1 = r0 * scale;
        if !r0.is_finite() || !r1.is_finite() {
            return Err(BridgeError::refused("invalid_params"));
        }
        Self::check_path(&now, (center.0 - r0, center.1), (center.0 - r1, center.1))?;
        Self::check_path(&now, (center.0 + r0, center.1), (center.0 + r1, center.1))?;
        let ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        self.act(
            BridgeCommand::Pinch {
                center_x: center.0,
                center_y: center.1,
                scale,
                span_pt,
                duration_ms: ms.clamp(50, MAX_SWIPE_MS),
            },
            pass,
        )
        .await
    }

    /// Two-finger rotation around `center`. Validates center and both finger arcs before dispatch.
    pub async fn rotate(
        &self,
        center: (f64, f64),
        angle_radians: f64,
        radius_pt: Option<f64>,
        duration: Duration,
        epoch: u64,
    ) -> Result<(), BridgeError> {
        if !center.0.is_finite()
            || !center.1.is_finite()
            || !angle_radians.is_finite()
            || radius_pt.is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            return Err(BridgeError::refused("invalid_params"));
        }
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let (_, now) = self.fresh_screen(None, pass).await?;
        Self::check_path(&now, center, center)?;
        let default_radius = (f64::from(now.width.min(now.height)) * 0.15).clamp(24.0, 140.0);
        let r = radius_pt.unwrap_or(default_radius);
        if !r.is_finite() {
            return Err(BridgeError::refused("invalid_params"));
        }
        let steps =
            ((angle_radians.abs() / (std::f64::consts::PI / 16.0)).ceil() as usize).clamp(8, 64);
        for base in [0.0_f64, std::f64::consts::PI] {
            let mut prev = (center.0 + r * base.cos(), center.1 + r * base.sin());
            for i in 1..=steps {
                let theta = base + angle_radians * (i as f64 / steps as f64);
                let next = (center.0 + r * theta.cos(), center.1 + r * theta.sin());
                Self::check_path(&now, prev, next)?;
                prev = next;
            }
        }
        let ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        self.act(
            BridgeCommand::Rotate {
                center_x: center.0,
                center_y: center.1,
                angle_radians,
                radius_pt,
                duration_ms: ms.clamp(50, MAX_SWIPE_MS),
            },
            pass,
        )
        .await
    }

    /// Types plain text into `ref_id`, or into the focused field. Never into a password field, and
    /// not at all when the focused field is not known.
    pub async fn type_text(
        &self,
        target: Option<ScreenRef<'_>>,
        text: BridgeText,
        epoch: u64,
    ) -> Result<(), BridgeError> {
        check_text(&text)?;
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let (seen, now) = self
            .fresh_screen(target.map(|t| t.snapshot_id), pass)
            .await?;
        let field = match target {
            Some(target) => Self::same_node(&seen, &now, target.ref_id)?,
            None => focused_field(&now)?,
        };
        if field.password_field {
            return Err(BridgeError::refused("secure_field_requires_fill_secret"));
        }
        if !field.editable {
            return Err(BridgeError::refused("no_focused_field"));
        }
        self.send_text(&now, field, text, false, pass).await
    }

    /// Types a vault secret, only into a password field: `ref_id`, or the only one on the screen.
    pub async fn fill_secret(
        &self,
        target: Option<ScreenRef<'_>>,
        secret: BridgeText,
        epoch: u64,
    ) -> Result<(), BridgeError> {
        check_text(&secret)?;
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        let (seen, now) = self
            .fresh_screen(target.map(|t| t.snapshot_id), pass)
            .await?;
        let field = match target {
            Some(target) => Self::same_node(&seen, &now, target.ref_id)?,
            None => {
                let mut fields = now.nodes.iter().filter(|n| n.password_field);
                match (fields.next(), fields.next()) {
                    (Some(field), None) => field,
                    (None, _) => return Err(BridgeError::refused("no_secure_target_detected")),
                    _ => return Err(BridgeError::refused("ambiguous_selector")),
                }
            }
        };
        if !field.password_field {
            return Err(BridgeError::refused("secret_destination_refused"));
        }
        self.send_text(&now, field, secret, true, pass).await
    }

    async fn send_text(
        &self,
        now: &ObserveResult,
        target: &BridgeNode,
        text: BridgeText,
        vault_secret: bool,
        pass: ControlPass,
    ) -> Result<(), BridgeError> {
        self.act(
            BridgeCommand::Type {
                text,
                vault_secret,
                snapshot_id: Some(now.snapshot_id.clone()),
                ref_id: Some(target.ref_id.clone()),
            },
            pass,
        )
        .await
    }

    pub async fn press(&self, key: &str, epoch: u64) -> Result<(), BridgeError> {
        let wanted = key.trim().to_ascii_lowercase();
        let key = KEYS
            .iter()
            .find(|(name, _)| *name == wanted)
            .map(|(_, key)| *key)
            .ok_or_else(|| BridgeError::refused("unsupported_key"))?;
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        self.client.check_control(pass)?;
        let now = self.read_screen().await?;
        if key == "home" {
            Self::check_unlocked(&now)?;
        } else {
            self.check_screen(&now)?;
        }
        self.act(
            BridgeCommand::Press {
                key: key.to_owned(),
            },
            pass,
        )
        .await
    }

    pub async fn open_app(&self, package: &str, epoch: u64) -> Result<(), BridgeError> {
        if self.is_protected(Some(package)) {
            return Err(BridgeError::refused("hard_denied_app"));
        }
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        self.client.check_control(pass)?;
        Self::check_unlocked(&self.read_screen().await?)?;
        self.act(
            BridgeCommand::OpenApp {
                package_name: package.to_owned(),
                url: None,
            },
            pass,
        )
        .await
    }

    /// The app the phone opens a web address with. Refused when it would ask the person, and by a
    /// companion app that is too old to say.
    pub async fn resolve_url(&self, url: &str) -> Result<String, BridgeError> {
        let answer: ResolveUrlResult = self
            .client
            .call(
                BridgeCommand::ResolveUrl {
                    url: url.to_owned(),
                },
                None,
                READ_DEADLINE,
            )
            .await?;
        goat2_phone::normalize_bundle_id(&answer.package_name)
            .map(|_| answer.package_name)
            .ok_or_else(|| BridgeError::refused("invalid_response"))
    }

    /// Opens a web address in the app the phone names for it, and in no other: the app is asked for
    /// and judged right here, and the phone gets its name with the address.
    pub async fn open_url(&self, url: &str, epoch: u64) -> Result<(), BridgeError> {
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        self.client.check_control(pass)?;
        let handler = self.resolve_url(url).await?;
        if self.is_protected(Some(&handler)) {
            return Err(BridgeError::refused("hard_denied_app"));
        }
        self.check_screen(&self.read_screen().await?)?;
        self.act(
            BridgeCommand::OpenApp {
                package_name: handler,
                url: Some(url.to_owned()),
            },
            pass,
        )
        .await
    }

    /// The screen the caller saw last as a bare JPEG. The phone is checked before and after the
    /// picture, so one taken while a protected, secure or other app came up is thrown away.
    pub async fn screenshot(&self) -> Result<(u32, u32, Vec<u8>), BridgeError> {
        let _one = self.input.lock().await;
        let before = self.read_screen().await?;
        self.check_screen(&before)?;
        let shot: ScreenshotResult = self
            .client
            .call(BridgeCommand::Screenshot {}, None, PICTURE_DEADLINE)
            .await?;
        if shot.secure_screen {
            return Err(BridgeError::refused("secure_screen_active"));
        }
        let data = shot
            .data_base64
            .filter(|_| shot.mime_type.as_deref() == Some("image/jpeg"))
            .ok_or_else(|| BridgeError::refused("invalid_response"))?;
        if data.len() > RELAY_FRAME_MAX_BYTES / 3 * 4 + 4 {
            return Err(BridgeError::refused("frame_too_large"));
        }
        let raw = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| BridgeError::refused("invalid_response"))?;
        let after = self.read_screen().await?;
        self.check_screen(&after)?;
        if after.package_name != before.package_name {
            return Err(BridgeError::refused("foreground_changed").retryable());
        }
        if raw.len() > RELAY_FRAME_MAX_BYTES {
            return Err(BridgeError::refused("frame_too_large"));
        }
        relay_jpeg(&raw, image::ImageFormat::Jpeg).map_err(|e| BridgeError::refused(&e.reason))
    }

    /// The phone's notifications without those of protected apps.
    pub async fn notifications(&self) -> Result<Vec<BridgeNotification>, BridgeError> {
        locked(&self.notifications).clear();
        let listed: NotificationsResult = self
            .client
            .call(BridgeCommand::NotificationsList {}, None, READ_DEADLINE)
            .await?;
        let mut listed = listed.sanitized().notifications;
        listed.retain(|n| !self.is_protected(Some(&n.package_name)));
        locked(&self.notifications).extend(listed.iter().map(|n| {
            (
                n.key.clone(),
                ListedNotification {
                    identity_hash: n.identity_hash.clone(),
                    package_name: n.package_name.clone(),
                    can_reply: n.can_reply,
                },
            )
        }));
        Ok(listed)
    }

    /// Replies to a listed notification that is still the same conversation.
    pub async fn reply(
        &self,
        reply: AndroidNotificationReply,
        epoch: u64,
    ) -> Result<ReplyStatus, BridgeError> {
        check_text(&reply.text)?;
        let id_ok = (1..=128).contains(&reply.operation_id.len())
            && reply.operation_id.bytes().all(|b| b.is_ascii_graphic());
        if !id_ok {
            return Err(BridgeError::refused("invalid_params"));
        }
        let pass = self.client.admit(epoch)?;
        let _one = self.input.lock().await;
        self.client.check_control(pass)?;
        let content = reply_content(&reply);
        match self
            .replies
            .check(&reply.operation_id, content, Instant::now())?
        {
            ReplyStep::AlreadyPosted => return Ok(ReplyStatus::DuplicateSuppressed),
            ReplyStep::Send => {}
        }
        {
            let listed = locked(&self.notifications);
            let known = listed
                .get(&reply.key)
                .ok_or_else(|| BridgeError::refused("notification_not_found"))?;
            if known.identity_hash != reply.identity_hash {
                return Err(BridgeError::refused("conversation_changed"));
            }
            if self.is_protected(Some(&known.package_name)) {
                return Err(BridgeError::refused("hard_denied_app"));
            }
            if !known.can_reply {
                return Err(BridgeError::refused("reply_unavailable"));
            }
        }
        let key = reply.key.clone();
        let attempt = self
            .replies
            .sending(&reply.operation_id, content, Instant::now())?;
        let sent: Result<NotificationReplyResult, BridgeError> = self
            .client
            .call(
                BridgeCommand::NotificationReply {
                    key: reply.key,
                    identity_hash: reply.identity_hash,
                    text: reply.text,
                    operation_id: reply.operation_id,
                },
                Some(pass),
                INPUT_DEADLINE,
            )
            .await;
        attempt.finish(&sent);
        if sent
            .as_ref()
            .is_err_and(|e| e.code == "conversation_changed")
        {
            locked(&self.notifications).remove(&key);
        }
        sent.map(|r| r.status)
    }
}

/// The content an operationId stands for, without keeping the text.
fn reply_content(reply: &AndroidNotificationReply) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in [&reply.key, &reply.identity_hash, reply.text.as_str()] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize().into()
}

#[path = "android_bridge_files.rs"]
mod files;

fn check_text(text: &BridgeText) -> Result<(), BridgeError> {
    let chars = text.as_str().chars().count();
    if chars == 0 || chars > MAX_TYPE_CHARS {
        return Err(BridgeError::refused("invalid_params"));
    }
    Ok(())
}

/// The one focused field. A focused password field is returned too, so the caller can refuse it.
fn focused_field(now: &ObserveResult) -> Result<&BridgeNode, BridgeError> {
    let mut focused = now
        .nodes
        .iter()
        .filter(|n| n.focused && (n.editable || n.password_field));
    match (focused.next(), focused.next()) {
        (Some(field), None) => Ok(field),
        (Some(a), Some(b)) if a.password_field || b.password_field => {
            Err(BridgeError::refused("secure_field_requires_fill_secret"))
        }
        (Some(_), Some(_)) => Err(BridgeError::refused("ambiguous_selector")),
        (None, _) => Err(BridgeError::refused("no_focused_field")),
    }
}

#[cfg(test)]
#[path = "android_bridge_session_tests.rs"]
mod tests;
