//! `agent-iphone` daemon UDS methods behind [`NativeRustIosBackend`]: physical lock state,
//! keep-awake, wait_auth handoff, app list, Wi-Fi pairing, SpringBoard icons and video stop.
//!
//! Every call carries its own bound: on alpha.2 hardware `lock_state` was seen not answering for
//! over a minute, and an unanswered lock query must read as "not known unlocked", never stall.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use goat2_phone::{CommandTarget, CommandVerdict, LockStateReport, PhoneCommand, UdsError};
use serde_json::{Value, json};

use super::native_backend::{NativeRustIosBackend, native_unavailable};
use super::native_backend_map::{foreground_from_detail, map_receipt_error};
use super::{
    ForegroundState, InstalledAppInfo, PairWifiResult, PhysicalIosError, SidecarWsEndpoint,
    SpringBoardIconState, WaitAuthOptions, WaitAuthResult, WaitStableOptions, WaitStableResult,
    validate_lan_wifi_host, validate_udid,
};

/// Default bound for one daemon UDS request.
pub(crate) const UDS_CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound for the physical lock-state query on the request path.
pub(crate) const LOCK_STATE_TIMEOUT: Duration = Duration::from_secs(3);
/// Poll interval while waiting for a human to authenticate on the device.
pub(crate) const WAIT_AUTH_POLL: Duration = Duration::from_millis(500);
const WAIT_AUTH_REASON: &str = "Authentication required on device";
/// Poll interval while waiting for the screen to settle.
pub(crate) const WAIT_STABLE_POLL: Duration = Duration::from_millis(150);

/// Combines the observation's lock report with the daemon's own lock state. Unlocked needs both
/// to say so explicitly (and no lock banner); either one saying locked is locked; anything else,
/// including a daemon that errs or does not answer, is unknown.
pub(crate) fn combine_lock_state(detail: &Value, daemon: LockStateReport) -> LockStateReport {
    let banner = detail
        .get("banners")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|b| b.as_str() == Some("device_locked")));
    let observed = detail.get("locked").and_then(Value::as_bool);
    if observed == Some(true) || banner || daemon == LockStateReport::Locked {
        LockStateReport::Locked
    } else if observed == Some(false) && daemon == LockStateReport::Unlocked {
        LockStateReport::Unlocked
    } else {
        LockStateReport::Unknown
    }
}

/// Maps a daemon UDS error envelope.
pub(crate) fn uds_error(err: Option<UdsError>) -> PhysicalIosError {
    let Some(err) = err else {
        return PhysicalIosError::UpstreamError("agent-iphone returned an empty error".into());
    };
    match err.code.as_str() {
        "device_not_found" => PhysicalIosError::NotFound,
        "invalid_argument" => PhysicalIosError::InvalidInput(err.message),
        "stale_control_epoch" | "control_paused" | "device_paused" | "emergency_stopped" => {
            PhysicalIosError::DevicePaused
        }
        "control_locked"
        | "control_lock_denied"
        | "missing_control_epoch"
        | "privacy_curtain_active"
        | "wait_auth_pending" => PhysicalIosError::ControlDisabled,
        "device_locked" | "secure_screen_active" => PhysicalIosError::DeviceLocked,
        "policy_denied" | "blocked_bundle" => PhysicalIosError::BlockedBundle,
        _ => PhysicalIosError::UpstreamError(format!("{}: {}", err.code, err.message)),
    }
}

/// `{lockState: "locked" | "unlocked" | "unknown"}`; anything else is unknown.
pub(crate) fn parse_lock_state(result: &Value) -> LockStateReport {
    match result.get("lockState").and_then(Value::as_str) {
        Some("unlocked") => LockStateReport::Unlocked,
        Some("locked") => LockStateReport::Locked,
        _ => LockStateReport::Unknown,
    }
}

fn str_field<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
}

