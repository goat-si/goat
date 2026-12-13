//! Remote Phone Use over Pen 2 (`screen.phone({ host })`, S6 / Track 6C-3).
//!
//! Sending machine: [RoutingPhoneEngine] is the engine the screen cells see. It runs a call on this
//! host's own engine, or, for a binding made with `host`, sends it through the host's
//! [RemotePhoneTransport] (`/mesh/rpc`, `PeerRpcBody::PhoneCall`) as a
//! [goat2_contracts::remote_phone::RemotePhoneRequest]. Owning machine: [serve_remote_phone_call] admits
//! the request by its own `remoteLiveAccess.devices`, refuses physical phones unless its owner allowed
//! them, and runs the call on its own engine under its own agent device access rules.
//!
//! INV-4: `fillSecret` never leaves this machine. The wire has no such method
//! ([goat2_contracts::remote_phone::RemotePhoneMethod]); [remote_method] refuses it before anything is
//! dialled, and the owner's call context never holds a secret store.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::live_access::{LiveAccessMode, LiveAccessSurface};
use goat2_contracts::remote_phone::{
    REMOTE_PHONE_TIMEOUT_MAX_MS, RemoteDeviceClass, RemotePhoneEffect, RemotePhoneImage,
    RemotePhoneMethod, RemotePhoneOutcome, RemotePhoneRequest,
};
use goat2_contracts::{RunId, ThreadId};
use goat2_host_kit::live_access::LiveAccessFence;
use serde_json::{Value, json};

use super::{
    AppImage, AppLimits, Effect, PhoneAccessPolicy, PhoneBinding, PhoneCallCtx, PhoneEngine,
    PhoneError, PhoneMethod, PhoneReadiness, PhoneReply, SafeRefusalCode,
};
use crate::screen::app_port::APP_IMAGE_MIME_TYPES;

/// Longest `host` a `screen.phone({ host })` may name.
const HOST_NAME_MAX: usize = 256;

/// A transport failure: whether the request may already have reached the owner, and a fixed code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemotePhoneTransportError {
    /// False only when the request was certainly not written to the peer (dial, handshake,
    /// capability or brain-fence refusal).
    pub sent: bool,
    /// One of `peer_unreachable`, `remote_outdated`, `brain_fenced`, `remote_phone_failed`.
    pub code: &'static str,
}

/// The sending host's way to another machine's phones (host-core implements it over `/mesh/rpc`).
#[async_trait]
pub trait RemotePhoneTransport: Send + Sync {
    /// `Ok(None)` when `host` names this machine; `Ok(Some(peer))` names the peer to dial.
    fn resolve(&self, host: &str) -> Result<Option<String>, PhoneError>;

    /// Sends one request for `caller`'s cell to `peer` and waits until `deadline`.
    async fn call(
        &self,
        peer: &str,
        caller: &ThreadId,
        request: RemotePhoneRequest,
        deadline: tokio::time::Instant,
    ) -> Result<RemotePhoneOutcome, RemotePhoneTransportError>;
}

/// The cell-facing engine of a host: this host's own engine (if any) plus the remote route.
pub struct RoutingPhoneEngine {
    local: Option<Arc<dyn PhoneEngine>>,
    remote: OnceLock<Arc<dyn RemotePhoneTransport>>,
}

impl RoutingPhoneEngine {
    pub fn new(local: Option<Arc<dyn PhoneEngine>>) -> Self {
        Self {
            local,
            remote: OnceLock::new(),
        }
    }

    /// The engine screen cells get: always a router, so a host without phones of its own can still
    /// drive another machine's.
    pub fn wrap(local: Option<Arc<dyn PhoneEngine>>) -> Arc<dyn PhoneEngine> {
        Arc::new(Self::new(local))
    }

    fn local_unavailable() -> PhoneError {
        PhoneError::not_sent(
            "phone_unavailable",
            "Phone automation engine is not configured on this host; pass screen.phone({ host }) to use another machine's phone. Nothing was sent.",
        )
    }

    async fn call_local(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        mut args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        let Some(local) = self.local.as_ref() else {
            return Err(Self::local_unavailable());
        };
        if let PhoneReadiness::NotReady { code, next_step } = local.readiness(&ctx.thread).await {
            return Err(PhoneError::not_sent(code, next_step));
        }
        if let Some(obj) = args.as_object_mut() {
            obj.remove("host");
        }
        local.call(ctx, method, args).await
    }

