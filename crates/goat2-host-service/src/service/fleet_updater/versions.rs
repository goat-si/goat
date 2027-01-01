//! Version and role text: OpenCodex role and sync answers, Grok CLI update checks, broken-shim
//! version diagnostics, platform strings and bounded version fetches.

use super::*;

/// Earliest OpenCodex release family that can participate in Remote Link (Home/Child).
/// Older 2.x builds (such as 2.5.4) predate `ocx link` and `--json` status output; when their
/// on-disk `~/.opencodex` state is verified readable and completely free of Remote Link artifacts,
/// they can safely be treated as Standalone.
pub(super) const OCX_REMOTE_LINK_SINCE: [u64; 3] = [2, 50, 0];

/// Upper bound when reading local OpenCodex metadata files (`config.json`, `hub-state.json`)
/// during fallback role detection. Larger files fail closed (`Unreadable`).
pub(super) const MAX_OPENCODEX_CONFIG_BYTES: u64 = 256 * 1024;

/// Maximum bytes kept for a sanitized broken-shim `--version` diagnostic line.
pub(super) const MAX_VERSION_DIAGNOSTIC_BYTES: usize = 240;

const OPENCODEX_ROLE_JSON_KEYS: &[&str] = &[
    "role",
    "runtimeRole",
    "link",
    "runtime",
    "links",
    "child",
    "client",
    "schemaVersion",
];

fn is_opencodex_role_json_object(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|obj| {
        OPENCODEX_ROLE_JSON_KEYS
            .iter()
            .any(|key| obj.contains_key(*key))
    })
}

/// Extracts a JSON value from `raw`: first tries parsing the whole ANSI-stripped text directly;
/// if surrounding non-JSON log/warning lines are present, scans line starts beginning with `{` for
/// complete standalone JSON objects matching `accept_embedded` and returns the last match.
fn extract_json_value(
    raw: &str,
    accept_embedded: impl Fn(&serde_json::Value) -> bool,
) -> Option<serde_json::Value> {
    let clean = runtime_install::strip_ansi(raw);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Some(value);
    }
    let mut found: Option<serde_json::Value> = None;
    let mut offset = 0usize;
    let mut skip_until = 0usize;
    for line in clean.split_inclusive('\n') {
        if offset < skip_until {
            offset += line.len();
            continue;
        }
        let trimmed_start = line.trim_start_matches([' ', '\t', '\r']);
        if trimmed_start.starts_with('{') {
            let start = offset + (line.len() - trimmed_start.len());
            let slice = &clean[start..];
            let mut stream =
                serde_json::Deserializer::from_str(slice).into_iter::<serde_json::Value>();
            if let Some(Ok(val)) = stream.next() {
                let end = stream.byte_offset();
                skip_until = start + end;
                let trailing = &slice[end..];
                let ends_cleanly = trailing
                    .split(['\n', '\r'])
                    .next()
                    .is_none_or(|rest| rest.trim().is_empty());
                if ends_cleanly && val.is_object() && accept_embedded(&val) {
                    found = Some(val);
                }
            }
        }
        offset += line.len();
    }
    found
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParsedRoleValue {
    Role(OpenCodexRole),
    Standalone,
    Unknown,
}

fn parse_role_str(raw: &str) -> ParsedRoleValue {
    match raw.trim().to_ascii_lowercase().as_str() {
        "home" | "hub" => ParsedRoleValue::Role(OpenCodexRole::Home),
        "child" | "client" => ParsedRoleValue::Role(OpenCodexRole::Child),
        "standalone" | "none" => ParsedRoleValue::Standalone,
        _ => ParsedRoleValue::Unknown,
    }
}