/// Installed apps from `list_apps` (a bare array or `{apps: [...]}`). A malformed answer is an
/// error, never an empty list.
pub(crate) fn parse_installed_apps(
    result: &Value,
) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
    let items = result
        .as_array()
        .or_else(|| result.get("apps").and_then(Value::as_array))
        .ok_or_else(|| {
            PhysicalIosError::UpstreamError("agent-iphone list_apps: no app list".into())
        })?;
    items
        .iter()
        .map(|item| {
            let bundle_id = str_field(
                item,
                &["bundleId", "bundleIdentifier", "CFBundleIdentifier"],
            )
            .ok_or_else(|| {
                PhysicalIosError::UpstreamError(
                    "agent-iphone list_apps: app without bundle id".into(),
                )
            })?;
            Ok(InstalledAppInfo {
                bundle_id: bundle_id.to_owned(),
                name: str_field(
                    item,
                    &["name", "displayName", "CFBundleDisplayName", "CFBundleName"],
                )
                .unwrap_or(bundle_id)
                .to_owned(),
                version: str_field(
                    item,
                    &["version", "shortVersion", "CFBundleShortVersionString"],
                )
                .map(str::to_owned),
                blocked: false,
            })
        })
        .collect()
}

/// `{pages, dock}` from `springboard_icons`; both must be arrays.
pub(crate) fn parse_springboard(result: &Value) -> Result<SpringBoardIconState, PhysicalIosError> {
    match (result.get("pages"), result.get("dock")) {
        (Some(pages @ Value::Array(_)), Some(dock @ Value::Array(_))) => Ok(SpringBoardIconState {
            pages: pages.clone(),
            dock: dock.clone(),
        }),
        _ => Err(PhysicalIosError::UpstreamError(
            "agent-iphone springboard_icons: malformed icon state".into(),
        )),
    }
}

/// A pairing counts only when the daemon verified the same device at `host`.
pub(crate) fn parse_pair_wifi(
    udid: &str,
    host: &str,
    result: &Value,
) -> Result<PairWifiResult, PhysicalIosError> {
    let verified = str_field(result, &["verifiedUdid", "udid", "deviceId"]);
    if !verified.is_some_and(|v| v.eq_ignore_ascii_case(udid)) {
        return Err(PhysicalIosError::UpstreamError(
            "agent-iphone pair_wifi did not verify this device at that address".into(),
        ));
    }
    Ok(PairWifiResult {
        udid: udid.to_owned(),
        paired: true,
        address: Some(host.to_owned()),
    })
}

/// Coarse screen identity below the status bar: foreground bundle plus AX elements (role, label,
/// position rounded to 2% of the screen).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ScreenFingerprint {
    bundle: Option<String>,
    elements: BTreeSet<String>,
}

