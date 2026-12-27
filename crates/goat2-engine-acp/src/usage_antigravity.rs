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
    ProviderCreditsSnapshot, ProviderInstanceId, ProviderProbeResult, ProviderResetCredits,
    ProviderUsageSnapshot, ProviderUsageStatus, ProviderUsageWindow, ServerProviderAuthStatus,
    ServerProviderState, UsageWindowKind,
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
    let groups = usage_data(output)?.get("groups")?.as_array()?;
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

/// The data of an answer that is the usage command's own (no model turn ran, the CLI did not fail).
fn usage_data(output: &Value) -> Option<&Value> {
    (text(output, "status") == Some("SUCCESS")
        && output.get("num_turns").and_then(Value::as_u64) == Some(0)
        && output.pointer("/command/name").and_then(Value::as_str) == Some("usage"))
    .then(|| output.pointer("/command/data"))
    .flatten()
}

/// The longest balance text kept.
const MAX_BALANCE_CHARS: usize = 32;

/// A balance as decimal text: a number, or the CLI's own text when it reads as one.
fn balance(value: &Value) -> Option<(f64, String)> {
    let shown = match value {
        Value::Number(number) => number.to_string(),
        Value::String(shown) => shown.trim().to_owned(),
        _ => return None,
    };
    let amount = shown
        .trim_start_matches('$')
        .replace(',', "")
        .parse::<f64>()
        .ok()
        .filter(|amount| amount.is_finite())?;
    (shown.len() <= MAX_BALANCE_CHARS).then_some((amount, shown))
}

/// The AI credits in a usage answer. agy 1.6.4 names the balance `remaining_credits` (its `/credits`
/// answer) and leaves it out of `/usage`; a release that adds it there, or groups it under `credits`, is
/// read. None when the answer names none.
pub fn usage_credits(output: &Value) -> Option<ProviderCreditsSnapshot> {
    const BALANCE_KEYS: [&str; 2] = ["remaining_credits", "balance"];
    let data = usage_data(output)?;
    let (balance, unlimited, has_credits) = match data.get("credits") {
        Some(credits @ Value::Object(_)) => (
            BALANCE_KEYS
                .iter()
                .find_map(|key| credits.get(*key).and_then(balance)),
            credits.get("unlimited").and_then(Value::as_bool),
            credits.get("has_credits").and_then(Value::as_bool),
        ),
        Some(plain) if !plain.is_null() => (balance(plain), None, None),
        _ => (data.get("remaining_credits").and_then(balance), None, None),
    };
    if balance.is_none() && unlimited.is_none() && has_credits.is_none() {
        return None;
    }
    let unlimited = unlimited.unwrap_or(false);
    Some(ProviderCreditsSnapshot {
        has_credits: has_credits
            .unwrap_or(unlimited || balance.as_ref().is_some_and(|(amount, _)| *amount > 0.0)),
        unlimited,
        balance: balance.map(|(_, shown)| shown),
    })
}

/// The earned quota resets in a usage answer: agy's `banked_resets` list, or a `reset_credits` summary with
/// its count. None when there is none to redeem.
pub fn usage_reset_credits(output: &Value) -> Option<ProviderResetCredits> {
    let data = usage_data(output)?;
    let time = |value: &Value, key| {
        text(value, key)
            .filter(|t| parse_rfc3339_ms(t).is_some_and(|ms| ms > 0))
            .and_then(normalize_rfc3339)
    };
    let id = |value: &Value, key| {
        text(value, key)
            .filter(|id| id.len() <= 200 && !id.chars().any(char::is_control))
            .map(str::to_owned)
    };
    if let Some(resets) = data.get("banked_resets").and_then(Value::as_array) {
        let left = |reset: &Value| count(reset, "remaining_count").unwrap_or(1);
        let open = || {
            resets.iter().filter(|reset| {
                reset.is_object()
                    && reset.get("claimable").and_then(Value::as_bool) != Some(false)
                    && left(reset) > 0
            })
        };
        let available = open().fold(0u64, |sum, reset| sum.saturating_add(left(reset)));
        // The one that expires first; one without an expiry comes last.
        let next = open().min_by_key(|reset| {
            time(reset, "expire_time")
                .as_deref()
                .and_then(parse_rfc3339_ms)
                .unwrap_or(i64::MAX)
        })?;
        return Some(ProviderResetCredits {
            available_count: u32::try_from(available).unwrap_or(u32::MAX),
            next_expires_at: time(next, "expire_time"),
            next_credit_id: id(next, "reset_id"),
        });
    }
    let summary = data.get("reset_credits")?;
    Some(ProviderResetCredits {
        available_count: count(summary, "available_count")
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)?,
        next_expires_at: time(summary, "next_expires_at"),
        next_credit_id: id(summary, "next_credit_id"),
    })
}

/// What the usage command said.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageReading {
    pub windows: Vec<ProviderUsageWindow>,
    pub credits: Option<ProviderCreditsSnapshot>,
    pub reset_credits: Option<ProviderResetCredits>,
}

/// Everything read from one usage answer. None when [usage_windows] finds no window.
pub fn usage_reading(output: &Value) -> Option<UsageReading> {
    Some(UsageReading {
        windows: usage_windows(output)?,
        credits: usage_credits(output),
        reset_credits: usage_reset_credits(output),
    })
}

/// What one run of the usage command gave.
#[derive(Debug, PartialEq)]
pub enum UsageRun {
    Windows(UsageReading),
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
                if let Some(reading) = serde_json::from_str::<Value>(&result.stdout)
                    .ok()
                    .as_ref()
                    .and_then(usage_reading)
                {
                    return (UsageRun::Windows(reading), None);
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
        UsageRun::Windows(reading) => ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            provider_instance_id: instance_id.clone(),
            account_id: None,
            checked_at: rfc3339_ms(now_ms()),
            windows: reading.windows,
            status: None,
            status_detail: None,
            credits: reading.credits.map(Box::new),
            reset_credits: reading.reset_credits.map(Box::new),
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
mod tests;
