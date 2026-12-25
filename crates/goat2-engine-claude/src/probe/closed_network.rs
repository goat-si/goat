//! `claude auth status` runs with its network closed.
//!
//! Observed with Claude Code 2.1.348 (2026-12-25, a scratch home with an invented login): when the
//! access token is expired or about to expire, `auth status` tries to refresh it. A refused refresh
//! empties the stored tokens while the command still prints `"loggedIn": true`, and the next check
//! reports signed out. A check must not change what it checks. With every proxy pointing at a closed
//! loopback port the refresh cannot leave the machine, the login stays as it is and the answer is
//! the same. The answer needs no network for an API key, a key helper or a cloud backend either.
//!
//! Limits: settings an administrator manages can still win over `--settings`, and a login whose
//! refresh token is dead is reported signed in until a session uses it.

use std::ffi::OsString;

use super::LaunchOptions;

/// Nothing listens on port 1 (tcpmux), so a connection is refused at once.
const CLOSED: &str = "http://127.0.0.1:1";
const PROXIES: [&str; 6] = [
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "https_proxy",
    "http_proxy",
    "all_proxy",
];
/// Empty: no host may go around the closed proxy.
const EXEMPT: [&str; 2] = ["NO_PROXY", "no_proxy"];
/// Larger settings files are not looked into; the overriding argument is then always passed.
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

fn values() -> impl Iterator<Item = (&'static str, &'static str)> {
    PROXIES
        .into_iter()
        .map(|name| (name, CLOSED))
        .chain(EXEMPT.into_iter().map(|name| (name, "")))
}

/// Replaces every proxy variable of the instance.
pub(super) fn close_env(env_set: &mut Vec<(OsString, OsString)>) {
    env_set.retain(|(name, _)| {
        let name = name.to_string_lossy();
        !values().any(|(known, _)| name.eq_ignore_ascii_case(known))
    });
    env_set.extend(values().map(|(name, value)| (name.into(), value.into())));
}

/// Claude lets the `env` block of its settings file win over the process environment, so a file that
/// may name a proxy is overridden with `--settings`. Without one the argument is left out, because
/// the CLI versions that accept it before a subcommand are not known.
pub(super) async fn settings_override(options: &LaunchOptions) -> Option<[OsString; 2]> {
    let file =
        crate::launch::parse::resolve_claude_config_dir(&options.env, None)?.join("settings.json");
    let size = tokio::fs::metadata(&file).await.ok()?.len();
    if size <= MAX_SETTINGS_BYTES {
        let text = tokio::fs::read(&file).await.unwrap_or_default();
        let text = String::from_utf8_lossy(&text).to_ascii_lowercase();
        if !text.contains("_proxy") {
            return None;
        }
    }
    let env: serde_json::Map<String, serde_json::Value> = values()
        .map(|(name, value)| (name.to_owned(), value.into()))
        .collect();
    let settings = serde_json::json!({ "env": env }).to_string();
    Some(["--settings".into(), settings.into()])
}
