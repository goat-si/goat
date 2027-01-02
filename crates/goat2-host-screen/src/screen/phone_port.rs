//! Typed host port between the screen-cell dispatcher and the Tier-1 phone automation engine
//! (`goat2-phone`).
//!
//! Mirrors [`super::app_port`]:
//! - Static `&'static str` error codes/messages plus bounded [`SafeRefusalCode`] tokens ensure
//!   raw secret bytes, typed text, or device PII can never cross the error boundary.
//! - Effect honesty: [`Effect::Unknown`] is treated as `effectStarted: true, possibleCommit: true`
//!   and triggers an uncatchable `taint_abort` piercing guest `try/catch`. Only [`Effect::NotSent`]
//!   reports `nothingSent: true`.

use std::borrow::Cow;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{RunId, ThreadId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use super::app_port::{AppImage, AppLimits, Effect, SafeRefusalCode};

#[path = "phone_engine.rs"]
mod engine;
#[path = "phone_observe_image.rs"]
mod observe_image;
#[path = "phone_remote.rs"]
mod remote;
#[path = "phone_wait_auths.rs"]
mod wait_auths;
pub use engine::{Goat2PhoneEngine, LastPhoneAction};
pub use observe_image::{
    CachedPhoneScreenshot, CallerScreenshotCache, MAX_CACHED_SCREENSHOTS, ScreenContext,
    ScreenContextMismatch, ScreenOrientation, ScreenshotCallerKey,
    validate_screen_context_consistency,
};
pub use remote::{
    RemotePhoneCaller, RemotePhoneOwner, RemotePhoneTransport, RemotePhoneTransportError,
    RoutingPhoneEngine, remote_method, serve_remote_phone_call,
};
pub use wait_auths::{ActivePhoneWaitAuth, PhoneWaitAuthBoard, WaitAuthSlot};

/// Receives the person's Phone Use guard choices.
pub type PhoneGuardSink = Arc<dyn Fn(&goat2_contracts::DeviceSettings) + Send + Sync>;

/// Bytes the screen cell adds around a phone reply value before it checks the cell's
/// `return_bytes` limit: a successful reply goes out as `{"result":{"v":<value>}}`
/// (`child/phone_call.rs`).
const PHONE_RESULT_WRAPPER_BYTES: usize = r#"{"result":{"v":}}"#.len();

/// Next step on a phone `image_too_large` refusal; the cell adds `limit.imageBytesRemaining`.
pub(crate) const PHONE_IMAGE_BUDGET_NEXT_STEP: &str = "Take the next screenshot in a new cell, which starts with a fresh image budget, or raise the cell's imageBytes limit; limit.imageBytesRemaining shows what this cell has left.";

/// An observation that kept the caller's snapshot instead of returning a new one.
///
/// An observation that only leaves out an unchanged picture (`skipUnchanged`) says `unchanged` too,
/// but carries its own elements and snapshot, and counts as an observation.
pub(crate) fn is_unchanged(value: &Value) -> bool {
    value.get("unchanged") == Some(&Value::Bool(true))
        && !value.get("elements").is_some_and(Value::is_array)
}

/// Every `screen.phone()` wire method sent by `goat2-screen-cell`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneMethod {
    PhoneBind,
    PhoneDescribe,
    PhoneObserve,
    PhoneTap,
    PhoneType,
    PhoneSwipe,
    PhonePress,
    PhoneOpenApp,
    PhoneFillSecret,
    PhoneFillLogin,
    PhoneClaimControl,
    PhoneReleaseControl,
    PhoneEmergencyStop,
    PhonePressKey,
    PhoneWaitFor,
    PhoneWaitGone,
    PhoneWaitStable,
    PhoneReleaseHid,
    PhoneWaitAuth,
    PhoneBatch,
    PhoneScrollUntilVisible,
    PhonePinch,
    PhoneRotate,
    PhoneOpenUrl,
    PhoneClipboard,
    PhoneListApps,
    PhoneAssert,
    PhoneSyslog,
    PhoneRecord,
    PhoneDnd,
    PhoneVoiceover,
    PhoneFiles,
}

