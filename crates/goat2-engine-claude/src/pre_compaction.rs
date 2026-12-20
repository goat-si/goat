//! Native background pre-compaction wiring (`precomputeCompactionEnabled`) for Claude CLI sessions.
//!
//! Injects `"precomputeCompactionEnabled": true` into the launch `--settings` JSON when not opted
//! out by the user and not latched off for the provider instance, with a per-instance failure latch
//! so older Claude CLI builds that reject the key cleanly fall back without retry loops or broken
//! turns.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use goat2_engine_api::is_send_refused;
use serde_json::{Map, Value, json};

use crate::process::Launch;
use crate::usage;

/// Claude `--settings` JSON key enabling background pre-compaction.
pub const PRECOMPUTE_COMPACTION_KEY: &str = "precomputeCompactionEnabled";

/// Cross-engine opt-out env var (truthy disables pre-compaction).
pub const ENV_DISABLE_PRECOMPACTION: &str = "GOAT_DISABLE_PRECOMPACTION";

/// Claude-specific opt-out env var (truthy disables precompute compaction).
pub const ENV_DISABLE_PRECOMPUTE_COMPACTION: &str = "DISABLE_PRECOMPUTE_COMPACTION";

/// Claude-specific toggle env var (falsy disables precompute compaction).
pub const ENV_CLAUDE_PRECOMPUTE_COMPACTION: &str = "CLAUDE_CODE_PRECOMPUTE_COMPACTION";

const MAX_SETTINGS_READ_BYTES: u64 = 256 * 1024;

/// Per-instance failure latch: once a Claude provider instance rejects `precomputeCompactionEnabled`,
/// subsequent launches for that instance omit the flag immediately without retry loops.
#[derive(Debug, Default)]
pub struct PreCompactionLatch {
    latched_instances: Mutex<HashSet<String>>,
}

impl PreCompactionLatch {
    pub fn is_latched_off(&self, provider_instance_id: &str) -> bool {
        self.latched_instances
            .lock()
            .map(|set| set.contains(provider_instance_id))
            .unwrap_or(false)
    }

    pub fn latch_off(&self, provider_instance_id: &str) {
        if let Ok(mut set) = self.latched_instances.lock() {
            set.insert(provider_instance_id.to_owned());
        }
    }

    pub fn reset(&self, provider_instance_id: &str) {
        if let Ok(mut set) = self.latched_instances.lock() {
            set.remove(provider_instance_id);
        }
    }
}

/// Resolution outcome for a Claude session launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreCompactionDecision {
    /// GOAT should inject `"precomputeCompactionEnabled": true` into `--settings`.
    Enabled,
    /// User already set `"precomputeCompactionEnabled": true` explicitly; leave untouched.
    UserExplicit,
    /// User opted out via settings JSON, settings files, or environment variables.
    UserOptedOut,
    /// Per-instance failure latch is tripped after an earlier CLI rejection.
    LatchedOff,
}

/// Resolve the Claude config directory (`CLAUDE_CONFIG_DIR`, else `$HOME/.claude`, else
/// `%USERPROFILE%/.claude` on Windows).
pub fn resolve_config_dir(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(dir) = env("CLAUDE_CONFIG_DIR").filter(|d| !d.trim().is_empty()) {
        return Some(PathBuf::from(dir));
    }
    env("HOME")
        .filter(|d| !d.trim().is_empty())
        .or_else(|| env("USERPROFILE").filter(|d| !d.trim().is_empty()))
        .map(|home| PathBuf::from(home).join(".claude"))
}

