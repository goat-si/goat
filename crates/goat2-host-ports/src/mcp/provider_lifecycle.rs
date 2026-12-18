//! Pure contracts, validators, OAuth origin allowlists, pre-reservation secretRef hashing,
//! secret scrubbers, and deterministic `aside repl --file -` stdin payload builder for the
//! 6 MCP provider lifecycle tools (`provider.add`, `provider.remove`, `provider.install`,
//! `provider.login`, `provider.auth_respond`, `provider.logout`).

use std::collections::BTreeMap;

use goat2_contracts::ProviderCodeMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// All 6 MCP provider lifecycle tool paths.
pub const LIFECYCLE_PATHS: &[&str] = &[
    "provider.add",
    "provider.remove",
    "provider.install",
    "provider.login",
    "provider.auth_respond",
    "provider.logout",
];

/// Maximum bounded wait for `provider.install` (`start` / `status`), in milliseconds.
pub const MAX_INSTALL_WAIT_MS: u64 = 15_000;

/// Returns `true` for the 6 provider lifecycle MCP paths handled by this module.
pub fn handles(path: &str) -> bool {
    LIFECYCLE_PATHS.contains(&path)
}

/// Arguments for `provider.add` (strictly additive, zero plaintext secret fields).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAddArgs {
    pub instance_id: String,
    pub driver: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub acp_agent_id: Option<String>,
    #[serde(default)]
    pub code_mode: Option<ProviderCodeMode>,
    #[serde(default)]
    pub use_system_login: Option<bool>,
    #[serde(default)]
    pub home_path: Option<String>,
    #[serde(default)]
    pub shadow_home_path: Option<String>,
    #[serde(default)]
    pub server_url: Option<String>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// Arguments for `provider.remove` (removes a non-default provider instance).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRemoveArgs {
    pub instance_id: String,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// Arguments for `provider.install` (`start | status | cancel | update | remove`).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderInstallArgs {
    pub instance_id: String,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub wait_ms: Option<u64>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// Arguments for `provider.login` (`start | status | cancel` with Local vs Remote handoff).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLoginArgs {
    pub instance_id: String,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub method_id: Option<String>,
    #[serde(default)]
    pub flow_id: Option<String>,
    #[serde(default)]
    pub handoff: Option<String>,
    #[serde(default)]
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// Arguments for `provider.auth_respond` (zero plaintext secret fields; opaque `secretRef` only).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAuthRespondArgs {
    pub instance_id: String,
    pub flow_id: String,
    #[serde(default)]
    pub interaction_id: Option<String>,
    pub response_kind: String,
    #[serde(default)]
    pub secret_ref: Option<String>,
    #[serde(default)]
    pub secret_refs: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub field_name: Option<String>,
    #[serde(default)]
    pub browser_action: Option<String>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// Arguments for `provider.logout`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLogoutArgs {
    pub instance_id: String,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// Validated OAuth URL split into the human/browser-only full URL and the model-safe origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedAuthUrl {
    pub full_url: String,
    pub origin: String,
}