impl PhoneMethod {
    pub const ALL: [PhoneMethod; 32] = [
        PhoneMethod::PhoneBind,
        PhoneMethod::PhoneDescribe,
        PhoneMethod::PhoneObserve,
        PhoneMethod::PhoneTap,
        PhoneMethod::PhoneType,
        PhoneMethod::PhoneSwipe,
        PhoneMethod::PhonePress,
        PhoneMethod::PhoneOpenApp,
        PhoneMethod::PhoneFillSecret,
        PhoneMethod::PhoneFillLogin,
        PhoneMethod::PhoneClaimControl,
        PhoneMethod::PhoneReleaseControl,
        PhoneMethod::PhoneEmergencyStop,
        PhoneMethod::PhonePressKey,
        PhoneMethod::PhoneWaitFor,
        PhoneMethod::PhoneWaitGone,
        PhoneMethod::PhoneWaitStable,
        PhoneMethod::PhoneReleaseHid,
        PhoneMethod::PhoneWaitAuth,
        PhoneMethod::PhoneBatch,
        PhoneMethod::PhoneScrollUntilVisible,
        PhoneMethod::PhonePinch,
        PhoneMethod::PhoneRotate,
        PhoneMethod::PhoneOpenUrl,
        PhoneMethod::PhoneClipboard,
        PhoneMethod::PhoneListApps,
        PhoneMethod::PhoneAssert,
        PhoneMethod::PhoneSyslog,
        PhoneMethod::PhoneRecord,
        PhoneMethod::PhoneDnd,
        PhoneMethod::PhoneVoiceover,
        PhoneMethod::PhoneFiles,
    ];

    pub fn wire_name(self) -> &'static str {
        match self {
            PhoneMethod::PhoneBind => "phone_bind",
            PhoneMethod::PhoneDescribe => "phone_describe",
            PhoneMethod::PhoneObserve => "phone_observe",
            PhoneMethod::PhoneTap => "phone_tap",
            PhoneMethod::PhoneType => "phone_type",
            PhoneMethod::PhoneSwipe => "phone_swipe",
            PhoneMethod::PhonePress => "phone_press",
            PhoneMethod::PhoneOpenApp => "phone_open_app",
            PhoneMethod::PhoneFillSecret => "phone_fill_secret",
            PhoneMethod::PhoneFillLogin => "phone_fill_login",
            PhoneMethod::PhoneClaimControl => "phone_claim_control",
            PhoneMethod::PhoneReleaseControl => "phone_release_control",
            PhoneMethod::PhoneEmergencyStop => "phone_emergency_stop",
            PhoneMethod::PhonePressKey => "phone_press_key",
            PhoneMethod::PhoneWaitFor => "phone_wait_for",
            PhoneMethod::PhoneWaitGone => "phone_wait_gone",
            PhoneMethod::PhoneWaitStable => "phone_wait_stable",
            PhoneMethod::PhoneReleaseHid => "phone_release_hid",
            PhoneMethod::PhoneWaitAuth => "phone_wait_auth",
            PhoneMethod::PhoneBatch => "phone_batch",
            PhoneMethod::PhoneScrollUntilVisible => "phone_scroll_until_visible",
            PhoneMethod::PhonePinch => "phone_pinch",
            PhoneMethod::PhoneRotate => "phone_rotate",
            PhoneMethod::PhoneOpenUrl => "phone_open_url",
            PhoneMethod::PhoneClipboard => "phone_clipboard",
            PhoneMethod::PhoneListApps => "phone_list_apps",
            PhoneMethod::PhoneAssert => "phone_assert",
            PhoneMethod::PhoneSyslog => "phone_syslog",
            PhoneMethod::PhoneRecord => "phone_record",
            PhoneMethod::PhoneDnd => "phone_dnd",
            PhoneMethod::PhoneVoiceover => "phone_voiceover",
            PhoneMethod::PhoneFiles => "phone_files",
        }
    }

    pub fn from_wire(name: &str) -> Option<PhoneMethod> {
        PhoneMethod::ALL.into_iter().find(|m| m.wire_name() == name)
    }

    /// Whether the method can mutate device or control-lock state.
    /// Waits only observe, so they are not effecting; `phone_release_hid` drops the device's input
    /// session, which counts as an effect (it is still allowed after a halt, like an emergency stop).
    /// `phone_wait_auth` releases that session too and blocks input until the person authenticates.
    pub fn is_effecting(self) -> bool {
        matches!(
            self,
            PhoneMethod::PhoneTap
                | PhoneMethod::PhoneType
                | PhoneMethod::PhoneSwipe
                | PhoneMethod::PhonePress
                | PhoneMethod::PhoneOpenApp
                | PhoneMethod::PhoneFillSecret
                | PhoneMethod::PhoneFillLogin
                | PhoneMethod::PhoneClaimControl
                | PhoneMethod::PhoneReleaseControl
                | PhoneMethod::PhoneEmergencyStop
                | PhoneMethod::PhonePressKey
                | PhoneMethod::PhoneReleaseHid
                | PhoneMethod::PhoneWaitAuth
                | PhoneMethod::PhoneBatch
                | PhoneMethod::PhoneScrollUntilVisible
                | PhoneMethod::PhonePinch
                | PhoneMethod::PhoneRotate
                | PhoneMethod::PhoneOpenUrl
                | PhoneMethod::PhoneClipboard
                | PhoneMethod::PhoneRecord
                | PhoneMethod::PhoneDnd
                | PhoneMethod::PhoneVoiceover
                | PhoneMethod::PhoneFiles
        )
    }
}

