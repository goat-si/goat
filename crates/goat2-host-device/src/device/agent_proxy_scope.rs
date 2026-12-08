//! Project ownership rules of the agent-device daemon proxy: which requests a project token may send, how a request
//! is pinned to the device `device.open` granted, and which artifacts a project may download.

use std::collections::{HashMap, VecDeque};

use axum::http::{HeaderMap, Method};
use serde_json::{Map, Value, json};

use super::super::{DeviceError, DevicePlatform, DeviceService};
use super::{ProxyTokenScope, SessionGrant, ct_eq};

/// Commands that run script files the proxy cannot read; a script line could select another device.
const SCRIPT_COMMANDS: [&str; 2] = ["replay", "test"];
/// Flag or input keys that pick a device the proxy cannot check against the grant, or move the session into a
/// tenant or lease namespace the proxy does not see.
const UNSCOPED_KEYS: [&str; 7] = [
    "device",
    "tenant",
    "sessionIsolation",
    "leaseId",
    "leaseBackend",
    "iosSimulatorDeviceSet",
    "androidDeviceAllowlist",
];
const UNSCOPED_META: [&str; 3] = ["tenantId", "sessionIsolation", "leaseId"];
/// Artifact ids remembered per project; the oldest are forgotten first.
const MAX_ARTIFACT_GRANTS: usize = 4096;
const REFUSED: &str = "This agent-device request selects a device or session outside the one device.open granted. Pass only the --platform, --udid, --config and --session flags from device.open.";
const SCRIPT_REFUSED: &str = "agent-device replay and test scripts are not available through GOAT's device proxy; run their commands one by one or with batch.";

fn is_set(value: Option<&Value>) -> bool {
    value.is_some_and(|v| !v.is_null())
}

fn selector_keys(platform: DevicePlatform) -> (&'static str, &'static str) {
    match platform {
        DevicePlatform::Ios => ("udid", "serial"),
        DevicePlatform::Android => ("serial", "udid"),
    }
}

/// Refuse selector keys of one flags or input object that name anything but the granted session and device.
fn check_selectors(
    obj: &Map<String, Value>,
    session: &str,
    grant: &SessionGrant,
) -> Result<(), &'static str> {
    let (id_key, other_key) = selector_keys(grant.platform);
    let differs = |key: &str, want: &str| {
        is_set(obj.get(key)) && obj.get(key).and_then(Value::as_str) != Some(want)
    };
    if UNSCOPED_KEYS.iter().any(|k| is_set(obj.get(*k)))
        || is_set(obj.get(other_key))
        || differs(id_key, &grant.device_id)
        || differs("platform", grant.platform.as_str())
        || differs("session", session)
    {
        return Err(REFUSED);
    }
    Ok(())
}

/// Check `holder.input` (structured command input, where CLI flags become camelCase keys).
fn check_input(
    holder: &Map<String, Value>,
    session: &str,
    grant: &SessionGrant,
) -> Result<(), &'static str> {
    match holder.get("input") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Object(input)) => check_selectors(input, session, grant),
        Some(_) => Err(REFUSED),
    }
}

/// Check `holder.flags` and pin it to the granted platform and device id, so the daemon never picks a device.
fn pin_flags<'a>(
    holder: &'a mut Map<String, Value>,
    session: &str,
    grant: &SessionGrant,
) -> Result<&'a mut Map<String, Value>, &'static str> {
    let flags = holder.entry("flags").or_insert(Value::Null);
    if flags.is_null() {
        *flags = json!({});
    }
    let flags = flags.as_object_mut().ok_or(REFUSED)?;
    check_selectors(flags, session, grant)?;
    flags.insert("platform".to_owned(), json!(grant.platform.as_str()));
    flags.insert(
        selector_keys(grant.platform).0.to_owned(),
        json!(grant.device_id),
    );
    Ok(flags)
}

