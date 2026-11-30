//! Provider probe without a session: is `claude` installed, which version, signed in, which
//! models.
//!
//! v1 probes by opening an SDK query (`provider/ClaudeProvider.ts`); GOAT 2 asks the CLI directly:
//! `claude --version` and `claude auth status` (JSON). Messages follow v1
//! (`ClaudeProvider.ts:861-885`). Models are v1's bundled manifest entry for `claudeAgent`
//! (`apps/server/src/provider/model-manifest.json`, copied verbatim into
//! `data/model-manifest.claudeAgent.json`), filtered by each model's `claudeCode.minVersion`.

use std::process::Stdio;
use std::time::Duration;

use goat2_contracts::{
    ModelCapabilities, ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus,
    ServerProviderCli, ServerProviderModel, ServerProviderState,
};
use serde_json::Value;
use tokio::process::Command;

use crate::launch::LaunchOptions;
use crate::util;

pub(crate) const MANIFEST: &str = include_str!("../data/model-manifest.claudeAgent.json");
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// The environment changes every CLI command the driver runs gets, as a session's launch does:
/// host session variables, GOAT's own identity and the host's UI token are removed, then the
/// instance environment is set.
pub(crate) fn cli_env(options: &LaunchOptions) -> (Vec<std::ffi::OsString>, Vec<(String, String)>) {
    let mut removed: Vec<std::ffi::OsString> = crate::launch::REMOVED_ENV
        .iter()
        .chain(crate::launch::REMOVED_HOST_IDENTITY.iter())
        .map(std::ffi::OsString::from)
        .collect();
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if crate::launch::REMOVED_ENV_PREFIXES
            .iter()
            .any(|prefix| text.starts_with(prefix))
        {
            removed.push(name);
        }
    }
    (removed, options.env.clone())
}

/// Runs `claude <args>` with the instance's environment; (success, stdout).
pub(crate) async fn run(options: &LaunchOptions, args: &[&str]) -> Result<(bool, String), String> {
    let mut command = Command::new(&options.binary);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (removed, set) = cli_env(options);
    for name in removed {
        command.env_remove(name);
    }
    for (key, value) in set {
        command.env(key, value);
    }
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
    let output = tokio::time::timeout(PROBE_TIMEOUT, command.output())
        .await
        .map_err(|_| format!("{} {} timed out", options.binary.display(), args.join(" ")))?
        .map_err(|error| error.to_string())?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    ))
}

/// `2.1.332 (Claude Code)` -> `2.1.332`.
fn parse_version(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|word| word.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(str::to_owned)
}

fn version_parts(version: &str) -> Vec<u64> {
    version
        .split(['.', '-'])
        .take(3)
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

/// Models for this CLI version from the bundled manifest.
pub fn manifest_models(version: Option<&str>) -> Vec<ServerProviderModel> {
    let manifest: Value = serde_json::from_str(MANIFEST).unwrap_or(Value::Null);
    let default = manifest
        .pointer("/defaults/chat")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let installed = version.map(version_parts);
    let Some(models) = manifest.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter(|model| {
            let min = model
                .pointer("/adapter/claudeCode/minVersion")
                .and_then(Value::as_str);
            match (min, &installed) {
                (Some(min), Some(installed)) => version_parts(min) <= *installed,
                _ => true,
            }
        })
        .filter_map(|model| {
            let slug = model.get("slug")?.as_str()?.to_string();
            let capabilities = model
                .get("profile")
                .and_then(Value::as_str)
                .and_then(|profile| manifest.pointer(&format!("/profiles/{profile}/capabilities")))
                .and_then(|value| serde_json::from_value::<ModelCapabilities>(value.clone()).ok());
            Some(ServerProviderModel {
                name: model
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&slug)
                    .to_string(),
                short_name: None,
                sub_provider: None,
                aliases: model
                    .get("aliases")
                    .and_then(|a| serde_json::from_value::<Vec<String>>(a.clone()).ok()),
                badge: None,
                is_custom: false,
                is_default: (slug == default).then_some(true),
                is_legacy: (model.get("status").and_then(Value::as_str) == Some("legacy"))
                    .then_some(true),
                supports_text_generation: None,
                capabilities,
                slug,
            })
        })
        .collect()
}

fn auth(status: ServerProviderAuthStatus) -> ServerProviderAuth {
    ServerProviderAuth {
        status,
        auth_type: None,
        label: None,
        email: None,
        action: None,
        can_logout: None,
        subscription_sharing: None,
        profile_id: None,
        workspace_id: None,
        endpoint: None,
    }
}