fn extract_explicit_roles(value: &serde_json::Value) -> Result<Option<ParsedRoleValue>, String> {
    let candidates = [
        value.get("link").and_then(|l| l.get("role")),
        value.get("link").and_then(|l| l.get("runtimeRole")),
        value.get("role"),
        value.get("runtimeRole"),
        value.get("runtime").and_then(|r| r.get("role")),
        value.get("runtime").and_then(|r| r.get("runtimeRole")),
    ];
    let mut resolved: Option<ParsedRoleValue> = None;
    for raw in candidates.into_iter().flatten().filter(|v| !v.is_null()) {
        let parsed = match raw.as_str() {
            Some(text) => parse_role_str(text),
            None => ParsedRoleValue::Unknown,
        };
        if parsed == ParsedRoleValue::Unknown {
            return Err(format!(
                "it reported the role {}",
                crate::ssh::host_prepare::command_output_text(&raw.to_string(), None, 64)
            ));
        }
        if let Some(prev) = resolved
            && prev != parsed
        {
            return Err("its link status reported conflicting roles".to_owned());
        }
        resolved = Some(parsed);
    }
    Ok(resolved)
}

fn is_nonempty_json_indicator(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(_) => true,
        serde_json::Value::String(s) => !s.trim().is_empty(),
        serde_json::Value::Array(arr) => !arr.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
    }
}

fn json_structural_indicators(value: &serde_json::Value) -> (bool, bool) {
    let has_child = value.get("client").is_some_and(|c| {
        ["link", "serverUrl"]
            .iter()
            .any(|key| c.get(*key).is_some_and(is_nonempty_json_indicator))
    }) || value
        .get("child")
        .and_then(|c| c.get("attached"))
        .and_then(serde_json::Value::as_bool)
        == Some(true)
        || value
            .get("child")
            .and_then(|c| c.get("alias"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
    // Only Remote-Link-scoped `link.listener.state` indicates a Home listener; never read
    // top-level `listener.state`, which may belong to a local Codex proxy on any machine.
    let has_home = value
        .get("link")
        .and_then(|l| l.get("listener"))
        .and_then(|l| l.get("state"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "on" | "running" | "listening" | "active"
            )
        });
    (has_child, has_home)
}

fn read_opencodex_role_from_json_value(value: &serde_json::Value) -> RoleRead {
    if !value.is_object() {
        return RoleRead::Unknown("its link status was not a JSON object".into());
    }
    let (has_child, has_home) = json_structural_indicators(value);
    match extract_explicit_roles(value) {
        Err(why) => RoleRead::Unknown(why),
        Ok(Some(ParsedRoleValue::Role(role))) => {
            if (role == OpenCodexRole::Home && has_child)
                || (role == OpenCodexRole::Child && has_home)
            {
                return RoleRead::Unknown("its link status reported conflicting roles".into());
            }
            RoleRead::Role(role)
        }
        Ok(Some(ParsedRoleValue::Standalone)) => {
            if has_child || has_home {
                return RoleRead::Unknown("its link status reported conflicting roles".into());
            }
            RoleRead::Standalone
        }
        Ok(Some(ParsedRoleValue::Unknown)) => {
            RoleRead::Unknown("it reported an unknown role".into())
        }
        Ok(None) => {
            if has_child && has_home {
                return RoleRead::Unknown("its link status reported conflicting roles".into());
            }
            if has_child {
                return RoleRead::Role(OpenCodexRole::Child);
            }
            if has_home {
                return RoleRead::Role(OpenCodexRole::Home);
            }
            if value.get("error").is_some_and(is_nonempty_json_indicator) {
                return RoleRead::Unknown("its link status reported an error".into());
            }
            RoleRead::Standalone
        }
    }
}

fn strip_leading_decorations(line: &str) -> &str {
    line.trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
}

fn parse_opencodex_role_from_plain_text(clean: &str) -> Option<RoleRead> {
    let mut found: Option<ParsedRoleValue> = None;
    let mut record = |next: ParsedRoleValue| -> Result<(), ()> {
        if let Some(prev) = found
            && prev != next
        {
            return Err(());
        }
        found = Some(next);
        Ok(())
    };
    for raw_line in clean.lines() {
        let line = strip_leading_decorations(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower
            .strip_prefix("role:")
            .or_else(|| lower.strip_prefix("runtime role:"))
            .or_else(|| lower.strip_prefix("link role:"))
        {
            let word = rest
                .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';'))
                .find(|t| !t.is_empty())
                .unwrap_or("");
            let parsed = parse_role_str(word);
            if parsed == ParsedRoleValue::Unknown {
                return Some(RoleRead::Unknown(format!(
                    "it reported the role {}",
                    crate::ssh::host_prepare::command_output_text(word, None, 64)
                )));
            }
            if record(parsed).is_err() {
                return Some(RoleRead::Unknown(
                    "its link status reported conflicting roles".into(),
                ));
            }
            continue;
        }
        if let Some(rest) = lower.strip_prefix("remote link home:") {
            let val = rest.trim();
            if !val.is_empty()
                && !val.starts_with("disconnected")
                && !val.starts_with("none")
                && !val.starts_with("off")
                && !val.starts_with("not ")
                && record(ParsedRoleValue::Role(OpenCodexRole::Child)).is_err()
            {
                return Some(RoleRead::Unknown(
                    "its link status reported conflicting roles".into(),
                ));
            }
            continue;
        }
        if lower.starts_with("state from home ")
            && record(ParsedRoleValue::Role(OpenCodexRole::Child)).is_err()
        {
            return Some(RoleRead::Unknown(
                "its link status reported conflicting roles".into(),
            ));
        }
        if let Some(rest) = lower.strip_prefix("remote link listener:") {
            let val = rest.trim();
            if (val.starts_with("on")
                || val.starts_with("running")
                || val.starts_with("listening")
                || val.starts_with("active"))
                && record(ParsedRoleValue::Role(OpenCodexRole::Home)).is_err()
            {
                return Some(RoleRead::Unknown(
                    "its link status reported conflicting roles".into(),
                ));
            }
        }
    }
    match found? {
        ParsedRoleValue::Role(role) => Some(RoleRead::Role(role)),
        ParsedRoleValue::Standalone => Some(RoleRead::Standalone),
        ParsedRoleValue::Unknown => None,
    }
}