/// Decide whether GOAT should inject `precomputeCompactionEnabled` for this launch.
pub fn resolve_decision(
    launch_settings: &Map<String, Value>,
    cwd: &str,
    config_dir: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
    latched_off: bool,
) -> PreCompactionDecision {
    if latched_off {
        return PreCompactionDecision::LatchedOff;
    }

    let env_names = [
        "DISABLE_COMPACT",
        "DISABLE_AUTO_COMPACT",
        ENV_DISABLE_PRECOMPUTE_COMPACTION,
        ENV_DISABLE_PRECOMPACTION,
        ENV_CLAUDE_PRECOMPUTE_COMPACTION,
    ];
    let launch_val = Value::Object(launch_settings.clone());
    let mut precompute = field_bool(&launch_val, PRECOMPUTE_COMPACTION_KEY);
    let mut auto_compact = field_bool(&launch_val, "autoCompactEnabled");
    let mut found_env: [Option<String>; 5] =
        std::array::from_fn(|i| settings_env(&launch_val, env_names[i]));

    if let Some(dir) = config_dir {
        for file in usage::settings_files(cwd, dir) {
            if precompute.is_some()
                && auto_compact.is_some()
                && found_env.iter().all(Option::is_some)
            {
                break;
            }
            let Some(settings) = read_bounded_json(&file) else {
                continue;
            };
            if precompute.is_none() {
                precompute = field_bool(&settings, PRECOMPUTE_COMPACTION_KEY);
            }
            if auto_compact.is_none() {
                auto_compact = field_bool(&settings, "autoCompactEnabled");
            }
            for (slot, name) in found_env.iter_mut().zip(env_names) {
                if slot.is_none() {
                    *slot = settings_env(&settings, name);
                }
            }
        }
    }

    let lookup = |idx: usize| found_env[idx].clone().or_else(|| env(env_names[idx]));
    // Truthy disable env vars or falsy toggle env var always opt out.
    if lookup(0).as_deref().is_some_and(is_truthy)
        || lookup(1).as_deref().is_some_and(is_truthy)
        || lookup(2).as_deref().is_some_and(is_truthy)
        || lookup(3).as_deref().is_some_and(is_truthy)
        || lookup(4).as_deref().is_some_and(is_falsy)
    {
        return PreCompactionDecision::UserOptedOut;
    }

    if auto_compact == Some(false) {
        return PreCompactionDecision::UserOptedOut;
    }

    match precompute {
        Some(false) => PreCompactionDecision::UserOptedOut,
        Some(true) => PreCompactionDecision::UserExplicit,
        None => PreCompactionDecision::Enabled,
    }
}