/// Parse `claude auth status` JSON.
pub fn parse_auth_status(text: &str) -> ServerProviderAuth {
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return auth(ServerProviderAuthStatus::Unknown);
    };
    let status = match value.get("loggedIn").and_then(Value::as_bool) {
        Some(true) => ServerProviderAuthStatus::Authenticated,
        Some(false) => ServerProviderAuthStatus::Unauthenticated,
        None => ServerProviderAuthStatus::Unknown,
    };
    let mut result = auth(status);
    let method = value
        .get("authMethod")
        .and_then(Value::as_str)
        .filter(|method| *method != "none");
    result.auth_type = method.map(str::to_owned);
    result.email = value
        .get("email")
        .and_then(Value::as_str)
        .map(str::to_owned);
    result.label = value
        .get("subscriptionType")
        .or_else(|| value.get("orgName"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let first_party_provider = value
        .get("apiProvider")
        .and_then(Value::as_str)
        .is_none_or(|p| {
            p.eq_ignore_ascii_case("firstparty") || p.eq_ignore_ascii_case("first_party")
        });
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
    result
}

/// Whether the launch environment supplies `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, or
/// `CLAUDE_CODE_OAUTH_TOKEN` (env credentials that `claude auth logout` cannot clear).
fn has_env_anthropic_override(options: &LaunchOptions) -> bool {
    let (removed, set) = cli_env(options);
    for key in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
    ] {
        if let Some((_, val)) = set.iter().rev().find(|(k, _)| k == key) {
            if !val.trim().is_empty() {
                return true;
            }
            continue;
        }
        if removed.iter().any(|k| k == key) {
            continue;
        }
        if std::env::var(key)
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            return true;
        }
    }
    false
}

/// Probe the CLI.
pub async fn probe(options: &LaunchOptions) -> ProviderProbeResult {
    let checked_at = util::now_rfc3339();
    let version = match run(options, &["--version"]).await {
        Ok((true, stdout)) => parse_version(&stdout),
        _ => {
            return ProviderProbeResult {
                installed: false,
                version: None,
                installed_version: None,
                cli: Some(ServerProviderCli::Missing),
                binary_path: Some(options.binary.display().to_string()),
                status: ServerProviderState::Error,
                auth: auth(ServerProviderAuthStatus::Unknown),
                models: Vec::new(),
                checked_at,
                message: Some(format!(
                    "Claude Code CLI was not found at {}. Install it or set the binary path.",
                    options.binary.display()
                )),
            };
        }
    };
    let mut auth = match run(options, &["auth", "status"]).await {
        Ok((_, stdout)) => parse_auth_status(&stdout),
        Err(_) => auth(ServerProviderAuthStatus::Unknown),
    };
    if auth.status == ServerProviderAuthStatus::Authenticated
        && auth.can_logout == Some(true)
        && has_env_anthropic_override(options)
    {
        auth.can_logout = Some(false);
    }
    let (status, message) = match auth.status {
        ServerProviderAuthStatus::Authenticated => (ServerProviderState::Ready, None),
        ServerProviderAuthStatus::Unauthenticated => (
            ServerProviderState::Error,
            Some(
                "Claude Code is not authenticated. Run `claude auth login` and try again."
                    .to_string(),
            ),
        ),
        ServerProviderAuthStatus::Unknown => (
            ServerProviderState::Warning,
            Some("Could not verify Claude authentication status.".to_string()),
        ),
    };
    ProviderProbeResult {
        installed: true,
        models: manifest_models(version.as_deref()),
        version,
        installed_version: None,
        cli: Some(ServerProviderCli::Present),
        binary_path: Some(options.binary.display().to_string()),
        status,
        auth,
        checked_at,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_auth_status_populates_can_logout() {
        let oauth = parse_auth_status(
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"a@b.com","subscriptionType":"max"}"#,
        );
        assert_eq!(oauth.status, ServerProviderAuthStatus::Authenticated);
        assert_eq!(oauth.can_logout, Some(true));

        let oauth_generic = parse_auth_status(r#"{"loggedIn":true,"authMethod":"oauth"}"#);
        assert_eq!(oauth_generic.can_logout, Some(true));

        for non_logoutable in [
            r#"{"loggedIn":true,"authMethod":"api_key","apiKeySource":"ANTHROPIC_API_KEY"}"#,
            r#"{"loggedIn":true,"authMethod":"oauth_token"}"#,
            r#"{"loggedIn":true,"authMethod":"third_party","apiProvider":"bedrock"}"#,
            r#"{"loggedIn":true,"authMethod":"bedrock"}"#,
            r#"{"loggedIn":true,"authMethod":"vertex"}"#,
            r#"{"loggedIn":true,"authMethod":"foundry"}"#,
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"vertex"}"#,
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiKeySource":"apiKeyHelper"}"#,
            r#"{"loggedIn":true,"authMethod":"apiKeyHelper"}"#,
        ] {
            let parsed = parse_auth_status(non_logoutable);
            assert_eq!(
                parsed.status,
                ServerProviderAuthStatus::Authenticated,
                "{non_logoutable}"
            );
            assert_eq!(parsed.can_logout, Some(false), "{non_logoutable}");
        }

        let signed_out = parse_auth_status(r#"{"loggedIn":false,"authMethod":"none"}"#);
        assert_eq!(signed_out.status, ServerProviderAuthStatus::Unauthenticated);
        assert_eq!(signed_out.can_logout, Some(false));

        let unknown = parse_auth_status(r#"{"authMethod":"claude.ai"}"#);
        assert_eq!(unknown.status, ServerProviderAuthStatus::Unknown);
        assert_eq!(unknown.can_logout, None);
    }
}
