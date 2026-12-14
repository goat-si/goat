//! Credential and host-identity environment scrubbing helpers shared across all spawned provider
//! engines and child tool/shell processes (Part 9 §3.1).

use super::{HOST_RUNTIME_ENV_KEYS, is_host_runtime_env_key};

/// Returns `true` when `name` is an internal GOAT/Pen host token or secret variable that must
/// never leak into spawned provider engines or child tool/shell processes (Part 9 §3.1):
/// `GOAT2_*_TOKEN`, `GOAT2_*_SECRET`, `GOAT2_GATEWAY_*`, `PEN_*_SECRET` (ASCII case-insensitive).
pub fn is_host_secret_env_key(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    (upper.starts_with("GOAT2_") && (upper.ends_with("_TOKEN") || upper.ends_with("_SECRET")))
        || upper.starts_with("GOAT2_GATEWAY_")
        || upper == "GOAT2_KEYCHAIN_MASTER_KEY_HEX"
        || (upper.starts_with("PEN_") && upper.ends_with("_SECRET"))
}

/// Returns `true` when `name` is any GOAT host identity, runtime wiring, or internal secret
/// environment variable (ASCII case-insensitive).
pub fn is_host_identity_env_key(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("GOAT_")
        || upper.starts_with("T3CODE_")
        || upper.starts_with("T3_ACP_MCP_")
        || is_host_runtime_env_key(&upper)
        || is_host_secret_env_key(&upper)
        || matches!(
            upper.as_str(),
            "ELECTRON_RUN_AS_NODE"
                | "CODEX_THREAD_ID"
                | "CODEX_SESSION_ID"
                | "CODEX_TOOL_CALL_ID"
                | "CODEX_INTERNAL_ORIGINATOR_OVERRIDE"
        )
}

/// Provider authentication environment variables across GOAT 2's supported engines (Part 9 §3.1).
///
/// At the host→provider boundary, a single-provider engine preserves only its own required startup
/// auth keys (plus explicit `LaunchSpec.env` overrides) and scrubs unrelated provider credentials.
/// At the child tool/shell boundary, all of these are scrubbed.
pub const PROVIDER_AUTH_ENV_KEYS: &[&str] = &[
    // Anthropic / Claude
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_AWS_API_KEY",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
    "AWS_BEARER_TOKEN_BEDROCK",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    // OpenAI / Codex
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    // Google / Gemini / Antigravity
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    // xAI / Grok
    "XAI_API_KEY",
    "GROK_API_KEY",
    // Cursor
    "CURSOR_API_KEY",
    "CURSOR_AUTH_TOKEN",
    // OpenCode
    "OPENCODE_PASSWORD",
    "OPENCODE_SERVER_PASSWORD",
    // Muse
    "MUSE_API_KEY",
    "META_API_KEY",
];

/// Cloud and VCS credential variables scrubbed from spawned child tool/shell environments.
pub const CHILD_TOOL_SECRET_ENV_KEYS: &[&str] = &[
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "GH_TOKEN",
    "GITHUB_TOKEN",
];

/// Returns `true` when `name` matches one of [PROVIDER_AUTH_ENV_KEYS] (ASCII case-insensitive).
pub fn is_provider_auth_env_key(name: &str) -> bool {
    PROVIDER_AUTH_ENV_KEYS
        .iter()
        .any(|key| key.eq_ignore_ascii_case(name))
}

/// Returns `true` when `name` is an MCP authentication header/token variable (ASCII
/// case-insensitive).
pub fn is_mcp_auth_env_key(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("GOAT_MCP_")
        || upper.starts_with("T3_ACP_MCP_")
        || (upper.starts_with("MCP_")
            && (upper.ends_with("_TOKEN")
                || upper.ends_with("_API_KEY")
                || upper.ends_with("_SECRET")
                || upper.ends_with("_AUTH")
                || upper.ends_with("_AUTH_HEADER")
                || upper.ends_with("_AUTHORIZATION")
                || upper.ends_with("_PASSWORD")))
}