/// Who holds a phone's control lease, and under which epoch (read by the owner of a remote call).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneControlLease {
    pub owner: Option<String>,
    pub control_epoch: u64,
}

/// Host-owned binding identity for a bound `screen.phone()` target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneBinding {
    pub device_id: String,
    pub control_epoch: Option<u64>,
    /// The machine the phone is attached to, when it is not this one (`screen.phone({ host })`):
    /// every call of the binding then runs there ([RoutingPhoneEngine]). None for this host's phones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Per-step cursor observer invoked by `phone_batch` after each step passes preflight checks.
pub trait PhoneBatchCursorObserver: Send + Sync {
    fn on_step_start(
        &self,
        step_index: usize,
        method_wire: &str,
        args: &Value,
    ) -> Option<crate::cursor::HostCallGuard>;
    fn on_observe_reply(&self, reply_value: &Value, image: Option<&AppImage>);
}

/// Cloneable, `Debug`-safe handle wrapping [`PhoneBatchCursorObserver`] for [`PhoneCallCtx`].
#[derive(Clone)]
pub struct PhoneCursorBatchHook(std::sync::Arc<dyn PhoneBatchCursorObserver>);

impl PhoneCursorBatchHook {
    pub fn new(observer: std::sync::Arc<dyn PhoneBatchCursorObserver>) -> Self {
        Self(observer)
    }

    pub fn on_step_start(
        &self,
        step_index: usize,
        method_wire: &str,
        args: &Value,
    ) -> Option<crate::cursor::HostCallGuard> {
        self.0.on_step_start(step_index, method_wire, args)
    }

    pub fn on_observe_reply(&self, reply_value: &Value, image: Option<&AppImage>) {
        self.0.on_observe_reply(reply_value, image);
    }
}

impl std::fmt::Debug for PhoneCursorBatchHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PhoneCursorBatchHook(..)")
    }
}

/// Per-call context passed from the screen-cell dispatcher to a [`PhoneEngine`].
#[derive(Debug, Clone)]
pub struct PhoneCallCtx {
    pub thread: ThreadId,
    pub run_id: RunId,
    pub turn_id: String,
    pub cell_id: String,
    pub call_id: u64,
    pub binding: Option<PhoneBinding>,
    pub target_ref: Option<Value>,
    pub limits: AppLimits,
    pub deadline: tokio::time::Instant,
    /// This cell's host secret store for `phone.fillSecret` with a host secret ref; `None` when the
    /// host has none or the run's vault policy keeps secrets out.
    pub secret_requests: Option<std::sync::Arc<crate::secrets::SecretRequests>>,
    /// Optional per-step cursor hook for local `phone_batch` live mirroring (`None` on remote phones).
    pub cursor_batch_hook: Option<PhoneCursorBatchHook>,
    /// The folders this cell may send files from. Empty: none.
    pub upload_roots: std::sync::Arc<[std::path::PathBuf]>,
}