pub(crate) fn screen_fingerprint(
    detail: &Value,
    point_height: f64,
    status_bar_fraction: f64,
) -> ScreenFingerprint {
    let cutoff = point_height.max(1.0) * status_bar_fraction.clamp(0.0, 0.5);
    let elements = detail
        .get("elements")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|el| {
                    let b = el.get("bounds")?;
                    let (x, y) = (b.get("x")?.as_f64()?, b.get("y")?.as_f64()?);
                    let (w, h) = (b.get("width")?.as_f64()?, b.get("height")?.as_f64()?);
                    if y + h <= cutoff {
                        return None;
                    }
                    let bucket = |v: f64| (v / (point_height.max(1.0) * 0.02)).round() as i64;
                    Some(format!(
                        "{}|{}|{}|{}|{}|{}",
                        el.get("role").and_then(Value::as_str).unwrap_or(""),
                        el.get("label").and_then(Value::as_str).unwrap_or(""),
                        bucket(x),
                        bucket(y),
                        bucket(w),
                        bucket(h)
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    ScreenFingerprint {
        bundle: detail
            .get("foregroundBundle")
            .and_then(Value::as_str)
            .map(str::to_owned),
        elements,
    }
}

/// Fraction of the screen identity that changed (1.0 when the foreground app changed).
pub(crate) fn fingerprint_diff(a: &ScreenFingerprint, b: &ScreenFingerprint) -> f64 {
    if a.bundle != b.bundle {
        return 1.0;
    }
    let union = a.elements.union(&b.elements).count();
    if union == 0 {
        return 0.0;
    }
    a.elements.symmetric_difference(&b.elements).count() as f64 / union as f64
}

/// Resume parameters for a daemon wait_auth challenge (`None` when the issue lacks them).
fn resume_params(dev_id: &str, issue: &Value) -> Option<Value> {
    let token = issue.get("hostResumeToken").and_then(Value::as_str)?;
    let digest = issue
        .pointer("/challenge/intentDigest")
        .and_then(Value::as_str)?;
    Some(json!({
        "deviceId": dev_id,
        "action": "resume",
        "resumeToken": token,
        "intentDigest": digest,
    }))
}

/// How long a wait gives the daemon to answer `begin`; a later answer is settled in the background.
fn begin_wait() -> Duration {
    #[cfg(test)]
    {
        BEGIN_WAIT.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        UDS_CALL_TIMEOUT
    }
}

#[cfg(test)]
thread_local! {
    /// Per test thread (each `#[tokio::test]` runs its own): only the test that holds `begin`
    /// shortens it, so loaded runs of the other tests keep the production bound.
    pub(crate) static BEGIN_WAIT: std::cell::Cell<Duration> = const { std::cell::Cell::new(UDS_CALL_TIMEOUT) };
}

type Transport = std::sync::Arc<goat2_phone::SidecarTransport>;
type BeginTask = tokio::task::JoinHandle<Result<goat2_phone::UdsResponse, goat2_phone::PhoneError>>;

async fn resume_call(transport: &Transport, params: Value) -> bool {
    matches!(
        tokio::time::timeout(UDS_CALL_TIMEOUT, transport.call_raw("wait_auth", params)).await,
        Ok(Ok(resp)) if resp.ok
            && resp.result.as_ref().and_then(|r| r.get("verdict")).and_then(Value::as_str)
                == Some("confirmed")
    )
}

const RESET_ATTEMPTS: u32 = 3;

/// Serializes wait_auth per device, detached cleanup included: held until this wait's own
/// challenge is known settled (or the device is marked unknown), so a reset can only ever meet a
/// challenge the same wait opened.
pub(crate) use super::native_input::AuthFence;

/// What a wait's cleanup needs, independent of the caller's future.
#[derive(Clone)]
struct AuthCtx {
    transport: Transport,
    dev_id: String,
    unknown: super::native_input::AuthUnknown,
    generation: u64,
    daemon: Option<std::sync::Arc<super::native_daemon::NativeDaemon>>,
}

impl AuthCtx {
    /// The challenge state cannot be proven settled (a begin whose reply was lost may still be
    /// applied, a reset failed): refuse waits and mutations on this device for the rest of this
    /// daemon generation, and end that generation now when the backend owns the daemon. A killed
    /// process can apply nothing more; the next start is a new generation. An attached daemon
    /// cannot be restarted from here, so the device stays refused (fail closed).
    async fn mark_unknown(&self) {
        self.unknown
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(self.dev_id.clone(), self.generation);
        if let Some(daemon) = &self.daemon
            && daemon.generation() == self.generation
        {
            daemon.stop().await;
        }
    }

    async fn pending(&self) -> Option<bool> {
        let status = tokio::time::timeout(
            UDS_CALL_TIMEOUT,
            self.transport.call_raw(
                "wait_auth",
                json!({ "deviceId": self.dev_id, "action": "status" }),
            ),
        )
        .await;
        match status {
            Ok(Ok(resp)) if resp.ok => Some(
                resp.result
                    .as_ref()
                    .and_then(|r| r.get("pending"))
                    .is_some_and(|p| !p.is_null()),
            ),
            _ => None,
        }
    }

    /// Clears the challenge this wait opened but can no longer resume: a fresh begin replaces it
    /// and that begin's own token resumes it (the fence guarantees the pending one is ours).
    /// `true` only when the daemon then reports nothing pending; a begin whose reply is lost makes
    /// the outcome unknown (`false`).
    async fn reset(&self) -> bool {
        for _ in 0..RESET_ATTEMPTS {
            match self.pending().await {
                Some(false) => return true,
                None => return false,
                Some(true) => {}
            }
            let begin = tokio::time::timeout(
                UDS_CALL_TIMEOUT,
                self.transport.call_raw(
                    "wait_auth",
                    json!({ "deviceId": self.dev_id, "action": "begin", "reason": WAIT_AUTH_REASON, "timeoutMs": 1_000 }),
                ),
            )
            .await;
            match begin {
                Ok(Ok(resp)) if resp.ok => {
                    if let Some(params) =
                        resume_params(&self.dev_id, resp.result.as_ref().unwrap_or(&Value::Null))
                    {
                        resume_call(&self.transport, params).await;
                    }
                }
                Ok(Ok(_)) => {}
                _ => return false,
            }
        }
        self.pending().await == Some(false)
    }

    /// Reset, and mark the device unknown when even that cannot be proven.
    async fn reset_or_mark(&self) {
        if !self.reset().await {
            self.mark_unknown().await;
        }
    }
}

/// Settles a begin whose reply the wait did not consume. A reply resumes (or resets) what it
/// opened; a lost reply leaves the outcome unknown. The fence is released last.
async fn settle_begin(ctx: AuthCtx, handle: BeginTask, fence: Option<AuthFence>) {
    match handle.await {
        Ok(Ok(resp)) if resp.ok => {
            let resumed =
                match resume_params(&ctx.dev_id, resp.result.as_ref().unwrap_or(&Value::Null)) {
                    Some(params) => resume_call(&ctx.transport, params).await,
                    None => false,
                };
            if !resumed {
                ctx.reset_or_mark().await;
            }
        }
        // Refused by the daemon: nothing opened, but confirm.
        Ok(Ok(_)) => ctx.reset_or_mark().await,
        _ => ctx.mark_unknown().await,
    }
    drop(fence);
}

fn spawn_detached(fut: impl std::future::Future<Output = ()> + Send + 'static) {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(fut);
    }
}

/// A begin still in flight: dropped before its reply was consumed, it settles in the background
/// and keeps the device fenced until then.
struct PendingBegin {
    ctx: AuthCtx,
    handle: Option<BeginTask>,
    fence: Option<AuthFence>,
}

impl Drop for PendingBegin {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            spawn_detached(settle_begin(self.ctx.clone(), handle, self.fence.take()));
        }
    }
}

