//! Native background pre-compaction policy for Codex app-server sessions.
//!
//! Enables `features.async_compaction` on Codex `>= 0.163.0` so long threads pre-compact in the
//! background (default 85% threshold) before hitting context walls, while strictly respecting
//! explicit user opt-outs (`config.toml`, project `.codex/config.toml`, `config/read`, CLI flags,
//! and environment overrides) and falling back cleanly on older versions or RPC rejections.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};

use crate::process::Launch;

/// First Codex CLI release supporting `features.async_compaction`.
pub const ASYNC_COMPACTION_MIN_VERSION: &str = "0.163.0";

/// Dotted Codex config key enabling background pre-compaction.
pub const ASYNC_COMPACTION_FEATURE_KEY: &str = "features.async_compaction";

/// Default pre-compaction context-window threshold percentage.
pub const PRECOMPACTION_THRESHOLD_PERCENT: u8 = 85;

/// Codex config key specifying an explicit auto-compaction token ceiling (`int64`).
pub const AUTO_COMPACT_TOKEN_LIMIT_KEY: &str = "model_auto_compact_token_limit";

/// Maximum bytes read from a `config.toml` file when inspecting user compaction overrides.
pub const MAX_CONFIG_READ_BYTES: u64 = 256 * 1024;

/// Environment variable that disables GOAT pre-compaction across engines when truthy.
pub const ENV_DISABLE_PRECOMPACTION: &str = "GOAT_DISABLE_PRECOMPACTION";

/// Codex-specific environment variable disabling async compaction when truthy.
pub const ENV_CODEX_DISABLE_ASYNC_COMPACTION: &str = "CODEX_DISABLE_ASYNC_COMPACTION";

/// Codex-specific environment toggle (`0`/`false`/`no`/`off` opts out).
pub const ENV_GOAT_CODEX_ASYNC_COMPACTION: &str = "GOAT_CODEX_ASYNC_COMPACTION";

/// Whether `codex_version` is known and at least [ASYNC_COMPACTION_MIN_VERSION].
pub fn supports_async_compaction(codex_version: Option<&str>) -> bool {
    codex_version.is_some_and(|v| crate::subagent_config::at_least(v, ASYNC_COMPACTION_MIN_VERSION))
}

/// Compute the 85% pre-compaction token limit for an explicit `context_window`.
///
/// Uses `u128` arithmetic to avoid overflow on untrusted config values and rejects results that
/// are zero or exceed Codex's signed `int64` schema bound (`i64::MAX`).
pub fn precompaction_token_limit(context_window: u64) -> Option<u64> {
    if context_window == 0 {
        return None;
    }
    let limit = (u128::from(context_window) * u128::from(PRECOMPACTION_THRESHOLD_PERCENT)) / 100;
    if limit == 0 || limit > u128::from(i64::MAX as u64) {
        return None;
    }
    u64::try_from(limit).ok()
}

/// User-configured compaction overrides discovered across config layers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactionOverrides {
    /// Explicit `features.async_compaction` setting (`Some(false)` = opt-out, `Some(true)` = opt-in).
    pub async_compaction_explicit: Option<bool>,
    /// Whether the user explicitly configured `model_auto_compact_token_limit`.
    pub auto_compact_token_limit_set: bool,
    /// Explicit `model_context_window` configured by the user (if valid positive integer).
    pub model_context_window: Option<u64>,
}

impl CompactionOverrides {
    /// Overlay higher-precedence overrides on top of `self`.
    pub fn apply(&mut self, higher: CompactionOverrides) {
        if higher.async_compaction_explicit.is_some() {
            self.async_compaction_explicit = higher.async_compaction_explicit;
        }
        if higher.auto_compact_token_limit_set {
            self.auto_compact_token_limit_set = true;
        }
        if higher.model_context_window.is_some() {
            self.model_context_window = higher.model_context_window;
        }
    }
}

