//! Pre-emit fence-bound Pool deduplication claim log (PRD §3.6).
//!
//! Guarantees at-most-once proactive emission across Pool primary/stand-in failover:
//! 1. Verifies `pool_brain::output_allowed` before claiming.
//! 2. Reads `<dataDir>/memory/bots/<botId>/proactive-claims.json` (30-day retention horizon).
//! 3. Filters out any already-claimed `firing_id` or `cause_key` within the 30-day horizon.
//! 4. Atomically commits the new claim BEFORE any user-visible briefing/push side effect.
//! 5. Re-verifies `pool_brain::output_still_valid` immediately after the claim lands.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use goat2_contracts::ThreadId;
use goat2_host_core::core::Host;
use serde::{Deserialize, Serialize};

use crate::bot::{HostBots, pool_brain};

/// 30-day claim retention horizon (milliseconds).
pub const CLAIM_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveClaimLog {
    pub version: u32,
    pub claimed_firings: HashMap<String, i64>,
    pub claimed_causes: HashMap<String, i64>,
    pub updated_at_ms: i64,
}

impl ProactiveClaimLog {
    pub fn prune(&mut self, now_ms: i64) {
        let cutoff = now_ms.saturating_sub(CLAIM_RETENTION_MS);
        self.claimed_firings.retain(|_, ts| *ts >= cutoff);
        self.claimed_causes.retain(|_, ts| *ts >= cutoff);
    }

    pub fn is_firing_claimed(&self, firing_id: &str, now_ms: i64) -> bool {
        let cutoff = now_ms.saturating_sub(CLAIM_RETENTION_MS);
        self.claimed_firings
            .get(firing_id)
            .is_some_and(|ts| *ts >= cutoff)
    }

    pub fn is_cause_claimed(&self, cause_key: &str, now_ms: i64) -> bool {
        let cutoff = now_ms.saturating_sub(CLAIM_RETENTION_MS);
        self.claimed_causes
            .get(cause_key)
            .is_some_and(|ts| *ts >= cutoff)
    }
}

/// Result of attempting a pre-emit Pool claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimDecision {
    /// Claim acquired; returns the subset of `cause_keys` not already claimed within 30 days.
    Claimed(Vec<String>),
    /// This `firing_id` or all `cause_keys` were already claimed (fail-closed at-most-once).
    AlreadyClaimed,
    /// Pool brain fence refused emission on this machine.
    PoolNotPrimary(String),
}

pub fn claim_file_path(data_dir: &Path, bot_id: &str) -> PathBuf {
    data_dir
        .join("memory")
        .join("bots")
        .join(bot_id)
        .join("proactive-claims.json")
}

pub fn read_claim_log(path: &Path) -> ProactiveClaimLog {
    match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => ProactiveClaimLog {
            version: 1,
            ..Default::default()
        },
    }
}

pub fn write_claim_log_atomic(path: &Path, log: &ProactiveClaimLog) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create proactive claim dir failed: {e}"))?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    let bytes =
        serde_json::to_vec_pretty(log).map_err(|e| format!("serialize claim log failed: {e}"))?;
    std::fs::write(&tmp, bytes).map_err(|e| format!("write tmp claim log failed: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename claim log failed: {e}"))?;
    Ok(())
}

