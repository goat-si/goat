//! Host-backed MCP handlers for `device.list`, `device.open`, `device.screenshot`, and
//! `device.close` (GOAT 1 parity `apps/server/src/mcp/toolkits/device/handlers.ts` @ `916b5ccc1b2`).

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::device::{
    AgentDeviceTargetInfo, DeviceCloseInput, DeviceError, DeviceHostStatus, DeviceHostSummary,
    DeviceOpenInput, DevicePlatform, DeviceScreenshot, DeviceServiceState, DeviceSession,
    DeviceSummary, LOCAL_DEVICE_HOST_ID,
};
use crate::screen::app_port::AppImage;

/// Refusal copy from GOAT 1 `toolAvailability.ts:25` (`AGENT_DEVICE_ACCESS_OFF`) @ 916b5ccc1b2, naming GOAT 2's
/// Settings → Devices page instead of v1's Settings → Integrations → Devices.
pub const AGENT_DEVICE_ACCESS_OFF: &str = "Agent device access is off for this thread. Only a person can turn it on, in Settings → Devices → Agent device access (a project can override it). Ask the user to turn it on, and stop device work until they do.";

const DEVICE_SUPPORT_OFF: &str = "Device support is off. Ask the user to enable it in Settings → Devices → Device support or the Device panel before installing or starting device tools.";

// `DEVICE_PATHS` and `handles` live in goat2-host-ports (the router and core both route by them).
pub use goat2_host_ports::mcp::device_dispatch::*;
// The router half (`prevalidate`, `dispatch`) lives in goat2-host-mcp (PART_HOT Wave 2 W2-mcp).
// goat2-host re-exports it beside this half at `goat2_host::mcp::device_dispatch` (PART_HOT Wave 2 W2-core).

/// What the calling thread's project means for agent device access (plan 2026-12-09 S13). Only an active
/// thread in a registered project or an active thread with no project may be allowed; every other outcome
/// is refused with its own reason, never the "turn agent device access on" text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallerProject {
    /// Active thread in a project this machine has: that project's override, else the host setting.
    Project(String),
    /// Active thread with no project: the host setting (as `screen.phone()` reads it).
    Projectless,
    Archived,
    /// No card for the calling thread on this machine.
    UnknownCaller,
    /// The card names a project this machine does not have (removed, or another machine's project).
    MissingProject,
    /// This machine's project list could not be read.
    LookupFailed,
}

impl CallerProject {
    /// `card` is `(archived, project id)`; `project_known` answers whether this machine has a project.
    pub(crate) fn classify(
        card: Option<(bool, Option<&str>)>,
        project_known: impl FnOnce(&str) -> Result<bool, ()>,
    ) -> Self {
        match card {
            None => Self::UnknownCaller,
            Some((true, _)) => Self::Archived,
            Some((false, None)) => Self::Projectless,
            Some((false, Some(id))) => match project_known(id) {
                Ok(true) => Self::Project(id.to_owned()),
                Ok(false) => Self::MissingProject,
                Err(()) => Self::LookupFailed,
            },
        }
    }

    /// The project whose device access applies (`None`: the host setting), or the refusal.
    pub(crate) fn access_scope(self) -> Result<Option<String>, (&'static str, &'static str, bool)> {
        match self {
            Self::Project(id) => Ok(Some(id)),
            Self::Projectless => Ok(None),
            Self::Archived => Err((
                "thread_archived",
                "This thread is archived, so it cannot use devices. Continue in an active thread.",
                false,
            )),
            Self::UnknownCaller => Err((
                "caller_unknown",
                "This thread is not on this machine, so it cannot use devices here.",
                false,
            )),
            Self::MissingProject => Err((
                "project_missing",
                "This thread's project is not on this machine (removed, or it belongs to another machine), so its device access cannot be checked. Use a thread of a project on this machine.",
                false,
            )),
            Self::LookupFailed => Err((
                "project_lookup_failed",
                "This machine's projects could not be read, so device access cannot be checked. Try again shortly.",
                true,
            )),
        }
    }
}

