//! Antigravity quota usage, read through the unmodified `agy` CLI's own `/usage` command
//! (P2-B compliance, owner 2026-12-01).
//!
//! GOAT 1 (`apps/server/src/provider/antigravityUsageLimits.ts:17-409` @916b5ccc1b2) and the first
//! GOAT 2 port read Antigravity's OAuth token files, minted access tokens itself and called
//! `v1internal:retrieveUserQuotaSummary` / `fetchAvailableModels` with an Antigravity user agent.
//! Antigravity's terms (section 6(a)) forbid direct calls with its tokens; section 6 allows running
//! the unmodified CLI. GOAT 2 therefore runs, per provider instance,
//! `agy --gemini_dir <profile> --app_data_dir antigravity-acp usage --json` (falling back to
//! `agy --gemini_dir <profile> --app_data_dir antigravity-acp -p /usage --output-format json
//! --print-timeout 25s` on older CLIs) with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` so each instance
//! reads only its own isolated ACP profile token without touching `~/.gemini` or OS keyrings. No
//! token file is read and no Google endpoint is called by GOAT.
//!
//! agy 1.5.20 (verified 2026-12-01): about 2-5 s, `num_turns` 0 and 0 tokens; `command.data.groups[]`
//! holds `buckets[]` with `window` (`weekly` / `5h`), `remaining_fraction` and a UTC `reset_time`
//! (`1970-01-01T00:00:00Z` for an untouched window). An older CLI could take `/usage` for a prompt
//! and run a model turn, so the command runs only for a CLI that reports [MIN_USAGE_VERSION] or
//! newer, and any answer that is not the usage command with zero turns is unavailable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    ProviderInstanceId, ProviderProbeResult, ProviderUsageSnapshot, ProviderUsageStatus,
    ProviderUsageWindow, ServerProviderAuthStatus, ServerProviderState, UsageWindowKind,
};
use goat2_engine_api::ProbeUsageUpdate;
use serde_json::Value;

use crate::engine::AcpEngineFactory;
use crate::flavor::AuthPolicy;
use crate::items::{normalize_rfc3339, now_ms, parse_rfc3339_ms, rfc3339_ms};
use crate::probe::ProbeConfig;

