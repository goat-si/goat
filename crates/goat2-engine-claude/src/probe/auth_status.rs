//! `claude auth status` parsing and the launch-environment credential checks behind it.

use super::*;

pub(super) fn auth(status: ServerProviderAuthStatus) -> ServerProviderAuth {
    ServerProviderAuth::with_status(status)
}

pub(super) struct AuthProbeStatus {
    pub(super) auth: ServerProviderAuth,
    pub(super) supports_rate_limits: bool,
}

fn is_first_party_api_provider(api_provider: &str) -> bool {
    let trimmed = api_provider.trim();
    trimmed.eq_ignore_ascii_case("firstparty") || trimmed.eq_ignore_ascii_case("first_party")
}

/// Canonical `(auth_type, label)` for cloud backends (v1 `apiProviderAuthMetadata`,
/// `ClaudeProvider.ts:212-233`, extended for Vertex and Foundry).
pub(super) fn cloud_api_provider_metadata(
    api_provider: &str,
) -> Option<(&'static str, &'static str)> {
    match api_provider.trim().to_ascii_lowercase().as_str() {
        "bedrock" => Some(("bedrock", "Amazon Bedrock")),
        "vertex" => Some(("vertex", "Google Vertex AI")),
        "foundry" => Some(("foundry", "Microsoft Foundry")),
        _ => None,
    }
}

/// Apply cloud/third-party `apiProvider` metadata (`status = Authenticated`, `can_logout = false`,
/// and canonical `auth_type` / `label` for Bedrock, Vertex, and Foundry). Returns `true` when
/// `api_provider` identifies a non-first-party provider.
pub(super) fn apply_cloud_api_provider(auth: &mut ServerProviderAuth, api_provider: &str) -> bool {
    let trimmed = api_provider.trim();
    if trimmed.is_empty() || is_first_party_api_provider(trimmed) {
        return false;
    }
    auth.status = ServerProviderAuthStatus::Authenticated;
    auth.can_logout = Some(false);
    auth.source = Some(goat2_contracts::ProviderAuthSource::CloudIam);
    if let Some((auth_type, label)) = cloud_api_provider_metadata(trimmed) {
        auth.auth_type = Some(auth_type.to_owned());
        auth.label = Some(label.to_owned());
    }
    true
}

/// Parse `claude auth status` JSON.
pub fn parse_auth_status(text: &str) -> ServerProviderAuth {
    parse_auth_status_with_meta(text).auth
}

pub(super) fn parse_auth_status_with_meta(text: &str) -> AuthProbeStatus {
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return AuthProbeStatus {
            auth: auth(ServerProviderAuthStatus::Unknown),
            supports_rate_limits: false,
        };
    };
    let status = match value.get("loggedIn").and_then(Value::as_bool) {
        Some(true) => ServerProviderAuthStatus::Authenticated,
        Some(false) => ServerProviderAuthStatus::Unauthenticated,
        None => ServerProviderAuthStatus::Unknown,
    };
    let mut result = auth(status);
    let non_empty = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let method = non_empty("authMethod").filter(|method| *method != "none");
    result.auth_type = method.map(str::to_owned);
    result.email = non_empty("email").map(str::to_owned);
    // The organization the login works in (lane goat2_p6_fleet_usage): with the email it names the
    // account whose limits these are, so one email in two organizations stays two accounts (v1
    // read the same id from the Claude config, ClaudeDriver.ts:270).
    result.workspace_id = non_empty("orgId").map(str::to_owned);
    let subscription_type = non_empty("subscriptionType");
    result.plan_tier = subscription_type.map(str::to_owned);
    result.label = subscription_type
        .or_else(|| non_empty("orgName"))
        .map(str::to_owned);
    let api_provider = non_empty("apiProvider");
    let first_party_provider = api_provider.is_none_or(is_first_party_api_provider);
    let external_key_source = value
        .get("apiKeySource")
        .and_then(Value::as_str)
        .is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "env"
                    | "env_var"
                    | "anthropic_api_key"
                    | "anthropic_auth_token"
                    | "apikeyhelper"
                    | "api_key_helper"
            )
        });
    let third_party_or_key_method = method.is_some_and(|m| {
        matches!(
            m.to_ascii_lowercase().as_str(),
            "api_key"
                | "third_party"
                | "bedrock"
                | "vertex"
                | "foundry"
                | "apikeyhelper"
                | "api_key_helper"
        )
    });
    // Allowlist of stored OAuth methods that `claude auth logout` can actually sign out.
    // Excludes third_party/bedrock/vertex/foundry, oauth_token (CLAUDE_CODE_OAUTH_TOKEN),
    // apiKeyHelper, and env API key overrides.
    let logoutable_method = method.is_some_and(|m| {
        matches!(
            m.to_ascii_lowercase().as_str(),
            "claude.ai" | "claude_ai" | "oauth"
        )
    });
    result.can_logout = match result.status {
        ServerProviderAuthStatus::Authenticated => {
            Some(logoutable_method && first_party_provider && !external_key_source)
        }
        ServerProviderAuthStatus::Unauthenticated => Some(false),
        ServerProviderAuthStatus::Unknown => None,
    };
    if let Some(provider) = api_provider {
        apply_cloud_api_provider(&mut result, provider);
    } else if result.status == ServerProviderAuthStatus::Authenticated
        && let Some(method_name) = method
        && cloud_api_provider_metadata(method_name).is_some()
    {
        apply_cloud_api_provider(&mut result, method_name);
    } else if result.status == ServerProviderAuthStatus::Authenticated {
        result.source = Some(if external_key_source || third_party_or_key_method {
            goat2_contracts::ProviderAuthSource::ByokApiKey
        } else {
            goat2_contracts::ProviderAuthSource::SubscriptionOauth
        });
    }
    let supports_rate_limits = result.status == ServerProviderAuthStatus::Authenticated
        && first_party_provider
        && !external_key_source
        && !third_party_or_key_method;
    AuthProbeStatus {
        auth: result,
        supports_rate_limits,
    }
}