/// Parses an [`OpenCodexRole`] from JSON output of `ocx link status --json` or `ocx status --json`.
#[must_use]
pub fn parse_opencodex_role_from_json(raw: &str) -> Option<OpenCodexRole> {
    let value = extract_json_value(raw, is_opencodex_role_json_object)?;
    read_opencodex_role_from_json_value(&value).role()
}

/// What a machine's OpenCodex said about its Home/Child role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleRead {
    Role(OpenCodexRole),
    /// It answered its link status with no role: neither a Home nor a Child.
    Standalone,
    /// It could not be asked or its answer could not be read: it may be a Child.
    Unknown(String),
    /// It gave no answer, to its version or its role. It may be the Home, or a Child at work.
    Silent,
}

/// What the check and the sync say about a machine with [RoleRead::Silent].
pub(crate) const SILENT_OPENCODEX: &str = "OpenCodex gave no answer, so GOAT cannot tell whether this machine is the Home or a Child; its row in the update check says why";

impl RoleRead {
    #[must_use]
    pub fn role(&self) -> Option<OpenCodexRole> {
        match self {
            Self::Role(role) => Some(*role),
            _ => None,
        }
    }

    /// Why nobody knows the role, when it may be a Child.
    #[must_use]
    pub fn unknown(&self) -> Option<&str> {
        match self {
            Self::Unknown(why) => Some(why),
            Self::Silent => Some("GOAT got no answer from it in time"),
            Self::Role(_) | Self::Standalone => None,
        }
    }
}

