//! `screen.app({ host })`: the calling machine's side of remote desktop app automation over Pen 2.
//!
//! [RoutingAppEngine] wraps this machine's own [AppEngine]. A call whose arguments name `host`, or
//! whose bound target was bound on another machine, goes to that machine as one typed
//! [RemoteAppCommand] through a [RemoteAppTransport]; every other call reaches the local engine
//! unchanged. A remote window is bound locally under a synthetic negative pid (a real process never
//! has one), so the dispatcher keeps minting and checking targetRefs exactly as for local apps and the
//! frozen [super::app_port] stays as it is.
//!
//! The owning machine enforces its policy (full-peer trust, computer use on, `remoteLiveAccess.desktop`).
//! This side refuses any command naming a secret before it is sent (INV-4) and shows only its own
//! fixed texts for a remote refusal: no runtime text from the wire reaches the cell or the logs.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::{
    RemoteAppBinding, RemoteAppCommand, RemoteAppEffect, RemoteAppOutcome, RemoteAppRefusal,
    ThreadId, remote_app_carries_secret, remote_app_codes,
};
use serde_json::Value;

use super::app_port::{
    APP_IMAGE_MIME_TYPES, AppAvailabilityDiagnostic, AppBinding, AppCallCtx, AppEngine, AppError,
    AppImage, AppMethod, AppReadiness, AppReply, CuaActivityState, Effect, SafeRefusalCode,
    TurnEndReason,
};

/// Why a command did not get an answer from the other machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteAppSendError {
    /// No stream opened (offline, unknown, not bound): nothing was sent.
    Unreachable,
    /// The other machine runs a GOAT 2 without [goat2_contracts::REMOTE_APP_CAPABILITY]: nothing was sent.
    Outdated,
    /// The command was sent and no answer came back: it may have run.
    Lost,
}

/// Sends one [RemoteAppCommand] to the machine named `host` (a device id or machine name) and waits
/// for its outcome until `deadline`.
#[async_trait]
pub trait RemoteAppTransport: Send + Sync {
    async fn send(
        &self,
        host: &str,
        command: RemoteAppCommand,
        deadline: tokio::time::Instant,
    ) -> Result<RemoteAppOutcome, RemoteAppSendError>;
}

/// The most remote windows remembered at once; the oldest is forgotten first.
const MAX_ROUTES: usize = 4096;

#[derive(Debug, Clone)]
struct Route {
    host: String,
    pid: i64,
}

/// This machine's [AppEngine] plus routing of `host` calls to other machines.
pub struct RoutingAppEngine {
    local: Arc<dyn AppEngine>,
    transport: Arc<dyn RemoteAppTransport>,
    /// Synthetic (negative) pid -> the machine and its real pid.
    routes: Mutex<BTreeMap<i64, Route>>,
    next: AtomicI64,
}

impl RoutingAppEngine {
    pub fn new(local: Arc<dyn AppEngine>, transport: Arc<dyn RemoteAppTransport>) -> Self {
        Self {
            local,
            transport,
            routes: Mutex::new(BTreeMap::new()),
            next: AtomicI64::new(-1),
        }
    }