/// Check one `agent_device.command` against its session grant and pin it, and every batch step in it, to the
/// granted device. The bound-session lock makes the daemon refuse a selector that differs from the session's device.
pub(super) fn pin_session_request(
    params: &mut Map<String, Value>,
    session: &str,
    grant: &SessionGrant,
) -> Result<(), &'static str> {
    let is_script = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .is_some_and(|c| SCRIPT_COMMANDS.contains(&c))
    };
    if is_script(params.get("command")) {
        return Err(SCRIPT_REFUSED);
    }
    let meta = params.entry("meta").or_insert(Value::Null);
    if meta.is_null() {
        *meta = json!({});
    }
    let meta = meta.as_object_mut().ok_or(REFUSED)?;
    if UNSCOPED_META.iter().any(|k| is_set(meta.get(*k))) {
        return Err(REFUSED);
    }
    meta.insert("lockPolicy".to_owned(), json!("reject"));
    meta.insert("lockPlatform".to_owned(), json!(grant.platform.as_str()));
    check_input(params, session, grant)?;
    let flags = pin_flags(params, session, grant)?;
    if let Some(steps) = flags.get_mut("batchSteps").filter(|v| !v.is_null()) {
        for step in steps.as_array_mut().ok_or(REFUSED)? {
            let step = step.as_object_mut().ok_or(REFUSED)?;
            if is_script(step.get("command")) {
                return Err(SCRIPT_REFUSED);
            }
            check_input(step, session, grant)?;
            pin_flags(step, session, grant)?;
        }
    }
    Ok(())
}

/// Artifact ids the daemon returned to each project; a project downloads only its own.
#[derive(Default)]
pub(super) struct ArtifactGrants {
    by_id: HashMap<String, ProxyTokenScope>,
    order: VecDeque<String>,
}

impl ArtifactGrants {
    /// Remember as `scope`'s the artifacts a successful daemon response lists in `result.data.artifacts`
    /// (or `result.data.artifactId`), for each complete JSON line of `lines` (one JSON body, or NDJSON
    /// `{"type":"progress",...}` records followed by `{"type":"response","response":{...}}`). Only those
    /// daemon-built result fields count: the echoed JSON-RPC id, errors, progress events, and other fields
    /// can carry caller text. An id keeps its first owner, so no response can move another project's artifact.
    pub(super) fn record_lines(&mut self, scope: &ProxyTokenScope, lines: &[u8]) {
        for line in lines.split(|b| *b == b'\n') {
            let Ok(parsed) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            // `meta.requestProgress` (`agent-device@0.21.36`) streams NDJSON progress events and wraps
            // the final JSON-RPC object in `{"type":"response","response":<jsonrpc>}`. Plain HTTP RPC
            // responses carry the JSON-RPC object directly at top level.
            let response = match parsed.get("type").and_then(Value::as_str) {
                Some("progress") => continue,
                Some("response") => {
                    let Some(inner) = parsed.get("response").filter(|v| v.is_object()) else {
                        continue;
                    };
                    inner
                }
                _ => &parsed,
            };
            let result = &response["result"];
            if !response["error"].is_null() || result["ok"] != json!(true) {
                continue;
            }
            let data = &result["data"];
            if let Some(artifacts) = data["artifacts"].as_array() {
                for id in artifacts.iter().filter_map(|a| a["artifactId"].as_str()) {
                    if !self.by_id.contains_key(id) {
                        self.by_id.insert(id.to_owned(), scope.clone());
                        self.order.push_back(id.to_owned());
                    }
                }
            }
            if let Some(id) = data["artifactId"].as_str()
                && !self.by_id.contains_key(id)
            {
                self.by_id.insert(id.to_owned(), scope.clone());
                self.order.push_back(id.to_owned());
            }
        }
        while self.order.len() > MAX_ARTIFACT_GRANTS {
            if let Some(old) = self.order.pop_front() {
                self.by_id.remove(&old);
            }
        }
    }

    /// Whether the percent-encoded path segment `raw_id` names an artifact returned to `scope`.
    pub(super) fn owned_by(&self, raw_id: &str, scope: &ProxyTokenScope) -> bool {
        percent_decode(raw_id).is_some_and(|id| self.by_id.get(&id) == Some(scope))
    }