/// Why an agent behind the Vault fence uses no phone, here or on another machine. A phone runs without the fence, and a simulator
/// shares this computer's network, so it would open GOAT's own port for the agent.
pub fn fence_refusal(thread: &ThreadId) -> Option<PhoneError> {
    goat2_engine_api::vault_fence::is_fenced(thread.as_str()).then(|| {
        PhoneError::not_sent(
            "vault_fence",
            "This agent runs behind the Vault fence, so it cannot use phones. Nothing was sent.",
        )
    })
}

/// Successful reply returned by a [`PhoneEngine`].
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneReply {
    pub value: Value,
    pub effect: Effect,
    pub image: Option<AppImage>,
}

/// PII-safe `@eN` candidate hint attached to `ambiguous_selector` / `no_focused_field` refusals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneCandidateHint {
    pub ref_id: String,
    pub role: String,
    pub label: String,
}

/// An installed app offered with an `ambiguous_app` or `app_not_found` refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneAppCandidate {
    pub bundle_id: String,
    pub name: String,
}

/// PII-safe refusal or failure returned by a [`PhoneEngine`].
///
/// Static strings and bounded [`SafeRefusalCode`] tokens make it structurally impossible for
/// raw secret values, typed text, or arbitrary runtime strings to leak into error frames.
/// Optional diagnostic fields live behind a single boxed [`PhoneErrorExtra`] so `PhoneError`
/// stays compact on the stack (`result_large_err`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneError {
    code: &'static str,
    message: Cow<'static, str>,
    effect: Effect,
    next_step: Option<&'static str>,
    raw_code: Option<SafeRefusalCode>,
    extra: Option<Box<PhoneErrorExtra>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PhoneErrorExtra {
    detail: Option<SafeRefusalCode>,
    recovery_action: Option<&'static str>,
    retry_after_ms: Option<std::num::NonZeroU32>,
    candidates: Vec<PhoneCandidateHint>,
    app_candidates: Vec<PhoneAppCandidate>,
    changing_nodes: Vec<goat2_phone::WaitStableChangingNode>,
}

impl PhoneError {
    pub fn new(code: &'static str, message: &'static str, effect: Effect) -> Self {
        Self {
            code,
            message: Cow::Borrowed(message),
            effect,
            next_step: None,
            raw_code: None,
            extra: None,
        }
    }

    /// Replaces the static refusal message with a strictly allowlisted, pre-sanitized string
    /// (for example an allowlisted Apple/CoreSimulator launch-rejection error domain and code).
    pub(super) fn with_sanitized_message(mut self, message: String) -> Self {
        self.message = Cow::Owned(message);
        self
    }

    pub(super) fn with_effect(mut self, effect: Effect) -> Self {
        self.effect = effect;
        self
    }

    pub fn not_sent(code: &'static str, next_step: &'static str) -> Self {
        let token = SafeRefusalCode::parse_or_unknown(code);
        Self::new(code, next_step, Effect::NotSent)
            .with_next_step(next_step)
            .with_raw_code(token.clone())
            .with_detail(token)
    }

    fn extra_mut(&mut self) -> &mut PhoneErrorExtra {
        self.extra
            .get_or_insert_with(|| Box::new(PhoneErrorExtra::default()))
    }

    pub fn with_next_step(mut self, next_step: &'static str) -> Self {
        self.next_step = Some(next_step);
        self
    }

    pub fn with_raw_code(mut self, raw_code: SafeRefusalCode) -> Self {
        self.raw_code = Some(raw_code);
        self
    }

    pub fn with_detail(mut self, detail: SafeRefusalCode) -> Self {
        self.extra_mut().detail = Some(detail);
        self
    }

    pub fn with_recovery_action(mut self, recovery_action: &'static str) -> Self {
        self.extra_mut().recovery_action = Some(recovery_action);
        self
    }

    /// Tells the agent how long to wait before retrying (a person is using the phone).
    /// Zero means "now" and sets nothing; values past u32::MAX ms saturate.
    pub fn with_retry_after_ms(mut self, retry_after_ms: u64) -> Self {
        let bounded = std::num::NonZeroU32::new(u32::try_from(retry_after_ms).unwrap_or(u32::MAX));
        if let Some(ms) = bounded {
            self.extra_mut().retry_after_ms = Some(ms);
        } else if let Some(extra) = self.extra.as_mut() {
            extra.retry_after_ms = None;
        }
        self
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn message(&self) -> &str {
        self.message.as_ref()
    }

    pub fn effect(&self) -> Effect {
        self.effect
    }

    pub fn next_step(&self) -> Option<&'static str> {
        self.next_step
    }