/// Decision produced by [async_compaction_config].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsyncCompactionDecision {
    Enabled,
    VersionTooOld,
    UserOptedOut,
    UserAlreadyEnabled,
    LatchedOff,
}

/// Resolved Codex config overrides for background pre-compaction.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AsyncCompactionConfig {
    pub config: Map<String, Value>,
    pub decision: Option<AsyncCompactionDecision>,
}

/// Decide which Codex `thread/start` / `thread/resume` config entries to inject.
pub fn async_compaction_config(
    codex_version: Option<&str>,
    overrides: &CompactionOverrides,
    latched_off: bool,
) -> AsyncCompactionConfig {
    if latched_off {
        return AsyncCompactionConfig {
            config: Map::new(),
            decision: Some(AsyncCompactionDecision::LatchedOff),
        };
    }
    if !supports_async_compaction(codex_version) {
        return AsyncCompactionConfig {
            config: Map::new(),
            decision: Some(AsyncCompactionDecision::VersionTooOld),
        };
    }
    match overrides.async_compaction_explicit {
        Some(false) => {
            return AsyncCompactionConfig {
                config: Map::new(),
                decision: Some(AsyncCompactionDecision::UserOptedOut),
            };
        }
        Some(true) => {
            return AsyncCompactionConfig {
                config: Map::new(),
                decision: Some(AsyncCompactionDecision::UserAlreadyEnabled),
            };
        }
        None => {}
    }

    let mut config = Map::new();
    config.insert(ASYNC_COMPACTION_FEATURE_KEY.to_owned(), Value::Bool(true));
    if !overrides.auto_compact_token_limit_set
        && let Some(window) = overrides.model_context_window
        && let Some(limit) = precompaction_token_limit(window)
    {
        config.insert(AUTO_COMPACT_TOKEN_LIMIT_KEY.to_owned(), json!(limit));
    }
    AsyncCompactionConfig {
        config,
        decision: Some(AsyncCompactionDecision::Enabled),
    }
}

/// Per-instance failure latch: if a Codex instance rejects `features.async_compaction` or
/// `model_auto_compact_token_limit` on `thread/start` or `thread/resume`, subsequent sessions for
/// that instance omit them immediately without retry loops.
#[derive(Debug, Default)]
pub struct AsyncCompactionLatch {
    latched_instances: Mutex<HashSet<String>>,
}

impl AsyncCompactionLatch {
    pub fn is_latched_off(&self, instance_key: &str) -> bool {
        self.latched_instances
            .lock()
            .map(|set| set.contains(instance_key))
            .unwrap_or(false)
    }

    pub fn latch_off(&self, instance_key: &str) {
        if let Ok(mut set) = self.latched_instances.lock() {
            set.insert(instance_key.to_owned());
        }
    }

    pub fn reset(&self, instance_key: &str) {
        if let Ok(mut set) = self.latched_instances.lock() {
            set.remove(instance_key);
        }
    }
}

/// Whether a JSON-RPC error message indicates Codex rejected our injected compaction override.
///
/// Strictly requires naming `async_compaction` or `model_auto_compact_token_limit` so unrelated
/// `thread/start` / `thread/resume` errors (e.g. active writer, auth, invalid model) are never
/// misclassified.
pub fn is_rejection_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let names_key =
        lower.contains("async_compaction") || lower.contains("model_auto_compact_token_limit");
    if !names_key {
        return false;
    }
    lower.contains("unknown")
        || lower.contains("unrecognized")
        || lower.contains("unsupported")
        || lower.contains("invalid")
        || lower.contains("not allowed")
        || lower.contains("rejected")
        || lower.contains("no such")
        || lower.contains("unexpected")
}

/// Resolve the effective `CODEX_HOME` seen by `launch`, preferring the last `CODEX_HOME` in
/// `launch.env_set` (when non-empty) over `fallback`.
pub fn resolved_codex_home(launch: &Launch, fallback: &Path) -> PathBuf {
    launch
        .env_set
        .iter()
        .rev()
        .find(|(k, _)| k == "CODEX_HOME")
        .map(|(_, v)| PathBuf::from(v))
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| fallback.to_path_buf())
}