pub(crate) fn resolve_caller_project(host: &Host, caller: &Caller) -> CallerProject {
    let card = host.store().card(&caller.thread_id);
    let card_view = card.as_ref().map(|c| {
        (
            c.archived_at.is_some(),
            c.project_id.as_ref().map(|p| p.as_str()),
        )
    });
    CallerProject::classify(card_view, |id| {
        let projects = host.forge_state().projects().as_ref().map_err(|_| ())?;
        Ok(projects
            .get(&goat2_contracts::ProjectId::new(id), false)
            .is_some())
    })
}

/// The project whose device access applies to `caller`, or the refusal for a caller that cannot be resolved.
fn caller_access_scope(host: &Host, caller: &Caller) -> Result<Option<String>, Box<SurfaceResult>> {
    resolve_caller_project(host, caller)
        .access_scope()
        .map_err(|(reason, message, retryable)| {
            Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                reason,
                message,
                retryable,
            ))
        })
}

pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    if !handles(path) {
        return None;
    }
    let backend = HostDeviceBackend { host, caller };
    Some(handle_with_backend(&backend, caller, path, args).await)
}

pub(crate) async fn authorize_device_access(
    host: &Host,
    caller: &Caller,
) -> Result<(), SurfaceResult> {
    if phone_use_skill_disabled(host) {
        return Err(phone_use_disabled_error());
    }
    let project_id = caller_access_scope(host, caller).map_err(|refusal| *refusal)?;
    if host
        .devices()
        .agent_access_allowed_for(project_id.as_deref())
        .await
    {
        Ok(())
    } else {
        Err(device_access_disabled_error())
    }
}

fn device_access_disabled_error() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "device_access_disabled",
        AGENT_DEVICE_ACCESS_OFF,
        false,
    )
}

/// True when the phone-use built-in skill is turned off in Settings. Agents then cannot list,
/// open or screenshot devices (screen.phone() is refused at the screen cell the same way);
/// closing stays available so an agent can release a device.
fn phone_use_skill_disabled(host: &Host) -> bool {
    host.settings_store()
        .get()
        .disabled_built_in_skills
        .iter()
        .any(|s| s == "phone-use")
}

fn phone_use_disabled_error() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "skill_disabled",
        "Phone Use is off: the phone-use built-in skill is turned off in Settings. Turn it back on in Settings > Skills to list, open or screenshot devices.",
        false,
    )
}

/// The refusal for an agent device call right now, if any: the phone-use skill toggle first,
/// then a caller whose project cannot be resolved, then agent device access.
async fn access_refusal<B: DeviceBackend + ?Sized>(backend: &B) -> Option<SurfaceResult> {
    if backend.phone_use_disabled() {
        return Some(phone_use_disabled_error());
    }
    if let Some(refusal) = backend.caller_refusal() {
        return Some(refusal);
    }
    if !backend.agent_access_allowed().await {
        return Some(device_access_disabled_error());
    }
    None
}

fn device_support_disabled_error() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::FailedPrecondition,
        "device_support_disabled",
        DEVICE_SUPPORT_OFF,
        false,
    )
}

fn parse_args<T: DeserializeOwned>(args: Value) -> Result<T, Box<SurfaceResult>> {
    serde_json::from_value(args).map_err(|err| {
        Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            err.to_string(),
            false,
        ))
    })
}

mod paused;
use paused::{SIDECAR_TRANSITION, device_paused_error};