    async fn call_remote(
        &self,
        transport: &Arc<dyn RemotePhoneTransport>,
        peer: &str,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        mut args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        let remote = remote_method(method)?;
        if remote == RemotePhoneMethod::EmergencyStop && args.get("all") == Some(&Value::Bool(true))
        {
            return Err(PhoneError::not_sent(
                "remote_phone_unsupported",
                "phone.emergencyStop({ all: true }) stops only this machine's phones; call phone.emergencyStop() on the remote phone to stop it. Nothing was sent.",
            ));
        }
        // This machine's phone emergency stop also halts its agents' input on other machines.
        if remote.need() == Some(LiveAccessMode::Control)
            && self
                .local
                .as_ref()
                .is_some_and(|l| l.is_emergency_stopped())
        {
            return Err(PhoneError::not_sent(
                "phone_emergency_stopped",
                "Phone emergency stop is active on this machine; resume it before sending input to another machine's phone. Nothing was sent.",
            ));
        }
        if let Some(obj) = args.as_object_mut() {
            obj.remove("host");
        }
        let args = match args {
            Value::Object(map) => map,
            Value::Null => Default::default(),
            _ => {
                return Err(invalid(
                    "Phone call arguments must be an object; nothing was sent.",
                ));
            }
        };
        let binding = ctx.binding.as_ref();
        let now = tokio::time::Instant::now();
        let left = ctx.deadline.saturating_duration_since(now).as_millis();
        let request = RemotePhoneRequest {
            method: remote,
            device_id: (remote != RemotePhoneMethod::Bind)
                .then(|| binding.map(|b| b.device_id.clone()))
                .flatten(),
            control_epoch: binding.and_then(|b| b.control_epoch),
            args,
            image_bytes: ctx.limits.image_bytes,
            return_bytes: ctx.limits.return_bytes,
            tree_bytes: ctx.limits.tree_bytes,
            timeout_ms: u32::try_from(left)
                .unwrap_or(u32::MAX)
                .min(REMOTE_PHONE_TIMEOUT_MAX_MS),
        };
        if let Err(invalid_request) = request.validate() {
            return Err(PhoneError::not_sent(
                invalid_request.reason(),
                "This phone call cannot be sent to another machine as given; nothing was sent.",
            ));
        }
        let outcome = transport
            .call(peer, &ctx.thread, request, ctx.deadline)
            .await
            .map_err(|failure| transport_error(failure, remote))?;
        let mut reply = outcome_reply(outcome)?;
        if let Some(obj) = reply.value.as_object_mut() {
            obj.insert("host".into(), json!(peer));
            if remote == RemotePhoneMethod::Bind
                && let Some(Value::Object(bound)) = obj.get_mut("binding")
            {
                bound.insert("host".into(), json!(peer));
            }
            if remote == RemotePhoneMethod::Observe
                && let Some(mut target_ref) = ctx.target_ref.clone()
                && let Some(t) = target_ref.as_object_mut()
            {
                let next = t
                    .get("generation")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .saturating_add(1);
                t.insert("generation".into(), json!(next));
                obj.insert("targetRef".into(), target_ref);
            }
        }
        Ok(reply)
    }
}