/// Reads `ocx link status --json` (or `ocx status --json`): a known role, a confirmed standalone
/// machine (a JSON object with no role anywhere), or unknown, which callers treat as "may be a
/// Child" and refuse.
#[must_use]
pub fn read_opencodex_role(exit_ok: bool, stdout: &str) -> RoleRead {
    if !exit_ok {
        return RoleRead::Unknown("its link status command failed".into());
    }
    let clean = runtime_install::strip_ansi(stdout);
    if let Some(value) = extract_json_value(&clean, is_opencodex_role_json_object) {
        return read_opencodex_role_from_json_value(&value);
    }
    parse_opencodex_role_from_plain_text(&clean)
        .unwrap_or_else(|| RoleRead::Unknown("its link status was not JSON".into()))
}

/// Tri-state result of inspecting an on-disk OpenCodex link artifact: any I/O error, symlink, or
/// unrecognized schema maps to [`Self::Unreadable`] so fallback role detection fails closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiskProbeState {
    Absent,
    Present,
    Unreadable,
}

/// Tri-state result of reading `~/.opencodex/config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DiskConfigState {
    Absent,
    Parsed(serde_json::Value),
    Unreadable,
}

/// Snapshot of local `~/.opencodex` role/link artifacts for fail-closed fallback role detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiskOpenCodexState {
    pub dir_readable: bool,
    pub config: DiskConfigState,
    pub child_links: DiskProbeState,
    pub home_links: DiskProbeState,
}

/// Whether an `Unknown` role read from a CLI command is eligible for fallback (`status --json`
/// or local disk check for legacy builds). Explicit CLI refusals (conflicts, unknown roles,
/// non-object JSON, JSON errors) must fail closed immediately and never fall through.
pub(super) fn is_role_fallback_eligible(read: &RoleRead) -> bool {
    matches!(
        read,
        RoleRead::Unknown(why)
            if why == "its link status command failed"
                || why == "its link status was not JSON"
                || why.starts_with("could not start ocx:")
    )
}

/// Evaluates `~/.opencodex/hub-state.json` fail-closed for Home link indicators.
pub(super) fn parse_hub_state_home_links(val: &serde_json::Value) -> DiskProbeState {
    if !val.is_object() {
        return DiskProbeState::Unreadable;
    }
    let has_links = ["links", "children", "tunnels", "devices"]
        .iter()
        .any(|key| {
            val.get(*key).is_some_and(|v| match v {
                serde_json::Value::Array(arr) => !arr.is_empty(),
                serde_json::Value::Object(map) => !map.is_empty(),
                _ => false,
            })
        });
    let listener_on = val
        .get("listener")
        .and_then(|l| l.get("state"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "on" | "running" | "listening" | "active"
            )
        });
    let explicit_role = match extract_explicit_roles(val) {
        Ok(role) => role,
        Err(_) => return DiskProbeState::Unreadable,
    };
    let known_schema = [
        "links", "children", "tunnels", "devices", "listener", "role",
    ]
    .iter()
    .any(|key| val.get(*key).is_some());
    match explicit_role {
        Some(ParsedRoleValue::Role(OpenCodexRole::Home)) => DiskProbeState::Present,
        Some(ParsedRoleValue::Role(OpenCodexRole::Child) | ParsedRoleValue::Unknown) => {
            DiskProbeState::Unreadable
        }
        Some(ParsedRoleValue::Standalone) => {
            if has_links || listener_on {
                DiskProbeState::Unreadable
            } else {
                DiskProbeState::Absent
            }
        }
        None => {
            if has_links || listener_on {
                DiskProbeState::Present
            } else if known_schema {
                DiskProbeState::Absent
            } else {
                DiskProbeState::Unreadable
            }
        }
    }
}