/// The first agy release whose `-p /usage --output-format json` answer was verified.
pub const MIN_USAGE_VERSION: (u64, u64, u64) = (1, 5, 20);
/// The CLI's own time limit for the usage command (allows slow responses under host load).
pub const PRINT_TIMEOUT: &str = "25s";
/// The arguments of the legacy `-p /usage` command (kept for older `agy` CLIs).
pub fn usage_args() -> Vec<String> {
    [
        "-p",
        "/usage",
        "--output-format",
        "json",
        "--print-timeout",
        PRINT_TIMEOUT,
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Top-level `agy` CLI flags that pin `agy usage --json` to GOAT 2's isolated ACP profile
/// (`<profile>/antigravity-acp`, matching `agy acp --gemini-dir <profile> --app-data-dir antigravity-acp`).
/// Top-level `agy` ignores `GEMINI_HOME` and requires underscored `--gemini_dir` / `--app_data_dir`.
pub fn usage_args_for_profile(profile: Option<&Path>) -> Vec<String> {
    let mut args = profile_scope_args(profile);
    args.push("usage".to_owned());
    args.push("--json".to_owned());
    args
}

fn legacy_usage_args_for_profile(profile: Option<&Path>) -> Vec<String> {
    let mut args = profile_scope_args(profile);
    args.extend(usage_args());
    args
}

fn profile_scope_args(profile: Option<&Path>) -> Vec<String> {
    let Some(profile) = profile.filter(|p| !p.as_os_str().is_empty()) else {
        return Vec::new();
    };
    vec![
        "--gemini_dir".to_owned(),
        profile.display().to_string(),
        "--app_data_dir".to_owned(),
        "antigravity-acp".to_owned(),
    ]
}

fn looks_like_unsupported_cli_flag_or_subcommand(stdout: &str, stderr: &str) -> bool {
    let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    combined.contains("unexpected argument")
        || combined.contains("unknown command")
        || combined.contains("unrecognized subcommand")
        || combined.contains("unknown flag")
        || combined.contains("flag provided but not defined")
}

fn sanitize_usage_failure_detail(stdout: &str, stderr: &str) -> Option<String> {
    let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    if combined.contains("please sign in")
        || combined.contains("authentication required")
        || combined.contains("not logged into antigravity")
        || combined.contains("authentication failed")
    {
        return Some("Antigravity is not signed in for this profile".to_owned());
    }
    None
}
/// How long `agy --version` may take (kept <= 5 s so a cold version check leaves >= 25 s of
/// `ANTIGRAVITY_MAX_USAGE_BUDGET = 30s` for `agy -p /usage --print-timeout 25s`).
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
/// Versions read per binary (resolved path, modified time, length): one `--version` per installed
/// binary instead of one per probe (cc-02 review P3). At most [MAX_CACHED_VERSIONS].
type BinaryKey = (std::path::PathBuf, std::time::SystemTime, u64);
type Versions = std::collections::HashMap<BinaryKey, Option<(u64, u64, u64)>>;
static VERSIONS: std::sync::LazyLock<std::sync::Mutex<Versions>> =
    std::sync::LazyLock::new(Default::default);
const MAX_CACHED_VERSIONS: usize = 32;

fn binary_key(
    program: &Path,
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
) -> Option<BinaryKey> {
    let resolved = crate::process::resolve_program(
        program,
        crate::probe::support::env_get(env, "PATH").map(std::ffi::OsStr::new),
        cwd,
    )
    .ok()?;
    let meta = std::fs::metadata(&resolved).ok()?;
    Some((resolved, meta.modified().ok()?, meta.len()))
}

async fn cli_version(
    program: &Path,
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<(PathBuf, Option<(u64, u64, u64)>), ()> {
    let mut candidates = crate::probe::support::cli_candidates(program, env).peekable();
    let key = candidates
        .peek()
        .and_then(|candidate| binary_key(candidate, env, cwd));
    if let Some(key) = &key
        && let Some(cached) = VERSIONS.lock().expect("agy versions").get(key)
    {
        return Ok((key.0.clone(), *cached));
    }
    let (selected, result) =
        crate::probe::support::probe_version(candidates, env, &[], cwd, timeout).await;
    let version = match result {
        // A non-zero exit is a failed check, not an answer (cc-02: caching it would read the CLI
        // as old until it changes); only a version the CLI printed and exited 0 with is kept.
        Ok(Some(result)) if result.code == 0 => {
            crate::probe::support::parse_cli_version_result(&result)
        }
        // A timeout or spawn failure is no version answer at all (Err: the probe failed, the CLI
        // is not "old"), and it is not remembered: the next probe asks again.
        _ => return Err(()),
    };
    let parsed = crate::agents::antigravity::parse_version(version.as_deref());
    // Never cache a fallback version under the failed shim's identity.
    if let Some(key) = key.filter(|key| key.0 == selected) {
        let mut versions = VERSIONS.lock().expect("agy versions");
        if versions.len() >= MAX_CACHED_VERSIONS {
            versions.clear();
        }
        versions.insert(key, parsed);
    }
    Ok((selected, parsed))
}

const SESSION_WINDOW_MINS: u64 = 5 * 60;
const WEEKLY_WINDOW_MINS: u64 = 7 * 24 * 60;

fn unavailable(instance_id: &ProviderInstanceId, detail: impl Into<String>) -> ProbeUsageUpdate {
    ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
        provider_instance_id: instance_id.clone(),
        account_id: None,
        checked_at: rfc3339_ms(now_ms()),
        windows: Vec::new(),
        status: Some(ProviderUsageStatus::Unavailable),
        status_detail: Some(detail.into()),
        credits: None,
        reset_credits: None,
    })
}

fn unsupported_version_detail(version: Option<(u64, u64, u64)>) -> String {
    match version {
        Some((maj, min, patch)) => format!(
            "agy {maj}.{min}.{patch} < {}.{}.{} — run agy update",
            MIN_USAGE_VERSION.0, MIN_USAGE_VERSION.1, MIN_USAGE_VERSION.2
        ),
        None => format!(
            "agy CLI < {}.{}.{} — run agy update",
            MIN_USAGE_VERSION.0, MIN_USAGE_VERSION.1, MIN_USAGE_VERSION.2
        ),
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// A count in a bucket: a whole number, or its digits in a string (how 64-bit numbers are written).
fn count(bucket: &Value, key: &str) -> Option<u64> {
    let value = bucket.get(key)?;
    value
        .as_u64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

/// The used percentage of a bucket, with its counts for the label when it has no fraction. The window
/// contract has no count fields, so the label is where they stay readable.
fn bucket_use(bucket: &Value) -> Option<(f64, String)> {
    if let Some(fraction) = bucket
        .get("remaining_fraction")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
    {
        return Some(((1.0 - fraction.clamp(0.0, 1.0)) * 100.0, String::new()));
    }
    let remaining = count(bucket, "remaining")?;
    match count(bucket, "limit") {
        // The plan has none of this quota, which is not the same as having used it up.
        Some(0) => None,
        Some(limit) => {
            let used = limit.saturating_sub(remaining) as f64 / limit as f64 * 100.0;
            Some((used, format!(" ({remaining} of {limit} left)")))
        }
        // How much was used is not known; only an empty bucket says it.
        None => {
            let used = if remaining == 0 { 100.0 } else { 0.0 };
            Some((used, format!(" ({remaining} left)")))
        }
    }
}

/// The usage windows in the JSON `agy -p /usage --output-format json` printed. None when the
/// answer is not the usage command (a model turn ran, or the CLI failed) or names no window.
pub fn usage_windows(output: &Value) -> Option<Vec<ProviderUsageWindow>> {
    if text(output, "status") != Some("SUCCESS")
        || output.get("num_turns").and_then(Value::as_u64) != Some(0)
        || output.pointer("/command/name").and_then(Value::as_str) != Some("usage")
    {
        return None;
    }
    let groups = output.pointer("/command/data/groups")?.as_array()?;
    let mut windows: Vec<ProviderUsageWindow> = Vec::new();
    for group in groups {
        let family = text(group, "name").unwrap_or("Antigravity");
        for bucket in group
            .get("buckets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(id) = text(bucket, "id") else {
                continue;
            };
            let Some((used_percent, count)) = bucket_use(bucket) else {
                continue;
            };
            let (kind, mins, window_label) = match text(bucket, "window") {
                Some("weekly") => (UsageWindowKind::Weekly, Some(WEEKLY_WINDOW_MINS), "Weekly"),
                Some("5h") => (
                    UsageWindowKind::Session,
                    Some(SESSION_WINDOW_MINS),
                    "5-hour",
                ),
                _ => (
                    UsageWindowKind::Other,
                    None,
                    text(bucket, "name").unwrap_or("Quota"),
                ),
            };
            // An untouched window reports the epoch: no reset to show.
            let resets_at = text(bucket, "reset_time")
                .filter(|t| parse_rfc3339_ms(t).is_some_and(|ms| ms > 0))
                .and_then(normalize_rfc3339);
            let window = ProviderUsageWindow {
                id: id.to_owned(),
                label: format!("{family} · {window_label}{count}"),
                kind,
                model_ids: None,
                used_percent,
                resets_at,
                window_duration_mins: mins,
                exhausted: None,
                observed_at: None,
            };
            match windows.iter_mut().find(|w| w.id == window.id) {
                Some(existing) => *existing = window,
                None => windows.push(window),
            }
        }
    }
    (!windows.is_empty()).then_some(windows)
}

/// What one run of the usage command gave.
#[derive(Debug, PartialEq)]
pub enum UsageRun {
    Windows(Vec<ProviderUsageWindow>),
    /// The CLI is older than [MIN_USAGE_VERSION] or its version is unknown: not run.
    UnsupportedVersion(Option<(u64, u64, u64)>),
    /// Timed out, failed, or answered with something other than the usage command.
    Failed,
}

/// Run the version check and then the usage command with `program` and the instance's child
/// environment `env`, within `budget` (the child is killed past it).
pub async fn run_usage(
    program: &Path,
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
    budget: Duration,
) -> UsageRun {
    run_usage_with(program, env, cwd, budget, VERSION_TIMEOUT).await
}

/// [run_usage] with the version check bounded by `version_timeout` (within `budget`).
async fn run_usage_with(
    program: &Path,
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
    budget: Duration,
    version_timeout: Duration,
) -> UsageRun {
    let (run, _) =
        run_usage_for_profile_with(program, env, cwd, None, budget, version_timeout, false).await;
    run
}

async fn run_usage_for_profile_with(
    program: &Path,
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
    profile: Option<&Path>,
    budget: Duration,
    version_timeout: Duration,
    prefer_subcommand: bool,
) -> (UsageRun, Option<String>) {
    let started = std::time::Instant::now();
    let program = match cli_version(program, env, cwd, version_timeout.min(budget)).await {
        // A slow or failing --version is a failed probe (lane G 2026-12-01: a loaded Mac read it
        // as an old CLI).
        Err(()) => return (UsageRun::Failed, None),
        Ok((_, version)) if version.is_none_or(|v| v < MIN_USAGE_VERSION) => {
            return (UsageRun::UnsupportedVersion(version), None);
        }
        Ok((selected, _)) => selected,
    };
    let remaining = budget.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return (UsageRun::Failed, None);
    }
    let primary_args = if prefer_subcommand {
        usage_args_for_profile(profile)
    } else {
        legacy_usage_args_for_profile(profile)
    };
    let mut attempts: Vec<Vec<String>> = vec![primary_args];
    if prefer_subcommand {
        attempts.push(legacy_usage_args_for_profile(profile));
    }
    let mut last_detail = None;
    for (idx, args) in attempts.iter().enumerate() {
        let rem = budget.saturating_sub(started.elapsed());
        if rem.is_zero() {
            return (UsageRun::Failed, last_detail);
        }
        match crate::probe::support::spawn_and_collect(&program, args, env, cwd, rem).await {
            Ok(Some(result)) if result.code == 0 => {
                if let Some(windows) = serde_json::from_str::<Value>(&result.stdout)
                    .ok()
                    .as_ref()
                    .and_then(usage_windows)
                {
                    return (UsageRun::Windows(windows), None);
                }
                return (
                    UsageRun::Failed,
                    sanitize_usage_failure_detail(&result.stdout, &result.stderr),
                );
            }
            Ok(Some(result)) => {
                last_detail =
                    sanitize_usage_failure_detail(&result.stdout, &result.stderr).or(last_detail);
                if idx + 1 < attempts.len()
                    && looks_like_unsupported_cli_flag_or_subcommand(&result.stdout, &result.stderr)
                {
                    continue;
                }
                return (UsageRun::Failed, last_detail);
            }
            _ => return (UsageRun::Failed, last_detail),
        }
    }
    (UsageRun::Failed, last_detail)
}

/// Production entry point invoked by `probe::probe_instance_full` for the Antigravity flavor.
pub async fn probe_antigravity_usage(
    factory: &AcpEngineFactory,
    config: &ProbeConfig,
    instance_id: &ProviderInstanceId,
    probe: &ProviderProbeResult,
    budget: Duration,
) -> ProbeUsageUpdate {
    if !probe.installed
        || probe.status == ServerProviderState::Disabled
        || probe.auth.status == ServerProviderAuthStatus::Unauthenticated
    {
        return ProbeUsageUpdate::Clear;
    }
    if probe.status == ServerProviderState::Error {
        return ProbeUsageUpdate::Unchanged;
    }
    let method = match factory.flavor().auth_policy() {
        AuthPolicy::Eager { method_id } => method_id,
        AuthPolicy::OnRequired { method_id } => {
            method_id.unwrap_or_else(|| "oauth-personal".to_owned())
        }
    };
    // A key has no account quota (agy exits 2 for /usage with GEMINI_API_KEY).
    if !matches!(method.as_str(), "oauth-personal" | "oauth-business") {
        return ProbeUsageUpdate::Clear;
    }
    let Ok((runtime, command)) = crate::probe::antigravity::runtime_and_command(factory, config)
    else {
        return unavailable(instance_id, "Could not resolve agy CLI runtime for /usage");
    };
    // The managed agy_acp_server serves ACP only; it has no usage command.
    if runtime.managed {
        return unavailable(
            instance_id,
            "Managed ACP server does not support /usage; install the agy CLI",
        );
    }
    let (_, mut env) = crate::probe::support::command_environments(&command);
    let storage = factory.flavor().antigravity_credential_storage();
    let profile = factory.flavor().account_profile();
    let profile_opt =
        if storage == crate::agents::antigravity_auth::AntigravityCredentialStorage::SystemCli {
            env.remove("GEMINI_HOME");
            None
        } else {
            if profile.as_os_str().is_empty() {
                return unavailable(
                    instance_id,
                    "Antigravity isolated profile directory is unavailable",
                );
            }
            // Enforce isolated file-backed token storage even if an instance's launch env attempted
            // to clear or override these keys, so secondary instances never probe the system login.
            env.insert(
                "AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(),
                "1".to_owned(),
            );
            env.insert("AGY_ACP_FORCE_FILE_STORAGE".to_owned(), "1".to_owned());
            env.insert("GEMINI_HOME".to_owned(), profile.display().to_string());
            Some(profile.as_path())
        };
    let cwd = (!profile.as_os_str().is_empty())
        .then_some(profile.as_path())
        .filter(|p| p.is_dir());
    let (run, failure_detail) = run_usage_for_profile_with(
        &runtime.executable,
        &env,
        cwd,
        profile_opt,
        budget,
        VERSION_TIMEOUT,
        true,
    )
    .await;
    match run {
        UsageRun::Windows(windows) => ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            provider_instance_id: instance_id.clone(),
            account_id: None,
            checked_at: rfc3339_ms(now_ms()),
            windows,
            status: None,
            status_detail: None,
            credits: None,
            reset_credits: None,
        }),
        UsageRun::UnsupportedVersion(version) => {
            unavailable(instance_id, unsupported_version_detail(version))
        }
        UsageRun::Failed => unavailable(
            instance_id,
            failure_detail.unwrap_or_else(|| "agy usage check failed or timed out".to_owned()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Recorded from agy 1.5.20 on 2026-12-01 (descriptions shortened).
    fn recorded() -> Value {
        json!({
            "conversation_id": "", "status": "SUCCESS",
            "response": "Gemini Models\tWeekly Limit Remaining\t62%\t2026-12-04T04:22:19Z\n",
            "duration_seconds": 0, "num_turns": 0,
            "usage": {"input_tokens": 0, "output_tokens": 0, "thinking_tokens": 0, "cache_read_tokens": 0, "total_tokens": 0},
            "command": {"name": "usage", "data": {
                "description": "Within each group, models share a weekly limit and a 5-hour limit.",
                "groups": [
                    {"name": "Gemini Models", "description": "Models within this group: Gemini 4 Neon", "buckets": [
                        {"id": "gemini-weekly", "name": "Weekly Limit Remaining", "description": "You have used some of your weekly limit.",
                         "window": "weekly", "remaining_fraction": 0.6200118660926819, "reset_time": "2026-12-04T04:22:19Z"},
                        {"id": "gemini-5h", "name": "Five Hour Limit Remaining", "description": "You have used some of your 5-hour limit.",
                         "window": "5h", "remaining_fraction": 0.8632799983024597, "reset_time": "2026-12-01T06:48:28Z"}]},
                    {"name": "Claude and GPT models", "description": "Models within this group: Claude Opus 5.5", "buckets": [
                        {"id": "3p-weekly", "name": "Weekly Limit Remaining", "window": "weekly",
                         "remaining_fraction": 0.3642042875289917, "reset_time": "2026-12-07T02:05:00Z"},
                        {"id": "3p-5h", "name": "Five Hour Limit Remaining", "window": "5h",
                         "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"}]}
                ]}}
        })
    }

    #[test]
    fn recorded_usage_maps_to_weekly_and_five_hour_windows() {
        let windows = usage_windows(&recorded()).expect("windows");
        let summary: Vec<_> = windows
            .iter()
            .map(|w| {
                (
                    w.id.as_str(),
                    w.label.as_str(),
                    w.kind.clone(),
                    w.used_percent.round() as i64,
                    w.resets_at.clone(),
                    w.window_duration_mins,
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "gemini-weekly",
                    "Gemini Models · Weekly",
                    UsageWindowKind::Weekly,
                    38,
                    Some("2026-12-04T04:22:19.000Z".to_owned()),
                    Some(WEEKLY_WINDOW_MINS)
                ),
                (
                    "gemini-5h",
                    "Gemini Models · 5-hour",
                    UsageWindowKind::Session,
                    14,
                    Some("2026-12-01T06:48:28.000Z".to_owned()),
                    Some(SESSION_WINDOW_MINS)
                ),
                (
                    "3p-weekly",
                    "Claude and GPT models · Weekly",
                    UsageWindowKind::Weekly,
                    64,
                    Some("2026-12-07T02:05:00.000Z".to_owned()),
                    Some(WEEKLY_WINDOW_MINS)
                ),
                // An untouched window's epoch reset is not shown.
                (
                    "3p-5h",
                    "Claude and GPT models · 5-hour",
                    UsageWindowKind::Session,
                    0,
                    None,
                    Some(SESSION_WINDOW_MINS)
                ),
            ]
        );
    }

    #[test]
    fn answers_that_are_not_the_usage_command_are_unavailable() {
        let mut missing_groups = recorded();
        missing_groups["command"]["data"]
            .as_object_mut()
            .unwrap()
            .remove("groups");
        let mut empty_groups = recorded();
        empty_groups["command"]["data"]["groups"] = json!([]);
        let mut model_turn = recorded();
        model_turn["num_turns"] = json!(1);
        model_turn["command"] = Value::Null;
        let mut failed = recorded();
        failed["status"] = json!("ERROR");
        let mut other_command = recorded();
        other_command["command"]["name"] = json!("credits");
        let mut no_buckets = recorded();
        no_buckets["command"]["data"]["groups"] =
            json!([{"name": "Gemini Models", "buckets": [{"id": "x", "window": "weekly"}]}]);
        for (case, output) in [
            ("missing groups", missing_groups),
            ("empty groups", empty_groups),
            ("a model turn ran", model_turn),
            ("failed", failed),
            ("other command", other_command),
            ("bucket without a fraction", no_buckets),
            ("not an object", json!("usage")),
        ] {
            assert_eq!(usage_windows(&output), None, "{case}");
        }
    }

    #[test]
    fn buckets_with_counts_and_no_fraction_are_kept() {
        let used = |mut bucket: Value| {
            let mut output = recorded();
            bucket["id"] = json!("b");
            bucket["name"] = json!("Requests");
            output["command"]["data"]["groups"] = json!([{"name": "G", "buckets": [bucket]}]);
            usage_windows(&output).map(|w| (w[0].used_percent, w[0].label.clone(), w[0].exhausted))
        };
        let window = |percent: f64, label: &str| Some((percent, label.to_owned(), None));
        for (bucket, expected) in [
            (
                json!({"remaining": 12, "limit": 48}),
                window(75.0, "G · Requests (12 of 48 left)"),
            ),
            (
                json!({"remaining": "12", "limit": "48"}),
                window(75.0, "G · Requests (12 of 48 left)"),
            ),
            (
                json!({"remaining": 0, "limit": 48}),
                window(100.0, "G · Requests (0 of 48 left)"),
            ),
            (
                json!({"remaining": 50, "limit": 48}),
                window(0.0, "G · Requests (50 of 48 left)"),
            ),
            (
                json!({"remaining": 0}),
                window(100.0, "G · Requests (0 left)"),
            ),
            (
                json!({"remaining": 7}),
                window(0.0, "G · Requests (7 left)"),
            ),
            (
                json!({"remaining_fraction": 0.5, "remaining": 1, "limit": 48}),
                window(50.0, "G · Requests"),
            ),
            (json!({"remaining": 0, "limit": 0}), None),
            (json!({"remaining": -1, "limit": 48}), None),
            (json!({"limit": 48}), None),
        ] {
            assert_eq!(used(bucket.clone()), expected, "{bucket}");
        }
    }

    #[cfg(unix)]
    fn fake_agy(dir: &Path, version: &str, usage: &str) -> std::path::PathBuf {
        let path = dir.join("agy");
        crate::test_script::write_script(
            &path,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo v >> \"$(dirname \"$AGY_ARGS_LOG\")/versions.log\"; echo '{version}'; exit 0; fi\n\
                 echo \"$@\" >> \"$AGY_ARGS_LOG\"\n{usage}\n"
            ),
        );
        path
    }

    #[cfg(unix)]
    fn env_for(dir: &Path) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        env.insert("PATH".into(), std::env::var("PATH").unwrap_or_default());
        env.insert(
            "AGY_ARGS_LOG".into(),
            dir.join("args.log").display().to_string(),
        );
        env
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_cli_runs_the_usage_command_and_maps_its_answer() {
        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join("usage.json");
        std::fs::write(&json_path, recorded().to_string()).unwrap();
        let agy = fake_agy(
            dir.path(),
            "1.5.20",
            &format!("cat '{}'", json_path.display()),
        );
        let run = run_usage_with(
            &agy,
            &env_for(dir.path()),
            None,
            Duration::from_secs(60),
            Duration::from_secs(30),
        )
        .await;
        let UsageRun::Windows(windows) = run else {
            panic!("{run:?}")
        };
        assert_eq!(windows.len(), 4);
        let args = std::fs::read_to_string(dir.path().join("args.log")).unwrap();
        assert_eq!(args.trim(), usage_args().join(" "));
        // A second probe of the same binary asks its version from the cache.
        let versions_log = dir.path().join("versions.log");
        assert!(
            !versions_log.exists()
                || std::fs::read_to_string(&versions_log)
                    .unwrap()
                    .lines()
                    .count()
                    == 1
        );
        let again = run_usage_with(
            &agy,
            &env_for(dir.path()),
            None,
            Duration::from_secs(60),
            Duration::from_secs(30),
        )
        .await;
        assert!(matches!(again, UsageRun::Windows(_)));
        assert_eq!(
            std::fs::read_to_string(&versions_log)
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_old_or_unknown_cli_never_gets_the_usage_command() {
        for (version, expected) in [
            ("1.5.19", UsageRun::UnsupportedVersion(Some((1, 5, 19)))),
            ("agy (unknown)", UsageRun::UnsupportedVersion(None)),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let agy = fake_agy(dir.path(), version, "echo '{}'");
            let run = run_usage_with(
                &agy,
                &env_for(dir.path()),
                None,
                Duration::from_secs(60),
                Duration::from_secs(30),
            )
            .await;
            assert_eq!(run, expected, "{version}");
            assert!(
                !dir.path().join("args.log").exists(),
                "{version}: usage ran"
            );
        }
    }

    #[test]
    fn unsupported_version_detail_and_unavailable_snapshots_carry_concise_reasons() {
        assert_eq!(
            unsupported_version_detail(Some((1, 5, 19))),
            "agy 1.5.19 < 1.5.20 — run agy update"
        );
        assert_eq!(
            unsupported_version_detail(None),
            "agy CLI < 1.5.20 — run agy update"
        );
        let id = ProviderInstanceId::new("antigravity");
        match unavailable(&id, unsupported_version_detail(Some((1, 5, 19)))) {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(snap.provider_instance_id, id);
                assert_eq!(snap.status, Some(ProviderUsageStatus::Unavailable));
                assert_eq!(
                    snap.status_detail.as_deref(),
                    Some("agy 1.5.19 < 1.5.20 — run agy update")
                );
                assert!(snap.windows.is_empty());
            }
            other => panic!("expected unavailable snapshot, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_failing_or_garbled_cli_is_unavailable() {
        for (case, body, budget) in [
            // Every way the run can run out of time ends Failed, whichever step the deadline hits
            // on a loaded machine, so the outcome does not depend on timing.
            ("timeout", "sleep 30".to_owned(), Duration::from_secs(2)),
            ("exit 2", "exit 2".to_owned(), Duration::from_secs(10)),
            (
                "garbled",
                "echo 'not json'".to_owned(),
                Duration::from_secs(10),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let agy = fake_agy(dir.path(), "1.5.20", &body);
            let started = std::time::Instant::now();
            let run = run_usage(&agy, &env_for(dir.path()), None, budget).await;
            assert_eq!(run, UsageRun::Failed, "{case}");
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "{case}: not bounded"
            );
        }
    }

    /// Lane G 2026-12-01 (Dev gate on a loaded mac-studio): a `--version` that does not answer in
    /// time is a failed probe, never an old CLI.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_version_check_that_times_out_is_a_failed_probe() {
        let dir = tempfile::tempdir().unwrap();
        let agy = dir.path().join("agy");
        crate::test_script::write_script(&agy, "#!/bin/sh\nsleep 30\n");
        let started = std::time::Instant::now();
        let run = run_usage(&agy, &env_for(dir.path()), None, Duration::from_secs(2)).await;
        assert_eq!(run, UsageRun::Failed);
        assert!(started.elapsed() < Duration::from_secs(15), "not bounded");
        assert!(!dir.path().join("args.log").exists(), "usage ran");
    }

    /// cc-02: a `--version` that fails once is asked again next time, never cached as old.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_failing_version_check_is_not_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join("fail-once");
        std::fs::write(&flag, "").unwrap();
        let json_path = dir.path().join("usage.json");
        std::fs::write(&json_path, recorded().to_string()).unwrap();
        let agy = dir.path().join("agy");
        crate::test_script::write_script(
            &agy,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then if [ -e '{flag}' ]; then rm '{flag}'; exit 3; fi; echo 1.5.20; exit 0; fi\ncat '{json}'\n",
                flag = flag.display(),
                json = json_path.display()
            ),
        );
        let first = run_usage_with(
            &agy,
            &env_for(dir.path()),
            None,
            Duration::from_secs(60),
            Duration::from_secs(30),
        )
        .await;
        assert_eq!(first, UsageRun::Failed);
        let second = run_usage_with(
            &agy,
            &env_for(dir.path()),
            None,
            Duration::from_secs(60),
            Duration::from_secs(30),
        )
        .await;
        assert!(matches!(second, UsageRun::Windows(_)), "{second:?}");
    }

    #[test]
    fn antigravity_usage_budget_and_print_timeout_accommodate_loaded_hosts() {
        assert_eq!(PRINT_TIMEOUT, "25s");
        let args = usage_args();
        let timeout_idx = args
            .iter()
            .position(|a| a == "--print-timeout")
            .expect("--print-timeout flag present");
        assert_eq!(args.get(timeout_idx + 1).map(String::as_str), Some("25s"));
        assert!(
            crate::probe::ANTIGRAVITY_MAX_USAGE_BUDGET >= Duration::from_secs(30),
            "usage budget must cover cold --version plus PRINT_TIMEOUT"
        );
        assert!(
            crate::probe::PROBE_FULL_ENVELOPE >= Duration::from_secs(38),
            "probe envelope must leave room for status check plus full usage budget"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn slow_usage_cli_succeeds_within_extended_budget_and_fails_when_budget_too_small() {
        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join("usage.json");
        let ready_path = dir.path().join("ready");
        std::fs::write(&json_path, recorded().to_string()).unwrap();
        // Script signals startup via ready_path, waits briefly, then prints valid usage JSON.
        let agy = fake_agy(
            dir.path(),
            "1.5.21",
            &format!(
                "touch '{}'; sleep 0.35; cat '{}'",
                ready_path.display(),
                json_path.display()
            ),
        );
        let env = env_for(dir.path());

        // First call with generous budget succeeds (and caches --version).
        let ok_run = run_usage_with(
            &agy,
            &env,
            None,
            Duration::from_secs(15),
            Duration::from_secs(5),
        )
        .await;
        let UsageRun::Windows(windows) = ok_run else {
            panic!("expected Windows within generous budget, got {ok_run:?}");
        };
        assert_eq!(windows.len(), 4);
        assert!(ready_path.exists());

        // Tight-budget test: warm the version cache first, then run a hanging usage CLI with a
        // bounded 2 s budget. Every way the run can exceed the budget ends `Failed` (no timing
        // dependency on how quickly the shell starts on a loaded host).
        let slow_agy = fake_agy(
            dir.path(),
            "1.5.21",
            &format!("sleep 30; cat '{}'", json_path.display()),
        );
        let ver = cli_version(&slow_agy, &env, None, Duration::from_secs(10)).await;
        assert!(
            matches!(&ver, Ok((path, Some(_))) if path == &slow_agy),
            "expected warmed --version check to succeed, got {ver:?}"
        );
        let started = std::time::Instant::now();
        let tight = run_usage_with(
            &slow_agy,
            &env,
            None,
            Duration::from_secs(2),
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(tight, UsageRun::Failed);
        assert!(started.elapsed() < Duration::from_secs(15), "not bounded");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn profile_usage_pins_gemini_dir_uses_subcommand_falls_back_and_surfaces_auth_detail() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        let json_path = dir.path().join("usage.json");
        std::fs::write(&json_path, recorded().to_string()).unwrap();

        // 1. Modern CLI accepting `--gemini_dir <profile> --app_data_dir antigravity-acp usage --json`.
        let modern = fake_agy(
            dir.path(),
            "1.5.25",
            &format!("cat '{}'", json_path.display()),
        );
        let (run, detail) = run_usage_for_profile_with(
            &modern,
            &env_for(dir.path()),
            Some(&profile),
            Some(&profile),
            Duration::from_secs(15),
            Duration::from_secs(5),
            true,
        )
        .await;
        assert!(matches!(run, UsageRun::Windows(w) if w.len() == 4));
        assert!(detail.is_none());
        let logged = std::fs::read_to_string(dir.path().join("args.log")).unwrap();
        assert_eq!(
            logged.trim(),
            usage_args_for_profile(Some(&profile)).join(" ")
        );

        // 2. Older CLI rejecting `usage` subcommand falls back cleanly to `-p /usage`.
        let legacy_dir = tempfile::tempdir().unwrap();
        let legacy_agy = fake_agy(
            legacy_dir.path(),
            "1.5.20",
            &format!(
                "case \"$*\" in *\" usage --json\"*) echo 'error: unexpected argument \"usage\"' >&2; exit 2;; *) cat '{}';; esac",
                json_path.display()
            ),
        );
        let (legacy_run, _) = run_usage_for_profile_with(
            &legacy_agy,
            &env_for(legacy_dir.path()),
            Some(&profile),
            Some(&profile),
            Duration::from_secs(15),
            Duration::from_secs(5),
            true,
        )
        .await;
        assert!(matches!(legacy_run, UsageRun::Windows(w) if w.len() == 4));

        // 3. Unauthenticated profile surfaces concise sign-in detail immediately.
        let unauth_dir = tempfile::tempdir().unwrap();
        let unauth_agy = fake_agy(
            unauth_dir.path(),
            "1.5.25",
            "echo 'Error: Please sign in to view account usage.' >&2; exit 1",
        );
        let (unauth_run, unauth_detail) = run_usage_for_profile_with(
            &unauth_agy,
            &env_for(unauth_dir.path()),
            Some(&profile),
            Some(&profile),
            Duration::from_secs(15),
            Duration::from_secs(5),
            true,
        )
        .await;
        assert_eq!(unauth_run, UsageRun::Failed);
        assert_eq!(
            unauth_detail.as_deref(),
            Some("Antigravity is not signed in for this profile")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_antigravity_usage_matches_system_cli_and_isolated_storage_targets() {
        use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
        use crate::agents::antigravity_auth::{
            AntigravityAuthConfig, AntigravityCredentialStorage, AntigravityProfile,
        };
        use goat2_contracts::{
            ProviderInstanceId, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderState,
        };

        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join("usage.json");
        std::fs::write(&json_path, recorded().to_string()).unwrap();
        let call_log = dir.path().join("usage-calls.log");
        let agy = fake_agy(
            dir.path(),
            "1.5.28",
            &format!(
                "echo \"ARGS=$* | FORCE=${{AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-}} | GEMINI_HOME=${{GEMINI_HOME:-}}\" >> '{}'; cat '{}'",
                call_log.display(),
                json_path.display()
            ),
        );
        let ready_probe = ProviderProbeResult {
            installed: true,
            status: ServerProviderState::Ready,
            auth: ServerProviderAuth {
                auth_type: Some("oauth-personal".into()),
                label: Some("Google account".into()),
                can_logout: Some(true),
                ..crate::probe::support::auth_status(ServerProviderAuthStatus::Authenticated)
            },
            models: Vec::new(),
            slash_commands: None,
            skills: None,
            version: Some("1.5.28".into()),
            installed_version: None,
            cli: None,
            binary_path: Some(agy.display().to_string()),
            checked_at: "2026-12-10T00:00:00Z".into(),
            message: None,
            catalog_freshness: None,
            catalog_fetched_at: None,
        };

        for (storage, expect_isolated) in [
            (AntigravityCredentialStorage::SystemCli, false),
            (AntigravityCredentialStorage::IsolatedProfile, true),
        ] {
            let profile_dir = dir.path().join(if expect_isolated {
                "isolated"
            } else {
                "system"
            });
            let profile = AntigravityProfile::new(&profile_dir, String::new());
            let auth = AntigravityAuthConfig {
                credential_storage: storage,
                ..Default::default()
            };
            profile.prepare(&auth).unwrap();
            let flavor = std::sync::Arc::new(Antigravity {
                auth,
                launch: Some(AntigravityLaunch {
                    installation: AntigravityInstallation::external(agy.clone()),
                    profile,
                    runtime_temp_directory: None,
                    base_env: Some(std::collections::HashMap::new()),
                }),
                ..Antigravity::default()
            });
            let factory = AcpEngineFactory::new(flavor);
            let config = factory.probe_config().clone();
            let update = probe_antigravity_usage(
                &factory,
                &config,
                &ProviderInstanceId::new("antigravity"),
                &ready_probe,
                Duration::from_secs(15),
            )
            .await;
            assert!(
                matches!(update, ProbeUsageUpdate::Snapshot(ref s) if s.windows.len() == 4),
                "expected 4 usage windows for {storage:?}, got {update:?}"
            );
        }

        let log = std::fs::read_to_string(&call_log).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 2, "expected 2 usage calls: {log}");
        assert!(
            lines[0].starts_with("ARGS=usage --json | FORCE= | GEMINI_HOME="),
            "SystemCli usage must omit --gemini_dir, FORCE_FILE, and GEMINI_HOME: {}",
            lines[0]
        );
        assert!(
            lines[1].contains("--gemini_dir")
                && lines[1].contains("FORCE=1")
                && lines[1].contains("GEMINI_HOME="),
            "IsolatedProfile usage must scope --gemini_dir, FORCE_FILE=1, and GEMINI_HOME: {}",
            lines[1]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_antigravity_usage_fails_closed_for_launchless_extra_instance_via_with_target() {
        use crate::agents::antigravity::Antigravity;
        use crate::agents::antigravity_auth::{
            AntigravityAuthConfig, AntigravityCredentialStorage,
        };
        use goat2_contracts::{
            ProviderInstanceId, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderState,
        };
        use goat2_engine_api::{LaunchSpec, ProviderTarget};

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("unscoped-agy-called");
        let agy = fake_agy(
            dir.path(),
            "1.5.28",
            &format!("echo \"$*\" > '{}'; echo '{{}}'", marker.display()),
        );
        let base_flavor = std::sync::Arc::new(Antigravity {
            auth: AntigravityAuthConfig {
                credential_storage: AntigravityCredentialStorage::SystemCli,
                ..Default::default()
            },
            launch: None,
            auth_resolver: Some(std::sync::Arc::new(|_| {
                Some(AntigravityAuthConfig {
                    credential_storage: AntigravityCredentialStorage::IsolatedProfile,
                    ..Default::default()
                })
            })),
            ..Antigravity::default()
        });
        let base_factory = AcpEngineFactory::new(base_flavor);
        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("antigravity-2"),
            launch: Some(LaunchSpec {
                binary: Some(agy.clone()),
                ..LaunchSpec::default()
            }),
            home: Some(dir.path().join("secondary-home")),
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let instance_factory = crate::probe::instance_factory(&base_factory, &target).unwrap();
        let config = instance_factory.probe_config().clone();
        let ready_probe = ProviderProbeResult {
            installed: true,
            status: ServerProviderState::Ready,
            auth: ServerProviderAuth {
                auth_type: Some("oauth-personal".into()),
                label: Some("Google account".into()),
                can_logout: Some(true),
                ..crate::probe::support::auth_status(ServerProviderAuthStatus::Authenticated)
            },
            models: Vec::new(),
            slash_commands: None,
            skills: None,
            version: Some("1.5.28".into()),
            installed_version: None,
            cli: None,
            binary_path: Some(agy.display().to_string()),
            checked_at: "2026-12-13T00:00:00Z".into(),
            message: None,
            catalog_freshness: None,
            catalog_fetched_at: None,
        };

        let update = probe_antigravity_usage(
            &instance_factory,
            &config,
            &target.instance_id,
            &ready_probe,
            Duration::from_secs(10),
        )
        .await;
        assert!(
            !marker.exists(),
            "launchless isolated secondary instance must fail closed without spawning unscoped agy"
        );
        assert!(
            matches!(
                update,
                ProbeUsageUpdate::Snapshot(ref s)
                    if s.provider_instance_id == target.instance_id
                        && s.status == Some(ProviderUsageStatus::Unavailable)
                        && s.windows.is_empty()
            ),
            "expected Unavailable snapshot for launchless isolated instance, got {update:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_antigravity_usage_enforces_isolated_storage_env_over_launch_overrides() {
        use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
        use crate::agents::antigravity_auth::{
            AntigravityAuthConfig, AntigravityCredentialStorage, AntigravityProfile,
        };
        use goat2_contracts::{
            ProviderInstanceId, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderState,
        };
        use goat2_engine_api::LaunchSpec;

        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join("usage.json");
        std::fs::write(&json_path, recorded().to_string()).unwrap();
        let env_log = dir.path().join("env.log");
        let agy = fake_agy(
            dir.path(),
            "1.5.28",
            &format!(
                "echo \"CLI=${{AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-}} ACP=${{AGY_ACP_FORCE_FILE_STORAGE:-}} GEMINI_HOME=${{GEMINI_HOME:-}}\" > '{}'; cat '{}'",
                env_log.display(),
                json_path.display()
            ),
        );
        let profile_dir = dir.path().join("secondary");
        let profile = AntigravityProfile::new(&profile_dir, String::new());
        let auth = AntigravityAuthConfig {
            credential_storage: AntigravityCredentialStorage::IsolatedProfile,
            ..Default::default()
        };
        profile.prepare(&auth).unwrap();
        let flavor = std::sync::Arc::new(Antigravity {
            auth,
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation::external(agy.clone()),
                profile,
                runtime_temp_directory: None,
                base_env: Some(std::collections::HashMap::new()),
            }),
            extra_instance: true,
            ..Antigravity::default()
        });
        let factory = AcpEngineFactory::new(flavor).with_probe_config(ProbeConfig {
            launch: Some(LaunchSpec {
                env: BTreeMap::from([
                    ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "0".into()),
                    ("AGY_ACP_FORCE_FILE_STORAGE".into(), "0".into()),
                    ("GEMINI_HOME".into(), "/wrong/home".into()),
                ]),
                ..LaunchSpec::default()
            }),
            ..ProbeConfig::default()
        });
        let config = factory.probe_config().clone();
        let ready_probe = ProviderProbeResult {
            installed: true,
            status: ServerProviderState::Ready,
            auth: ServerProviderAuth {
                auth_type: Some("oauth-personal".into()),
                label: Some("Google account".into()),
                can_logout: Some(true),
                ..crate::probe::support::auth_status(ServerProviderAuthStatus::Authenticated)
            },
            models: Vec::new(),
            slash_commands: None,
            skills: None,
            version: Some("1.5.28".into()),
            installed_version: None,
            cli: None,
            binary_path: Some(agy.display().to_string()),
            checked_at: "2026-12-13T00:00:00Z".into(),
            message: None,
            catalog_freshness: None,
            catalog_fetched_at: None,
        };
        let update = probe_antigravity_usage(
            &factory,
            &config,
            &ProviderInstanceId::new("antigravity-2"),
            &ready_probe,
            Duration::from_secs(10),
        )
        .await;
        assert!(matches!(update, ProbeUsageUpdate::Snapshot(ref s) if s.windows.len() == 4));
        let recorded_env = std::fs::read_to_string(&env_log).unwrap();
        assert_eq!(
            recorded_env.trim(),
            format!("CLI=1 ACP=1 GEMINI_HOME={}", profile_dir.display())
        );
    }
}