#[async_trait]
impl PhoneEngine for RoutingPhoneEngine {
    /// This host's readiness gates the cell only while it has no remote route: with one, every
    /// local call checks it again ([Self::call_local]) and a remote call is the owner's to admit.
    async fn readiness(&self, thread: &ThreadId) -> PhoneReadiness {
        if self.remote.get().is_some() {
            return PhoneReadiness::Ready;
        }
        match self.local.as_ref() {
            Some(local) => local.readiness(thread).await,
            None => PhoneReadiness::NotReady {
                code: "phone_unavailable",
                next_step: "Phone automation engine is not configured on this host.",
            },
        }
    }

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        let host = if method == PhoneMethod::PhoneBind {
            match args.get("host") {
                None | Some(Value::Null) => None,
                Some(Value::String(raw))
                    if !raw.trim().is_empty() && raw.trim().len() <= HOST_NAME_MAX =>
                {
                    Some(raw.trim().to_owned())
                }
                Some(_) => {
                    return Err(invalid(
                        "screen.phone({ host }) needs a machine name or id of 1 to 256 characters; nothing was sent.",
                    ));
                }
            }
        } else {
            ctx.binding.as_ref().and_then(|b| b.host.clone())
        };
        let Some(host) = host else {
            return self.call_local(ctx, method, args).await;
        };
        let Some(transport) = self.remote.get() else {
            return Err(PhoneError::not_sent(
                "remote_phone_unavailable",
                "This host cannot reach phones on other machines (no Pen 2 link); nothing was sent.",
            ));
        };
        match transport.resolve(&host)? {
            None if method == PhoneMethod::PhoneBind => self.call_local(ctx, method, args).await,
            // A binding never names this machine (a bind to it is local), so this is a stale one.
            None => Err(PhoneError::not_sent(
                "stale_reference",
                "This phone binding no longer names another machine; call screen.phone() again.",
            )),
            Some(peer) => self.call_remote(transport, &peer, ctx, method, args).await,
        }
    }

    async fn emergency_stop_all(&self) -> Value {
        match self.local.as_ref() {
            Some(local) => local.emergency_stop_all().await,
            None => json!({ "privacyCurtainActive": false, "devices": [] }),
        }
    }

    fn attach_access_policy(&self, policy: Arc<dyn PhoneAccessPolicy>) {
        if let Some(local) = self.local.as_ref() {
            local.attach_access_policy(policy);
        }
    }

    fn attach_remote_transport(&self, transport: Arc<dyn RemotePhoneTransport>) {
        let _ = self.remote.set(transport);
    }

    async fn pause_device(&self, device_id: &str) {
        if let Some(local) = self.local.as_ref() {
            local.pause_device(device_id).await;
        }
    }

    async fn resume_device(&self, device_id: &str) {
        if let Some(local) = self.local.as_ref() {
            local.resume_device(device_id).await;
        }
    }

    async fn resume_all(&self) -> Value {
        match self.local.as_ref() {
            Some(local) => local.resume_all().await,
            None => json!({ "resumed": false }),
        }
    }

    fn is_emergency_stopped(&self) -> bool {
        self.local
            .as_ref()
            .is_some_and(|l| l.is_emergency_stopped())
    }

    fn is_device_stopped(&self, device_id: &str) -> bool {
        self.local
            .as_ref()
            .is_some_and(|l| l.is_device_stopped(device_id))
    }

    async fn revoke_device_control(&self, device_id: &str) {
        if let Some(local) = self.local.as_ref() {
            local.revoke_device_control(device_id).await;
        }
    }

    async fn control_lease(&self, device_id: &str) -> Option<super::PhoneControlLease> {
        match self.local.as_ref() {
            Some(local) => local.control_lease(device_id).await,
            None => None,
        }
    }

    fn wait_auths(&self) -> Option<tokio::sync::watch::Receiver<Vec<super::ActivePhoneWaitAuth>>> {
        self.local.as_ref().and_then(|local| local.wait_auths())
    }

    fn note_human_input(
        &self,
        device_id: &str,
        kind: crate::screen::collab::HumanInputKind,
    ) -> bool {
        self.local
            .as_ref()
            .is_some_and(|local| local.note_human_input(device_id, kind))
    }
}