/// Evaluates local `~/.opencodex` disk state when the CLI could not report a role (e.g. legacy
/// pre-Remote-Link OpenCodex 2.5.4). Fails closed (`None`) on any unreadable state, contradiction,
/// or modern OpenCodex (`>= 2.50.0`) lacking an explicit role declaration.
pub(super) fn read_opencodex_role_from_disk(
    state: &DiskOpenCodexState,
    version_text: &str,
) -> Option<RoleRead> {
    if !state.dir_readable
        || state.child_links == DiskProbeState::Unreadable
        || state.home_links == DiskProbeState::Unreadable
        || matches!(state.config, DiskConfigState::Unreadable)
    {
        return None;
    }

    let (config_role, config_child, config_home) = match &state.config {
        DiskConfigState::Absent => (None, false, false),
        DiskConfigState::Unreadable => return None,
        DiskConfigState::Parsed(value) => {
            if !value.is_object() {
                return None;
            }
            let explicit = extract_explicit_roles(value).ok()?;
            let (child, home) = json_structural_indicators(value);
            (explicit, child, home)
        }
    };

    let child_indicator = config_child || state.child_links == DiskProbeState::Present;
    let home_indicator = config_home || state.home_links == DiskProbeState::Present;

    // Any contradiction fails closed.
    if child_indicator && home_indicator {
        return None;
    }
    match (config_role, child_indicator, home_indicator) {
        (Some(ParsedRoleValue::Unknown), _, _) => None,
        (Some(ParsedRoleValue::Role(OpenCodexRole::Home)), true, _) => None,
        (Some(ParsedRoleValue::Role(OpenCodexRole::Child)), _, true) => None,
        (Some(ParsedRoleValue::Standalone), true, _)
        | (Some(ParsedRoleValue::Standalone), _, true) => None,
        (Some(ParsedRoleValue::Role(role)), _, _) => Some(RoleRead::Role(role)),
        (None, true, true) => None,
        (None, true, false) => Some(RoleRead::Role(OpenCodexRole::Child)),
        (None, false, true) => Some(RoleRead::Role(OpenCodexRole::Home)),
        (Some(ParsedRoleValue::Standalone), false, false) => Some(RoleRead::Standalone),
        (None, false, false) => {
            // Only provably pre-Remote-Link OpenCodex builds (e.g. 2.5.4) with completely clean
            // on-disk state may be unblocked as Standalone without an explicit role declaration.
            runtime_install::version_triple(version_text)
                .filter(|v| *v < OCX_REMOTE_LINK_SINCE)
                .map(|_| RoleRead::Standalone)
        }
    }
}

/// Parsed answer of `grok update --check --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GrokUpdateCheck {
    pub latest_version: Option<String>,
    pub current_version: Option<String>,
    pub update_available: Option<bool>,
}

fn is_orderable_version(raw: &str) -> bool {
    let trimmed = raw.trim();
    is_valid_version_string(trimmed)
        && crate::service::fleet_latest::compare_versions(trimmed, trimmed).is_some()
}

fn is_grok_update_check_json(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|obj| {
        obj.contains_key("latestVersion")
            || obj.contains_key("updateAvailable")
            || obj.contains_key("installedVersion")
            || obj.contains_key("currentVersion")
    })
}

/// Parses JSON output of `grok update --check --json`, validating that version strings are
/// orderable (rejecting non-versions like `"unknown"` or `"latest"`).
pub(super) fn parse_grok_update_check(stdout: &str) -> Option<GrokUpdateCheck> {
    let value = extract_json_value(stdout, is_grok_update_check_json)?;
    if !value.is_object() {
        return None;
    }
    let read_ver = |keys: &[&str]| {
        keys.iter().find_map(|key| {
            value
                .get(*key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|v| is_orderable_version(v))
                .map(str::to_owned)
        })
    };
    let latest_version = read_ver(&["latestVersion", "targetVersion", "availableVersion"]);
    let current_version = read_ver(&["installedVersion", "currentVersion"]);
    let update_available = value
        .get("updateAvailable")
        .and_then(serde_json::Value::as_bool);
    if latest_version.is_none() && update_available != Some(false) {
        return None;
    }
    Some(GrokUpdateCheck {
        latest_version,
        current_version,
        update_available,
    })
}