/// Per-driver trusted OAuth hosts for first-party providers.
pub fn trusted_oauth_hosts(driver: &str) -> &'static [&'static str] {
    match driver {
        "codex" => &["auth.openai.com", "chatgpt.com"],
        "claudeAgent" => &[
            "claude.ai",
            "claude.com",
            "console.anthropic.com",
            "platform.claude.com",
        ],
        "antigravity" => &["accounts.google.com"],
        "grok" => &["auth.x.ai", "accounts.x.ai", "x.ai"],
        "cursor" => &["cursor.com", "authenticator.cursor.sh", "www.cursor.com"],
        "muse" => &["auth.meta.com", "meta.ai", "dev.meta.ai"],
        _ => &[],
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

/// Validate an OAuth authorization URL before opening any browser or returning its origin.
///
/// - Rejects control chars, embedded whitespace, and URL userinfo (`user:pass@`).
/// - Strips any URL fragment (`#...`).
/// - For first-party drivers: requires `https://` AND host in [trusted_oauth_hosts] remotely;
///   locally also permits `http://127.0.0.1|localhost|[::1]:<port>` when a local loopback server
///   is used.
/// - For `acpRegistry`: requires `https://` and non-loopback/non-private host (and callers must
///   still require explicit human consent displaying `origin` before opening).
pub fn validate_auth_url(
    driver: &str,
    raw_url: &str,
    is_remote: bool,
) -> Result<ValidatedAuthUrl, &'static str> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > 16_384
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("authorization URL contains invalid whitespace or control characters");
    }
    let mut parsed =
        url::Url::parse(trimmed).map_err(|_| "authorization URL is not a valid URL")?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("authorization URL must not contain userinfo credentials");
    }
    parsed.set_fragment(None);
    let Some(host_str) = parsed.host_str() else {
        return Err("authorization URL is missing a host");
    };
    let host_lower = host_str.to_ascii_lowercase();
    let scheme = parsed.scheme();

    if driver == "acpRegistry" {
        if scheme != "https" {
            return Err("ACP Registry sign-in URL must use https");
        }
        if is_loopback_host(&host_lower) {
            return Err("ACP Registry sign-in URL must not target loopback");
        }
        if let Ok(ip) = host_lower.parse::<std::net::IpAddr>()
            && is_non_public_ip(ip)
        {
            return Err("ACP Registry sign-in URL must not target private network addresses");
        }
        let origin = parsed.origin().ascii_serialization();
        return Ok(ValidatedAuthUrl {
            full_url: parsed.to_string(),
            origin,
        });
    }

    let allowed = trusted_oauth_hosts(driver);
    if allowed.is_empty() {
        return Err("provider has no trusted OAuth host allowlist");
    }

    let host_ok = match scheme {
        "https" => allowed.iter().any(|h| h.eq_ignore_ascii_case(&host_lower)),
        "http" if !is_remote => is_loopback_host(&host_lower) && parsed.port().is_some(),
        _ => false,
    };
    if !host_ok {
        return Err("authorization URL host or scheme is not trusted for this provider");
    }
    let origin = parsed.origin().ascii_serialization();
    Ok(ValidatedAuthUrl {
        full_url: parsed.to_string(),
        origin,
    })
}

fn is_non_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
        }
    }
}

/// Known static API key / long-lived token prefixes that must NEVER be accepted as a remote OAuth
/// callback or authorization code over Pen 2.
const STATIC_API_KEY_PREFIXES: &[&str] = &[
    "sk-", "xai-", "aiza", "ghp_", "gho_", "glpat-", "eyj", "ya29.", "1//", "bearer ",
];

fn has_static_api_key_pattern(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    if STATIC_API_KEY_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    lower
        .split(|c: char| c.is_whitespace() || matches!(c, '=' | '&' | '?' | ':' | ',' | '/' | '#'))
        .any(|token| {
            !token.is_empty()
                && STATIC_API_KEY_PREFIXES
                    .iter()
                    .any(|prefix| token.starts_with(prefix.trim()))
        })
}

fn is_allowed_remote_callback_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    if matches!(h.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1") {
        return true;
    }
    matches!(
        h.as_str(),
        "antigravity.google"
            | "accounts.google.com"
            | "auth.openai.com"
            | "chatgpt.com"
            | "claude.ai"
            | "console.anthropic.com"
            | "cursor.com"
            | "authenticator.cursor.sh"
            | "x.ai"
            | "console.x.ai"
            | "accounts.x.ai"
    )
}