/// The wire method of a cell method, or the refusal of one that never crosses machines. Exhaustive:
/// a new [PhoneMethod] must decide here, and none may produce a fill (INV-4).
pub fn remote_method(method: PhoneMethod) -> Result<RemotePhoneMethod, PhoneError> {
    Ok(match method {
        PhoneMethod::PhoneBind => RemotePhoneMethod::Bind,
        PhoneMethod::PhoneDescribe => RemotePhoneMethod::Describe,
        PhoneMethod::PhoneObserve => RemotePhoneMethod::Observe,
        PhoneMethod::PhoneTap => RemotePhoneMethod::Tap,
        PhoneMethod::PhoneType => RemotePhoneMethod::Type,
        PhoneMethod::PhoneSwipe => RemotePhoneMethod::Swipe,
        PhoneMethod::PhonePress => RemotePhoneMethod::Press,
        PhoneMethod::PhonePressKey => RemotePhoneMethod::PressKey,
        PhoneMethod::PhoneOpenApp => RemotePhoneMethod::OpenApp,
        PhoneMethod::PhoneWaitFor => RemotePhoneMethod::WaitFor,
        PhoneMethod::PhoneWaitGone => RemotePhoneMethod::WaitGone,
        PhoneMethod::PhoneWaitStable => RemotePhoneMethod::WaitStable,
        PhoneMethod::PhoneClaimControl => RemotePhoneMethod::ClaimControl,
        PhoneMethod::PhoneReleaseControl => RemotePhoneMethod::ReleaseControl,
        PhoneMethod::PhoneReleaseHid => RemotePhoneMethod::ReleaseHid,
        PhoneMethod::PhoneEmergencyStop => RemotePhoneMethod::EmergencyStop,
        PhoneMethod::PhoneBatch => RemotePhoneMethod::Batch,
        PhoneMethod::PhoneFillSecret | PhoneMethod::PhoneFillLogin => {
            return Err(PhoneError::not_sent(
                "secret_fill_remote_refused",
                "Secrets are never sent to another machine: phone.fillSecret and phone.fillLogin work only on this machine's phones. Nothing was sent.",
            ));
        }
        PhoneMethod::PhoneWaitAuth => {
            return Err(PhoneError::not_sent(
                "remote_phone_unsupported",
                "phone.waitAuth runs only on the phone's own machine; ask the person there. Nothing was sent.",
            ));
        }
        PhoneMethod::PhoneScrollUntilVisible
        | PhoneMethod::PhonePinch
        | PhoneMethod::PhoneRotate => {
            return Err(PhoneError::not_sent(
                "remote_phone_unsupported",
                "This phone gesture action runs only on the phone's own machine. Nothing was sent.",
            ));
        }
    })
}

/// The owner's cell method for a wire method (exhaustive; the wire has no fill).
fn cell_method(method: RemotePhoneMethod) -> PhoneMethod {
    match method {
        RemotePhoneMethod::Bind => PhoneMethod::PhoneBind,
        RemotePhoneMethod::Describe => PhoneMethod::PhoneDescribe,
        RemotePhoneMethod::Observe => PhoneMethod::PhoneObserve,
        RemotePhoneMethod::Tap => PhoneMethod::PhoneTap,
        RemotePhoneMethod::Type => PhoneMethod::PhoneType,
        RemotePhoneMethod::Swipe => PhoneMethod::PhoneSwipe,
        RemotePhoneMethod::Press => PhoneMethod::PhonePress,
        RemotePhoneMethod::PressKey => PhoneMethod::PhonePressKey,
        RemotePhoneMethod::OpenApp => PhoneMethod::PhoneOpenApp,
        RemotePhoneMethod::WaitFor => PhoneMethod::PhoneWaitFor,
        RemotePhoneMethod::WaitGone => PhoneMethod::PhoneWaitGone,
        RemotePhoneMethod::WaitStable => PhoneMethod::PhoneWaitStable,
        RemotePhoneMethod::ClaimControl => PhoneMethod::PhoneClaimControl,
        RemotePhoneMethod::ReleaseControl => PhoneMethod::PhoneReleaseControl,
        RemotePhoneMethod::ReleaseHid => PhoneMethod::PhoneReleaseHid,
        RemotePhoneMethod::EmergencyStop => PhoneMethod::PhoneEmergencyStop,
        RemotePhoneMethod::Batch => PhoneMethod::PhoneBatch,
    }
}

fn invalid(message: &'static str) -> PhoneError {
    PhoneError::new("invalid_argument", message, Effect::NotSent)
}

fn transport_error(failure: RemotePhoneTransportError, method: RemotePhoneMethod) -> PhoneError {
    let message = match failure.code {
        "remote_outdated" => {
            "That machine runs a GOAT 2 without remote Phone Use; update it. Nothing was sent."
        }
        "brain_fenced" => {
            "This bot no longer holds the Pool's brain; nothing was sent to the other machine."
        }
        "computer_use_emergency_stopped" => {
            "The person's emergency stop is active on this machine; they resume it from the stop banner before input goes to another machine's phone. Nothing was sent."
        }
        "remote_phone_refused" if !failure.sent => {
            "The phone's machine does not let this machine use its phones (a full peer with thread control is needed); nothing was sent."
        }
        "peer_unreachable" if !failure.sent => {
            "The phone's machine did not answer (asleep, offline or its Pen link is down); nothing was sent."
        }
        _ => {
            "The phone's machine did not answer this call in time; observe the phone before acting again."
        }
    };
    let code = if failure.sent {
        "remote_phone_failed"
    } else {
        failure.code
    };
    // Input that may have reached the owner is unknown, never "nothing sent".
    let effect = if !failure.sent {
        Effect::NotSent
    } else if method.is_input() {
        Effect::Unknown
    } else {
        Effect::NotSent
    };
    PhoneError::new(code, message, effect)
        .with_next_step(message)
        .with_raw_code(SafeRefusalCode::parse_or_unknown(failure.code))
}

