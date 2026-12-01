//! Codex settings that hold its native subagents to the thread's GOAT limit (SessionSpec
//! `native_subagent_limit`), ported from GOAT v1
//! `apps/server/src/orchestration-v2/Adapters/CodexNativeSubagentConfig.ts` @ 916b5ccc1b2, and the
//! version check it needs (v1 `packages/shared/src/semver.ts` parseSemver / compareSemverVersions).

use serde_json::{Map, Value, json};

/// openai/codex 2f19a57704 (0.147.0) keeps a boolean `features.multi_agent_v2` enabled when a
/// table overlays it. Earlier releases drop the boolean, so the v2 cap would switch the feature off.
pub const MULTI_AGENT_V2_CAP_VERSION: &str = "0.147.0";
/// `agents.enabled` arrived in 0.145.0 (03bb3b1236); older Codex rejects unknown `agents` keys.
pub const AGENTS_ENABLED_VERSION: &str = "0.145.0";

/// The config overrides for one limit, and the keys left out because this Codex is too old.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeSubagentConfig {
    pub config: Map<String, Value>,
    pub omitted: Vec<&'static str>,
}

/// v1 `codexNativeSubagentConfig(limit, codexVersion)`. An unknown version leaves out the keys
/// older Codex rejects.
pub fn native_subagent_config(
    limit: Option<u32>,
    codex_version: Option<&str>,
) -> NativeSubagentConfig {
    let Some(limit) = limit else {
        return NativeSubagentConfig::default();
    };
    let supports = |minimum: &str| codex_version.is_some_and(|v| at_least(v, minimum));
    let mut config = Map::new();
    let mut omitted = Vec::new();
    if limit == 0 {
        // Model metadata can choose multi-agent v2 by itself; only `agents.enabled = false`
        // overrides that, and an enabled v2 feature overrides `agents.enabled`.
        config.insert("features.multi_agent".into(), json!(false));
        config.insert("features.multi_agent_v2".into(), json!(false));
        if supports(AGENTS_ENABLED_VERSION) {
            config.insert("agents.enabled".into(), json!(false));
        } else {
            omitted.push("agents.enabled");
        }
        return NativeSubagentConfig { config, omitted };
    }
    // V1 reads `agents.max_threads` as is. V2 counts the root thread, and an explicit v2 cap in
    // the user's config outranks the `agents` fallback.
    config.insert("agents.max_threads".into(), json!(limit));
    if supports(MULTI_AGENT_V2_CAP_VERSION) {
        config.insert(
            "features.multi_agent_v2.max_concurrent_threads_per_session".into(),
            json!(u64::from(limit) + 1),
        );
    } else {
        omitted.push("features.multi_agent_v2.max_concurrent_threads_per_session");
    }
    NativeSubagentConfig { config, omitted }
}

/// v1 parseSemver: `major.minor.patch` with optional `-prerelease` and `+build`, a leading `v`
/// allowed, missing minor or patch read as 0; numeric prerelease parts with a leading zero refused.
fn parse(version: &str) -> Option<([u64; 3], Vec<String>)> {
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let (version, _build) = version.split_once('+').unwrap_or((version, ""));
    let (main, pre) = match version.split_once('-') {
        Some((main, pre)) => (main, Some(pre)),
        None => (version, None),
    };
    let mut parts: Vec<&str> = main.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    while parts.len() < 3 {
        parts.push("0");
    }
    let mut core = [0u64; 3];
    for (slot, part) in core.iter_mut().zip(&parts) {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    let pre: Vec<String> = match pre {
        None => Vec::new(),
        Some(pre) => {
            let ids: Vec<&str> = pre.split('.').collect();
            let valid = |id: &&str| {
                !id.is_empty()
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && !(id.len() > 1
                        && id.starts_with('0')
                        && id.bytes().all(|b| b.is_ascii_digit()))
            };
            if !ids.iter().all(valid) {
                return None;
            }
            ids.into_iter().map(str::to_owned).collect()
        }
    };
    Some((core, pre))
}

/// Whether `version` is at least `minimum` (semver order: a prerelease sorts before its release);
/// false when either does not parse.
pub fn at_least(version: &str, minimum: &str) -> bool {
    let (Some((v, v_pre)), Some((m, m_pre))) = (parse(version), parse(minimum)) else {
        return false;
    };
    match v.cmp(&m) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => compare_pre(&v_pre, &m_pre) != std::cmp::Ordering::Less,
    }
}

fn compare_pre(a: &[String], b: &[String]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    for (x, y) in a.iter().zip(b) {
        let numeric = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
        let order = match (numeric(x), numeric(y)) {
            (true, true) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}