/// Returns `true` when `name` must be scrubbed from a spawned child tool or shell environment
/// (host identity/secrets, provider auth keys, cloud/VCS tokens, and MCP auth vars).
pub fn is_child_tool_scrubbed_env_key(name: &str) -> bool {
    is_host_identity_env_key(name)
        || is_provider_auth_env_key(name)
        || is_mcp_auth_env_key(name)
        || CHILD_TOOL_SECRET_ENV_KEYS
            .iter()
            .any(|key| key.eq_ignore_ascii_case(name))
}

/// Returns the [PROVIDER_AUTH_ENV_KEYS] that are NOT in `allow_keys` (ASCII case-insensitive).
pub fn unrelated_provider_auth_env_keys<'a>(
    allow_keys: &'a [&'a str],
) -> impl Iterator<Item = &'static str> + 'a {
    PROVIDER_AUTH_ENV_KEYS.iter().copied().filter(move |key| {
        !allow_keys
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(key))
    })
}

/// Prefix match for environment variable names: ASCII case-insensitive on Windows, exact on Unix.
pub fn env_prefix_matches(name: &str, prefix: &str) -> bool {
    if cfg!(windows) {
        name.len() >= prefix.len()
            && name.is_char_boundary(prefix.len())
            && name[..prefix.len()].eq_ignore_ascii_case(prefix)
    } else {
        name.starts_with(prefix)
    }
}

/// Exact name match for environment variables: ASCII case-insensitive on Windows, exact on Unix.
pub fn env_name_matches(name: &str, target: &str) -> bool {
    if cfg!(windows) {
        name.eq_ignore_ascii_case(target)
    } else {
        name == target
    }
}

/// Removes [HOST_RUNTIME_ENV_KEYS], host internal secret variables (`GOAT2_*_TOKEN`,
/// `GOAT2_*_SECRET`, `GOAT2_GATEWAY_*`, `PEN_*_SECRET`), and `ELECTRON_RUN_AS_NODE` from
/// `command` (including any case-variant keys currently present in this process's environment).
pub fn scrub_host_runtime_env(command: &mut std::process::Command) {
    for key in HOST_RUNTIME_ENV_KEYS {
        command.env_remove(key);
    }
    command.env_remove("ELECTRON_RUN_AS_NODE");
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if is_host_runtime_env_key(&text)
            || is_host_secret_env_key(&text)
            || text.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
        {
            command.env_remove(&name);
        }
    }
}

/// Scrubs inherited host identity/secret vars, MCP auth vars, and unrelated provider auth vars
/// from `command`, while preserving the provider's own `allow_auth_keys` (ASCII case-insensitive).
///
/// Explicit `command.env(...)` calls made afterwards still take effect.
pub fn scrub_inherited_env_for_provider(
    command: &mut std::process::Command,
    allow_auth_keys: &[&str],
) {
    scrub_host_runtime_env(command);
    for key in unrelated_provider_auth_env_keys(allow_auth_keys) {
        command.env_remove(key);
    }
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if is_host_identity_env_key(&text)
            || is_mcp_auth_env_key(&text)
            || (is_provider_auth_env_key(&text)
                && !allow_auth_keys
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(&text)))
        {
            command.env_remove(&name);
        }
    }
}