fn effect_from_wire(effect: RemotePhoneEffect) -> Effect {
    match effect {
        RemotePhoneEffect::NotSent => Effect::NotSent,
        RemotePhoneEffect::Started => Effect::Started,
        RemotePhoneEffect::Unknown => Effect::Unknown,
    }
}

fn effect_to_wire(effect: Effect) -> RemotePhoneEffect {
    match effect {
        Effect::NotSent => RemotePhoneEffect::NotSent,
        Effect::Started => RemotePhoneEffect::Started,
        Effect::Unknown => RemotePhoneEffect::Unknown,
    }
}

/// Most distinct refusal tokens [intern_token] keeps; past the cap a generic code is used.
const INTERN_CAP: usize = 256;

/// A refusal token of another machine (`^[a-z][a-z0-9_]{1,63}$`, so it carries no free text) as a
/// `&'static str`: the screen port's errors take only static texts. Bounded by [INTERN_CAP].
fn intern_token(raw: &str) -> Option<&'static str> {
    static TABLE: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let token = SafeRefusalCode::parse(raw)?;
    let mut table = TABLE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(found) = table.get(token.as_str()) {
        return Some(found);
    }
    if table.len() >= INTERN_CAP {
        return None;
    }
    let leaked: &'static str = Box::leak(token.into_string().into_boxed_str());
    table.insert(leaked);
    Some(leaked)
}

/// This host's own texts for an owner's refusal code: the owner's message never becomes one (it is
/// another machine's text), so the agent reads a fixed text and the code.
fn refusal_text(code: &str) -> (&'static str, Option<&'static str>) {
    match code {
        "live_access_off" => (
            "That machine does not share its devices with other machines (Remote access: Off).",
            Some("Ask the person at that machine to allow remote access to Devices."),
        ),
        "live_access_view_only" => (
            "That machine lets other machines watch its devices but not control them (Remote access: View).",
            Some("Observe only, or ask the person there to allow Control."),
        ),
        "live_access_revoked" => (
            "Remote access to that machine's devices changed during the call.",
            Some("Observe the phone again before acting."),
        ),
        "remote_physical_phone_refused" => (
            "That machine lets other machines use its simulators and emulators only; its owner has not allowed remote agents on physical phones.",
            Some("Pass a simulator or emulator deviceId."),
        ),
        "device_not_found" => (
            "That machine has no such phone booted or connected.",
            Some("Boot a simulator or emulator there, or pass another deviceId."),
        ),
        "skill_disabled" => ("Phone Use is turned off on that machine.", None),
        "device_support_disabled" | "device_agent_access_disabled" => (
            "Agent device access is off on that machine.",
            Some("Ask the person there to turn it on in Settings -> Devices."),
        ),
        "device_paused" | "control_disabled" | "device_control_unapproved" => (
            "That machine has paused this phone or keeps it read-only.",
            Some("Ask the person there to resume or allow control in its Device panel."),
        ),
        "remote_phone_unavailable" => (
            "That machine serves no remote phone calls (update GOAT 2 there).",
            None,
        ),
        "stale_reference" => (
            "The phone binding is no longer valid on that machine.",
            Some("Call screen.phone({ host }) again."),
        ),
        _ => (
            "The phone's machine refused this call; the code names the reason.",
            None,
        ),
    }
}
/// The cell reply for the owner's answer.
fn outcome_reply(outcome: RemotePhoneOutcome) -> Result<PhoneReply, PhoneError> {
    match outcome {
        RemotePhoneOutcome::Ok {
            value,
            effect,
            image,
        } => {
            let effect = effect_from_wire(effect);
            let image = match image {
                None => None,
                Some(image) => Some(image_from_wire(image).ok_or_else(|| {
                    PhoneError::new(
                        "invalid_image",
                        "The other machine returned a screenshot this host cannot read.",
                        effect,
                    )
                })?),
            };
            Ok(PhoneReply {
                value,
                effect,
                image,
            })
        }
        RemotePhoneOutcome::Refused {
            code,
            message: _,
            next_step: _,
            effect,
            raw_code,
            detail,
            recovery_action,
            retry_after_ms,
        } => {
            let code_static = intern_token(&code).unwrap_or("remote_phone_refused");
            let (message, next_step) = refusal_text(code_static);
            let mut error = PhoneError::new(code_static, message, effect_from_wire(effect))
                .with_raw_code(SafeRefusalCode::parse_or_unknown(
                    raw_code.as_deref().unwrap_or(&code),
                ));
            if let Some(step) = next_step {
                error = error.with_next_step(step);
            }
            if let Some(detail) = detail {
                error = error.with_detail(SafeRefusalCode::parse_or_unknown(&detail));
            }
            if let Some(action) = recovery_action.as_deref().and_then(intern_token) {
                error = error.with_recovery_action(action);
            }
            if let Some(ms) = retry_after_ms {
                error = error.with_retry_after_ms(ms);
            }
            Err(error)
        }
    }
}