    pub fn raw_code(&self) -> Option<&SafeRefusalCode> {
        self.raw_code.as_ref()
    }

    pub fn detail(&self) -> Option<&SafeRefusalCode> {
        self.extra.as_ref().and_then(|e| e.detail.as_ref())
    }

    pub fn recovery_action(&self) -> Option<&'static str> {
        self.extra.as_ref().and_then(|e| e.recovery_action)
    }

    pub fn retry_after_ms(&self) -> Option<u64> {
        self.extra
            .as_ref()
            .and_then(|e| e.retry_after_ms)
            .map(|ms| u64::from(ms.get()))
    }

    pub fn with_candidates(mut self, candidates: Vec<PhoneCandidateHint>) -> Self {
        if candidates.is_empty() {
            if let Some(extra) = self.extra.as_mut() {
                extra.candidates.clear();
            }
        } else {
            self.extra_mut().candidates = candidates;
        }
        self
    }

    pub fn candidates(&self) -> &[PhoneCandidateHint] {
        self.extra.as_ref().map_or(&[], |e| e.candidates.as_slice())
    }

    pub fn with_app_candidates(mut self, apps: Vec<PhoneAppCandidate>) -> Self {
        if !apps.is_empty() {
            self.extra_mut().app_candidates = apps;
        }
        self
    }

    pub fn app_candidates(&self) -> &[PhoneAppCandidate] {
        self.extra
            .as_ref()
            .map_or(&[], |e| e.app_candidates.as_slice())
    }

    pub fn with_changing_nodes(mut self, nodes: Vec<goat2_phone::WaitStableChangingNode>) -> Self {
        if !nodes.is_empty() {
            self.extra_mut().changing_nodes = nodes;
        }
        self
    }

    pub fn changing_nodes(&self) -> &[goat2_phone::WaitStableChangingNode] {
        self.extra
            .as_ref()
            .map_or(&[], |e| e.changing_nodes.as_slice())
    }

    /// True only when the engine is certain nothing reached the phone.
    pub fn nothing_sent(&self) -> bool {
        !self.effect.may_have_landed()
    }

    /// True when input started or outcome is unverifiable (`Effect::Started | Effect::Unknown`).
    pub fn may_have_landed(&self) -> bool {
        self.effect.may_have_landed()
    }
}

/// Readiness result checked before dispatching a cell's phone calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneReadiness {
    Ready,
    NotReady {
        code: &'static str,
        next_step: &'static str,
    },
}

/// Host-owned access decision for mutating `screen.phone()` operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneAccessDecision {
    Allowed,
    Denied {
        code: &'static str,
        next_step: &'static str,
    },
}

/// Host-owned policy gate enforcing device-support, per-project agent access,
/// operator control approval/read-only, and pause/emergency-stop invariants.
#[async_trait]
pub trait PhoneAccessPolicy: Send + Sync {
    async fn check_readiness(&self, thread: &ThreadId) -> PhoneReadiness;
    async fn check_mutation(&self, thread: &ThreadId, device_id: &str) -> PhoneAccessDecision;

    /// Optionally resolves a host-known device alias (such as an Android AVD name) to its live
    /// runtime device identifier (such as `emulator-5554`).
    async fn resolve_device_alias(&self, _requested: &str) -> Option<String> {
        None
    }

    /// Whether the host knows this physical Android phone (listed, open in a thread, or gone only moments ago), so a
    /// bind that does not find it waits a moment for it. An unknown id is refused at once.
    async fn expects_android_phone(&self, _device_id: &str) -> bool {
        false
    }

    /// Has the host list a physical Android phone it knows but misses in its list, before the bind reads what the
    /// thread may do with it.
    async fn ensure_android_phone_listed(&self, _device_id: &str) {}

    /// Returns `true` when `thread` holds an open `DeviceSession` for `device_id` (or when the
    /// policy does not track device sessions, e.g. isolated unit-test policies).
    async fn has_open_session(&self, _thread: &ThreadId, _device_id: &str) -> bool {
        true
    }