/// Merge `"precomputeCompactionEnabled": true` into the trailing `--settings` JSON object of
/// `launch` when `decision == PreCompactionDecision::Enabled`. Returns `true` iff GOAT injected
/// the flag.
pub fn apply_to_launch(launch: &mut Launch, decision: PreCompactionDecision) -> bool {
    if decision != PreCompactionDecision::Enabled {
        return false;
    }
    let len = launch.args.len();
    let has_settings = len >= 2 && launch.args[len - 2] == "--settings";
    let mut settings: Map<String, Value> = if has_settings {
        launch.args[len - 1]
            .to_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .and_then(|value| match value {
                Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default()
    } else {
        Map::new()
    };
    if settings.contains_key(PRECOMPUTE_COMPACTION_KEY) {
        return false;
    }
    settings.insert(PRECOMPUTE_COMPACTION_KEY.to_owned(), json!(true));
    let text = Value::Object(settings).to_string();
    if has_settings {
        launch.args[len - 1] = text.into();
    } else {
        launch.args.extend(["--settings".into(), text.into()]);
    }
    true
}

/// Resolve and apply `precomputeCompactionEnabled` for a single normal session launch.
pub fn apply_for_session(
    launch: &mut Launch,
    launch_settings: &Map<String, Value>,
    cwd: &str,
    provider_instance_id: &str,
    latch: &PreCompactionLatch,
    env: &dyn Fn(&str) -> Option<String>,
) -> bool {
    let config_dir = resolve_config_dir(env);
    let decision = resolve_decision(
        launch_settings,
        cwd,
        config_dir.as_deref(),
        env,
        latch.is_latched_off(provider_instance_id),
    );
    apply_to_launch(launch, decision)
}

/// Await startup stderr drain (bounded by `drain_timeout`) and report whether the CLI rejected
/// `precomputeCompactionEnabled`.
pub async fn startup_rejected_flag(
    error: &str,
    stderr: &std::sync::Arc<Mutex<crate::process::StderrTail>>,
    stderr_closed: &mut tokio::sync::watch::Receiver<bool>,
    drain_timeout: std::time::Duration,
) -> bool {
    if is_send_refused(error) || error.starts_with("Control request timeout") {
        return false;
    }
    let _ = tokio::time::timeout(drain_timeout, stderr_closed.wait_for(|done| *done)).await;
    let text = stderr.lock().ok().map(|t| t.text()).unwrap_or_default();
    is_flag_rejection(error, &text)
}

/// Whether a Claude startup failure indicates the CLI rejected `precomputeCompactionEnabled` (or
/// an unrecognized `--settings` key). Never matches send-gate refusals, timeouts, or spawn errors.
pub fn is_flag_rejection(error: &str, stderr: &str) -> bool {
    if is_send_refused(error)
        || error.starts_with("Control request timeout")
        || error.starts_with("could not start ")
    {
        return false;
    }
    let combined = format!("{error}\n{stderr}").to_ascii_lowercase();
    if combined.contains("precomputecompactionenabled") {
        return true;
    }
    let mentions_settings = combined.contains("settings") || combined.contains("--settings");
    let mentions_unknown_key = combined.contains("unrecognized key")
        || combined.contains("unrecognized_keys")
        || combined.contains("unknown key")
        || combined.contains("unknown option")
        || combined.contains("unknown flag")
        || combined.contains("additional properties")
        || combined.contains("invalid settings");
    mentions_settings && mentions_unknown_key
}

/// Per-attempt 3-state boot exit coordinator so a speculative `precomputeCompactionEnabled` boot
/// never emits a spurious `EngineEvent::Exited` before the retry check decides, while preserving
/// any EOF that races immediately after `initialize` succeeds.
#[derive(Debug)]
pub struct BootExitPolicy(AtomicU8);

const NORMAL: u8 = 0;
const HOLD_FOR_RETRY_CHECK: u8 = 1;
const HELD_EOF_PENDING: u8 = 2;

impl BootExitPolicy {
    pub fn new(hold_for_retry_check: bool) -> Self {
        Self(AtomicU8::new(if hold_for_retry_check {
            HOLD_FOR_RETRY_CHECK
        } else {
            NORMAL
        }))
    }

    /// Called by `on_eof`: returns `true` if EOF was held for the boot retry check (caller should
    /// wake pending controls and reap, without emitting `EngineEvent::Exited`).
    pub fn try_hold_eof(&self) -> bool {
        self.0
            .compare_exchange(
                HOLD_FOR_RETRY_CHECK,
                HELD_EOF_PENDING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// Called after `initialize` succeeds: switches to `Normal` and returns `true` iff an EOF was
    /// already held right after `initialize` succeeded (so the caller must settle and emit
    /// `EngineEvent::Exited`).
    pub fn release_after_init(&self) -> bool {
        self.0.swap(NORMAL, Ordering::AcqRel) == HELD_EOF_PENDING
    }
}

fn read_bounded_json(path: &Path) -> Option<Value> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SETTINGS_READ_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn field_bool(value: &Value, key: &str) -> Option<bool> {
    value.as_object()?.get(key)?.as_bool()
}

fn settings_env(value: &Value, key: &str) -> Option<String> {
    value
        .as_object()?
        .get("env")?
        .as_object()?
        .get(key)?
        .as_str()
        .map(str::to_owned)
}

fn is_truthy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn is_falsy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_engine_api::SEND_REFUSED_MEMORY_WITHDRAWN;

    #[test]
    fn defaults_to_enabled_and_merges_into_launch_settings() {
        let decision = resolve_decision(&Map::new(), "", None, &|_| None, false);
        assert_eq!(decision, PreCompactionDecision::Enabled);

        let mut launch = Launch::new("claude");
        launch.args = vec![
            "--verbose".into(),
            "--settings".into(),
            r#"{"showThinkingSummaries":true}"#.into(),
        ];
        assert!(apply_to_launch(&mut launch, decision));
        let raw = launch.args.last().and_then(|s| s.to_str()).unwrap_or("");
        let parsed: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
        assert_eq!(parsed["showThinkingSummaries"], json!(true));
        assert_eq!(parsed[PRECOMPUTE_COMPACTION_KEY], json!(true));
    }

    #[test]
    fn respects_user_opt_outs_in_settings_files_and_env() {
        // Explicit --settings false.
        let mut s = Map::new();
        s.insert(PRECOMPUTE_COMPACTION_KEY.into(), json!(false));
        assert_eq!(
            resolve_decision(&s, "", None, &|_| None, false),
            PreCompactionDecision::UserOptedOut
        );

        // Explicit --settings true is UserExplicit (not GOAT-injected).
        let mut explicit = Map::new();
        explicit.insert(PRECOMPUTE_COMPACTION_KEY.into(), json!(true));
        assert_eq!(
            resolve_decision(&explicit, "", None, &|_| None, false),
            PreCompactionDecision::UserExplicit
        );

        // autoCompactEnabled: false opts out of pre-compaction.
        let mut auto_off = Map::new();
        auto_off.insert("autoCompactEnabled".into(), json!(false));
        assert_eq!(
            resolve_decision(&auto_off, "", None, &|_| None, false),
            PreCompactionDecision::UserOptedOut
        );

        // Settings file opt-out in config_dir/settings.json.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"precomputeCompactionEnabled": false}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_decision(&Map::new(), "", Some(dir.path()), &|_| None, false),
            PreCompactionDecision::UserOptedOut
        );

        // Project settings.local.json opt-out beats clean user settings.
        std::fs::write(dir.path().join("settings.json"), r#"{}"#).unwrap();
        let proj = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(proj.path().join(".claude")).unwrap();
        std::fs::write(
            proj.path().join(".claude").join("settings.local.json"),
            r#"{"env":{"DISABLE_AUTO_COMPACT":"1"}}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_decision(
                &Map::new(),
                &proj.path().to_string_lossy(),
                Some(dir.path()),
                &|_| None,
                false,
            ),
            PreCompactionDecision::UserOptedOut
        );

        // Env opt-outs.
        for (k, v) in [
            ("DISABLE_COMPACT", "1"),
            ("DISABLE_AUTO_COMPACT", "true"),
            (ENV_DISABLE_PRECOMPUTE_COMPACTION, "yes"),
            (ENV_DISABLE_PRECOMPACTION, "1"),
            (ENV_CLAUDE_PRECOMPUTE_COMPACTION, "false"),
        ] {
            assert_eq!(
                resolve_decision(
                    &Map::new(),
                    "",
                    None,
                    &|name| (name == k).then(|| v.to_owned()),
                    false,
                ),
                PreCompactionDecision::UserOptedOut,
                "expected opt-out for {k}={v}"
            );
        }
    }

    #[test]
    fn latch_isolates_provider_instances_and_rejection_matcher_is_scoped() {
        let latch = PreCompactionLatch::default();
        assert!(!latch.is_latched_off("claude-a"));
        latch.latch_off("claude-a");
        assert!(latch.is_latched_off("claude-a"));
        assert!(!latch.is_latched_off("claude-b"));
        assert_eq!(
            resolve_decision(
                &Map::new(),
                "",
                None,
                &|_| None,
                latch.is_latched_off("claude-a"),
            ),
            PreCompactionDecision::LatchedOff
        );

        assert!(is_flag_rejection(
            "Claude exited before answering",
            "Invalid --settings JSON: Unrecognized key(s) in object: 'precomputeCompactionEnabled'"
        ));
        assert!(is_flag_rejection(
            "Broken pipe",
            "Error parsing --settings: unrecognized_keys"
        ));
        assert!(!is_flag_rejection(SEND_REFUSED_MEMORY_WITHDRAWN, ""));
        assert!(!is_flag_rejection(
            "Control request timeout: initialize",
            "precomputeCompactionEnabled"
        ));
        assert!(!is_flag_rejection(
            "Claude exited before answering",
            "Authentication failed: invalid API key"
        ));
    }

    #[test]
    fn boot_exit_policy_holds_and_releases_without_races() {
        let policy = BootExitPolicy::new(true);
        assert!(policy.try_hold_eof());
        assert!(!policy.try_hold_eof());
        assert!(policy.release_after_init());
        assert!(!policy.release_after_init());

        let normal = BootExitPolicy::new(false);
        assert!(!normal.try_hold_eof());
        assert!(!normal.release_after_init());
    }
}