fn image_from_wire(image: RemotePhoneImage) -> Option<AppImage> {
    let mime_type = APP_IMAGE_MIME_TYPES
        .iter()
        .copied()
        .find(|m| *m == image.mime_type)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image.data.as_bytes())
        .ok()?;
    let image = AppImage {
        image_ref: image.image_ref,
        mime_type,
        bytes,
    };
    image.well_formed().then_some(image)
}

// ------------------------------------------------------------------ Owner side

/// What the owning host knows about its own phones for a remote call.
#[async_trait]
pub trait RemotePhoneOwner: Send + Sync {
    /// The owner's device service's class of `device_id` (its own row; unknown fails closed).
    async fn device_class(&self, device_id: &str) -> RemoteDeviceClass;

    /// The simulator or emulator a remote `bind` without a `deviceId` (`auto`) gets: never a
    /// physical phone. None when none is booted.
    async fn default_virtual_device(&self) -> Option<String>;

    /// This host's Phone Use skill is turned off in its Settings (the cell gate of its own threads).
    fn phone_use_disabled(&self) -> bool;
}

/// Who asks: the Pen-proved peer and its calling thread there.
#[derive(Debug, Clone)]
pub struct RemotePhoneCaller {
    pub node_id: String,
    pub thread_id: ThreadId,
}

impl RemotePhoneCaller {
    /// The calling thread's id is a plain id (`[A-Za-z0-9_.-]`, 1 to 128 bytes), so the owner's lease
    /// owner `screen-cell:peer:<node>:<thread>` can never alias one of the owner's own threads.
    fn valid(&self) -> bool {
        let id = self.thread_id.as_str();
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    }

    /// The thread the owner's engine sees: one per remote caller, so control leases (owner
    /// `screen-cell:<thread>`) never mix with this host's threads or another caller's. No card has it,
    /// so the owner's agent device access host default applies.
    pub fn owner_thread(&self) -> ThreadId {
        ThreadId::new(format!("peer:{}:{}", self.node_id, self.thread_id.as_str()))
    }
}

fn refused(code: &str, message: &str, effect: RemotePhoneEffect) -> RemotePhoneOutcome {
    RemotePhoneOutcome::Refused {
        code: code.to_owned(),
        message: message.to_owned(),
        next_step: None,
        effect,
        raw_code: None,
        detail: None,
        recovery_action: None,
        retry_after_ms: None,
    }
}

/// Why a remote call may not use `class`; None when it may.
fn class_refusal(class: RemoteDeviceClass) -> Option<RemotePhoneOutcome> {
    match class {
        RemoteDeviceClass::Virtual
        | RemoteDeviceClass::Physical {
            remote_allowed: true,
        } => None,
        RemoteDeviceClass::Physical {
            remote_allowed: false,
        } => Some(refused(
            "remote_physical_phone_refused",
            "This machine lets agents on other machines use its simulators and emulators only; its owner has not allowed remote agents on physical phones. Pass a simulator or emulator deviceId.",
            RemotePhoneEffect::NotSent,
        )),
        RemoteDeviceClass::Unknown => Some(refused(
            "device_not_found",
            "This machine's device service does not list that phone; nothing was sent.",
            RemotePhoneEffect::NotSent,
        )),
    }
}