    /// Returns `true` when an existing daemon control lease held by `owner` on `device_id` is
    /// known to be stale/idle (e.g. an owed idle `physical-ios-service` lease or a closed/dead
    /// `screen-cell:<other-thread>` with no open session) and safe to release via CAS without
    /// ever preempting an active human touch or paused/emergency-stopped device.
    async fn can_reclaim_stale_lease(&self, _device_id: &str, _owner: &str) -> bool {
        false
    }
}

/// Fail-closed default [`PhoneAccessPolicy`] used until the host attaches its live policy.
#[derive(Debug, Default, Clone, Copy)]
pub struct DenyAllPhonePolicy;

#[async_trait]
impl PhoneAccessPolicy for DenyAllPhonePolicy {
    async fn check_readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        PhoneReadiness::NotReady {
            code: "phone_access_policy_unconfigured",
            next_step: "Host phone access policy is not configured; nothing was sent.",
        }
    }

    async fn check_mutation(&self, _thread: &ThreadId, _device_id: &str) -> PhoneAccessDecision {
        PhoneAccessDecision::Denied {
            code: "phone_access_policy_unconfigured",
            next_step: "Host phone access policy is not configured; nothing was sent.",
        }
    }
}

/// Explicit allow-all [`PhoneAccessPolicy`] for isolated unit tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct AllowAllPhonePolicy;

#[async_trait]
impl PhoneAccessPolicy for AllowAllPhonePolicy {
    async fn check_readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        PhoneReadiness::Ready
    }

    async fn check_mutation(&self, _thread: &ThreadId, _device_id: &str) -> PhoneAccessDecision {
        PhoneAccessDecision::Allowed
    }
}

/// Host port implemented by the Tier-1 phone automation engine.
#[async_trait]
pub trait PhoneEngine: Send + Sync {
    async fn readiness(&self, thread: &ThreadId) -> PhoneReadiness;

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError>;

    /// A run of this host ended: forget what was kept to compare its screenshots with.
    fn finish_run(&self, _run_id: &str) {}

    async fn emergency_stop_all(&self) -> Value;

    /// Attaches the host's live [`PhoneAccessPolicy`]. Default no-op for stub/test engines.
    fn attach_access_policy(&self, _policy: Arc<dyn PhoneAccessPolicy>) {}

    /// Attaches the host's route to other machines' phones (`screen.phone({ host })`). Only the
    /// [`RoutingPhoneEngine`] uses it; other engines drive this host's phones only.
    fn attach_remote_transport(&self, _transport: Arc<dyn RemotePhoneTransport>) {}

    /// Attaches a host listener notified whenever the engine or sidecar changes pause/stop
    /// visibility so UI surfaces (such as the Devices panel) update immediately over SSE.
    fn attach_state_change_notifier(&self, _notifier: Arc<dyn Fn() + Send + Sync>) {}

    /// The control lease of `device_id` (None when this engine keeps none or cannot read it).
    async fn control_lease(&self, _device_id: &str) -> Option<PhoneControlLease> {
        None
    }

    /// Propagates a host-side device pause (revoking control and fencing in-flight writers).
    async fn pause_device(&self, _device_id: &str) {}

    /// Propagates a host-side device resume (clearing per-device pause/curtain and demoting
    /// global emergency stop so `device_id` can observe and re-claim control again).
    async fn resume_device(&self, _device_id: &str) {}

    /// Follows a resume seen in the device list. It may be older than the latest stop, so an engine
    /// with stops of its own must not end one here.
    async fn follow_device_resume(&self, device_id: &str) {
        self.resume_device(device_id).await;
    }

    /// Stops every device because device support was turned off.
    async fn stop_for_device_support_off(&self) -> Value {
        self.emergency_stop_all().await
    }

    /// Device support is on again: ends the stop from turning it off, and no other.
    async fn resume_after_device_support_on(&self) {
        let _ = self.resume_all().await;
    }

    /// Propagates a host-side global emergency-stop resume across all managed phone devices.
    async fn resume_all(&self) -> Value {
        serde_json::json!({ "resumed": false })
    }

    /// Returns true while global emergency stop or global privacy curtain is active.
    fn is_emergency_stopped(&self) -> bool {
        false
    }

    /// Returns true while `device_id` is stopped/curtained by emergency stop or per-device pause.
    fn is_device_stopped(&self, _device_id: &str) -> bool {
        false
    }