/// Scrubs all host identity/secrets, provider auth keys, cloud/VCS tokens, and MCP auth vars
/// from a spawned child tool or shell `command` (ASCII case-insensitive).
pub fn scrub_inherited_env_for_child_tool(command: &mut std::process::Command) {
    scrub_host_runtime_env(command);
    for key in PROVIDER_AUTH_ENV_KEYS
        .iter()
        .chain(CHILD_TOOL_SECRET_ENV_KEYS.iter())
    {
        command.env_remove(key);
    }
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if is_child_tool_scrubbed_env_key(&text) {
            command.env_remove(&name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_secret_mcp_and_child_tool_env_classifiers_cover_all_part9_invariants() {
        for key in [
            "GOAT2_HOST_TOKEN",
            "goat2_custom_token",
            "GOAT2_SESSION_SECRET",
            "GOAT2_GATEWAY_URL",
            "goat2_gateway_key",
            "PEN_INVITE_SECRET",
            "pen_noise_secret",
        ] {
            assert!(is_host_secret_env_key(key), "{key} must be host secret");
            assert!(is_host_identity_env_key(key), "{key} must be host identity");
            assert!(
                is_child_tool_scrubbed_env_key(key),
                "{key} must be scrubbed from child tools"
            );
        }
        for key in [
            "GOAT_MCP_TOKEN",
            "T3_ACP_MCP_AUTHORIZATION",
            "MCP_LINEAR_TOKEN",
            "mcp_github_api_key",
            "MCP_CUSTOM_AUTH_HEADER",
            "MCP_DB_PASSWORD",
        ] {
            assert!(is_mcp_auth_env_key(key), "{key} must be MCP auth");
            assert!(
                is_child_tool_scrubbed_env_key(key),
                "{key} must be scrubbed from child tools"
            );
        }
        for key in [
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "GEMINI_API_KEY",
            "XAI_API_KEY",
            "CURSOR_API_KEY",
            "OPENCODE_SERVER_PASSWORD",
            "AWS_SECRET_ACCESS_KEY",
            "GH_TOKEN",
            "GITHUB_TOKEN",
        ] {
            assert!(
                is_child_tool_scrubbed_env_key(key),
                "{key} must be scrubbed from child tools"
            );
        }
        for allowed in [
            "PATH",
            "HOME",
            "USER",
            "RUST_LOG",
            "MCP_TIMEOUT",
            "GOAT2_PARITY_FAKE_DIR",
        ] {
            assert!(
                !is_child_tool_scrubbed_env_key(allowed),
                "{allowed} must not be scrubbed"
            );
        }

        let codex_unrelated: Vec<&str> =
            unrelated_provider_auth_env_keys(&["OPENAI_API_KEY", "CODEX_API_KEY"]).collect();
        assert!(!codex_unrelated.contains(&"OPENAI_API_KEY"));
        assert!(!codex_unrelated.contains(&"CODEX_API_KEY"));
        assert!(codex_unrelated.contains(&"ANTHROPIC_API_KEY"));
        assert!(codex_unrelated.contains(&"GEMINI_API_KEY"));
        assert!(codex_unrelated.contains(&"XAI_API_KEY"));
        assert!(codex_unrelated.contains(&"CURSOR_API_KEY"));
        assert!(codex_unrelated.contains(&"OPENCODE_SERVER_PASSWORD"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_scrub_helpers_remove_unrelated_provider_and_host_secrets_case_insensitively() {
        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Write-Output \"[$env:OPENAI_API_KEY][$env:ANTHROPIC_API_KEY][$env:GEMINI_API_KEY][$env:GOAT2_HOST_TOKEN]\"",
        ]);
        cmd.env("OPENAI_API_KEY", "sk-codex-own")
            .env("ANTHROPIC_API_KEY", "sk-ant-unrelated")
            .env("GEMINI_API_KEY", "gem-unrelated")
            .env("GOAT2_HOST_TOKEN", "host-secret");
        scrub_inherited_env_for_provider(&mut cmd, &["OPENAI_API_KEY"]);
        crate::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
        let out = crate::spawn_guard::spawn_locked(|| cmd.output()).expect("spawn powershell.exe");
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "[sk-codex-own][][][]"
        );

        let mut tool_cmd = std::process::Command::new("powershell.exe");
        tool_cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Write-Output \"[$env:OPENAI_API_KEY][$env:AWS_SECRET_ACCESS_KEY][$env:GH_TOKEN]\"",
        ]);
        tool_cmd
            .env("OPENAI_API_KEY", "sk-should-drop")
            .env("AWS_SECRET_ACCESS_KEY", "aws-should-drop")
            .env("GH_TOKEN", "ghp-should-drop");
        scrub_inherited_env_for_child_tool(&mut tool_cmd);
        crate::spawn_guard::NoConsoleWindow::no_console_window(&mut tool_cmd);
        let tool_out = crate::spawn_guard::spawn_locked(|| tool_cmd.output())
            .expect("spawn tool powershell.exe");
        assert!(tool_out.status.success());
        assert_eq!(String::from_utf8_lossy(&tool_out.stdout).trim(), "[][][]");
    }
}