/// Inspect Codex's `config.toml` content for explicit compaction overrides.
pub fn parse_config_toml(contents: &str) -> CompactionOverrides {
    let mut out = CompactionOverrides::default();
    let mut section = String::new();
    for raw_line in contents.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = parse_table_header(line) {
            section = header;
            continue;
        }
        let Some((raw_key, raw_val)) = split_key_value(line) else {
            continue;
        };
        let key = normalize_key(raw_key);
        let val = raw_val.trim();
        if section.is_empty() {
            match key.as_str() {
                "features.async_compaction" => {
                    if let Some(b) = parse_bool(val) {
                        out.async_compaction_explicit = Some(b);
                    }
                }
                "features" => {
                    if let Some(b) = parse_inline_table_bool(val, "async_compaction") {
                        out.async_compaction_explicit = Some(b);
                    }
                }
                "model_auto_compact_token_limit" if !val.is_empty() => {
                    out.auto_compact_token_limit_set = true;
                }
                "model_context_window" => {
                    if let Some(n) = parse_u64(val) {
                        out.model_context_window = Some(n);
                    }
                }
                _ => {}
            }
        } else if section == "features"
            && key == "async_compaction"
            && let Some(b) = parse_bool(val)
        {
            out.async_compaction_explicit = Some(b);
        }
    }
    out
}

/// Inspect Codex launch arguments (`-c`, `--config`, `--enable`, `--disable`) in order (last wins).
pub fn parse_launch_args(args: &[OsString]) -> CompactionOverrides {
    let mut out = CompactionOverrides::default();
    let mut iter = args.iter();
    while let Some(word) = iter.next() {
        let text = word.to_string_lossy();
        if text == "--disable" {
            if let Some(name) = iter.next()
                && name.to_string_lossy().trim() == "async_compaction"
            {
                out.async_compaction_explicit = Some(false);
            }
        } else if let Some(name) = text.strip_prefix("--disable=") {
            if name.trim() == "async_compaction" {
                out.async_compaction_explicit = Some(false);
            }
        } else if text == "--enable" {
            if let Some(name) = iter.next()
                && name.to_string_lossy().trim() == "async_compaction"
            {
                out.async_compaction_explicit = Some(true);
            }
        } else if let Some(name) = text.strip_prefix("--enable=") {
            if name.trim() == "async_compaction" {
                out.async_compaction_explicit = Some(true);
            }
        } else if text == "-c" || text == "--config" {
            if let Some(kv) = iter.next() {
                apply_config_kv(&kv.to_string_lossy(), &mut out);
            }
        } else if let Some(kv) = text.strip_prefix("--config=") {
            apply_config_kv(kv, &mut out);
        } else if text.starts_with("-c") && !text.starts_with("--") && text.len() > 2 {
            apply_config_kv(&text[2..], &mut out);
        }
    }
    out
}