/// Acquires a durable pre-emit Pool claim before any briefing/nudge/memory side effect lands.
pub async fn claim_before_emit(
    host: &Host,
    main_bot_thread: Option<&ThreadId>,
    bot_id: &str,
    firing_id: &str,
    cause_keys: &[String],
    now_ms: i64,
) -> Result<ClaimDecision, String> {
    if let Some(tid) = main_bot_thread
        && let Err(refused) = pool_brain::output_allowed(host, tid).await
    {
        return Ok(ClaimDecision::PoolNotPrimary(format!("{refused:?}")));
    }

    let path = claim_file_path(&host.options().data_dir, bot_id);
    let mut log = read_claim_log(&path);
    log.version = 1;
    log.prune(now_ms);

    if log.is_firing_claimed(firing_id, now_ms) {
        return Ok(ClaimDecision::AlreadyClaimed);
    }

    let fresh_causes: Vec<String> = cause_keys
        .iter()
        .filter(|k| !log.is_cause_claimed(k, now_ms))
        .cloned()
        .collect();
    if fresh_causes.is_empty() && !cause_keys.is_empty() {
        return Ok(ClaimDecision::AlreadyClaimed);
    }

    // Re-check fence immediately before committing the claim.
    if let Some(tid) = main_bot_thread
        && let Err(refused) = pool_brain::output_still_valid(host, tid)
    {
        return Ok(ClaimDecision::PoolNotPrimary(format!("{refused:?}")));
    }

    log.claimed_firings.insert(firing_id.to_owned(), now_ms);
    for key in &fresh_causes {
        log.claimed_causes.insert(key.clone(), now_ms);
    }
    log.updated_at_ms = now_ms;
    write_claim_log_atomic(&path, &log)?;

    // Re-verify brain permit immediately after durable write when Pool is enabled.
    if host.bot_services().pool_on.load(Ordering::Relaxed)
        && let Some(tid) = main_bot_thread
        && let Err(refused) = pool_brain::output_still_valid(host, tid)
    {
        return Ok(ClaimDecision::PoolNotPrimary(format!("{refused:?}")));
    }

    Ok(ClaimDecision::Claimed(fresh_causes))
}

/// Removes a single `cause_key` from the claim log when the owner explicitly snoozes an item so
/// it can resurface once after its snooze deadline expires (while still acquiring a fresh pre-emit
/// claim before the resurfaced briefing lands).
pub fn unclaim_cause(data_dir: &Path, bot_id: &str, cause_key: &str) -> Result<(), String> {
    let path = claim_file_path(data_dir, bot_id);
    if !path.exists() {
        return Ok(());
    }
    let mut log = read_claim_log(&path);
    if log.claimed_causes.remove(cause_key).is_some() {
        write_claim_log_atomic(&path, &log)?;
    }
    Ok(())
}

/// Verifies the Pool write fence immediately before any side effect lands.
pub fn verify_fence_now(host: &Host, main_bot_thread: Option<&ThreadId>) -> Result<(), String> {
    if let Some(tid) = main_bot_thread {
        pool_brain::output_still_valid(host, tid)
            .map_err(|r| format!("pool_not_primary: {r:?}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retention_horizon_keeps_causes_beyond_200_items_and_prunes_after_30_days() {
        let mut log = ProactiveClaimLog {
            version: 1,
            ..Default::default()
        };
        let now = 1_800_000_000_000i64;
        for i in 0..350 {
            log.claimed_causes.insert(format!("cause:{i}"), now - 1000);
        }
        log.claimed_causes
            .insert("cause:expired".into(), now - CLAIM_RETENTION_MS - 1);
        log.prune(now);
        assert_eq!(log.claimed_causes.len(), 350);
        assert!(log.is_cause_claimed("cause:0", now));
        assert!(log.is_cause_claimed("cause:349", now));
        assert!(!log.is_cause_claimed("cause:expired", now));
    }

    #[test]
    fn pre_emit_claim_prevents_failover_duplicate_after_crash() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = claim_file_path(dir.path(), "goat");
        let now = 1_800_000_000_000i64;
        let mut log = ProactiveClaimLog {
            version: 1,
            ..Default::default()
        };
        log.claimed_firings
            .insert("morning:goat:2026-12-12:08:30".into(), now);
        log.claimed_causes.insert("pr:1:sha".into(), now);
        write_claim_log_atomic(&path, &log).expect("write");

        // Simulated stand-in reading replicated claim file sees firing & cause already claimed.
        let reloaded = read_claim_log(&path);
        assert!(reloaded.is_firing_claimed("morning:goat:2026-12-12:08:30", now + 5000));
        assert!(reloaded.is_cause_claimed("pr:1:sha", now + 5000));
    }
}