    /// Follows the person's Phone Use guard choices (Settings > Devices). None for engines that
    /// keep no sensitive-app or `FLAG_SECURE` guards of their own.
    fn phone_guard_sink(&self) -> Option<PhoneGuardSink> {
        None
    }

    /// Where the host registers phones that connect to it themselves (the Android companion app).
    /// None for engines that hold no drivers.
    fn companion_registrar(
        &self,
    ) -> Option<std::sync::Arc<dyn goat2_phone::CompanionDriverRegistrar>> {
        None
    }

    /// Attaches what the host does with a phone beside its screen. Engines without phones ignore it.
    fn attach_device_tools(&self, _tools: std::sync::Arc<dyn goat2_phone::PhoneDeviceTools>) {}

    /// The control epoch `thread_id` holds on a companion phone, when this engine would let that
    /// thread act on it right now; otherwise a refusal code.
    async fn admit_companion_control(
        &self,
        _device_id: &str,
        _thread_id: &str,
    ) -> Result<u64, &'static str> {
        Err("phone_engine_unavailable")
    }

    /// Propagates a host-side control-disabled / read-only toggle (revoking control).
    async fn revoke_device_control(&self, _device_id: &str) {}

    /// Releases a thread's `screen-cell:<thread_id>` control lease on `device_id` if that thread
    /// currently owns it (called on `device.close` / thread shutdown; never touches another
    /// owner's lease).
    async fn release_thread_control(&self, _device_id: &str, _thread_id: &str) {}

    /// Clears only ephemeral transition pause state after an emulator/simulator session closes or
    /// shuts down (#6793), never clearing operator pause, human takeover, or emergency stop.
    async fn clear_ephemeral_pause(&self, _device_id: &str) {}

    /// Why `device_id` is paused, as [goat2_phone::PauseSource] names it.
    fn pause_source(&self, _device_id: &str) -> Option<&'static str> {
        None
    }

    /// Ends the pause of an emulator or simulator that works, when no person is known to have paused
    /// it. Never that of a physical phone. True when it ended. `may_start` allows starting the sidecar for it.
    async fn recover_transition_pause(&self, _device_id: &str, _may_start: bool) -> bool {
        false
    }

    /// A person touched or typed on `device_id` (live preview or its input socket). Agent
    /// mutations on that phone then yield (see [crate::screen::collab]). Returns true when the
    /// input opened a new yield episode. Default no-op for stub/test engines.
    fn note_human_input(
        &self,
        _device_id: &str,
        _kind: crate::screen::collab::HumanInputKind,
    ) -> bool {
        false
    }

    /// The `phone.waitAuth` handoffs open on this host's phones, for the host's thread requests.
    /// None for engines that hold no handoffs (stubs, tests).
    fn wait_auths(&self) -> Option<tokio::sync::watch::Receiver<Vec<ActivePhoneWaitAuth>>> {
        None
    }
}

#[cfg(test)]
#[path = "phone_port_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "phone_fill_secret_tests.rs"]
mod fill_secret_tests;

#[cfg(all(test, unix))]
#[path = "phone_fill_target_tests.rs"]
mod fill_target_tests;

#[cfg(test)]
#[path = "phone_collab_tests.rs"]
mod collab_tests;

#[cfg(all(test, unix))]
#[path = "phone_tap_cover_tests.rs"]
mod tap_cover_tests;

#[cfg(all(test, unix))]
#[path = "phone_ios_field_tests.rs"]
mod ios_field_tests;

#[cfg(all(test, unix))]
#[path = "phone_build31_tests.rs"]
mod build31_tests;

#[cfg(all(test, unix))]
#[path = "phone_long_text_tests.rs"]
mod long_text_tests;

#[cfg(test)]
#[path = "phone_frontier_tests.rs"]
mod frontier_tests;

#[cfg(test)]
#[path = "phone_surface_security_tests.rs"]
mod surface_security_tests;

#[cfg(all(test, unix))]
#[path = "phone_batch_regression_tests.rs"]
mod batch_regression_tests;

#[cfg(all(test, unix))]
#[path = "phone_rebind_tests.rs"]
mod rebind_tests;

#[cfg(all(test, unix))]
#[path = "phone_contract_tests.rs"]
mod contract_tests;