/// An open challenge. The resume runs on its own task (a cancelled caller cannot interrupt it)
/// and falls back to a reset; an unconsumed guard resumes on drop. The fence goes with the task.
struct ChallengeGuard {
    ctx: AuthCtx,
    params: Option<Value>,
    fence: Option<AuthFence>,
}

async fn finish_challenge(ctx: AuthCtx, params: Value, fence: Option<AuthFence>) -> bool {
    let resumed = resume_call(&ctx.transport, params).await;
    if !resumed {
        ctx.reset_or_mark().await;
    }
    drop(fence);
    resumed
}

impl ChallengeGuard {
    async fn resume(mut self) -> bool {
        let Some(params) = self.params.take() else {
            return false;
        };
        let task = tokio::spawn(finish_challenge(
            self.ctx.clone(),
            params,
            self.fence.take(),
        ));
        task.await.unwrap_or(false)
    }
}

impl Drop for ChallengeGuard {
    fn drop(&mut self) {
        if let Some(params) = self.params.take() {
            let fut = finish_challenge(self.ctx.clone(), params, self.fence.take());
            spawn_detached(async move {
                fut.await;
            });
        }
    }
}

impl NativeRustIosBackend {
    #[cfg(all(test, unix))]
    pub(crate) async fn mark_auth_unknown_for_test(&self, dev_id: &str) {
        AuthCtx {
            transport: self.adapter().sidecar_transport().clone(),
            dev_id: dev_id.to_owned(),
            unknown: self.input.auth_unknown(),
            generation: self.auth_generation(),
            daemon: match &self.link {
                Some(super::native_backend::DaemonLink::Supervised(d)) => Some(d.clone()),
                _ => None,
            },
        }
        .mark_unknown()
        .await;
    }

    /// Generation of the daemon this backend owns (0 when it does not own one).
    pub(crate) fn auth_generation(&self) -> u64 {
        match &self.link {
            Some(super::native_backend::DaemonLink::Supervised(d)) => d.generation(),
            _ => 0,
        }
    }