/// Validate a one-shot OAuth callback URL or authorization code BEFORE it crosses Pen 2.
/// Rejects static API keys / long-lived tokens (both raw and embedded in `code=` query params)
/// so a generic secret cannot be relabeled as an OAuth callback to bypass the Pen 2 credential
/// boundary.
pub fn validate_remote_oauth_callback_value(
    accepts_callback: bool,
    raw: &str,
) -> Result<(), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.encode_utf16().count() > 16_384 {
        return Err("OAuth callback/code must be non-empty and at most 16384 characters");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("OAuth callback/code must not contain control characters");
    }
    if has_static_api_key_pattern(trimmed) {
        return Err(
            "static API keys and long-lived tokens cannot be sent as a remote OAuth callback",
        );
    }
    if accepts_callback {
        let parsed =
            url::Url::parse(trimmed).map_err(|_| "expected a full http(s) OAuth callback URL")?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err("OAuth callback URL must use http or https");
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("OAuth callback URL must not contain userinfo");
        }
        let host = parsed
            .host_str()
            .ok_or("OAuth callback URL must have a valid host")?;
        if !is_allowed_remote_callback_host(host) {
            return Err("OAuth callback URL host must be loopback or an allowlisted provider host");
        }
        let mut saw_code = false;
        for (k, v) in parsed.query_pairs() {
            if has_static_api_key_pattern(&v) {
                return Err(
                    "static API keys and long-lived tokens cannot be sent in OAuth callback parameters",
                );
            }
            if k == "code" && !v.trim().is_empty() {
                saw_code = true;
            }
        }
        if !saw_code {
            return Err("OAuth callback URL must contain a non-empty code query parameter");
        }
    } else {
        if trimmed.chars().any(char::is_whitespace) {
            return Err("OAuth authorization code must not contain whitespace");
        }
        if let Ok(parsed) = url::Url::parse(trimmed) {
            for (_k, v) in parsed.query_pairs() {
                if has_static_api_key_pattern(&v) {
                    return Err(
                        "static API keys and long-lived tokens cannot be sent as a remote OAuth code",
                    );
                }
            }
        }
    }
    Ok(())
}

/// Scrub OAuth codes, query parameters, and token-like prefixes from diagnostics or error strings.
pub fn scrub_oauth_secrets(input: &str) -> String {
    let mut out = input.to_owned();
    for key in [
        "code=",
        "state=",
        "access_token=",
        "refresh_token=",
        "id_token=",
    ] {
        let mut cursor = 0;
        while let Some(rel) = out[cursor..].find(key) {
            let start = cursor + rel + key.len();
            let end = out[start..]
                .find(|c: char| c == '&' || c == '#' || c.is_whitespace() || c == '"' || c == '\'')
                .map_or(out.len(), |r| start + r);
            if &out[start..end] != "[REDACTED]" {
                out.replace_range(start..end, "[REDACTED]");
            }
            cursor = start + "[REDACTED]".len().min(out.len().saturating_sub(start));
        }
    }
    for prefix in [
        "ya29.", "1//", "sk-", "xai-", "AIza", "ghp_", "gho_", "glpat-",
    ] {
        let mut cursor = 0;
        while let Some(rel) = out[cursor..].find(prefix) {
            let start = cursor + rel;
            let end = out[start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | '#' | '"' | '\'' | ')'))
                .map_or(out.len(), |r| start + r);
            out.replace_range(start..end, "[REDACTED]");
            cursor = start + "[REDACTED]".len();
        }
    }
    out
}

/// Build the deterministic 2-line JS snippet piped to `aside repl --file -` over private stdin
/// (zero URL in process argv, zero temp script files on disk, zero LLM reading untrusted pages).
pub fn build_aside_repl_stdin(validated_url: &str) -> Result<String, &'static str> {
    let json_url = serde_json::to_string(validated_url).map_err(|_| "failed to encode URL")?;
    Ok(format!(
        "const tab = await openTab({json_url});\nawait handOff(tab, {{ reason: \"Complete provider sign-in\" }});\n"
    ))
}

fn hash_secret_ref_for_keying(thread_id: &str, raw_ref: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"goat2-provider-auth-respond-ref\0");
    hasher.update(thread_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(raw_ref.as_bytes());
    format!("ref-digest:{:x}", hasher.finalize())
}

/// Replace `secretRef` and every value inside `secretRefs` on `provider.auth_respond` with a
/// domain-separated SHA-256 digest BEFORE `call_pipeline.rs` stores/hashes arguments in the
/// reservation map or durable `mcp-keys.sqlite` store.
pub fn sanitize_args_for_keying(path: &str, thread_id: &str, args: &Value) -> Value {
    if path != "provider.auth_respond" {
        return args.clone();
    }
    let mut cloned = args.clone();
    if let Some(obj) = cloned.as_object_mut() {
        if let Some(raw) = obj.get("secretRef").and_then(Value::as_str) {
            let digest = hash_secret_ref_for_keying(thread_id, raw);
            obj.insert("secretRef".to_owned(), Value::String(digest));
        }
        if let Some(map) = obj.get_mut("secretRefs").and_then(Value::as_object_mut) {
            for value in map.values_mut() {
                if let Some(raw) = value.as_str() {
                    *value = Value::String(hash_secret_ref_for_keying(thread_id, raw));
                }
            }
        }
    }
    cloned
}