/// Inspect a `config/read` JSON response for explicit compaction overrides.
///
/// When `origins` is present, a key is only treated as an explicit user override if its origin is
/// recorded (and not a built-in default layer), preventing Codex's default
/// `features.async_compaction: false` from being misread as an explicit user opt-out on threads
/// that happen to run `config/read` for external MCP servers.
pub fn parse_config_read_response(response: &Value) -> CompactionOverrides {
    let mut out = CompactionOverrides::default();
    let origins = response.get("origins").and_then(Value::as_object);
    let is_explicit = |dotted_key: &str| -> bool {
        let Some(origins) = origins else {
            return true;
        };
        let Some(meta) = origins.get(dotted_key) else {
            return false;
        };
        let layer_type = meta
            .pointer("/name/type")
            .or_else(|| meta.get("type"))
            .and_then(Value::as_str);
        !matches!(layer_type, Some("default" | "builtin"))
    };

    if is_explicit(ASYNC_COMPACTION_FEATURE_KEY) {
        for pointer in [
            "/config/features/async_compaction",
            "/config/features/asyncCompaction",
            "/features/async_compaction",
        ] {
            if let Some(flag) = response.pointer(pointer).and_then(Value::as_bool) {
                out.async_compaction_explicit = Some(flag);
                break;
            }
        }
    }
    if is_explicit(AUTO_COMPACT_TOKEN_LIMIT_KEY)
        && response
            .pointer("/config/model_auto_compact_token_limit")
            .is_some_and(|v| !v.is_null())
    {
        out.auto_compact_token_limit_set = true;
    }
    if is_explicit("model_context_window")
        && let Some(window) = response
            .pointer("/config/model_context_window")
            .and_then(Value::as_u64)
            .filter(|&w| w > 0)
    {
        out.model_context_window = Some(window);
    }
    out
}

/// Whether environment variables seen by `launch` explicitly opt out of Codex pre-compaction.
pub fn env_async_compaction_opt_out(launch: &Launch) -> bool {
    env_async_compaction_opt_out_for_launch(launch, |name| std::env::var(name).ok())
}

/// Pure launch + host-env opt-out evaluator for deterministic unit tests.
pub fn env_async_compaction_opt_out_for_launch(
    launch: &Launch,
    host_env: impl Fn(&str) -> Option<String>,
) -> bool {
    env_async_compaction_opt_out_with(|name| effective_launch_env_with(launch, name, &host_env))
}

/// Pure env opt-out evaluator for deterministic unit tests.
pub fn env_async_compaction_opt_out_with(lookup: impl Fn(&str) -> Option<String>) -> bool {
    if lookup(ENV_DISABLE_PRECOMPACTION)
        .as_deref()
        .is_some_and(is_truthy)
    {
        return true;
    }
    if lookup(ENV_CODEX_DISABLE_ASYNC_COMPACTION)
        .as_deref()
        .is_some_and(is_truthy)
    {
        return true;
    }
    if lookup(ENV_GOAT_CODEX_ASYNC_COMPACTION)
        .as_deref()
        .is_some_and(is_falsy)
    {
        return true;
    }
    false
}

/// Resolve all compaction overrides with Codex precedence:
/// user `config.toml` < project `.codex/config.toml` < `config/read` < CLI args < env opt-out.
pub fn resolve_user_overrides(
    config_home: &Path,
    cwd: &Path,
    launch_args: &[OsString],
    env_opt_out: bool,
    config_read: Option<&Value>,
) -> CompactionOverrides {
    let mut overrides = CompactionOverrides::default();
    if let Some(parsed) = read_bounded_toml(&config_home.join("config.toml")) {
        overrides.apply(parsed);
    }
    if !cwd.as_os_str().is_empty()
        && let Some(parsed) = read_bounded_toml(&cwd.join(".codex").join("config.toml"))
    {
        overrides.apply(parsed);
    }
    if let Some(response) = config_read {
        overrides.apply(parse_config_read_response(response));
    }
    overrides.apply(parse_launch_args(launch_args));
    if env_opt_out {
        overrides.async_compaction_explicit = Some(false);
    }
    overrides
}

fn read_bounded_toml(path: &Path) -> Option<CompactionOverrides> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_READ_BYTES {
        return None;
    }
    let content = std::fs::read_to_string(path).ok()?;
    Some(parse_config_toml(&content))
}