#[async_trait]
trait DeviceBackend: Send + Sync {
    async fn agent_access_allowed(&self) -> bool;
    /// The calling thread cannot be resolved to a project or to none (archived, unknown, missing project).
    fn caller_refusal(&self) -> Option<SurfaceResult> {
        None
    }
    /// The phone-use built-in skill is turned off in Settings (read live on every check).
    fn phone_use_disabled(&self) -> bool {
        false
    }
    async fn state(&self) -> DeviceServiceState;
    async fn list(&self) -> Result<DeviceServiceState, DeviceError>;
    async fn open(&self, input: DeviceOpenInput) -> Result<DeviceSession, DeviceError>;
    /// Waits a moment for a physical Android phone the last listing missed; true once it is listed again.
    async fn await_android_phone(
        &self,
        _host_id: &str,
        _device_id: &str,
    ) -> Result<bool, DeviceError> {
        Ok(false)
    }
    /// Why a device is paused (see [DeviceService::pause_source]).
    fn pause_source(&self, _host_id: &str, _device_id: &str) -> Option<&'static str> {
        None
    }
    /// Ends the pause of an emulator or simulator that works, when no person is known to have paused it.
    async fn recover_transition_pause(&self, _host_id: &str, _device_id: &str) -> bool {
        false
    }
    async fn close(&self, input: DeviceCloseInput) -> Result<(), DeviceError>;
    async fn screenshot(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceScreenshot, DeviceError>;
    fn local_host_base_url(&self) -> Option<String> {
        None
    }
    fn resolve_device_alias(&self, _host_id: &str, device_id: &str) -> String {
        device_id.to_owned()
    }
    async fn agent_target(
        &self,
        thread_id: &str,
        host_id: &str,
        device_id: &str,
        platform: DevicePlatform,
    ) -> Result<AgentDeviceTargetInfo, DeviceError>;
}

struct HostDeviceBackend<'a> {
    host: &'a Host,
    caller: &'a Caller,
}

#[async_trait]
impl DeviceBackend for HostDeviceBackend<'_> {
    async fn agent_access_allowed(&self) -> bool {
        let Ok(project_id) = caller_access_scope(self.host, self.caller) else {
            return false;
        };
        self.host
            .devices()
            .agent_access_allowed_for(project_id.as_deref())
            .await
    }
    fn caller_refusal(&self) -> Option<SurfaceResult> {
        caller_access_scope(self.host, self.caller)
            .err()
            .map(|refusal| *refusal)
    }
    fn phone_use_disabled(&self) -> bool {
        phone_use_skill_disabled(self.host)
    }
    async fn state(&self) -> DeviceServiceState {
        self.host.devices().state().await
    }
    async fn list(&self) -> Result<DeviceServiceState, DeviceError> {
        self.host.devices().list(false, None).await
    }
    async fn open(&self, input: DeviceOpenInput) -> Result<DeviceSession, DeviceError> {
        self.host.devices().open(input).await
    }
    async fn await_android_phone(
        &self,
        host_id: &str,
        device_id: &str,
    ) -> Result<bool, DeviceError> {
        self.host
            .devices()
            .await_android_phone(host_id, device_id)
            .await
    }
    fn pause_source(&self, host_id: &str, device_id: &str) -> Option<&'static str> {
        self.host.devices().pause_source(host_id, device_id)
    }
    async fn recover_transition_pause(&self, host_id: &str, device_id: &str) -> bool {
        self.host
            .devices()
            .recover_transition_pause(host_id, device_id, true)
            .await
    }
    async fn close(&self, input: DeviceCloseInput) -> Result<(), DeviceError> {
        self.host.devices().close(input).await
    }
    async fn screenshot(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceScreenshot, DeviceError> {
        self.host.devices().screenshot(host_id, device_id).await
    }
    fn local_host_base_url(&self) -> Option<String> {
        self.host.devices().local_host_base_url()
    }
    fn resolve_device_alias(&self, host_id: &str, device_id: &str) -> String {
        self.host.devices().resolve_device_alias(host_id, device_id)
    }
    async fn agent_target(
        &self,
        thread_id: &str,
        host_id: &str,
        device_id: &str,
        platform: DevicePlatform,
    ) -> Result<AgentDeviceTargetInfo, DeviceError> {
        let project_id = resolve_caller_project(self.host, self.caller)
            .access_scope()
            .map_err(|(reason, message, _)| DeviceError::permission_denied(reason, message))?;
        self.host
            .devices()
            .agent_target(
                thread_id,
                host_id,
                device_id,
                platform,
                project_id.as_deref(),
            )
            .await
    }
}

