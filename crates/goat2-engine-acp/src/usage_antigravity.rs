//! Antigravity quota usage, read through the unmodified `agy` CLI's own `/usage` command
//! (P2-B compliance, owner 2026-12-01).
//!
//! GOAT 1 (`apps/server/src/provider/antigravityUsageLimits.ts:17-409` @916b5ccc1b2) and the first
//! GOAT 2 port read Antigravity's OAuth token files, minted access tokens itself and called
//! `v1internal:retrieveUserQuotaSummary` / `fetchAvailableModels` with an Antigravity user agent.
//! Antigravity's terms (section 6(a)) forbid direct calls with its tokens; section 6 allows running
//! the unmodified CLI. GOAT 2 therefore runs, per provider instance,
//! `agy -p /usage --output-format json --print-timeout 15s` with the instance's own environment
//! (`GEMINI_HOME` is the instance profile, as for its ACP sessions; `agy -p` takes no
//! `--gemini-dir` / `--app-data-dir`, which belong to `agy acp`). No token file is read and no Google
//! endpoint is called by GOAT.
//!
//! agy 1.5.20 (verified 2026-12-01): about 2-5 s, `num_turns` 0 and 0 tokens; `command.data.groups[]`
//! holds `buckets[]` with `window` (`weekly` / `5h`), `remaining_fraction` and a UTC `reset_time`
//! (`1970-01-01T00:00:00Z` for an untouched window). An older CLI could take `/usage` for a prompt
//! and run a model turn, so the command runs only for a CLI that reports [MIN_USAGE_VERSION] or
//! newer, and any answer that is not the usage command with zero turns is unavailable.

use std::collections::BTreeMap;
use std::path::Path;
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
/// The CLI's own time limit for the usage command.
pub const PRINT_TIMEOUT: &str = "15s";
/// The arguments of the usage command.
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
/// How long `agy --version` may take.
const VERSION_TIMEOUT: Duration = Duration::from_secs(4);

const SESSION_WINDOW_MINS: u64 = 5 * 60;
const WEEKLY_WINDOW_MINS: u64 = 7 * 24 * 60;

fn unavailable(instance_id: &ProviderInstanceId) -> ProbeUsageUpdate {
    ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
        provider_instance_id: instance_id.clone(),
        account_id: None,
        checked_at: rfc3339_ms(now_ms()),
        windows: Vec::new(),
        status: Some(ProviderUsageStatus::Unavailable),
    })
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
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
            let Some(remaining) = bucket
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
            else {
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
                label: format!("{family} · {window_label}"),
                kind,
                model_ids: None,
                used_percent: (1.0 - remaining.clamp(0.0, 1.0)) * 100.0,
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
    UnsupportedVersion,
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
    let started = std::time::Instant::now();
    let version = crate::probe::support::spawn_and_collect(
        program,
        &["--version".to_owned()],
        env,
        cwd,
        VERSION_TIMEOUT.min(budget),
    )
    .await;
    let version = match version {
        Ok(Some(result)) => crate::probe::support::parse_cli_version_result(&result),
        _ => None,
    };
    let supported = crate::agents::antigravity::parse_version(version.as_deref())
        .is_some_and(|v| v >= MIN_USAGE_VERSION);
    if !supported {
        return UsageRun::UnsupportedVersion;
    }
    let remaining = budget.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return UsageRun::Failed;
    }
    match crate::probe::support::spawn_and_collect(program, &usage_args(), env, cwd, remaining)
        .await
    {
        Ok(Some(result)) if result.code == 0 => serde_json::from_str::<Value>(&result.stdout)
            .ok()
            .as_ref()
            .and_then(usage_windows)
            .map_or(UsageRun::Failed, UsageRun::Windows),
        _ => UsageRun::Failed,
    }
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
        return unavailable(instance_id);
    };
    // The managed agy_acp_server serves ACP only; it has no usage command.
    if runtime.managed {
        return unavailable(instance_id);
    }
    let (_, env) = crate::probe::support::command_environments(&command);
    let profile = factory.flavor().account_profile();
    let cwd = (!profile.as_os_str().is_empty() && profile.is_dir()).then_some(profile.as_path());
    match run_usage(&runtime.executable, &env, cwd, budget).await {
        UsageRun::Windows(windows) => ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            provider_instance_id: instance_id.clone(),
            account_id: None,
            checked_at: rfc3339_ms(now_ms()),
            windows,
            status: None,
        }),
        UsageRun::UnsupportedVersion | UsageRun::Failed => unavailable(instance_id),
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

    #[cfg(unix)]
    fn fake_agy(dir: &Path, version: &str, usage: &str) -> std::path::PathBuf {
        let path = dir.join("agy");
        crate::test_script::write_script(
            &path,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{version}'; exit 0; fi\n\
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
        let run = run_usage(&agy, &env_for(dir.path()), None, Duration::from_secs(10)).await;
        let UsageRun::Windows(windows) = run else {
            panic!("{run:?}")
        };
        assert_eq!(windows.len(), 4);
        let args = std::fs::read_to_string(dir.path().join("args.log")).unwrap();
        assert_eq!(args.trim(), usage_args().join(" "));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_old_or_unknown_cli_never_gets_the_usage_command() {
        for version in ["1.5.19", "agy (unknown)"] {
            let dir = tempfile::tempdir().unwrap();
            let agy = fake_agy(dir.path(), version, "echo '{}'");
            let run = run_usage(&agy, &env_for(dir.path()), None, Duration::from_secs(10)).await;
            assert_eq!(run, UsageRun::UnsupportedVersion, "{version}");
            assert!(
                !dir.path().join("args.log").exists(),
                "{version}: usage ran"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_failing_or_garbled_cli_is_unavailable() {
        for (case, body, budget) in [
            // The child writes its pid first, so the deadline is armed only after it started.
            (
                "timeout",
                "echo $$ > \"$AGY_ARGS_LOG.pid\"; sleep 30".to_owned(),
                Duration::from_secs(2),
            ),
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
}