    /// The device's wait_auth state is unknown in the current daemon generation: no new waits
    /// and no mutations (see `AuthCtx::mark_unknown`).
    pub(crate) fn auth_blocked(&self, dev_id: &str) -> bool {
        self.input.auth_blocked(dev_id, self.auth_generation())
    }

    /// No mutation while a wait_auth holds the device or its state is unknown.
    pub(crate) fn auth_refuses_mutation(&self, dev_id: &str) -> bool {
        self.input.auth_in_flight(dev_id) || self.auth_blocked(dev_id)
    }

    pub(crate) async fn native_pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let canonical = validate_udid(udid)?;
        let validated = wifi_host.map(validate_lan_wifi_host).transpose()?;
        if !self.uses_daemon_uds() {
            return Err(native_unavailable("Wi-Fi pairing"));
        }
        // agent-iphone verifies an endpoint the user names; it cannot enable Wi-Fi sync over USB.
        let host = validated.ok_or_else(|| {
            PhysicalIosError::InvalidInput(
                "Enter the iPhone's Wi-Fi address to pair it over Wi-Fi".into(),
            )
        })?;
        self.ready().await?;
        let dev_id = self.resolve_device_id(&canonical).await;
        self.daemon_pair_wifi(&dev_id, &canonical, &host).await
    }

    pub(crate) async fn native_list_apps(
        &self,
        udid: &str,
    ) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        let _ = validate_udid(udid)?;
        if !self.uses_daemon_uds() {
            return Err(native_unavailable("the installed app list"));
        }
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        self.daemon_list_apps(&dev_id).await
    }

    pub(crate) async fn native_springboard_icons(
        &self,
        udid: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        let _ = validate_udid(udid)?;
        if !self.uses_daemon_uds() {
            return Err(native_unavailable("the SpringBoard icon layout"));
        }
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        self.daemon_springboard_icons(&dev_id).await
    }

    /// The daemon's `/stream?deviceId=` socket. It sends self-describing GHEV v1 frames (the
    /// HVCC-length-prefixed flag says which framing a frame carries) and the web client decodes
    /// either framing, so `hvcc` and `annexb` viewers share it; there is no MJPEG there.
    pub(crate) async fn native_stream_endpoint(
        &self,
        udid: &str,
        format: &'static str,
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
        let dev_id = self.resolve_device_id(&canonical).await;
        if self.pixel_epoch(&dev_id).is_none() {
            return Err(PhysicalIosError::ControlDisabled);
        }
        Ok(SidecarWsEndpoint {
            url: ep.stream_url(&dev_id),
            bearer_token: ep.token,
            wifi_host: None,
        })
    }

    /// One bounded daemon request; `ok:false` maps through [`uds_error`].
    pub(crate) async fn uds_call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, PhysicalIosError> {
        let resp = tokio::time::timeout(
            timeout,
            self.adapter().sidecar_transport().call_raw(method, params),
        )
        .await
        .map_err(|_| PhysicalIosError::Timeout)?
        .map_err(super::native_backend_map::map_phone_error)?;
        if resp.ok {
            Ok(resp.result.unwrap_or(Value::Null))
        } else {
            Err(uds_error(resp.error))
        }
    }

    /// Daemon `lock_state`, bounded; errors and timeouts are `Unknown`.
    pub(crate) async fn physical_lock_state(&self, dev_id: &str) -> LockStateReport {
        match self
            .uds_call(
                "lock_state",
                json!({ "deviceId": dev_id }),
                LOCK_STATE_TIMEOUT,
            )
            .await
        {
            Ok(v) => parse_lock_state(&v),
            Err(_) => LockStateReport::Unknown,
        }
    }

    /// Tri-state lock of an observation, cross-checked with the daemon when there is one (see
    /// [`combine_lock_state`]). In-process drivers have no second source: the observation decides.
    pub(crate) async fn lock_tri_state(&self, dev_id: &str, detail: &Value) -> LockStateReport {
        let observed = detail.get("locked").and_then(Value::as_bool);
        let daemon = if observed == Some(true) {
            LockStateReport::Locked
        } else if self.uses_daemon_uds() {
            self.physical_lock_state(dev_id).await
        } else if observed == Some(false) {
            LockStateReport::Unlocked
        } else {
            LockStateReport::Unknown
        };
        combine_lock_state(detail, daemon)
    }

    /// Fail-closed foreground: `locked` unless the lock state is known unlocked.
    pub(crate) async fn foreground_fail_closed(
        &self,
        dev_id: &str,
        detail: &Value,
    ) -> ForegroundState {
        let mut fg = foreground_from_detail(detail);
        fg.locked = self.lock_tri_state(dev_id, detail).await != LockStateReport::Unlocked;
        fg
    }

    /// Recovery after a live input with an unknown outcome: release HID, then require a fresh
    /// confirmed observation before input may flow again.
    pub(crate) async fn recover_live_input(&self, dev_id: &str) -> Result<(), PhysicalIosError> {
        let released = self
            .adapter()
            .act(CommandTarget::new(dev_id), PhoneCommand::ReleaseHid)
            .await;
        if released.verdict != CommandVerdict::Confirmed {
            return Err(PhysicalIosError::StaleScreen);
        }
        self.observe_detail(dev_id).await.map(|_| ())
    }

    /// Settles when the screen identity (foreground app + AX layout) holds still for
    /// `stable_ms`, measured from real observations.
    pub(crate) async fn daemon_wait_stable(
        &self,
        dev_id: &str,
        point_height: f64,
        options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        let started = Instant::now();
        let deadline = started + Duration::from_millis(options.timeout_ms);
        let mut prev = screen_fingerprint(&self.observe_detail(dev_id).await?, point_height, 0.0);
        let (mut frames, mut last_diff, mut still_since) = (1u32, 0.0, Instant::now());
        loop {
            if still_since.elapsed() >= Duration::from_millis(options.stable_ms) && frames > 1 {
                break;
            }
            if Instant::now() >= deadline {
                return Ok(WaitStableResult {
                    settled: false,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    frames_checked: frames,
                    final_diff_ratio: last_diff,
                });
            }
            tokio::time::sleep(
                WAIT_STABLE_POLL.min(deadline.saturating_duration_since(Instant::now())),
            )
            .await;
            let next = screen_fingerprint(&self.observe_detail(dev_id).await?, point_height, 0.0);
            frames += 1;
            last_diff = fingerprint_diff(&prev, &next);
            if last_diff > 0.0 {
                still_since = Instant::now();
                prev = next;
            }
        }
        Ok(WaitStableResult {
            settled: true,
            elapsed_ms: started.elapsed().as_millis() as u64,
            frames_checked: frames,
            final_diff_ratio: last_diff,
        })
    }

    /// Keep-awake through the daemon. Start needs the epoch of a live daemon lease; the backend
    /// holds one for its own session (fencing only: every mutation is still authorized by the
    /// service), so a read-only viewer stays awake too.
    pub(crate) async fn daemon_keep_awake(
        &self,
        dev_id: &str,
        enabled: bool,
    ) -> Result<bool, PhysicalIosError> {
        if !enabled {
            let v = self
                .uds_call(
                    "keep_awake",
                    json!({ "deviceId": dev_id, "action": "stop" }),
                    UDS_CALL_TIMEOUT,
                )
                .await?;
            return Ok(v
                .get("keepAwakeActive")
                .and_then(Value::as_bool)
                .unwrap_or(false));
        }
        let epoch = match self.adapter().lock_state(dev_id).await {
            Some(lock) if lock.allow_control && !lock.paused => lock.control_epoch,
            _ => {
                self.adapter()
                    .grant_control(dev_id, "physical-ios-service")
                    .await
                    .map_err(super::native_backend_map::map_phone_error)?
                    .control_epoch
            }
        };
        let v = self
            .uds_call(
                "keep_awake",
                json!({ "deviceId": dev_id, "action": "start", "controlEpoch": epoch }),
                UDS_CALL_TIMEOUT,
            )
            .await?;
        Ok(v.get("keepAwakeActive").and_then(Value::as_bool) == Some(true))
    }

    pub(crate) async fn daemon_list_apps(
        &self,
        dev_id: &str,
    ) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        let v = self
            .uds_call("list_apps", json!({ "deviceId": dev_id }), UDS_CALL_TIMEOUT)
            .await?;
        parse_installed_apps(&v)
    }

    pub(crate) async fn daemon_springboard_icons(
        &self,
        dev_id: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        let v = self
            .uds_call(
                "springboard_icons",
                json!({ "deviceId": dev_id }),
                UDS_CALL_TIMEOUT,
            )
            .await?;
        parse_springboard(&v)
    }

    pub(crate) async fn daemon_pair_wifi(
        &self,
        dev_id: &str,
        udid: &str,
        host: &str,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let v = self
            .uds_call(
                "pair_wifi",
                json!({ "deviceId": dev_id, "endpoint": host }),
                Duration::from_secs(30),
            )
            .await?;
        parse_pair_wifi(udid, host, &v)
    }

    /// Screenshot straight from the daemon's observation, released only under the same rule as
    /// control: observation and daemon both explicitly unlocked, no lock banner, no secure screen,
    /// curtain inactive and every element well formed and non-secure.
    pub(crate) async fn daemon_capture_png(
        &self,
        dev_id: &str,
    ) -> Result<Vec<u8>, PhysicalIosError> {
        use base64::Engine as _;
        let receipt = self
            .uds_call(
                "observe",
                json!({ "deviceId": dev_id, "includeImage": true, "includeScreenshot": true }),
                UDS_CALL_TIMEOUT,
            )
            .await?;
        if receipt.get("verdict").and_then(Value::as_str) != Some("confirmed") {
            return Err(PhysicalIosError::UpstreamError(
                "observation not confirmed".into(),
            ));
        }
        let mut detail = receipt.get("detail").cloned().unwrap_or(Value::Null);
        let b64 = detail
            .as_object_mut()
            .and_then(|o| o.remove("screenshotBase64"));
        let flag_false = |k: &str| detail.get(k).and_then(Value::as_bool) == Some(false);
        let elements_clear = detail
            .get("elements")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().all(|it| {
                    serde_json::from_value::<goat2_phone::ObservedElement>(it.clone())
                        .is_ok_and(|el| !el.is_secure)
                })
            });
        if !(flag_false("secureScreenDetected")
            && flag_false("privacyCurtainActive")
            && elements_clear)
        {
            return Err(PhysicalIosError::DeviceLocked);
        }
        let daemon = self.physical_lock_state(dev_id).await;
        if combine_lock_state(&detail, daemon) != LockStateReport::Unlocked {
            return Err(PhysicalIosError::DeviceLocked);
        }
        b64.as_ref()
            .and_then(Value::as_str)
            .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
            .filter(|png| png.starts_with(b"\x89PNG\r\n\x1a\n"))
            .ok_or_else(|| PhysicalIosError::UpstreamError("screenshot unavailable".into()))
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

    pub(crate) async fn observe_detail(&self, dev_id: &str) -> Result<Value, PhysicalIosError> {
        let receipt = self.adapter().observe(CommandTarget::new(dev_id)).await;
        map_receipt_error(&receipt)?;
        Ok(receipt.detail)
    }

    /// Human authentication handoff through the daemon: open a challenge (HID released, agent
    /// mutations refused meanwhile), then settle only when the lock state is known unlocked AND
    /// either it was explicitly locked when the wait began or the screen below the status bar
    /// changed by at least `diff_threshold` (an unlocked phone showing an auth sheet must move on).
    /// The challenge is always resumed, also when this future is dropped, so control never stays
    /// blocked by a stale challenge.
    pub(crate) async fn daemon_wait_auth(
        &self,
        dev_id: &str,
        point_height: f64,
        options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        let started = Instant::now();
        let transport = self.adapter().sidecar_transport().clone();
        let begin_params = json!({
            "deviceId": dev_id,
            "action": "begin",
            "reason": WAIT_AUTH_REASON,
            "timeoutMs": options.timeout_ms.max(1),
        });
        // One wait per device at a time, cleanup included (see AuthFence).
        let fence = self.input.auth_fence(dev_id).await;
        if self.auth_blocked(dev_id) {
            return Err(PhysicalIosError::ControlDisabled);
        }
        let ctx = AuthCtx {
            transport: transport.clone(),
            dev_id: dev_id.to_owned(),
            unknown: self.input.auth_unknown(),
            generation: self.auth_generation(),
            daemon: match &self.link {
                Some(super::native_backend::DaemonLink::Supervised(d)) => Some(d.clone()),
                _ => None,
            },
        };
        let begin_transport = transport.clone();
        let mut pending = PendingBegin {
            ctx: ctx.clone(),
            handle: Some(tokio::spawn(async move {
                begin_transport.call_raw("wait_auth", begin_params).await
            })),
            fence: Some(fence),
        };
        let Some(handle) = pending.handle.as_mut() else {
            return Err(PhysicalIosError::Timeout);
        };
        // Not answered in time: `pending` stays armed and settles the begin in the background.
        let joined = tokio::time::timeout(begin_wait(), handle)
            .await
            .map_err(|_| PhysicalIosError::Timeout)?;
        pending.handle = None;
        let fence = pending.fence.take();
        let cleanup = |fence: Option<AuthFence>, proven_nothing_sent: bool| {
            let ctx = ctx.clone();
            spawn_detached(async move {
                if proven_nothing_sent {
                    ctx.reset_or_mark().await;
                } else {
                    ctx.mark_unknown().await;
                }
                drop(fence);
            });
        };
        let issue = match joined {
            Ok(Ok(resp)) if resp.ok => resp.result.unwrap_or(Value::Null),
            Ok(Ok(resp)) => {
                cleanup(fence, true);
                return Err(uds_error(resp.error));
            }
            Ok(Err(err)) => {
                cleanup(fence, false);
                return Err(super::native_backend_map::map_phone_error(err));
            }
            Err(_) => {
                cleanup(fence, false);
                return Err(PhysicalIosError::UpstreamError(
                    "agent-iphone wait_auth begin was interrupted".into(),
                ));
            }
        };
        let Some(params) = resume_params(dev_id, &issue) else {
            cleanup(fence, true);
            return Err(PhysicalIosError::UpstreamError(
                "agent-iphone wait_auth begin returned no resume token".into(),
            ));
        };
        let guard = ChallengeGuard {
            ctx,
            params: Some(params),
            fence,
        };
        let outcome = self
            .wait_auth_poll(dev_id, point_height, &options, started)
            .await;
        let resumed = guard.resume().await;
        let result = outcome?;
        if !resumed {
            return Err(PhysicalIosError::UpstreamError(
                "agent-iphone wait_auth challenge could not be resumed".into(),
            ));
        }
        Ok(result)
    }

    async fn wait_auth_poll(
        &self,
        dev_id: &str,
        point_height: f64,
        options: &WaitAuthOptions,
        started: Instant,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        let deadline = started + Duration::from_millis(options.timeout_ms);
        let first = self.observe_detail(dev_id).await?;
        let initially_locked = self.lock_tri_state(dev_id, &first).await == LockStateReport::Locked;
        let initial = screen_fingerprint(&first, point_height, options.status_bar_fraction);
        let mut locked = true;
        let mut diff = 0.0;
        loop {
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(
                WAIT_AUTH_POLL.min(deadline.saturating_duration_since(Instant::now())),
            )
            .await;
            let Ok(detail) = self.observe_detail(dev_id).await else {
                continue;
            };
            locked = self.lock_tri_state(dev_id, &detail).await != LockStateReport::Unlocked;
            diff = fingerprint_diff(
                &initial,
                &screen_fingerprint(&detail, point_height, options.status_bar_fraction),
            );
            if !locked && (initially_locked || diff >= options.diff_threshold) {
                return Ok(WaitAuthResult {
                    settled: true,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    locked: false,
                    non_status_bar_diff_ratio: diff,
                });
            }
        }
        Ok(WaitAuthResult {
            settled: false,
            elapsed_ms: started.elapsed().as_millis() as u64,
            locked,
            non_status_bar_diff_ratio: diff,
        })
    }
}