fn map_error_code(code: &str) -> ErrorCode {
    match code {
        "invalid_input" | "invalid_request" => ErrorCode::InvalidRequest,
        "unauthenticated" => ErrorCode::Unauthenticated,
        "permission_denied" => ErrorCode::PermissionDenied,
        "device_not_found" | "not_found" => ErrorCode::NotFound,
        "conflict" => ErrorCode::Conflict,
        "device_host_unavailable"
        | "device_platform_unavailable"
        | "device_action_unavailable"
        | "device_boot_failed"
        | "device_operation_failed"
        | "unavailable" => ErrorCode::Unavailable,
        "timeout" => ErrorCode::Timeout,
        "expired" => ErrorCode::Expired,
        "cancelled" => ErrorCode::Cancelled,
        "resource_exhausted" => ErrorCode::ResourceExhausted,
        "failed_precondition" => ErrorCode::FailedPrecondition,
        "unknown_outcome" => ErrorCode::UnknownOutcome,
        _ => ErrorCode::Internal,
    }
}

fn map_device_error(err: DeviceError) -> Box<SurfaceResult> {
    Box::new(SurfaceResult::err(
        map_error_code(err.code),
        err.reason,
        err.message,
        err.retryable,
    ))
}

/// Format a device screenshot error matching GOAT 1 `screenshotFailureText.ts`.
pub(crate) fn screenshot_failure_text(err: &DeviceError) -> String {
    if err.reason == "hub_rejected" {
        format!(
            "{} Call goat_device_list to check the device state, and goat_device_open if it needs to be reopened.",
            err.message
        )
    } else if err.message.trim().is_empty() {
        "Device screenshot failed.".to_owned()
    } else {
        err.message.clone()
    }
}

/// Extract `(width, height)` from a PNG IHDR header (GOAT 1 `handlers.ts:339-349`).
pub(crate) fn png_dimensions(png: &[u8]) -> (u32, u32) {
    if png.len() < 24
        || png[0..8] != [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]
        || &png[12..16] != b"IHDR"
    {
        return (0, 0);
    }
    (
        u32::from_be_bytes([png[16], png[17], png[18], png[19]]),
        u32::from_be_bytes([png[20], png[21], png[22], png[23]]),
    )
}

fn resolve_host_id(
    hosts: &[DeviceHostSummary],
    selector: Option<&str>,
) -> Result<Option<String>, Box<SurfaceResult>> {
    let Some(selector) = selector else {
        return Ok(None);
    };
    if let Some(exact) = hosts.iter().find(|h| h.id == selector) {
        return Ok(Some(exact.id.clone()));
    }
    let matches: Vec<&DeviceHostSummary> = hosts
        .iter()
        .filter(|h| h.label.eq_ignore_ascii_case(selector))
        .collect();
    if matches.len() == 1 {
        return Ok(Some(matches[0].id.clone()));
    }
    if hosts.is_empty() && selector == LOCAL_DEVICE_HOST_ID {
        return Ok(Some(LOCAL_DEVICE_HOST_ID.to_owned()));
    }
    let cands: Vec<&DeviceHostSummary> = if matches.len() > 1 {
        matches.clone()
    } else {
        hosts.iter().collect()
    };
    let mut parts: Vec<String> = cands
        .iter()
        .take(10)
        .map(|h| {
            format!(
                "{} ({})",
                h.label.chars().take(64).collect::<String>(),
                h.id
            )
        })
        .collect();
    if cands.len() > 10 {
        parts.push(format!("{} more", cands.len() - 10));
    }
    let listed = parts.join(", ");
    let sel: String = selector.chars().take(128).collect();
    let (reason, message) = if matches.len() > 1 {
        (
            "device_host_ambiguous",
            format!("Several device hosts are named {sel}; pass one id: {listed}."),
        )
    } else {
        (
            "device_host_not_found",
            format!(
                "No device host {sel}. Known hosts: {}.",
                if listed.is_empty() { "none" } else { &listed }
            ),
        )
    };
    Err(Box::new(SurfaceResult::err(
        ErrorCode::NotFound,
        reason,
        message,
        false,
    )))
}