/// Extracts a single sanitized, length-bounded diagnostic line from a failed `--version` probe
/// (stderr preferred over stdout), skipping bare Node warnings/internal frame headers when a
/// clearer error line follows.
pub(super) fn version_read_diagnostic(stderr: &str, stdout: &str) -> Option<String> {
    let pick_from = |raw: &str| -> Option<String> {
        let clean = runtime_install::strip_ansi(raw);
        let lines: Vec<String> = clean
            .lines()
            .map(|line| {
                line.chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect::<String>()
            })
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            return None;
        }
        let is_node_warning = |l: &str| l.starts_with("(node:") && l.contains("Warning:");
        let is_node_internal_frame = |l: &str| l.starts_with("node:internal/");
        let is_actionable = |l: &str| {
            let lower = l.to_ascii_lowercase();
            lower.contains("error:")
                || lower.contains("cannot find")
                || lower.contains("missing")
                || lower.contains("no such file")
                || lower.contains("not found")
                || lower.contains("enoent")
                || lower.contains("eacces")
                || lower.contains("permission denied")
                || lower.contains("bad interpreter")
                || lower.contains("not recognized")
        };
        let chosen = lines
            .iter()
            .find(|l| !is_node_internal_frame(l) && is_actionable(l))
            .or_else(|| {
                lines
                    .iter()
                    .find(|l| !is_node_warning(l) && !is_node_internal_frame(l))
            })
            .or_else(|| lines.first())?;
        let sanitized = crate::ssh::host_prepare::command_output_text(
            chosen,
            None,
            MAX_VERSION_DIAGNOSTIC_BYTES,
        );
        (!sanitized.is_empty()).then_some(sanitized)
    };
    pick_from(stderr).or_else(|| pick_from(stdout))
}

/// Parses the number of loaded models from `ocx sync --json` or plain-text `ocx sync` output.
#[must_use]
pub fn parse_opencodex_sync_models_count(raw: &str) -> u32 {
    let trimmed = raw.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(n) = value
            .get("modelsLoaded")
            .or_else(|| value.get("models_loaded"))
            .or_else(|| value.get("count"))
            .and_then(serde_json::Value::as_u64)
        {
            return u32::try_from(n).unwrap_or(u32::MAX);
        }
        if let Some(arr) = value.get("models").and_then(serde_json::Value::as_array) {
            return u32::try_from(arr.len()).unwrap_or(u32::MAX);
        }
    }
    // Fallback text scan: look for `<number> model(s)`.
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for window in tokens.windows(2) {
        let word = window[1]
            .trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_ascii_lowercase();
        if (word == "model" || word == "models")
            && let Ok(n) = window[0].parse::<u32>()
        {
            return n;
        }
    }
    0
}

pub(super) fn current_platform_string() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

pub(super) fn normalize_uname_platform(uname_s: &str, uname_m: &str) -> String {
    let os_norm = uname_s.trim().to_ascii_lowercase();
    let os = match os_norm.as_str() {
        "darwin" => "darwin",
        "linux" => "linux",
        "windows" | "mingw64_nt" | "msys_nt" => "windows",
        "" => return "unknown".to_string(),
        other => return format!("{other}-unknown"),
    };
    let arch_norm = uname_m.trim().to_ascii_lowercase();
    let arch = match arch_norm.as_str() {
        "x86_64" | "amd64" => "x64",
        "arm64" | "aarch64" => "arm64",
        "" => "unknown",
        other => other,
    };
    format!("{os}-{arch}")
}

pub(super) fn parse_answering_host_status(raw: &str) -> Result<Option<String>, ()> {
    let status: serde_json::Value = serde_json::from_str(raw).map_err(|_| ())?;
    if status.get("running").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(());
    }
    Ok(status
        .get("version")
        .and_then(serde_json::Value::as_str)
        .and_then(extract_version_token))
}