    fn route(&self, binding: Option<&AppBinding>) -> Option<Route> {
        let pid = binding.map(|b| b.pid).filter(|pid| *pid < 0)?;
        self.routes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&pid)
            .cloned()
    }

    fn remember(&self, host: &str, pid: i64) -> i64 {
        let synthetic = self.next.fetch_sub(1, Ordering::Relaxed);
        let mut routes = self.routes.lock().unwrap_or_else(|p| p.into_inner());
        routes.insert(
            synthetic,
            Route {
                host: host.to_owned(),
                pid,
            },
        );
        while routes.len() > MAX_ROUTES {
            // Synthetic pids count down, so the oldest is the largest.
            let Some(oldest) = routes.keys().next_back().copied() else {
                break;
            };
            routes.remove(&oldest);
        }
        synthetic
    }

    /// Whether this call goes to another machine; `Err` refuses it unsent.
    fn remote_target(
        &self,
        ctx: &AppCallCtx,
        method: AppMethod,
        args: &Value,
    ) -> Result<Option<Route>, Box<AppError>> {
        let named = match args.get("host") {
            None | Some(Value::Null) => None,
            Some(Value::String(host)) if !host.trim().is_empty() && host.len() <= 256 => {
                Some(host.trim().to_owned())
            }
            Some(_) => {
                return Err(Box::new(AppError::new(
                    "invalid_argument",
                    "host must name another machine (its name or device id); nothing was sent.",
                    Effect::NotSent,
                )));
            }
        };
        if let Some(route) = self.route(ctx.binding.as_ref()) {
            if named.as_deref().is_some_and(|host| host != route.host) {
                return Err(Box::new(AppError::new(
                    "invalid_argument",
                    "This app target was bound on another machine than host names; nothing was sent.",
                    Effect::NotSent,
                )));
            }
            return Ok(Some(route));
        }
        if ctx.binding.as_ref().is_some_and(|b| b.pid < 0) {
            return Err(Box::new(AppError::new(
                "stale_reference",
                "The remote app target is no longer known here; bind it again with screen.app({ host }).",
                Effect::NotSent,
            )));
        }
        let Some(host) = named else { return Ok(None) };
        if ctx.binding.is_some() || !is_targetless(method) {
            return Err(Box::new(AppError::new(
                "invalid_argument",
                "host is taken only by screen.app, discovery and launch; later calls use the bound app. Nothing was sent.",
                Effect::NotSent,
            )));
        }
        Ok(Some(Route { host, pid: 0 }))
    }

    async fn call_remote(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        mut args: Value,
        route: Route,
    ) -> Result<AppReply, AppError> {
        if let Some(object) = args.as_object_mut() {
            object.remove("host");
        }
        // INV-4: no secret, secret reference or credential fill ever leaves this machine.
        if matches!(method, AppMethod::FillSecret | AppMethod::FillLogin)
            || remote_app_carries_secret(&args)
            || ctx
                .target_ref
                .as_ref()
                .is_some_and(remote_app_carries_secret)
        {
            return Err(refusal_error(&RemoteAppRefusal::not_sent(
                remote_app_codes::SECRET_REFUSED,
            )));
        }
        // A mention names an app the person picked on this machine; the other one cannot resolve it.
        if args.get("mentionId").is_some() || args.get("mention_id").is_some() {
            return Err(AppError::new(
                "unsupported",
                "Mentions name apps on this machine; pass bundleId or windowId with host. Nothing was sent.",
                Effect::NotSent,
            ));
        }
        let binding = ctx.binding.map(|b| RemoteAppBinding {
            pid: route.pid,
            window_id: b.window_id,
        });
        let now = tokio::time::Instant::now();
        let binds = matches!(method, AppMethod::BindApp)
            || (matches!(method, AppMethod::LaunchApp) && args["bind"] == true);
        let command = RemoteAppCommand {
            caller_thread_id: ctx.thread.clone(),
            run_id: ctx.run_id.as_str().to_owned(),
            turn_id: ctx.turn_id.clone(),
            method: method.wire_name().to_owned(),
            args,
            binding,
            target_ref: ctx.target_ref.clone(),
            tree_bytes: ctx.limits.tree_bytes,
            return_bytes: ctx.limits.return_bytes,
            image_bytes: ctx.limits.image_bytes,
            timeout_ms: u64::try_from(ctx.deadline.saturating_duration_since(now).as_millis())
                .unwrap_or(u64::MAX),
        };
        let reply = match self
            .transport
            .send(&route.host, command, ctx.deadline)
            .await
        {
            Ok(RemoteAppOutcome::Reply(reply)) => reply,
            Ok(RemoteAppOutcome::Refused(refusal)) => return Err(refusal_error(&refusal)),
            Err(RemoteAppSendError::Unreachable) => {
                return Err(AppError::new(
                    "peer_unreachable",
                    "The other machine did not answer; nothing was sent.",
                    Effect::NotSent,
                ));
            }
            Err(RemoteAppSendError::Outdated) => {
                return Err(AppError::new(
                    "remote_outdated",
                    "Update GOAT 2 on the other machine to drive its apps from here; nothing was sent.",
                    Effect::NotSent,
                ));
            }
            Err(RemoteAppSendError::Lost) => {
                let effect = if method.is_effecting() {
                    Effect::Unknown
                } else {
                    Effect::NotSent
                };
                return Err(AppError::new(
                    "remote_unknown_outcome",
                    "The other machine stopped answering during the call; check the app before trying again.",
                    effect,
                ));
            }
        };
        let effect = effect_of(reply.effect);
        let mut value = reply.value;
        let image = match reply.image {
            None => None,
            Some(image) => {
                let mime = APP_IMAGE_MIME_TYPES
                    .iter()
                    .copied()
                    .find(|m| *m == image.mime_type);
                let bytes = base64::engine::general_purpose::STANDARD.decode(image.data.as_bytes());
                match (mime, bytes) {
                    (Some(mime_type), Ok(bytes)) => Some(AppImage {
                        image_ref: image.image_ref,
                        mime_type,
                        bytes,
                    }),
                    _ => {
                        return Err(AppError::new(
                            "invalid_image",
                            "The other machine returned an image this machine cannot read.",
                            effect,
                        ));
                    }
                }
            }
        };
        if binds {
            self.rebind(&mut value, &route.host, effect)
                .map_err(|error| *error)?;
        }
        Ok(AppReply {
            value,
            effect,
            image,
        })
    }

    /// Replaces the remote pid of a bind reply with a synthetic one routed to `host`.
    fn rebind(&self, value: &mut Value, host: &str, effect: Effect) -> Result<(), Box<AppError>> {
        let nested = value.get("binding").is_some_and(Value::is_object);
        let slot = if nested {
            value.get_mut("binding")
        } else {
            Some(&mut *value)
        };
        let invalid = || {
            Box::new(AppError::new(
                "invalid_binding",
                "The other machine returned an invalid binding.",
                effect,
            ))
        };
        let Some(slot) = slot else {
            return Err(invalid());
        };
        let remote = serde_json::from_value::<AppBinding>(slot.clone()).map_err(|_| invalid())?;
        let Some(object) = slot.as_object_mut().filter(|_| remote.pid > 0) else {
            return Err(invalid());
        };
        let synthetic = self.remember(host, remote.pid);
        object.insert("pid".into(), Value::from(synthetic));
        if let Some(object) = value.as_object_mut() {
            object.insert("host".into(), Value::String(host.to_owned()));
        }
        Ok(())
    }

    fn is_remote_call(&self, ctx: &AppCallCtx, args: &Value) -> bool {
        args.get("host").is_some() || ctx.binding.is_some_and(|b| b.pid < 0)
    }
}

