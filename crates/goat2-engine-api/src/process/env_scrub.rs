//! Credential and host-identity environment scrubbing helpers shared across all spawned provider
//! engines and child tool/shell processes (Part 9 §3.1).

use std::sync::atomic::{AtomicBool, Ordering};

use super::{APP_IMAGE_NAMES, HOST_RUNTIME_ENV_KEYS, app_image_env_edits, is_host_runtime_env_key};

static TELEMETRY_EXPORT_ENABLED: AtomicBool = AtomicBool::new(false);

/// Records whether this host process has enabled OTLP telemetry export (surviving `otlp::take_env`
/// removing `GOAT2_OTLP_ENDPOINT` from the process environment at startup).
pub fn set_telemetry_export_enabled(enabled: bool) {
    TELEMETRY_EXPORT_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Returns `true` when `name` is an internal GOAT/Pen host token, secret variable, inherited
/// Antigravity gateway/auth override, or (when telemetry export is disabled) `OTEL_*` variable
/// that must never leak into spawned provider engines or child tool/shell processes (Part 9 §3.1):
/// `GOAT2_*_TOKEN`, `GOAT2_*_SECRET`, `GOAT2_GATEWAY_*`, `PEN_*_SECRET`, `AGY_LLM_GATEWAY_*`,
/// `AGY_ADC_AUTH`, `AGY_ACP_ENABLE_GATEWAY_AUTH`, `AGY_ACCOUNT`, `AGY_ALLOWED_DOMAINS`,
/// `AGY_CA_CERT`, and `OTEL_*` (ASCII case-insensitive).
pub fn is_host_secret_env_key(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    (upper.starts_with("GOAT2_") && (upper.ends_with("_TOKEN") || upper.ends_with("_SECRET")))
        || upper.starts_with("GOAT2_GATEWAY_")
        || upper == "GOAT2_KEYCHAIN_MASTER_KEY_HEX"
        || (upper.starts_with("PEN_") && upper.ends_with("_SECRET"))
        || is_inherited_agy_env_key(&upper)
        || (!is_telemetry_export_env_enabled() && is_otel_env_key(&upper))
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
/// `command` (including any case-variant keys currently present in this process's environment),
/// and what an AppImage's launcher added to it ([app_image_env_edits]). A search variable the
/// caller set on `command` stays as it is.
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
    let edits = app_image_env_edits(|name| std::env::var_os(name));
    let set: Vec<std::ffi::OsString> = command
        .get_envs()
        .map(|(name, _)| name.to_owned())
        .collect();
    for (name, value) in edits {
        match value {
            _ if set.iter().any(|own| own == name) => {}
            Some(value) => {
                command.env(name, value);
            }
            None => {
                command.env_remove(name);
            }
        }
    }
    if std::env::var_os("APPIMAGE").is_some() {
        for name in APP_IMAGE_NAMES {
            command.env_remove(name);
        }
    }
}

/// Inherited Antigravity gateway/auth environment keys stripped unless explicitly configured.
pub const INHERITED_AGY_ENV_KEYS: &[&str] = &[
    "AGY_LLM_GATEWAY_API_KEY_HELPER",
    "AGY_LLM_GATEWAY_API_KEY_HELPER_TTL_SECONDS",
    "AGY_ADC_AUTH",
    "AGY_ACP_ENABLE_GATEWAY_AUTH",
    "AGY_ACCOUNT",
    "AGY_ALLOWED_DOMAINS",
    "AGY_CA_CERT",
];

/// Returns `true` when `name` is an inherited Antigravity gateway/auth override
/// (`AGY_LLM_GATEWAY_*`, `AGY_ADC_AUTH`, `AGY_ACP_ENABLE_GATEWAY_AUTH`, `AGY_ACCOUNT`,
/// `AGY_ALLOWED_DOMAINS`, `AGY_CA_CERT`) matched ASCII case-insensitively.
pub fn is_inherited_agy_env_key(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("AGY_LLM_GATEWAY_") || INHERITED_AGY_ENV_KEYS.contains(&upper.as_str())
}

/// Returns `true` when `name` is an OpenTelemetry (`OTEL_*`) variable (ASCII case-insensitive).
pub fn is_otel_env_key(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 5 && bytes[..5].eq_ignore_ascii_case(b"OTEL_")
}

/// Returns `true` when this host process has OTLP telemetry export enabled via
/// `set_telemetry_export_enabled(true)` or `GOAT2_OTLP_ENDPOINT`.
pub fn is_telemetry_export_env_enabled() -> bool {
    TELEMETRY_EXPORT_ENABLED.load(Ordering::Relaxed)
        || std::env::var_os("GOAT2_OTLP_ENDPOINT").is_some_and(|v| !v.is_empty())
}

/// Strips inherited `AGY_LLM_GATEWAY_*`, Antigravity auth/domain/CA overrides, and (when
/// `telemetry_export_enabled` is `false`) `OTEL_*` variables from `command`, while preserving any
/// keys explicitly configured on `command`.
pub fn scrub_inherited_agy_and_otel_env(
    command: &mut std::process::Command,
    telemetry_export_enabled: bool,
) {
    let explicit: Vec<String> = command
        .get_envs()
        .filter(|&(_, v)| v.is_some())
        .map(|(k, _)| k.to_string_lossy().to_ascii_uppercase())
        .collect();
    let is_explicit = |name: &str| {
        let upper = name.to_ascii_uppercase();
        explicit.iter().any(|configured| configured == &upper)
    };
    for &key in INHERITED_AGY_ENV_KEYS {
        if !is_explicit(key) {
            command.env_remove(key);
        }
    }
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        let strip = is_inherited_agy_env_key(&text)
            || (!telemetry_export_enabled && is_otel_env_key(&text));
        if strip && !is_explicit(&text) {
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
    let telemetry_export_enabled = is_telemetry_export_env_enabled();
    scrub_host_runtime_env(command);
    scrub_inherited_agy_and_otel_env(command, telemetry_export_enabled);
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
    let telemetry_export_enabled = is_telemetry_export_env_enabled();
    scrub_host_runtime_env(command);
    scrub_inherited_agy_and_otel_env(command, telemetry_export_enabled);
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
            "AGY_LLM_GATEWAY_API_KEY_HELPER",
            "AGY_LLM_GATEWAY_API_KEY_HELPER_TTL_SECONDS",
            "AGY_ADC_AUTH",
            "AGY_ACP_ENABLE_GATEWAY_AUTH",
            "AGY_ACCOUNT",
            "AGY_ALLOWED_DOMAINS",
            "AGY_CA_CERT",
            "OTEL_EXPORTER_OTLP_HEADERS",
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

    /// A host started from an AppImage hands its children the system's libraries, never the image's.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_does_not_inherit_what_an_app_image_launcher_added() {
        const INNER: &str = "GOAT2_TEST_APP_IMAGE_CHILD";
        const NAME: &str =
            "process::env_scrub::tests::a_child_does_not_inherit_what_an_app_image_launcher_added";
        if std::env::var_os(INNER).is_none() {
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
            cmd.args(["--exact", NAME, "--nocapture"])
                .env(INNER, "1")
                .env("APPIMAGE", "/home/a/GOAT.AppImage")
                .env("APPDIR", "/tmp/.mount_GOATab")
                .env("ARGV0", "GOAT")
                .env("LD_LIBRARY_PATH", "/tmp/.mount_GOATab/usr/lib:")
                .env("PYTHONHOME", "/tmp/.mount_GOATab/usr")
                .env("XDG_DATA_DIRS", "/tmp/.mount_GOATab/usr/share:/usr/share");
            let out = crate::spawn_guard::spawn_locked(|| cmd.output()).unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{text}");
            return;
        }
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args([
            "-c",
            r#"printf '[%s]' "${APPIMAGE-}" "${APPDIR-}" "${ARGV0-}" "${LD_LIBRARY_PATH-unset}" "${PYTHONHOME-}" "${XDG_DATA_DIRS-}""#,
        ])
        .env("PYTHONHOME", "/opt/mine");
        scrub_host_runtime_env(&mut cmd);
        let out = crate::spawn_guard::spawn_locked(|| cmd.output()).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "[][][][unset][/opt/mine][/usr/share]"
        );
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