fn live_refusal(reason: &'static str, effect: RemotePhoneEffect) -> RemotePhoneOutcome {
    let message = match reason {
        "live_access_off" => {
            "This machine does not share its devices with other machines (Remote access: Off)."
        }
        "live_access_view_only" => {
            "This machine lets other machines watch its devices but not control them (Remote access: View)."
        }
        _ => "Remote access to this machine's devices changed during the call; observe again.",
    };
    refused(reason, message, effect)
}

/// Runs one remote phone call on the owning host. Order: shape and caller id, this host's live
/// access fence and Phone Use switch, the phone the call acts on (a remote `auto` bind picks a
/// simulator or emulator only) and the physical phone rule for every method, live access
/// (`devices` at the method's level) admitted right before this host's own engine runs (agent
/// device access, pause, read-only and emergency stop), then the ticket again for a read.
pub async fn serve_remote_phone_call(
    engine: &dyn PhoneEngine,
    owner: &dyn RemotePhoneOwner,
    fence: Option<&LiveAccessFence>,
    caller: &RemotePhoneCaller,
    mut request: RemotePhoneRequest,
) -> RemotePhoneOutcome {
    if let Err(bad) = request.validate() {
        return refused(
            bad.reason(),
            "The remote phone request is malformed; nothing was run.",
            RemotePhoneEffect::NotSent,
        );
    }
    if !caller.valid() {
        return refused(
            "remote_phone_bad_caller",
            "The calling thread id is not a plain id; nothing was run.",
            RemotePhoneEffect::NotSent,
        );
    }
    let Some(fence) = fence else {
        return refused(
            "remote_phone_unavailable",
            "This machine does not enforce remote live access, so it serves no remote phone calls.",
            RemotePhoneEffect::NotSent,
        );
    };
    if owner.phone_use_disabled() {
        return refused(
            "skill_disabled",
            "Phone Use is turned off on this machine.",
            RemotePhoneEffect::NotSent,
        );
    }
    let method = request.method;
    // An early answer with the accurate reason; the call is admitted again right before the engine.
    if let Some(need) = method.need()
        && let Err(denied) = fence.admit(LiveAccessSurface::Devices, need)
    {
        return live_refusal(denied.reason(), RemotePhoneEffect::NotSent);
    }
    let thread = caller.owner_thread();
    let own_lease_owner = format!("screen-cell:{}", thread.as_str());
    // The phone this call acts on, decided before the engine runs: a bind's own choice (`auto` is a
    // simulator or emulator only), else the bound device.
    let target = if method == RemotePhoneMethod::Bind {
        match request
            .args
            .get("deviceId")
            .and_then(Value::as_str)
            .map(str::trim)
        {
            Some(id) if !id.is_empty() && id != "auto" => Some(id.to_owned()),
            _ => {
                let Some(id) = owner.default_virtual_device().await else {
                    return refused(
                        "device_not_found",
                        "No iOS Simulator or Android emulator is booted on this machine; boot one or pass its deviceId.",
                        RemotePhoneEffect::NotSent,
                    );
                };
                request.args.insert("deviceId".into(), json!(id));
                Some(id)
            }
        }
    } else {
        request.device_id.clone()
    };
    // Every method, stops included: a physical phone the owner has not opened to remote agents is
    // neither driven, nor stopped, nor read from another machine.
    if let Some(device_id) = target.as_deref()
        && let Some(refusal) = class_refusal(owner.device_class(device_id).await)
    {
        return refusal;
    }
    // Input runs only under this caller's own control lease (phone.claimControl() on that phone),
    // with that lease's epoch: never another holder's lease, a replayed or guessed epoch, or the
    // current epoch adopted for a caller that holds none.
    let mut control_epoch = request.control_epoch;
    if needs_own_lease(method) {
        let lease = match target.as_deref() {
            Some(device_id) => engine.control_lease(device_id).await,
            None => None,
        };
        match lease {
            Some(lease)
                if lease.control_epoch > 0
                    && lease.owner.as_deref() == Some(own_lease_owner.as_str()) =>
            {
                control_epoch = Some(lease.control_epoch);
            }
            _ => {
                return refused(
                    "control_not_held",
                    "Take control of this phone first: call phone.claimControl() on it.",
                    RemotePhoneEffect::NotSent,
                );
            }
        }
    }
    // Admitted right before the engine runs (no await in between), so a lowering that happened
    // during the checks above refuses the call with nothing sent.
    let ticket = match method.need() {
        Some(need) => match fence.admit(LiveAccessSurface::Devices, need) {
            Ok(ticket) => Some(ticket),
            Err(denied) => return live_refusal(denied.reason(), RemotePhoneEffect::NotSent),
        },
        None => None,
    };
    let timeout = std::time::Duration::from_millis(u64::from(request.timeout_ms));
    let ctx = PhoneCallCtx {
        thread,
        run_id: RunId::new(format!("remote-phone:{}", caller.node_id)),
        turn_id: "remote-phone".into(),
        cell_id: "remote-phone".into(),
        call_id: 0,
        binding: request.device_id.clone().map(|device_id| PhoneBinding {
            device_id,
            control_epoch,
            host: None,
        }),
        target_ref: None,
        limits: AppLimits {
            tree_bytes: request.tree_bytes,
            return_bytes: request.return_bytes,
            image_bytes: request.image_bytes,
        },
        deadline: tokio::time::Instant::now() + timeout,
        // INV-4: a remote call never sees a secret store.
        secret_requests: None,
        cursor_batch_hook: None,
    };
    let args = Value::Object(request.args);
    let result = engine.call(ctx, cell_method(method), args).await;
    let mut reply = match result {
        Ok(reply) => reply,
        Err(error) => return error_to_wire(&error),
    };
    if method == RemotePhoneMethod::Bind {
        // The engine may resolve an alias (an AVD name) to another id: check what it bound too.
        let bound = reply.value.get("deviceId").and_then(Value::as_str);
        let class = match bound {
            Some(id) => owner.device_class(id).await,
            None => RemoteDeviceClass::Unknown,
        };
        if let Some(refusal) = class_refusal(class) {
            return refusal;
        }
    }
    strip_foreign_leases(&mut reply.value, &own_lease_owner);
    // A picture or reading taken while access was lowered is dropped. Input the engine already
    // started is reported as it is (it may have landed); the next call is refused.
    if let Some(ticket) = ticket.as_ref()
        && let Err(denied) = ticket.check()
        && !method.is_input()
    {
        return live_refusal(denied.reason(), RemotePhoneEffect::NotSent);
    }
    let image = reply.image.take().map(|image| RemotePhoneImage {
        image_ref: image.image_ref,
        mime_type: image.mime_type.to_owned(),
        data: base64::engine::general_purpose::STANDARD.encode(&image.bytes),
    });
    RemotePhoneOutcome::Ok {
        value: reply.value,
        effect: effect_to_wire(reply.effect),
        image,
    }
}