fn is_targetless(method: AppMethod) -> bool {
    matches!(
        method,
        AppMethod::ListApps
            | AppMethod::ListWindows
            | AppMethod::ListMenuBarExtras
            | AppMethod::BindApp
            | AppMethod::LaunchApp
    )
}

fn effect_of(effect: RemoteAppEffect) -> Effect {
    match effect {
        RemoteAppEffect::NotSent => Effect::NotSent,
        RemoteAppEffect::Started => Effect::Started,
        RemoteAppEffect::Unknown => Effect::Unknown,
    }
}

/// Remote refusal codes this machine names with its own fixed text.
const KNOWN_REFUSALS: &[(&str, &str)] = &[
    (
        remote_app_codes::SECRET_REFUSED,
        "Secrets never travel to another machine; nothing was sent.",
    ),
    (
        remote_app_codes::NOT_ALLOWED,
        "The other machine does not trust this one to control its desktop.",
    ),
    (
        remote_app_codes::COMPUTER_USE_DISABLED,
        "Computer use is turned off on the other machine.",
    ),
    (
        remote_app_codes::UNAVAILABLE,
        "The other machine has no desktop app automation.",
    ),
    (
        remote_app_codes::INVALID,
        "The other machine refused the call as invalid.",
    ),
    (
        "live_access_off",
        "The other machine does not share its desktop with other devices.",
    ),
    (
        "live_access_view_only",
        "The other machine lets other devices watch its desktop but not control it.",
    ),
    (
        "live_access_revoked",
        "Live access on the other machine changed during the call; nothing more was sent.",
    ),
    (
        "stale_reference",
        "The app target on the other machine is no longer valid.",
    ),
    (
        "target_missing",
        "The other machine did not find that app or window.",
    ),
    (
        "target_ambiguous",
        "The other machine found more than one match; name the window.",
    ),
    ("window_gone", "The window on the other machine is gone."),
    (
        "unsupported",
        "The other machine's desktop engine does not support this call.",
    ),
    (
        "invalid_argument",
        "The other machine refused the call's arguments.",
    ),
    ("timeout", "The call on the other machine ran out of time."),
    (
        "computer_use_permission_missing",
        "The other machine lacks the computer use permission.",
    ),
    (
        "computer_use_identity_unverified",
        "The other machine's computer use helper is not verified.",
    ),
    (
        "computer_use_bundle_unlinked",
        "GOAT 2 on the other machine was updated or moved on disk while running. Quit and reopen it to restore Computer Use permissions.",
    ),
    (
        "computer_use_helper_unreachable",
        "The other machine's computer use helper is not running.",
    ),
    (
        "computer_use_emergency_stopped",
        "Computer use on the other machine is emergency stopped.",
    ),
    (
        "screen_paused",
        "The person on the other machine is using it; computer use is paused there.",
    ),
    (
        "run_ended",
        "The other machine ended this call's run; bind the app again.",
    ),
];