fn effective_launch_env_with(
    launch: &Launch,
    name: &str,
    host_env: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    if let Some((_, value)) = launch
        .env_set
        .iter()
        .rev()
        .find(|(k, _)| k.to_string_lossy() == name)
    {
        return Some(value.to_string_lossy().into_owned());
    }
    let explicitly_removed = launch
        .env_remove
        .iter()
        .any(|k| k.to_string_lossy() == name);
    if explicitly_removed {
        return None;
    }
    // Host-side `GOAT_*` control flags are intentionally stripped from the child process via
    // `without_host_identity()` (`env_remove_prefixes` contains `"GOAT_"`), so prefix scrubbing
    // for the child must not hide host-level GOAT opt-outs from the driver.
    let prefix_removed = !name.starts_with("GOAT_")
        && launch
            .env_remove_prefixes
            .iter()
            .any(|p| name.starts_with(p.as_str()));
    if prefix_removed {
        return None;
    }
    host_env(name)
}

fn apply_config_kv(kv: &str, out: &mut CompactionOverrides) {
    let Some((raw_key, raw_val)) = kv.split_once('=') else {
        return;
    };
    let key = normalize_key(raw_key);
    let val = raw_val.trim();
    match key.as_str() {
        "features.async_compaction" => {
            if let Some(b) = parse_bool(val) {
                out.async_compaction_explicit = Some(b);
            }
        }
        "features" => {
            if let Some(b) = parse_inline_table_bool(val, "async_compaction") {
                out.async_compaction_explicit = Some(b);
            }
        }
        "model_auto_compact_token_limit" if !val.is_empty() => {
            out.auto_compact_token_limit_set = true;
        }
        "model_context_window" => {
            if let Some(n) = parse_u64(val) {
                out.model_context_window = Some(n);
            }
        }
        _ => {}
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn parse_table_header(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return None;
    }
    let inner = trimmed.trim_start_matches('[').trim_end_matches(']').trim();
    Some(normalize_key(inner))
}

fn split_key_value(line: &str) -> Option<(&str, &str)> {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '=' if !in_double && !in_single => return Some((&line[..idx], &line[idx + 1..])),
            _ => {}
        }
    }
    None
}