fn has_env_keys(options: &LaunchOptions, keys: &[&str]) -> bool {
    keys.iter()
        .any(|key| env_value(options, key).is_some_and(|v| !v.trim().is_empty()))
}

fn is_truthy_env(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Detect cloud backend env flags (`CLAUDE_CODE_USE_BEDROCK=1`, `CLAUDE_CODE_USE_VERTEX=1`,
/// `CLAUDE_CODE_USE_FOUNDRY=1`).
pub(super) fn configured_cloud_api_provider(options: &LaunchOptions) -> Option<&'static str> {
    for (env_key, provider) in [
        ("CLAUDE_CODE_USE_BEDROCK", "bedrock"),
        ("CLAUDE_CODE_USE_VERTEX", "vertex"),
        ("CLAUDE_CODE_USE_FOUNDRY", "foundry"),
    ] {
        if env_value(options, env_key).is_some_and(|v| is_truthy_env(&v)) {
            return Some(provider);
        }
    }
    None
}

/// Whether the launch environment supplies `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, or
/// `CLAUDE_CODE_OAUTH_TOKEN` (env credentials that `claude auth logout` cannot clear).
pub(super) fn has_env_anthropic_override(options: &LaunchOptions) -> bool {
    has_env_keys(
        options,
        &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ],
    )
}

/// Whether the launch environment supplies a direct API key (`ANTHROPIC_API_KEY` or
/// `ANTHROPIC_AUTH_TOKEN`), which has no Claude.ai subscription rate limits.
pub(crate) fn has_env_api_key(options: &LaunchOptions) -> bool {
    has_env_keys(options, &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"])
}

/// The Claude home the instance environment sets (the host's `<dataDir>/claude-home` or an
/// instance's own home); a `CLAUDE_CONFIG_DIR` the host merely inherited is not GOAT's home.
pub(super) fn instance_config_dir(options: &LaunchOptions) -> Option<String> {
    let raw = options
        .env
        .iter()
        .rev()
        .find(|(k, _)| goat2_engine_api::process::env_name_matches(k, "CLAUDE_CONFIG_DIR"))
        .map(|(_, v)| v.as_str())?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }
    let home = crate::launch::parse::resolve_home_dir(&options.env);
    Some(
        crate::launch::parse::expand_instance_config_dir(trimmed, home.as_deref())
            .to_string_lossy()
            .into_owned(),
    )
}

/// The signed-out message without an instance Claude home: GOAT's own sign-in.
pub(super) const SIGNED_OUT_MESSAGE: &str =
    "Claude Code is not signed in for GOAT. Sign in from Settings > Providers > Claude.";

/// The probe's signed-out message. GOAT runs Claude with its own home (`CLAUDE_CONFIG_DIR`; the
/// default instance's is `<dataDir>/claude-home`), so a plain `claude auth login` in a terminal
/// signs in to `~/.claude` and the probe keeps reporting signed out. The message points at GOAT's
/// sign-in first (Settings > Providers > Claude, on every OS). When the home is a path under the
/// person's home that ends in `claude-home`, it also names the terminal command with that
/// home-relative path; any other home gets a path-free hint. Probe output never carries an absolute
/// path, user name or instance folder (probe results are relayed to other machines).
pub(super) fn signed_out_probe_message(
    config_dir: Option<&str>,
    user_home: Option<&str>,
    windows: bool,
) -> String {
    let Some(dir) = config_dir.map(str::trim).filter(|dir| !dir.is_empty()) else {
        return SIGNED_OUT_MESSAGE.to_string();
    };
    let normalize = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/');
        if windows {
            path.to_ascii_lowercase()
        } else {
            path.to_owned()
        }
    };
    let relative = user_home
        .map(str::trim)
        .filter(|home| !home.is_empty())
        .and_then(|home| {
            let (dir_key, home_key) = (normalize(dir), normalize(home));
            let rest = dir_key.strip_prefix(&home_key)?.strip_prefix('/')?;
            // Keep the original spelling of the part under home.
            let original = dir.replace('\\', "/");
            let original = original.trim_end_matches('/');
            Some(original[original.len() - rest.len()..].to_owned())
        })
        .map(|rest| rest.split('/').map(str::to_owned).collect::<Vec<_>>())
        .filter(|parts| {
            parts.last().is_some_and(|last| last == "claude-home")
                && parts.iter().all(|part| {
                    !part.is_empty()
                        && part != ".."
                        && part
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                })
        });
    let Some(parts) = relative else {
        return format!(
            "{SIGNED_OUT_MESSAGE} GOAT keeps this sign-in in this instance's Claude home (CLAUDE_CONFIG_DIR), separate from the `claude` command in your own terminal."
        );
    };
    let command = if windows {
        format!(
            "$env:CLAUDE_CONFIG_DIR = \"$env:USERPROFILE\\{}\"; claude auth login",
            parts.join("\\")
        )
    } else {
        format!(
            "CLAUDE_CONFIG_DIR=\"$HOME/{}\" claude auth login",
            parts.join("/")
        )
    };
    format!(
        "{SIGNED_OUT_MESSAGE} Or run `{command}` in a terminal on this machine, then check again; a plain `claude auth login` signs in to ~/.claude instead."
    )
}