/// [fence_refusal] for every call of a batch, when it applies.
pub fn fence_refusals(calls: &[(AppCallCtx, AppMethod, Value)]) -> Option<Vec<(u64, AppError)>> {
    let refused = |(ctx, _, _): &(AppCallCtx, AppMethod, Value)| {
        fence_refusal(&ctx.thread).map(|refusal| (ctx.call_id, refusal))
    };
    let refused: Vec<_> = calls.iter().filter_map(refused).collect();
    (!refused.is_empty()).then_some(refused)
}

/// The local, fixed-text error for a remote refusal. An unknown code is kept only as a checked token.
pub fn refusal_error(refusal: &RemoteAppRefusal) -> AppError {
    let effect = effect_of(refusal.effect);
    let mut error = match KNOWN_REFUSALS
        .iter()
        .find(|(code, _)| *code == refusal.code)
    {
        Some((code, message)) => AppError::new(code, message, effect),
        None => AppError::new(
            "remote_app_refused",
            "The app on the other machine refused this call.",
            effect,
        )
        .with_raw_code(SafeRefusalCode::parse_or_unknown(&refusal.code)),
    };
    if let Some(raw) = refusal.raw_code.as_deref().and_then(SafeRefusalCode::parse) {
        error = error.with_detail(raw);
    }
    if let Some(ms) = refusal.retry_after_ms {
        error = error.with_retry_after_ms(ms.min(60_000));
    }
    error
}

/// Why an agent behind the Vault fence uses no desktop app, here or on another machine. An app of the person runs without the
/// fence, and a terminal or an editor would open or run anything for the agent.
pub fn fence_refusal(thread: &ThreadId) -> Option<AppError> {
    goat2_engine_api::vault_fence::is_fenced(thread.as_str()).then(|| {
        AppError::new(
            "vault_fence",
            "This agent runs behind the Vault fence, so it cannot use desktop apps. Nothing was sent.",
            Effect::NotSent,
        )
    })
}

#[async_trait]
impl AppEngine for RoutingAppEngine {
    async fn readiness(&self, thread: &ThreadId) -> AppReadiness {
        self.local.readiness(thread).await
    }

    async fn is_plan_mode(&self, thread: &ThreadId) -> bool {
        self.local.is_plan_mode(thread).await
    }