/// A version read from a command's output, redacted and bounded: probe snapshots keep it.
pub(super) fn extract_version_token(raw: &str) -> Option<String> {
    extract_version_text(raw)
        .map(|v| crate::ssh::host_prepare::command_output_text(&v, None, MAX_VERSION_TEXT_BYTES))
}

/// Most bytes of a version a probe keeps.
pub(super) const MAX_VERSION_TEXT_BYTES: usize = 128;

/// The version in a command's output: a JSON `version` field, else the first `1.2…` token on any
/// line, else a line that is a bare number (`42`, `v42`). ANSI escape sequences are stripped first.
/// None for anything else: a warning or an error message is never a version (#4769).
pub(super) fn extract_version_text(raw: &str) -> Option<String> {
    let clean = runtime_install::strip_ansi(raw);
    let lines: Vec<&str> = clean
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    for line in &lines {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(line)
            && let Some(v) = json.get("version").and_then(serde_json::Value::as_str)
        {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    let unprefixed = |text: &str| -> String { text.strip_prefix('v').unwrap_or(text).to_owned() };
    for line in &lines {
        for token in line.split_whitespace() {
            let cleaned = token.trim_matches([',', ';', '(', ')']);
            let stripped = unprefixed(cleaned);
            if stripped.chars().next().is_some_and(|c| c.is_ascii_digit()) && stripped.contains('.')
            {
                return Some(stripped);
            }
        }
    }
    lines
        .iter()
        .map(|line| unprefixed(line))
        .find(|line| line.bytes().all(|b| b.is_ascii_digit()) && !line.is_empty())
}

pub(super) const DEFAULT_NPM_REGISTRY_BASE_URL: &str = "https://registry.npmjs.org";
/// Reads a latest version out of a feed's response body.
pub(super) type VersionParser = fn(&[u8]) -> Option<String>;
pub(super) const VERSION_FETCH_TIMEOUT: Duration = Duration::from_secs(4);
pub(super) const VERSION_CACHE_TTL: Duration = Duration::from_secs(60);
pub(super) const MAX_VERSION_RESPONSE_BYTES: usize = 64 * 1024;

pub(super) fn is_valid_version_string(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed != "."
        && trimmed != ".."
        && trimmed.len() <= 128
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

pub(super) fn extract_json_version_field(value: &serde_json::Value) -> Option<String> {
    for key in [
        "latestVersion",
        "targetVersion",
        "availableVersion",
        "version",
        "latest",
        "tag",
    ] {
        if let Some(raw) = value.get(key).and_then(serde_json::Value::as_str) {
            let trimmed = raw.trim();
            if is_valid_version_string(trimmed) {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

pub(super) async fn fetch_bounded_text(
    url: &url::Url,
    timeout: Duration,
) -> Option<(u16, Vec<u8>)> {
    // Why a feed gave nothing stays in the log (host only; #4769), never only "unreachable".
    let host = url.host_str().unwrap_or_default().to_owned();
    match super::live_backend_feed::fetch_feed(url, timeout).await {
        Ok((status, body)) => {
            if status != 200 {
                tracing::debug!(%host, status, "version feed answered without a version");
            }
            Some((status, body))
        }
        Err(error) => {
            tracing::debug!(%host, %error, "version feed could not be read");
            None
        }
    }
}

/// The release a host feed names now (its `tag`, as [crate::update::release_source::version_from] reads it for the
/// fleet updater), for SSH host prepare to pin when it was given the feed and no version (live Nightly report
/// 2026-12-12). The feed is read only for that tag: the installer builds every download URL itself.
pub(crate) async fn current_host_feed_tag(
    feed: &url::Url,
    timeout: Duration,
) -> Result<String, String> {
    let (status, body) = super::live_backend_feed::fetch_feed(feed, timeout)
        .await
        .map_err(|e| e.to_string())?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    crate::update::release_source::version_from(
        crate::update::release_source::VersionDocument::HostFeed,
        &body,
    )
    .ok_or_else(|| "the feed names no valid release tag".to_owned())
}
