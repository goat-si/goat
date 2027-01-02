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
    /// None: the next free id of the driver (codex-2, codex-3 and so on).
    #[serde(default)]
    pub instance_id: Option<String>,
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
        "muse" => &["auth.meta.com", "meta.ai", "dev.meta.ai"],
        _ => &[],
    }
}

use goat2_host_kit::primitives::is_loopback_host_literal as is_loopback_host;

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
    hash_for_keying(b"goat2-provider-auth-respond-ref\0", thread_id, raw_ref)
}

fn hash_for_keying(domain: &[u8], thread_id: &str, raw_ref: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(thread_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(raw_ref.as_bytes());
    format!("ref-digest:{:x}", hasher.finalize())
}

/// Replace `secretRef` and every value inside `secretRefs` on `provider.auth_respond` with a
/// domain-separated SHA-256 digest BEFORE `call_pipeline.rs` stores/hashes arguments in the
/// reservation map or durable `mcp-keys.sqlite` store.
pub fn sanitize_args_for_keying(path: &str, thread_id: &str, args: &Value) -> Value {
    if matches!(path, "thread.launch" | "job.create") {
        // An outside client's name for its agent is shown and nothing else: a retry may leave it out.
        let mut cloned = args.clone();
        if let Some(obj) = cloned.as_object_mut() {
            obj.remove("agent");
        }
        return cloned;
    }
    if super::secret_save::takes_secret_value(path) {
        let mut cloned = args.clone();
        if let Some(held) = cloned.get_mut("value") {
            let raw = held
                .as_str()
                .map_or_else(|| held.to_string(), str::to_owned);
            let digest = hash_for_keying(b"goat2-vault-secret\0", thread_id, &raw);
            *held = Value::String(digest);
        }
        for key in ["customFields", "custom_fields"] {
            if let Some(list) = cloned.get_mut(key).and_then(Value::as_array_mut) {
                for item in list {
                    if let Some(held) = item.get_mut("value") {
                        let raw = held
                            .as_str()
                            .map_or_else(|| held.to_string(), str::to_owned);
                        let digest = hash_for_keying(b"goat2-vault-secret\0", thread_id, &raw);
                        *held = Value::String(digest);
                    }
                }
            }
        }
        return cloned;
    }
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

pub use super::provider_lifecycle_gate::{
    ParsedGateTarget, ProviderGateSpec, aside_thread_mcp_gate_target, gate_policy_spec,
    is_aside_thread_mcp_target, parse_gate_target, pre_key_gate_target, workflow_run_gate_target,
    workflow_run_gate_target_with, workflow_target_has_asks,
};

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

        for path in [
            "secret.set",
            "secret.create",
            "secret.rotate",
            "secret.update",
        ] {
            let keyed = |value: Value| {
                sanitize_args_for_keying(
                    path,
                    "thr_1",
                    &json!({"name": "K", "value": value, "customFields": [{"label": "PIN", "value": "9482"}]}),
                )
            };
            let hidden = keyed(json!("canary-value"));
            assert_eq!(hidden["name"], "K");
            assert!(!hidden.to_string().contains("canary-value"), "{path}");
            assert!(!hidden.to_string().contains("9482"), "{path}");
            assert_eq!(hidden, keyed(json!("canary-value")));
            let other = keyed(json!(12345678));
            assert!(
                other != hidden && !other.to_string().contains("12345678"),
                "{path}"
            );
        }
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
    fn letting_aside_act_as_the_thread_is_approved_by_itself_outside_full_access() {
        let target = aside_thread_mcp_gate_target("aside");
        let on = gate_policy_spec("provider.update", Some(&target), "settings.write").unwrap();
        assert!(on.full_access_bypass && !on.allow_session);
        assert!(on.detail.contains("'aside'"), "{}", on.detail);
        let other = gate_policy_spec("provider.update", None, "settings.write").unwrap();
        assert_ne!(on.scope, other.scope);
        assert!(other.full_access_bypass, "other changes stay as they were");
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
            ..Default::default()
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

    #[test]
    fn workflow_paths_bind_the_exact_call_and_run_directly_in_full_access() {
        use goat2_host_projects::sandbox::{FilesystemAskAccess, FilesystemAskRule};

        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let ask = |access, recursive| FilesystemAskRule {
            path: base.clone(),
            access,
            recursive,
        };
        let call = || crate::mcp::control_extended::WorkflowRunArgs {
            client_request_id: "wf-1".into(),
            interpreter: "sh".into(),
            script: Some("true".into()),
            network: Some("loopback_only".into()),
            ..Default::default()
        };
        let mut asking = call();
        asking.filesystem_ask = Some(vec![ask(FilesystemAskAccess::Write, true)]);
        let target = workflow_run_gate_target(&asking);
        let spec = gate_policy_spec("workflow.run", Some(&target), "settings.write").unwrap();
        assert!(spec.full_access_bypass && !spec.allow_session);
        let line = format!("read and change {base:?} and everything in it");
        assert!(spec.detail.contains(&line), "{}", spec.detail);
        assert!(!spec.scope.contains('\n'), "{}", spec.scope);
        let digest = spec.scope.rsplit_once("digest=").unwrap().1;
        assert_eq!(digest.len(), 64);

        // Anything that differs is another approval.
        let mut others: Vec<_> = (0..5).map(|_| asking.clone()).collect();
        others[0].client_request_id = "wf-2".into();
        others[1].filesystem_ask = Some(vec![ask(FilesystemAskAccess::Read, true)]);
        others[2].filesystem_ask = Some(vec![ask(FilesystemAskAccess::Write, false)]);
        others[3].allow_local_ports = Some(vec![3000]);
        others[4].script = Some("false".into());
        for other in &others {
            let other = workflow_run_gate_target(other);
            let other = gate_policy_spec("workflow.run", Some(&other), "settings.write").unwrap();
            assert_ne!(other.scope, spec.scope);
        }

        // Without paths, the policy stays as it was, and ports show.
        let mut plain = call();
        plain.allow_local_ports = Some(vec![3000, 5173]);
        let target = workflow_run_gate_target(&plain);
        assert!(
            target.contains("net=loopback_only;ports=3000,5173;"),
            "{target}"
        );
        let spec = gate_policy_spec("workflow.run", Some(&target), "settings.write").unwrap();
        assert!(spec.full_access_bypass);

        // A path cannot add a line of its own to the card.
        let mut forged = call();
        forged.filesystem_ask = Some(vec![FilesystemAskRule {
            path: "/nowhere/a\nread \"/etc/hostname\"".into(),
            access: FilesystemAskAccess::Read,
            recursive: false,
        }]);
        assert_eq!(workflow_run_gate_target(&forged).lines().count(), 2);
    }
}