/// Compute the `GatePolicy` target string for pre-key authorization in `call_pipeline.rs`.
/// Returns `Ok(None)` when the call is a read-only inspection (`action: "status"`) that does not
/// require write approval, or `Ok(Some(target_opt))` for write-gated actions.
pub fn pre_key_gate_target(path: &str, args: &Value) -> Option<Option<String>> {
    let raw_host = args
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match path {
        "provider.install" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("start");
            if action == "status" {
                return None;
            }
            if action == "remove" {
                return Some(Some(match raw_host {
                    Some(h) => format!("remove:mcp_host:{h}"),
                    None => "remove:local".to_owned(),
                }));
            }
            Some(raw_host.map(|h| format!("mcp_host:{h}")))
        }
        "provider.login" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("start");
            if action == "status" {
                return None;
            }
            let handoff = args
                .get("handoff")
                .and_then(Value::as_str)
                .unwrap_or("auto");
            if action == "start" && handoff == "aside" {
                let inst = args
                    .get("instanceId")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                return Some(Some(match raw_host {
                    Some(h) => format!("aside:{inst}|mcp_host:{h}"),
                    None => format!("aside:local:{inst}"),
                }));
            }
            Some(raw_host.map(|h| format!("mcp_host:{h}")))
        }
        "provider.add" | "provider.remove" | "provider.auth_respond" | "provider.logout" => {
            Some(raw_host.map(|h| format!("mcp_host:{h}")))
        }
        _ => None,
    }
}

/// Policy fields for provider lifecycle write-gate approvals (used by `goat2-host-core::control::gate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderGateSpec {
    pub scope: String,
    pub full_access_bypass: bool,
    pub allow_session: bool,
    pub summary: String,
    pub detail: String,
    pub handoff_title: String,
}

/// Deterministic single-call approval target binding `workflow.run`'s security-sensitive fields
/// (interpreter, script path or inline digest, expected SHA-256, workspace write flag, network
/// mode, and payload digest) so an approval cannot be reused for a different script or mode.
pub fn workflow_run_gate_target(args: &crate::mcp::control_extended::WorkflowRunArgs) -> String {
    let mut h = Sha256::new();
    let interp = args.interpreter.trim();
    let net = args.network.as_deref().unwrap_or("deny").trim();
    let write = args.allow_workspace_write.unwrap_or(false);
    h.update(b"workflow.run:v1\0");
    h.update(interp.as_bytes());
    h.update([0]);
    if let Some(path) = args.script_path.as_deref() {
        h.update(b"file\0");
        h.update(path.as_bytes());
    } else if let Some(script) = args.script.as_deref() {
        h.update(b"inline\0");
        h.update(script.as_bytes());
    }
    h.update([0]);
    if let Some(expected) = args.expected_sha256.as_deref() {
        h.update(expected.trim().to_ascii_lowercase().as_bytes());
    }
    h.update([0, u8::from(write), 0]);
    h.update(net.as_bytes());
    h.update([0]);
    if let Some(payload) = &args.payload {
        h.update(payload.to_string().as_bytes());
    }
    let digest = format!("{:x}", h.finalize());
    let source_label = if let Some(path) = args.script_path.as_deref() {
        let safe_name = std::path::Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("script");
        let safe_short: String = safe_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .take(32)
            .collect();
        format!(
            "file:{}",
            if safe_short.is_empty() {
                "script"
            } else {
                safe_short.as_str()
            }
        )
    } else {
        "inline".to_owned()
    };
    format!(
        "interp={interp};src={source_label};write={write};net={net};digest={}",
        &digest[..16]
    )
}

