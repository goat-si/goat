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
    RemotePhoneInvalid, RemotePhoneMethod, RemotePhoneOutcome, RemotePhoneRequest,
    SKIP_UNCHANGED_KEYS,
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
        // An owner older than skipUnchanged refuses the call for naming it, before running anything.
        // It is only a wish for less data, so ask again without it.
        let mut plain_args = request.args.clone();
        let plain = drop_skip_unchanged(&mut plain_args).then(|| RemotePhoneRequest {
            args: plain_args,
            ..request.clone()
        });
        let mut outcome = transport
            .call(peer, &ctx.thread, request, ctx.deadline)
            .await
            .map_err(|failure| transport_error(failure, remote))?;
        if let (Some(plain), RemotePhoneOutcome::Refused { code, effect, .. }) = (plain, &outcome)
            && code == RemotePhoneInvalid::UnknownArg.reason()
            && *effect == RemotePhoneEffect::NotSent
        {
            outcome = transport
                .call(peer, &ctx.thread, plain, ctx.deadline)
                .await
                .map_err(|failure| transport_error(failure, remote))?;
        }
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

/// Takes the skipUnchanged wish out of a call and out of the steps of a batch. True when there was one.
fn drop_skip_unchanged(args: &mut serde_json::Map<String, Value>) -> bool {
    let mut found = false;
    for key in SKIP_UNCHANGED_KEYS {
        found |= args.remove(key).is_some();
    }
    let steps = args.get_mut("steps").and_then(Value::as_array_mut);
    for step in steps.into_iter().flatten() {
        if let Some(step) = step.get_mut("args").and_then(Value::as_object_mut) {
            found |= drop_skip_unchanged(step);
        }
    }
    found
}

#[async_trait]
impl PhoneEngine for RoutingPhoneEngine {
    fn finish_run(&self, run_id: &str) {
        if let Some(local) = self.local.as_ref() {
            local.finish_run(run_id);
        }
    }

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
        if let Some(refusal) = crate::screen::phone_port::fence_refusal(&ctx.thread) {
            return Err(refusal);
        }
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

    fn attach_state_change_notifier(&self, notifier: Arc<dyn Fn() + Send + Sync>) {
        if let Some(local) = self.local.as_ref() {
            local.attach_state_change_notifier(notifier);
        }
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

    async fn follow_device_resume(&self, device_id: &str) {
        if let Some(local) = self.local.as_ref() {
            local.follow_device_resume(device_id).await;
        }
    }

    async fn stop_for_device_support_off(&self) -> Value {
        match self.local.as_ref() {
            Some(local) => local.stop_for_device_support_off().await,
            None => json!({ "privacyCurtainActive": false, "devices": [] }),
        }
    }

    async fn resume_after_device_support_on(&self) {
        if let Some(local) = self.local.as_ref() {
            local.resume_after_device_support_on().await;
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

    fn pause_source(&self, device_id: &str) -> Option<&'static str> {
        self.local.as_ref().and_then(|l| l.pause_source(device_id))
    }

    async fn recover_transition_pause(&self, device_id: &str, may_start: bool) -> bool {
        match self.local.as_ref() {
            Some(local) => local.recover_transition_pause(device_id, may_start).await,
            None => false,
        }
    }

    async fn clear_ephemeral_pause(&self, device_id: &str) {
        if let Some(local) = self.local.as_ref() {
            local.clear_ephemeral_pause(device_id).await;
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

    fn companion_registrar(&self) -> Option<Arc<dyn goat2_phone::CompanionDriverRegistrar>> {
        self.local
            .as_ref()
            .and_then(|local| local.companion_registrar())
    }

    fn attach_device_tools(&self, tools: Arc<dyn goat2_phone::PhoneDeviceTools>) {
        if let Some(local) = self.local.as_ref() {
            local.attach_device_tools(tools);
        }
    }

    async fn admit_companion_control(
        &self,
        device_id: &str,
        thread_id: &str,
    ) -> Result<u64, &'static str> {
        match self.local.as_ref() {
            Some(local) => local.admit_companion_control(device_id, thread_id).await,
            None => Err("phone_engine_unavailable"),
        }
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
        PhoneMethod::PhoneListApps => RemotePhoneMethod::ListApps,
        PhoneMethod::PhoneAssert => RemotePhoneMethod::Assert,
        PhoneMethod::PhoneSyslog => RemotePhoneMethod::Syslog,
        PhoneMethod::PhoneDnd => RemotePhoneMethod::Dnd,
        PhoneMethod::PhoneVoiceover => RemotePhoneMethod::Voiceover,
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
        // Both give out or take a file of the phone's own machine, which this one cannot open.
        PhoneMethod::PhoneRecord | PhoneMethod::PhoneFiles => {
            return Err(PhoneError::not_sent(
                "remote_phone_unsupported",
                "phone.record and phone.files work with files of the phone's own machine; run them there. Nothing was sent.",
            ));
        }
        PhoneMethod::PhoneOpenUrl | PhoneMethod::PhoneClipboard => {
            return Err(PhoneError::not_sent(
                "remote_phone_unsupported",
                "phone.openUrl and phone.clipboard run only on the phone's own machine. Nothing was sent.",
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
        RemotePhoneMethod::ListApps => PhoneMethod::PhoneListApps,
        RemotePhoneMethod::Assert => PhoneMethod::PhoneAssert,
        RemotePhoneMethod::Syslog => PhoneMethod::PhoneSyslog,
        RemotePhoneMethod::Dnd => PhoneMethod::PhoneDnd,
        RemotePhoneMethod::Voiceover => PhoneMethod::PhoneVoiceover,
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
        "remote_phone_refused"
            if !failure.sent
                && matches!(
                    method,
                    RemotePhoneMethod::ListApps
                        | RemotePhoneMethod::Assert
                        | RemotePhoneMethod::Syslog
                        | RemotePhoneMethod::Dnd
                        | RemotePhoneMethod::Voiceover
                ) =>
        {
            "The phone's machine runs an older GOAT 2 without this call, or does not let this machine use its phones; nothing was sent."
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
        "device_unauthorized" => (
            "That phone has not allowed USB debugging for the machine it is attached to.",
            Some(
                "Ask the person there to unlock the phone and accept the \"Allow USB debugging\" prompt.",
            ),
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
        "ambiguous_app" => (
            "Several apps on that phone match the name.",
            Some("Call phone.listApps({ query }) on that phone and pass one bundleId."),
        ),
        "app_not_found" => (
            "No app on that phone has the name or bundle ID.",
            Some("Call phone.listApps({ query }) on that phone and pass one bundleId."),
        ),
        "assertion_failed" => (
            "phone.assert failed on that phone; detail names the condition.",
            Some("Call phone.observe() to see the current screen before acting."),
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
#[path = "phone_remote_owner.rs"]
mod owner;
use owner::outcome_reply;
pub use owner::{RemotePhoneCaller, RemotePhoneOwner, serve_remote_phone_call};

#[cfg(test)]
#[path = "phone_remote_tests.rs"]
mod tests;