/// Input that the phone engine guards by an epoch alone: a remote caller must hold the lease.
fn needs_own_lease(method: RemotePhoneMethod) -> bool {
    matches!(
        method,
        RemotePhoneMethod::Tap
            | RemotePhoneMethod::Type
            | RemotePhoneMethod::Swipe
            | RemotePhoneMethod::Press
            | RemotePhoneMethod::PressKey
            | RemotePhoneMethod::OpenApp
            | RemotePhoneMethod::Batch
    )
}

/// Drops another holder's lease owner and epoch from an answer (`bind`'s `control`, `describe`'s
/// `locks`), so a remote caller never learns an epoch it could replay.
fn strip_foreign_leases(value: &mut Value, own_owner: &str) {
    let strip = |entry: &mut Value| {
        if let Some(obj) = entry.as_object_mut()
            && obj.get("owner").and_then(Value::as_str) != Some(own_owner)
        {
            obj.remove("owner");
            obj.remove("controlEpoch");
            obj.remove("control_epoch");
        }
    };
    if let Some(control) = value.get_mut("control") {
        strip(control);
    }
    match value.get_mut("locks") {
        Some(Value::Array(items)) => items.iter_mut().for_each(strip),
        Some(Value::Object(map)) => map.values_mut().for_each(strip),
        _ => {}
    }
}

fn error_to_wire(error: &PhoneError) -> RemotePhoneOutcome {
    RemotePhoneOutcome::Refused {
        code: error.code().to_owned(),
        message: error.message().to_owned(),
        next_step: error.next_step().map(str::to_owned),
        effect: effect_to_wire(error.effect()),
        raw_code: error.raw_code().map(|c| c.as_str().to_owned()),
        detail: error.detail().map(|c| c.as_str().to_owned()),
        recovery_action: error.recovery_action().map(str::to_owned),
        retry_after_ms: error.retry_after_ms(),
    }
}

#[cfg(test)]
#[path = "phone_remote_tests.rs"]
mod tests;