    async fn call(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError> {
        if let Some(refusal) = fence_refusal(&ctx.thread) {
            return Err(refusal);
        }
        match self
            .remote_target(&ctx, method, &args)
            .map_err(|error| *error)?
        {
            Some(route) => self.call_remote(ctx, method, args, route).await,
            None => self.local.call(ctx, method, args).await,
        }
    }

    async fn note_cell_shown(&self, thread: &ThreadId, value: &Value) {
        self.local.note_cell_shown(thread, value).await;
    }

    async fn preflight_batch(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<(u64, AppError)>> {
        let fenced = fence_refusals(calls);
        if fenced.is_some() {
            return fenced;
        }
        let mut refused = Vec::new();
        let mut local = Vec::new();
        for (ctx, method, args) in calls {
            match self.remote_target(ctx, *method, args) {
                // Local only: the other machine answers one app call at a time, so nothing there can
                // check all steps before the first one, which is what app.batch promises.
                Ok(Some(_)) if super::app_port::is_step_batch(args) => {
                    refused.push((
                        ctx.call_id,
                        AppError::new(
                            "unsupported",
                            "app.batch does not run on another machine's apps; nothing was sent.",
                            Effect::NotSent,
                        )
                        .with_next_step("Send the steps as single calls, or start them together with Promise.all."),
                    ));
                }
                Ok(Some(_)) => {
                    if remote_app_carries_secret(args)
                        || ctx
                            .target_ref
                            .as_ref()
                            .is_some_and(remote_app_carries_secret)
                    {
                        refused.push((
                            ctx.call_id,
                            refusal_error(&RemoteAppRefusal::not_sent(
                                remote_app_codes::SECRET_REFUSED,
                            )),
                        ));
                    }
                }
                Ok(None) => local.push((ctx.clone(), *method, args.clone())),
                Err(error) => refused.push((ctx.call_id, *error)),
            }
        }
        if !refused.is_empty() {
            return Some(refused);
        }
        if local.is_empty() {
            // Every member runs on another machine, which checks each one as it runs.
            return None;
        }
        // The local members keep this machine's atomic preflight; remote ones never reach it.
        if local.len() == calls.len() {
            return self.local.preflight_batch(calls).await;
        }
        self.local.preflight_batch(&local).await
    }

    async fn call_action_batch(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<Result<AppReply, AppError>>> {
        if calls
            .iter()
            .any(|(ctx, _, args)| self.is_remote_call(ctx, args))
        {
            return None;
        }
        self.local.call_action_batch(calls).await
    }

    async fn settle_action_batch(&self, ctx: &AppCallCtx) -> Option<Value> {
        if self.is_remote_call(ctx, &Value::Null) {
            return None;
        }
        self.local.settle_action_batch(ctx).await
    }

    async fn emergency_stop_all(&self, reason: &str) -> Vec<ThreadId> {
        self.local.emergency_stop_all(reason).await
    }

    async fn resume_emergency_stop(&self) -> bool {
        self.local.resume_emergency_stop().await
    }

    async fn availability_diagnostic(&self, thread: &ThreadId) -> AppAvailabilityDiagnostic {
        self.local.availability_diagnostic(thread).await
    }

    async fn availability_snapshot(&self, thread: &ThreadId) -> AppAvailabilityDiagnostic {
        self.local.availability_snapshot(thread).await
    }

    async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        self.local.set_agent_cursor_enabled(enabled).await
    }

    fn host_cursor_allowed(&self) -> bool {
        self.local.host_cursor_allowed()
    }

    fn effective_cursor_enabled(&self) -> bool {
        self.local.effective_cursor_enabled()
    }

    fn control_state(&self) -> goat2_contracts::ComputerUseControlState {
        self.local.control_state()
    }

    fn set_control_state_observer(
        &self,
        observer: Arc<dyn Fn(goat2_contracts::ComputerUseControlState) + Send + Sync>,
    ) {
        self.local.set_control_state_observer(observer);
    }

    fn set_cursor_phases(&self, phases: crate::cursor::ScreenCursorPhases) {
        self.local.set_cursor_phases(phases);
    }

    fn attach_cursor_hub(
        self: Arc<Self>,
        hub: &Arc<crate::cursor::CursorHub>,
        phases: crate::cursor::ScreenCursorPhases,
    ) {
        self.local.clone().attach_cursor_hub(hub, phases);
    }

    fn clear_thread_cursors(&self, thread_id: &str) {
        self.local.clear_thread_cursors(thread_id);
    }

    fn finish_cursor_run(&self, run_id: &str) {
        self.local.finish_cursor_run(run_id);
    }

    async fn on_session_lock(&self, locked: bool, reasons: &[String]) {
        self.local.on_session_lock(locked, reasons).await;
    }

    fn invalidate_readiness(&self) {
        self.local.invalidate_readiness();
    }

    fn cua_activity_state(&self) -> CuaActivityState {
        self.local.cua_activity_state()
    }

    fn watch_cua_activity(&self) -> Option<tokio::sync::watch::Receiver<CuaActivityState>> {
        self.local.watch_cua_activity()
    }

    fn update_escape_tap_available(&self, available: bool) {
        self.local.update_escape_tap_available(available);
    }

    async fn on_turn_ended(&self, session_key: &str, turn_rank: u64, reason: TurnEndReason) {
        self.local
            .on_turn_ended(session_key, turn_rank, reason)
            .await;
    }

    async fn begin_cell_clipboard_copy(&self, thread: &ThreadId, cell_id: &str) -> Option<i64> {
        self.local.begin_cell_clipboard_copy(thread, cell_id).await
    }

    async fn finish_cell_clipboard_copy(
        &self,
        thread: &ThreadId,
        cell_id: &str,
        before: Option<i64>,
        succeeded: bool,
    ) {
        self.local
            .finish_cell_clipboard_copy(thread, cell_id, before, succeeded)
            .await;
    }

    async fn cell_owns_clipboard(&self, thread: &ThreadId, cell_id: &str) -> bool {
        self.local.cell_owns_clipboard(thread, cell_id).await
    }
}

#[cfg(test)]
#[path = "remote_app_tests.rs"]
mod tests;
