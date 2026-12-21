//! Version and role text: OpenCodex role and sync answers, platform strings and bounded version
//! fetches.

use super::*;

/// Parses an [`OpenCodexRole`] from JSON output of `ocx link status --json` or `ocx status --json`.
#[must_use]
pub fn parse_opencodex_role_from_json(raw: &str) -> Option<OpenCodexRole> {
    let value: serde_json::Value = serde_json::from_str(raw.trim()).ok()?;
    let role_str = value
        .get("link")
        .and_then(|link| link.get("role"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| value.get("role").and_then(serde_json::Value::as_str))
        .or_else(|| {
            value
                .get("runtime")
                .and_then(|rt| rt.get("role"))
                .and_then(serde_json::Value::as_str)
        })?;
    match role_str.trim().to_ascii_lowercase().as_str() {
        "home" | "hub" => Some(OpenCodexRole::Home),
        "child" | "client" => Some(OpenCodexRole::Child),
        _ => None,
    }
}

/// What a machine's OpenCodex said about its Home/Child role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleRead {
    Role(OpenCodexRole),
    /// It answered its link status with no role: neither a Home nor a Child.
    Standalone,
    /// It could not be asked or its answer could not be read: it may be a Child.
    Unknown(String),
}

impl RoleRead {
    #[must_use]
    pub fn role(&self) -> Option<OpenCodexRole> {
        match self {
            Self::Role(role) => Some(*role),
            _ => None,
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
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout.trim()) else {
        return RoleRead::Unknown("its link status was not JSON".into());
    };
    if !value.is_object() {
        return RoleRead::Unknown("its link status was not a JSON object".into());
    }
    let found = [
        value.get("link").and_then(|l| l.get("role")),
        value.get("role"),
        value.get("runtime").and_then(|r| r.get("role")),
    ]
    .into_iter()
    .flatten()
    .find(|v| !v.is_null());
    match found {
        None => RoleRead::Standalone,
        Some(role) => {
            match parse_opencodex_role_from_json(&serde_json::json!({ "role": role }).to_string()) {
                Some(role) => RoleRead::Role(role),
                None => RoleRead::Unknown(format!(
                    "it reported the role {}",
                    crate::ssh::host_prepare::command_output_text(&role.to_string(), None, 64)
                )),
            }
        }
    }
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