fn host_failure_detail(state: &DeviceServiceState, host_id: &str) -> Option<String> {
    let entry = state.host_statuses.get(host_id)?;
    (entry.status == DeviceHostStatus::Failed)
        .then(|| {
            entry
                .detail
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        })
        .flatten()
}

/// Resolves `device_id` on `host_id` by exact id, recorded AVD alias, or unique booted Android
/// emulator AVD name (AND-01). Refuses alias resolution if multiple booted emulators share the
/// same name so an ambiguous AVD name can never silently route to one.
fn find_device_by_id_or_avd<'a>(
    devices: &'a [DeviceSummary],
    host_id: &str,
    device_id: &str,
    resolved_alias: &str,
) -> Option<&'a DeviceSummary> {
    if let Some(exact) = devices
        .iter()
        .find(|d| d.host_id == host_id && d.id == device_id)
    {
        return Some(exact);
    }
    let mut name_matches = devices.iter().filter(|d| {
        d.host_id == host_id
            && d.platform == DevicePlatform::Android
            && !d.physical
            && d.booted
            && d.name == device_id
    });
    let first_match = name_matches.next();
    if name_matches.next().is_some() {
        return None;
    }
    if resolved_alias != device_id
        && let Some(aliased) = devices
            .iter()
            .find(|d| d.host_id == host_id && d.id == resolved_alias)
    {
        return Some(aliased);
    }
    first_match
}

/// Priority: explicit `deviceId` -> open thread session -> booted simulator -> first iOS simulator.
/// Without an explicit id, simulators and emulators win over physical devices, so an agent never
/// silently takes over a plugged-in phone while a virtual device exists.
#[cfg(test)]
fn pick_device(
    state: &DeviceServiceState,
    thread_id: &str,
    device_id: Option<&str>,
    platform: Option<DevicePlatform>,
    host_id: Option<&str>,
) -> Result<DeviceSummary, Box<SurfaceResult>> {
    pick_device_with_alias(state, thread_id, device_id, None, platform, host_id)
}

fn pick_device_with_alias(
    state: &DeviceServiceState,
    thread_id: &str,
    device_id: Option<&str>,
    resolved_alias: Option<&str>,
    platform: Option<DevicePlatform>,
    host_id: Option<&str>,
) -> Result<DeviceSummary, Box<SurfaceResult>> {
    let host_id = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID);
    let failure = host_failure_detail(state, host_id);
    if let Some(device_id) = device_id {
        let alias = resolved_alias.unwrap_or(device_id);
        if let Some(found) = find_device_by_id_or_avd(&state.devices, host_id, device_id, alias) {
            return Ok(found.clone());
        }
        let detail = failure.map(|f| format!("{f} ")).unwrap_or_default();
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::NotFound,
            "device_not_found",
            format!(
                "No device {device_id} on host {host_id}. {detail}Call goat_device_list for current ids."
            ),
            false,
        )));
    }
    for session in state.sessions.iter().rev() {
        if session.thread_id == thread_id
            && session.host_id == host_id
            && let Some(device) = state.devices.iter().find(|d| {
                d.host_id == session.host_id
                    && d.id == session.device_id
                    && platform.is_none_or(|p| d.platform == p)
            })
        {
            return Ok(device.clone());
        }
    }
    let cands: Vec<&DeviceSummary> = state
        .devices
        .iter()
        .filter(|d| d.host_id == host_id && platform.is_none_or(|p| d.platform == p))
        .collect();
    if cands.is_empty() {
        let message = failure.unwrap_or_else(|| match platform {
            None => "No simulators or emulators were found. Call goat_device_list to see why."
                .to_owned(),
            Some(p) => format!(
                "No {} devices were found on host {host_id}. Call goat_device_list to see why.",
                p.as_str()
            ),
        });
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            "no_devices_available",
            message,
            false,
        )));
    }
    let virtual_cands: Vec<&DeviceSummary> =
        cands.iter().copied().filter(|d| !d.physical).collect();
    let cands = if virtual_cands.is_empty() {
        cands
    } else {
        virtual_cands
    };
    if platform.is_none()
        && let Some(d) = cands
            .iter()
            .find(|d| d.booted && d.platform == DevicePlatform::Ios)
    {
        return Ok((*d).clone());
    }
    if let Some(d) = cands.iter().find(|d| d.booted) {
        return Ok((*d).clone());
    }
    if platform.is_none()
        && let Some(d) = cands.iter().find(|d| d.platform == DevicePlatform::Ios)
    {
        return Ok((*d).clone());
    }
    Ok(cands[0].clone())
}