/// Compute per-action `GatePolicy` fields for provider/settings/machine write tools.
pub fn gate_policy_spec(
    path: &str,
    target: Option<&str>,
    settings_write_scope: &str,
) -> Result<ProviderGateSpec, &'static str> {
    match path {
        "provider.remove" | "provider.logout" => {
            let (scope, where_label) = match target
                .and_then(|t| t.strip_prefix("host:"))
                .and_then(|rest| rest.split_once(':'))
                .filter(|(id, lbl)| !id.is_empty() && !lbl.is_empty())
            {
                Some((node_id, label)) => {
                    (format!("{path}:host:{node_id}"), format!(" on {label}"))
                }
                None => (path.to_owned(), String::new()),
            };
            Ok(ProviderGateSpec {
                scope: scope.clone(),
                full_access_bypass: true,
                allow_session: false,
                summary: format!("Allow this agent to run {path}{where_label}?"),
                detail: format!(
                    "The agent wants to run {path}{where_label} to remove a provider instance or sign out its credentials."
                ),
                handoff_title: format!(
                    "This needs a person's explicit {scope} approval for {path}{where_label}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            })
        }
        "provider.install" if target.is_some_and(|t| t.starts_with("remove:")) => {
            let rest = target.and_then(|t| t.strip_prefix("remove:")).unwrap_or("");
            let (scope, where_label) = match rest
                .strip_prefix("host:")
                .and_then(|h| h.split_once(':'))
                .filter(|(id, lbl)| !id.is_empty() && !lbl.is_empty())
            {
                Some((node_id, label)) => (
                    format!("provider.install.remove:host:{node_id}"),
                    format!(" on {label}"),
                ),
                None => ("provider.install.remove".to_owned(), String::new()),
            };
            Ok(ProviderGateSpec {
                scope: scope.clone(),
                full_access_bypass: true,
                allow_session: false,
                summary: format!("Allow this agent to uninstall a provider CLI{where_label}?"),
                detail: format!(
                    "The agent wants to run provider.install (remove){where_label} to uninstall a GOAT-managed provider CLI."
                ),
                handoff_title: format!(
                    "Uninstalling a provider CLI needs explicit {scope} approval. GOAT asked them on the needs-you card; call again once they answer."
                ),
            })
        }
        "provider.login" if target.is_some_and(|t| t.starts_with("aside:")) => {
            let rest = target.and_then(|t| t.strip_prefix("aside:")).unwrap_or("");
            if rest.trim().is_empty() {
                return Err("provider.login with handoff 'aside' requires a target scope.");
            }
            Ok(ProviderGateSpec {
                scope: format!("provider.aside_oauth:{rest}"),
                full_access_bypass: true,
                allow_session: false,
                summary: "Open provider sign-in in Aside Browser?".to_owned(),
                detail: format!(
                    "The agent wants to open a provider sign-in tab in Aside Browser ({rest}) via provider.login (handoff: aside). Approve only if you want to complete this sign-in in Aside."
                ),
                handoff_title: "Opening provider sign-in in Aside Browser outside full-access requires a person's explicit single-call approval. GOAT asked them on the needs-you card; call again once they answer.".to_owned(),
            })
        }
        "machine.hide" | "machine.unhide" => Ok(ProviderGateSpec {
            scope: settings_write_scope.to_owned(),
            full_access_bypass: true,
            allow_session: true,
            summary: "Allow this agent to hide or show a machine?".to_owned(),
            detail: format!(
                "The agent wants to run {path} to change whether a bound machine shows in this host's fleet views."
            ),
            handoff_title: format!(
                "This needs a person's {settings_write_scope} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
            ),
        }),
        "workflow.run" => {
            let bound = target
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or("workflow.run requires a bound execution target.")?;
            let scope = format!("workflow.run:{bound}");
            Ok(ProviderGateSpec {
                scope,
                full_access_bypass: true,
                allow_session: false,
                summary: "Allow this agent to run a sandboxed workflow script?".to_owned(),
                detail: format!(
                    "The agent wants to execute a sandboxed dynamic workflow script via workflow.run ({bound}). Approve only if you trust this exact script, workspace write mode, and network setting."
                ),
                handoff_title: format!(
                    "Running workflow.run ({bound}) needs a person's explicit single-call approval. GOAT asked them on the needs-you card; call again once they answer."
                ),
            })
        }
        _ => {
            if let Some((node_id, label)) = target
                .and_then(|t| t.strip_prefix("host:"))
                .and_then(|rest| rest.split_once(':'))
                .filter(|(id, lbl)| !id.is_empty() && !lbl.is_empty())
            {
                Ok(ProviderGateSpec {
                    scope: format!("{settings_write_scope}:host:{node_id}"),
                    full_access_bypass: true,
                    allow_session: true,
                    summary: format!("Allow this agent to change GOAT settings on {label}?"),
                    detail: format!(
                        "The agent wants to run {path} on remote machine '{label}' ({node_id}) to change host settings or providers."
                    ),
                    handoff_title: format!(
                        "This needs a person's {settings_write_scope} approval for {path} on {label}. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            } else {
                Ok(ProviderGateSpec {
                    scope: settings_write_scope.to_owned(),
                    full_access_bypass: true,
                    allow_session: true,
                    summary: "Allow this agent to change GOAT settings?".to_owned(),
                    detail: format!(
                        "The agent wants to run {path} to change host settings, providers, or machines."
                    ),
                    handoff_title: format!(
                        "This needs a person's {settings_write_scope} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            }
        }
    }
}

/// Parsed form of a pre-key gate target that may carry an `mcp_host:` reference.
pub enum ParsedGateTarget<'a> {
    Plain(Option<&'a str>),
    McpHost(&'a str),
    RemoveMcpHost(&'a str),
    AsideMcpHost { instance: &'a str, host: &'a str },
}

pub fn parse_gate_target(target: Option<&str>) -> ParsedGateTarget<'_> {
    if let Some(raw_host) = target.and_then(|t| t.strip_prefix("mcp_host:")) {
        ParsedGateTarget::McpHost(raw_host)
    } else if let Some(raw_host) = target.and_then(|t| t.strip_prefix("remove:mcp_host:")) {
        ParsedGateTarget::RemoveMcpHost(raw_host)
    } else if let Some(rest) = target.and_then(|t| t.strip_prefix("aside:"))
        && let Some((instance, host)) = rest.split_once("|mcp_host:")
    {
        ParsedGateTarget::AsideMcpHost { instance, host }
    } else {
        ParsedGateTarget::Plain(target)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn validate_auth_url_enforces_trusted_hosts_and_local_only_loopback() {
        let ok = validate_auth_url(
            "antigravity",
            "https://accounts.google.com/o/oauth2/auth?client_id=abc&state=xyz#frag",
            true,
        )
        .expect("trusted Google OAuth URL");
        assert_eq!(ok.origin, "https://accounts.google.com");
        assert!(!ok.full_url.contains("#frag"));

        // Phishing / unapproved HTTPS host is refused.
        assert!(validate_auth_url("antigravity", "https://evil.example/oauth", true).is_err());
        // Userinfo credentials are refused.
        assert!(
            validate_auth_url(
                "antigravity",
                "https://user:pass@accounts.google.com/o/oauth2/auth",
                true
            )
            .is_err()
        );
        // Loopback http is allowed locally only, never remotely.
        assert!(validate_auth_url("codex", "http://127.0.0.1:45123/auth/callback", false).is_ok());
        assert!(validate_auth_url("codex", "http://127.0.0.1:45123/auth/callback", true).is_err());
        // ACP Registry rejects loopback & private IPs.
        assert!(validate_auth_url("acpRegistry", "https://127.0.0.1/auth", true).is_err());
        assert!(validate_auth_url("acpRegistry", "https://10.0.0.1/auth", true).is_err());
        assert!(validate_auth_url("acpRegistry", "http://example.com/auth", true).is_err());
    }

    #[test]
    fn validate_remote_oauth_callback_rejects_api_keys_and_malformed_urls() {
        assert!(validate_remote_oauth_callback_value(false, "sk-proj-1234567890").is_err());
        assert!(validate_remote_oauth_callback_value(false, "xai-secret-key-999").is_err());
        assert!(validate_remote_oauth_callback_value(false, "AIzaSyD-secret").is_err());
        assert!(validate_remote_oauth_callback_value(true, "sk-proj-1234567890").is_err());
        assert!(validate_remote_oauth_callback_value(true, "http://127.0.0.1:1455/cb").is_err());
        // API keys embedded in query params or non-prefix tokens are rejected.
        assert!(
            validate_remote_oauth_callback_value(
                true,
                "http://127.0.0.1:1455/cb?code=sk-proj-1234567890"
            )
            .is_err()
        );
        assert!(
            validate_remote_oauth_callback_value(
                false,
                "https://antigravity.google/oauth-callback?code=xai-secret-key"
            )
            .is_err()
        );
        assert!(validate_remote_oauth_callback_value(false, "token sk-proj-1234").is_err());
        // Untrusted remote callback host is rejected.
        assert!(
            validate_remote_oauth_callback_value(true, "https://evil.example/cb?code=abc123")
                .is_err()
        );
        assert!(
            validate_remote_oauth_callback_value(
                true,
                "http://127.0.0.1:1455/auth/callback?code=abc123&state=s1"
            )
            .is_ok()
        );
        assert!(validate_remote_oauth_callback_value(false, "4/0A-valid-oauth-code").is_ok());

        // Local aside pre-key target matches auth_local.rs (`aside:local:<instanceId>`).
        assert_eq!(
            pre_key_gate_target(
                "provider.login",
                &json!({"instanceId": "antigravity", "handoff": "aside"})
            ),
            Some(Some("aside:local:antigravity".to_owned()))
        );
    }

    #[test]
    fn sanitize_args_for_keying_hashes_secret_refs_deterministically() {
        let raw = json!({
            "instanceId": "antigravity",
            "flowId": "f1",
            "responseKind": "callback_secret_ref",
            "secretRef": "secret-ref:deadbeef0123456789abcdef01234567",
            "secretRefs": { "code": "secret-ref:00112233445566778899aabbccddeeff" },
            "clientRequestId": "req-1"
        });
        let sanitized = sanitize_args_for_keying("provider.auth_respond", "thr_1", &raw);
        let serialized = serde_json::to_string(&sanitized).unwrap();
        assert!(!serialized.contains("deadbeef0123456789abcdef01234567"));
        assert!(!serialized.contains("00112233445566778899aabbccddeeff"));
        assert!(
            sanitized["secretRef"]
                .as_str()
                .unwrap()
                .starts_with("ref-digest:")
        );

        let mut other = raw.clone();
        other["secretRef"] = json!("secret-ref:ffffffffffffffffffffffffffffffff");
        let sanitized_other = sanitize_args_for_keying("provider.auth_respond", "thr_1", &other);
        assert_ne!(sanitized["secretRef"], sanitized_other["secretRef"]);
    }

    #[test]
    fn scrub_oauth_secrets_redacts_query_params() {
        let scrubbed = scrub_oauth_secrets(
            "callback failed at https://antigravity.google/oauth-callback?code=4/secret-code&state=s123",
        );
        assert!(!scrubbed.contains("secret-code"));
        assert!(!scrubbed.contains("s123"));
        assert!(scrubbed.contains("code=[REDACTED]"));
        assert!(scrubbed.contains("state=[REDACTED]"));
    }

    #[test]
    fn build_aside_repl_stdin_json_escapes_url() {
        let script = build_aside_repl_stdin("https://accounts.google.com/o/oauth2/auth?a=1&b=2")
            .expect("script");
        assert!(script.contains("openTab(\"https://accounts.google.com/o/oauth2/auth?a=1&b=2\")"));
        assert!(script.contains("handOff(tab,"));
    }

    #[test]
    fn workflow_run_gate_policy_is_disjoint_from_settings_write_and_single_call_only() {
        let args = crate::mcp::control_extended::WorkflowRunArgs {
            client_request_id: "wf-gate-1".into(),
            interpreter: "sh".into(),
            script_path: Some("scripts/check.sh".into()),
            script: None,
            expected_sha256: Some("a".repeat(64)),
            payload: Some(json!({ "env": "dev" })),
            network: Some("loopback_only".into()),
            allow_workspace_write: Some(true),
            timeout_ms: Some(5000),
        };
        let target = workflow_run_gate_target(&args);
        assert!(target.contains("interp=sh"), "{target}");
        assert!(target.contains("write=true"), "{target}");
        assert!(target.contains("net=loopback_only"), "{target}");
        let spec = gate_policy_spec("workflow.run", Some(&target), "settings.write")
            .expect("workflow.run gate spec");
        assert!(spec.scope.starts_with("workflow.run:"), "{}", spec.scope);
        assert_ne!(spec.scope, "settings.write");
        assert!(!spec.allow_session, "workflow.run must never allow_session");
        assert!(
            spec.summary.to_lowercase().contains("workflow"),
            "{}",
            spec.summary
        );
        assert!(spec.detail.contains(&target), "{}", spec.detail);
        assert!(gate_policy_spec("workflow.run", None, "settings.write").is_err());
    }
}