fn normalize_key(raw: &str) -> String {
    raw.split('.')
        .map(|part| {
            let p = part.trim();
            p.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| p.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or(p)
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_u64(raw: &str) -> Option<u64> {
    let cleaned: String = raw.trim().chars().filter(|&c| c != '_').collect();
    cleaned.parse::<u64>().ok().filter(|&n| n > 0)
}

fn parse_inline_table_bool(raw: &str, target_key: &str) -> Option<bool> {
    let inner = raw.trim().strip_prefix('{')?.strip_suffix('}')?;
    for entry in inner.split(',') {
        let Some((k, v)) = split_key_value(entry) else {
            continue;
        };
        if normalize_key(k) == target_key {
            return parse_bool(v);
        }
    }
    None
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

    #[test]
    fn version_gate_requires_at_least_0_163_0() {
        assert!(!supports_async_compaction(None));
        assert!(!supports_async_compaction(Some("")));
        assert!(!supports_async_compaction(Some("not-a-version")));
        assert!(!supports_async_compaction(Some("0.162.9")));
        assert!(!supports_async_compaction(Some("0.163.0-alpha.1")));
        assert!(supports_async_compaction(Some("0.163.0")));
        assert!(supports_async_compaction(Some("v0.163.0")));
        assert!(supports_async_compaction(Some("0.167.0")));
        assert!(supports_async_compaction(Some("0.177.4")));
        assert!(supports_async_compaction(Some("1.0.0")));
    }

    #[test]
    fn precompaction_threshold_computes_85_percent_and_guards_overflow_and_i64_bound() {
        assert_eq!(precompaction_token_limit(0), None);
        assert_eq!(precompaction_token_limit(1), None);
        assert_eq!(precompaction_token_limit(200_000), Some(170_000));
        assert_eq!(precompaction_token_limit(1_000_000), Some(850_000));
        // Untrusted huge value must not overflow in debug builds and must respect int64 schema.
        assert_eq!(precompaction_token_limit(u64::MAX), None);
        assert_eq!(
            precompaction_token_limit((i64::MAX as u64).saturating_add(1)),
            Some(((u128::from((i64::MAX as u64) + 1) * 85) / 100) as u64)
        );
    }

    #[test]
    fn config_toml_parses_all_opt_out_and_threshold_forms() {
        let table = parse_config_toml(
            r#"
# comment
model_context_window = 200_000
[features]
async_compaction = false # user opt-out
"#,
        );
        assert_eq!(table.async_compaction_explicit, Some(false));
        assert_eq!(table.model_context_window, Some(200_000));
        assert!(!table.auto_compact_token_limit_set);

        let dotted = parse_config_toml(
            r#"
features.async_compaction = false
model_auto_compact_token_limit = 150000
"#,
        );
        assert_eq!(dotted.async_compaction_explicit, Some(false));
        assert!(dotted.auto_compact_token_limit_set);

        let inline =
            parse_config_toml(r#"features = { code_mode = true, async_compaction = false }"#);
        assert_eq!(inline.async_compaction_explicit, Some(false));

        let other_section = parse_config_toml(
            r#"
[other]
async_compaction = false
"#,
        );
        assert_eq!(other_section.async_compaction_explicit, None);
    }

    #[test]
    fn launch_args_respect_last_flag_wins() {
        let args: Vec<OsString> = [
            "-c",
            "features.async_compaction=true",
            "--disable",
            "async_compaction",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let parsed = parse_launch_args(&args);
        assert_eq!(parsed.async_compaction_explicit, Some(false));

        let args_reenable: Vec<OsString> = [
            "--disable=async_compaction",
            "--config=features.async_compaction=true",
            "-cmodel_auto_compact_token_limit=120000",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let parsed = parse_launch_args(&args_reenable);
        assert_eq!(parsed.async_compaction_explicit, Some(true));
        assert!(parsed.auto_compact_token_limit_set);
    }

    #[test]
    fn config_read_ignores_default_layer_false_and_respects_explicit_origin() {
        // Default layer without origin entry must NOT be treated as an explicit user opt-out.
        let default_reply = json!({
            "config": { "features": { "async_compaction": false } },
            "origins": {}
        });
        assert_eq!(
            parse_config_read_response(&default_reply).async_compaction_explicit,
            None
        );

        let explicit_reply = json!({
            "config": { "features": { "async_compaction": false } },
            "origins": {
                "features.async_compaction": { "name": { "type": "user" }, "version": "1" }
            }
        });
        assert_eq!(
            parse_config_read_response(&explicit_reply).async_compaction_explicit,
            Some(false)
        );

        let builtin_reply = json!({
            "config": { "features": { "async_compaction": false } },
            "origins": {
                "features.async_compaction": { "name": { "type": "default" }, "version": "1" }
            }
        });
        assert_eq!(
            parse_config_read_response(&builtin_reply).async_compaction_explicit,
            None
        );
    }

    #[test]
    fn env_opt_outs_respect_all_supported_variables() {
        assert!(!env_async_compaction_opt_out_with(|_| None));
        assert!(env_async_compaction_opt_out_with(|k| {
            (k == ENV_DISABLE_PRECOMPACTION).then(|| "1".to_owned())
        }));
        assert!(env_async_compaction_opt_out_with(|k| {
            (k == ENV_CODEX_DISABLE_ASYNC_COMPACTION).then(|| "true".to_owned())
        }));
        assert!(env_async_compaction_opt_out_with(|k| {
            (k == ENV_GOAT_CODEX_ASYNC_COMPACTION).then(|| "false".to_owned())
        }));
        assert!(!env_async_compaction_opt_out_with(|k| {
            (k == ENV_GOAT_CODEX_ASYNC_COMPACTION).then(|| "true".to_owned())
        }));

        // Regression: `without_host_identity()` strips `GOAT_` from the child process via
        // `env_remove_prefixes`, which must NOT hide host-side `GOAT_*` opt-outs from the driver.
        let launch = Launch::new("codex").without_host_identity();
        assert!(env_async_compaction_opt_out_for_launch(&launch, |k| {
            (k == ENV_DISABLE_PRECOMPACTION).then(|| "1".to_owned())
        }));
        assert!(env_async_compaction_opt_out_for_launch(&launch, |k| {
            (k == ENV_GOAT_CODEX_ASYNC_COMPACTION).then(|| "false".to_owned())
        }));
        assert!(env_async_compaction_opt_out_for_launch(&launch, |k| {
            (k == ENV_CODEX_DISABLE_ASYNC_COMPACTION).then(|| "true".to_owned())
        }));
        assert!(!env_async_compaction_opt_out_for_launch(&launch, |_| None));
    }

    #[test]
    fn async_compaction_config_enforces_version_opt_out_threshold_and_latch() {
        // Enabled on >= 0.163.0 with no opt-out.
        let enabled =
            async_compaction_config(Some("0.163.0"), &CompactionOverrides::default(), false);
        assert_eq!(enabled.decision, Some(AsyncCompactionDecision::Enabled));
        assert_eq!(
            enabled.config.get(ASYNC_COMPACTION_FEATURE_KEY),
            Some(&Value::Bool(true))
        );
        assert!(!enabled.config.contains_key(AUTO_COMPACT_TOKEN_LIMIT_KEY));

        // Explicit context window without explicit token limit gets 85% limit.
        let with_window = async_compaction_config(
            Some("0.167.0"),
            &CompactionOverrides {
                model_context_window: Some(200_000),
                ..Default::default()
            },
            false,
        );
        assert_eq!(
            with_window.config.get(AUTO_COMPACT_TOKEN_LIMIT_KEY),
            Some(&json!(170_000))
        );

        // Explicit user model_auto_compact_token_limit is never overwritten.
        let user_limit = async_compaction_config(
            Some("0.167.0"),
            &CompactionOverrides {
                auto_compact_token_limit_set: true,
                model_context_window: Some(200_000),
                ..Default::default()
            },
            false,
        );
        assert_eq!(
            user_limit.config.get(ASYNC_COMPACTION_FEATURE_KEY),
            Some(&Value::Bool(true))
        );
        assert!(!user_limit.config.contains_key(AUTO_COMPACT_TOKEN_LIMIT_KEY));

        // Older Codex version falls back cleanly.
        let older =
            async_compaction_config(Some("0.162.9"), &CompactionOverrides::default(), false);
        assert_eq!(older.decision, Some(AsyncCompactionDecision::VersionTooOld));
        assert!(older.config.is_empty());

        // Explicit user opt-out is strictly respected.
        let opt_out = async_compaction_config(
            Some("0.167.0"),
            &CompactionOverrides {
                async_compaction_explicit: Some(false),
                model_context_window: Some(200_000),
                ..Default::default()
            },
            false,
        );
        assert_eq!(
            opt_out.decision,
            Some(AsyncCompactionDecision::UserOptedOut)
        );
        assert!(opt_out.config.is_empty());

        // Per-instance failure latch disables injection cleanly.
        let latch = AsyncCompactionLatch::default();
        assert!(!latch.is_latched_off("inst-a"));
        latch.latch_off("inst-a");
        assert!(latch.is_latched_off("inst-a"));
        assert!(!latch.is_latched_off("inst-b"));
        let latched = async_compaction_config(
            Some("0.167.0"),
            &CompactionOverrides::default(),
            latch.is_latched_off("inst-a"),
        );
        assert_eq!(latched.decision, Some(AsyncCompactionDecision::LatchedOff));
        assert!(latched.config.is_empty());
    }

    #[test]
    fn rejection_error_matcher_is_strictly_scoped() {
        assert!(is_rejection_error(
            "unknown feature key `features.async_compaction`"
        ));
        assert!(is_rejection_error(
            "invalid config: unrecognized model_auto_compact_token_limit"
        ));
        assert!(!is_rejection_error("invalid params: model not found"));
        assert!(!is_rejection_error(
            "active writer lock held by another process"
        ));
    }
}