async fn release_session<B: DeviceBackend + ?Sized>(
    backend: &B,
    thread_id: &str,
    host_id: String,
    device_id: String,
) {
    let _ = backend
        .close(DeviceCloseInput {
            thread_id: thread_id.to_owned(),
            host_id: Some(host_id),
            device_id: Some(device_id),
            shutdown: Some(false),
        })
        .await;
}

async fn handle_with_backend<B: DeviceBackend + ?Sized>(
    backend: &B,
    caller: &Caller,
    path: &str,
    args: Value,
) -> SurfaceResult {
    let res = match path {
        "device.list" => handle_list(backend, caller, args).await,
        "device.open" => handle_open(backend, caller, args).await,
        "device.screenshot" => handle_screenshot(backend, caller, args).await,
        "device.close" => handle_close(backend, caller, args).await,
        _ => Err(Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "unknown_path",
            "Unknown device path",
            false,
        ))),
    };
    res.unwrap_or_else(|err| *err)
}

async fn handle_list<B: DeviceBackend + ?Sized>(
    backend: &B,
    caller: &Caller,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceResult>> {
    if let Some(refusal) = access_refusal(backend).await {
        return Err(Box::new(refusal));
    }
    let input: DeviceListArgs = parse_args(args)?;
    let state = backend.list().await.map_err(map_device_error)?;
    if state.host_status == DeviceHostStatus::Disabled {
        return Err(Box::new(device_support_disabled_error()));
    }
    let host_id = resolve_host_id(&state.hosts, input.host_id.as_deref())?;
    let host_statuses: BTreeMap<_, _> = state
        .host_statuses
        .into_iter()
        .filter(|(id, _)| host_id.as_deref().is_none_or(|w| w == id))
        .collect();
    let hosts: Vec<_> = state
        .hosts
        .into_iter()
        .filter(|h| host_id.as_deref().is_none_or(|w| w == h.id))
        .collect();
    let devices: Vec<_> = state
        .devices
        .into_iter()
        .filter(|d| host_id.as_deref().is_none_or(|w| w == d.host_id))
        .collect();
    let open: Vec<Value> = state
        .sessions
        .into_iter()
        .filter(|s| {
            s.thread_id == caller.thread_id.as_str()
                && host_id.as_deref().is_none_or(|w| w == s.host_id)
        })
        .map(|s| json!({ "hostId": s.host_id, "deviceId": s.device_id }))
        .collect();
    Ok(SurfaceResult::ok(
        json!({ "hostStatuses": host_statuses, "hosts": hosts, "devices": devices, "open": open }),
    ))
}

async fn handle_open<B: DeviceBackend + ?Sized>(
    backend: &B,
    caller: &Caller,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceResult>> {
    // Check 1: before discovery/boot (v1 handlers.ts:213).
    if let Some(refusal) = access_refusal(backend).await {
        return Err(Box::new(refusal));
    }
    let input: DeviceOpenArgs = parse_args(args)?;
    let state = backend.list().await.map_err(map_device_error)?;
    if state.host_status == DeviceHostStatus::Disabled {
        return Err(Box::new(device_support_disabled_error()));
    }
    let host_id = resolve_host_id(&state.hosts, input.host_id.as_deref())?;
    let effective_host = host_id.as_deref().unwrap_or(LOCAL_DEVICE_HOST_ID);
    let resolved_alias = input
        .device_id
        .as_deref()
        .map(|d| backend.resolve_device_alias(effective_host, d));
    let pick = |state: &DeviceServiceState| {
        pick_device_with_alias(
            state,
            caller.thread_id.as_str(),
            input.device_id.as_deref(),
            resolved_alias.as_deref(),
            input.platform,
            host_id.as_deref(),
        )
    };
    let mut picked = pick(&state);
    if picked.is_err()
        && input.platform != Some(DevicePlatform::Ios)
        && let Some(device_id) = resolved_alias.as_deref()
    {
        let back = backend
            .await_android_phone(effective_host, device_id)
            .await
            .map_err(map_device_error)?;
        let state = backend.state().await;
        if state.host_status == DeviceHostStatus::Disabled {
            return Err(Box::new(device_support_disabled_error()));
        }
        if back {
            picked = pick(&state);
        }
    }
    let target = picked?;
    if target.paused == Some(true) {
        let source = backend.pause_source(&target.host_id, &target.id);
        // One that is turned off is started first, and has to work before its pause ends.
        let starts_first = !target.booted
            && !target.physical
            && matches!(source, Some(SIDECAR_TRANSITION | "unknown"));
        if !starts_first
            && !backend
                .recover_transition_pause(&target.host_id, &target.id)
                .await
        {
            // A person may have paused it during the recovery.
            let source = backend.pause_source(&target.host_id, &target.id);
            return Err(Box::new(device_paused_error(&target.id, source)));
        }
    }
    let had_session = state.sessions.iter().any(|s| {
        s.thread_id == caller.thread_id.as_str()
            && s.host_id == target.host_id
            && s.device_id == target.id
    });
    let session = backend
        .open(DeviceOpenInput {
            thread_id: caller.thread_id.as_str().to_owned(),
            host_id: Some(target.host_id.clone()),
            device_id: target.id.clone(),
            platform: target.platform,
            boot: Some(true),
        })
        .await
        .map_err(map_device_error)?;
    // Check 2: after boot/open, before building agent target metadata (v1 handlers.ts:232).
    if let Some(refusal) = access_refusal(backend).await {
        release_session(
            backend,
            caller.thread_id.as_str(),
            session.host_id,
            session.device_id,
        )
        .await;
        return Err(Box::new(refusal));
    }
    let mut device = backend
        .state()
        .await
        .devices
        .into_iter()
        .find(|d| d.host_id == session.host_id && d.id == session.device_id)
        .unwrap_or(target);
    // The device that started may have another id, and a pause under it.
    if device.paused == Some(true) {
        if !backend
            .recover_transition_pause(&device.host_id, &device.id)
            .await
        {
            let source = backend.pause_source(&device.host_id, &device.id);
            let refusal = device_paused_error(&device.id, source);
            // One the thread had before stays open.
            if !had_session {
                release_session(
                    backend,
                    caller.thread_id.as_str(),
                    device.host_id,
                    device.id,
                )
                .await;
            }
            return Err(Box::new(refusal));
        }
        device.paused = None;
    }
    let agent = match backend
        .agent_target(
            caller.thread_id.as_str(),
            &device.host_id,
            &device.id,
            device.platform,
        )
        .await
    {
        Ok(agent) => agent,
        Err(err) => {
            release_session(
                backend,
                caller.thread_id.as_str(),
                device.host_id,
                device.id,
            )
            .await;
            return Err(map_device_error(err));
        }
    };
    // Check 3: right before returning daemon flags/credentials (v1 handlers.ts:268).
    if let Some(refusal) = access_refusal(backend).await {
        release_session(
            backend,
            caller.thread_id.as_str(),
            device.host_id,
            device.id,
        )
        .await;
        return Err(Box::new(refusal));
    }
    let mut payload = json!({
        "device": device,
        "quickStart": agent.quick_start,
    });
    if !agent.command.is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert(
            "agentDevice".to_owned(),
            json!({ "command": agent.command, "targetArgs": agent.target_args }),
        );
    }
    if device.platform == DevicePlatform::Ios
        && device.physical
        && let Some(obj) = payload.as_object_mut()
    {
        let mut phys_meta = json!({
            "udid": device.id,
            "basePath": format!("/api/device/physical-ios/{}", device.id),
            "transport": device.transport,
        });
        if let Some(base_url) = backend.local_host_base_url()
            && let Some(phys_obj) = phys_meta.as_object_mut()
        {
            phys_obj.insert("baseUrl".to_owned(), Value::String(base_url));
        }
        obj.insert("physicalIos".to_owned(), phys_meta);
    }
    Ok(SurfaceResult::ok(payload))
}

async fn handle_screenshot<B: DeviceBackend + ?Sized>(
    backend: &B,
    caller: &Caller,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceResult>> {
    if let Some(refusal) = access_refusal(backend).await {
        return Err(Box::new(refusal));
    }
    let input: DeviceScreenshotArgs = parse_args(args)?;
    let state = backend.state().await;
    let selected_host = resolve_host_id(&state.hosts, input.host_id.as_deref())?;
    let host_id = if input.device_id.is_none() {
        selected_host
    } else {
        selected_host.or_else(|| Some(LOCAL_DEVICE_HOST_ID.to_owned()))
    };
    let Some(target) = state.sessions.iter().rev().find(|s| {
        s.thread_id == caller.thread_id.as_str()
            && host_id.as_deref().is_none_or(|h| s.host_id == h)
            && input.device_id.as_deref().is_none_or(|d| {
                if s.device_id == d {
                    return true;
                }
                let resolved = backend.resolve_device_alias(&s.host_id, d);
                if resolved == s.device_id {
                    return true;
                }
                find_device_by_id_or_avd(&state.devices, &s.host_id, d, &resolved)
                    .is_some_and(|dev| dev.id == s.device_id)
            })
    }) else {
        let message = match &input.device_id {
            None => "No device is open in this thread. Call goat_device_open first.".to_owned(),
            Some(id) => format!(
                "Device {id} on host {} is not open in this thread. Call goat_device_open first.",
                host_id.as_deref().unwrap_or(LOCAL_DEVICE_HOST_ID)
            ),
        };
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "device_not_open",
            message,
            false,
        )));
    };
    let shot = backend
        .screenshot(Some(&target.host_id), &target.device_id)
        .await
        .map_err(|err| {
            Box::new(SurfaceResult::err(
                map_error_code(err.code),
                err.reason.clone(),
                screenshot_failure_text(&err),
                err.retryable,
            ))
        })?;
    let (pw, ph) = png_dimensions(&shot.bytes);
    let device_json = state
        .devices
        .iter()
        .find(|d| d.host_id == target.host_id && d.id == target.device_id)
        .and_then(|d| serde_json::to_value(d).ok())
        .unwrap_or_else(|| json!({ "id": target.device_id, "hostId": target.host_id }));
    let image_ref = crate::util::new_id("device-screenshot");
    Ok(SurfaceResult::Ok {
        value: json!({
            "device": device_json,
            "imageRef": image_ref,
            "screenshot": { "mimeType": shot.mime_type, "width": shot.width.unwrap_or(pw), "height": shot.height.unwrap_or(ph) }
        }),
        meta: None,
        images: vec![AppImage {
            image_ref,
            mime_type: shot.mime_type,
            bytes: shot.bytes,
        }],
    })
}

async fn handle_close<B: DeviceBackend + ?Sized>(
    backend: &B,
    caller: &Caller,
    args: Value,
) -> Result<SurfaceResult, Box<SurfaceResult>> {
    // Closing stays available after revocation so an agent can release its device (v1 handlers.ts:315-316).
    let input: DeviceCloseArgs = parse_args(args)?;
    let host_id = if input.host_id.is_some() {
        resolve_host_id(&backend.state().await.hosts, input.host_id.as_deref())?
    } else {
        None
    };
    backend
        .close(DeviceCloseInput {
            thread_id: caller.thread_id.as_str().to_owned(),
            host_id,
            device_id: input.device_id,
            shutdown: input.shutdown,
        })
        .await
        .map_err(map_device_error)?;
    Ok(SurfaceResult::ok(json!({})))
}

#[cfg(test)]
#[path = "device_dispatch_tests.rs"]
mod tests;