    pub(super) fn retain(&mut self, keep: impl Fn(&ProxyTokenScope) -> bool) {
        self.by_id.retain(|_, scope| keep(scope));
        let by_id = &self.by_id;
        self.order.retain(|id| by_id.contains_key(id));
    }
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(raw.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

impl DeviceService {
    /// Grant `session` to the thread's project only while the thread holds `device_id` open. The check and the grant
    /// run under the state lock `publish` holds while it revokes dropped sessions, so a close that races
    /// `device.open` never leaves a grant behind.
    pub(in crate::device) fn grant_open_session(
        &self,
        thread_id: &str,
        session: &str,
        host_id: &str,
        project_id: Option<&str>,
        device_id: &str,
        platform: DevicePlatform,
    ) -> Result<(), DeviceError> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let open =
            guard.state.sessions.iter().any(|s| {
                s.thread_id == thread_id && s.host_id == host_id && s.device_id == device_id
            });
        if !open {
            return Err(DeviceError::permission_denied(
                "device_not_open",
                "This thread no longer has the device open; call device.open again.",
            ));
        }
        self.agent_proxy
            .grant_session(session, host_id, project_id, device_id, platform);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProxyRouteKind {
    Health,
    Rpc,
    UploadPreflight,
    UploadBody,
    Artifact,
    /// `GET /sessions/<session>/requests/<id>/diagnostics`; the session must be the caller's.
    Diagnostics,
}

pub(super) fn normalize_proxy_route(raw_path: &str) -> Option<&str> {
    let lower = raw_path.to_ascii_lowercase();
    if raw_path.contains("..")
        || raw_path.contains('\\')
        || raw_path.contains('\0')
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return None;
    }
    if raw_path == "/agent-device" {
        return Some("/");
    }
    if let Some(rest) = raw_path.strip_prefix("/agent-device/") {
        return Some(&raw_path[raw_path.len() - rest.len() - 1..]);
    }
    Some(raw_path)
}

pub(super) fn classify_route(method: &Method, path: &str) -> Option<ProxyRouteKind> {
    if *method == Method::GET && path == "/health" {
        return Some(ProxyRouteKind::Health);
    }
    if *method == Method::POST && path == "/rpc" {
        return Some(ProxyRouteKind::Rpc);
    }
    if *method == Method::POST && path == "/upload/preflight" {
        return Some(ProxyRouteKind::UploadPreflight);
    }
    if *method == Method::POST && (path == "/upload" || path == "/upload/finalize") {
        return Some(ProxyRouteKind::UploadBody);
    }
    if *method == Method::PUT
        && let Some(id) = path.strip_prefix("/upload/direct/")
        && !id.is_empty()
        && !id.contains('/')
    {
        return Some(ProxyRouteKind::UploadBody);
    }
    if *method == Method::GET {
        if path == "/artifacts" || path == "/artifacts/" {
            return Some(ProxyRouteKind::Artifact);
        }
        if let Some(rest) = path.strip_prefix("/artifacts/")
            && !rest.is_empty()
            && !rest.contains('/')
        {
            return Some(ProxyRouteKind::Artifact);
        }
        let segs: Vec<&str> = path.split('/').collect();
        if segs.len() == 6
            && segs[1] == "sessions"
            && !segs[2].is_empty()
            && segs[3] == "requests"
            && !segs[4].is_empty()
            && segs[5] == "diagnostics"
        {
            return Some(ProxyRouteKind::Diagnostics);
        }
    }
    None
}

pub(super) fn extract_header_tokens(headers: &HeaderMap) -> (Option<&str>, Option<&str>) {
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            let prefix = raw.get(..7)?;
            if prefix.eq_ignore_ascii_case("bearer ") {
                Some(raw[7..].trim())
            } else {
                None
            }
        })
        .filter(|s| !s.is_empty());
    let header_tok = headers
        .get("x-agent-device-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    (bearer, header_tok)
}

pub(super) fn reconcile_client_token<'a>(
    bearer: Option<&'a str>,
    header_tok: Option<&'a str>,
    body_tok: Option<&'a str>,
) -> Option<&'a str> {
    let mut chosen: Option<&'a str> = None;
    for candidate in [bearer, header_tok, body_tok].into_iter().flatten() {
        if let Some(prev) = chosen {
            if !ct_eq(prev.as_bytes(), candidate.as_bytes()) {
                return None;
            }
        } else {
            chosen = Some(candidate);
        }
    }
    chosen
}
