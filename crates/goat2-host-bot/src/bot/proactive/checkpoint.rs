//! Pre-emit fence-bound Pool deduplication claim log (PRD §3.6).
//!
//! Guarantees at-most-once proactive emission across Pool primary/stand-in failover:
//! 1. Verifies `pool_brain::output_allowed` before claiming.
//! 2. Reads `<dataDir>/memory/bots/<botId>/proactive-claims.json` and any replicated claims in
//!    `<dataDir>/pool/replica.json` **fail-closed** (corrupt or unreadable state refuses emission
//!    instead of defaulting to empty).
//! 3. Filters out any already-claimed `firing_id` or `cause_key` within the 30-day horizon.
//! 4. Atomically commits (`fsync` + rename) the new claim BEFORE any user-visible side effect.
//! 5. When the gate of step 1 found this machine in a Pool (`pool_brain::gated`), replicates the
//!    updated claim ledger under the live brain fence via `pool_sync` to a quorum of Pool desktops
//!    before emitting (fail-closed if quorum is not met). A machine outside every Pool has no one
//!    to replicate to and emits as with the switch off.
//! 6. Re-verifies `pool_brain::output_still_valid` immediately after replication lands.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use goat2_contracts::ThreadId;
use goat2_contracts::pool_replica::POOL_REPLICA_MAX_PROACTIVE_CLAIMS_BYTES;
use goat2_host_core::core::Host;
use serde::{Deserialize, Serialize};

use crate::bot::{pool_brain, pool_sync};

/// 30-day claim retention horizon (milliseconds).
pub const CLAIM_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveClaimLog {
    pub version: u32,
    pub claimed_firings: HashMap<String, i64>,
    pub claimed_causes: HashMap<String, i64>,
    /// Versioned snooze tombstones (`cause_key -> unclaimed_at_ms`) so merging an older
    /// Pool replica never resurrects a snoozed cause before it resurfaces.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub unclaimed_causes: HashMap<String, i64>,
    pub updated_at_ms: i64,
}

impl ProactiveClaimLog {
    pub fn prune(&mut self, now_ms: i64) {
        let cutoff = now_ms.saturating_sub(CLAIM_RETENTION_MS);
        self.claimed_firings.retain(|_, ts| *ts >= cutoff);
        self.claimed_causes.retain(|_, ts| *ts >= cutoff);
        self.unclaimed_causes.retain(|_, ts| *ts >= cutoff);
    }

    pub fn is_empty(&self) -> bool {
        self.claimed_firings.is_empty()
            && self.claimed_causes.is_empty()
            && self.unclaimed_causes.is_empty()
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

    pub fn merge_from(&mut self, other: &Self, now_ms: i64) {
        for (fid, &ts) in &other.claimed_firings {
            self.claimed_firings
                .entry(fid.clone())
                .and_modify(|cur| *cur = (*cur).max(ts))
                .or_insert(ts);
        }
        for (ck, &ts) in &other.unclaimed_causes {
            self.unclaimed_causes
                .entry(ck.clone())
                .and_modify(|cur| *cur = (*cur).max(ts))
                .or_insert(ts);
        }
        for (ck, &ts) in &other.claimed_causes {
            self.claimed_causes
                .entry(ck.clone())
                .and_modify(|cur| *cur = (*cur).max(ts))
                .or_insert(ts);
        }
        // Any snooze tombstone newer than or equal to a claim wins over stale replicated claims.
        self.claimed_causes.retain(|ck, ts| {
            self.unclaimed_causes
                .get(ck)
                .is_none_or(|&tombstone_ts| *ts > tombstone_ts)
        });
        self.updated_at_ms = self.updated_at_ms.max(other.updated_at_ms);
        self.version = 1;
        self.prune(now_ms);
    }
}

/// Result of attempting a pre-emit Pool claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimDecision {
    /// Claim acquired; returns the subset of `cause_keys` not already claimed within 30 days.
    Claimed(Vec<String>),
    /// This `firing_id` or all `cause_keys` were already claimed (fail-closed at-most-once).
    AlreadyClaimed,
    /// Pool brain fence or quorum replication refused emission on this machine.
    PoolNotPrimary(String),
}

pub fn claim_file_path(data_dir: &Path, bot_id: &str) -> PathBuf {
    data_dir
        .join("memory")
        .join("bots")
        .join(bot_id)
        .join("proactive-claims.json")
}

/// Reads the claim log fail-closed: only `ErrorKind::NotFound` yields an empty log; any other
/// I/O error or malformed JSON returns `Err` so a corrupt claim log never silently allows
/// duplicate emissions.
pub fn read_claim_log(path: &Path) -> Result<ProactiveClaimLog, String> {
    match std::fs::read_to_string(path) {
        Ok(raw) => {
            let log: ProactiveClaimLog = serde_json::from_str(&raw).map_err(|e| {
                format!("corrupt_claim_log: failed to parse {}: {e}", path.display())
            })?;
            if log.version != 1 {
                return Err(format!(
                    "corrupt_claim_log: unsupported version {} in {}",
                    log.version,
                    path.display()
                ));
            }
            Ok(log)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ProactiveClaimLog {
            version: 1,
            ..Default::default()
        }),
        Err(e) => Err(format!(
            "unreadable_claim_log: failed to read {}: {e}",
            path.display()
        )),
    }
}

pub fn parse_replicated_claim_log(raw: &str) -> Result<ProactiveClaimLog, String> {
    let log: ProactiveClaimLog =
        serde_json::from_str(raw).map_err(|e| format!("corrupt_replicated_claim_log: {e}"))?;
    if log.version != 1 {
        return Err(format!(
            "corrupt_replicated_claim_log: unsupported version {}",
            log.version
        ));
    }
    Ok(log)
}

pub fn write_claim_log_atomic(path: &Path, log: &ProactiveClaimLog) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create proactive claim dir failed: {e}"))?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    let bytes =
        serde_json::to_vec_pretty(log).map_err(|e| format!("serialize claim log failed: {e}"))?;
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write tmp claim log failed: {e}"));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename claim log failed: {e}")
    })?;
    Ok(())
}

/// Serializes the local claim ledger merged with an optional base replica's claims for inclusion
/// in a fence-bound [`goat2_contracts::pool_replica::PoolReplica`].
pub fn serialize_claims_for_replica(
    data_dir: &Path,
    bot_id: &str,
    base_claims_json: Option<&str>,
    now_ms: i64,
) -> Result<Option<String>, String> {
    let path = claim_file_path(data_dir, bot_id);
    let mut log = read_claim_log(&path)?;
    if let Some(raw) = base_claims_json {
        let base = parse_replicated_claim_log(raw)?;
        log.merge_from(&base, now_ms);
    }
    log.prune(now_ms);
    if log.is_empty() {
        return Ok(None);
    }
    let json = serde_json::to_string(&log)
        .map_err(|e| format!("serialize proactive claims for replica failed: {e}"))?;
    if json.len() > POOL_REPLICA_MAX_PROACTIVE_CLAIMS_BYTES {
        return Err(format!(
            "proactive claim ledger ({} bytes) exceeds PoolReplica limit ({} bytes)",
            json.len(),
            POOL_REPLICA_MAX_PROACTIVE_CLAIMS_BYTES
        ));
    }
    Ok(Some(json))
}

/// Durably merges incoming fence-verified replicated claims into the receiver's local claim file.
pub fn absorb_replicated_claims(
    data_dir: &Path,
    bot_id: &str,
    claims_json: Option<&str>,
    now_ms: i64,
) -> Result<(), String> {
    let Some(raw) = claims_json else {
        return Ok(());
    };
    let incoming = parse_replicated_claim_log(raw)?;
    let path = claim_file_path(data_dir, bot_id);
    let mut local = read_claim_log(&path)?;
    let before = local.clone();
    local.merge_from(&incoming, now_ms);
    if local != before || !path.exists() {
        write_claim_log_atomic(&path, &local)?;
    }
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
    let auto = crate::bot::pool::automatic(host);
    if auto
        && !crate::bot::pool::mapped_main(host).is_some_and(|b| {
            b.bot_id.as_str() == bot_id && Some(&b.session_thread_id) == main_bot_thread
        })
    {
        return Ok(ClaimDecision::PoolNotPrimary(
            "missing or stale Hub main".into(),
        ));
    }
    if let Some(tid) = main_bot_thread
        && let Err(refused) = pool_brain::output_allowed(host, tid).await
    {
        return Ok(ClaimDecision::PoolNotPrimary(format!("{refused:?}")));
    }

    // Decided before the claim is written. On the main bot's thread the gate above decided whether
    // this is a Pool write: replicate exactly then, so a join that enrolls this machine meanwhile
    // cannot turn a claim made outside the Pool into a failed replication that leaves the firing
    // claimed and unsent. Any other thread (none, or the archived former main bot of a desktop
    // that lost the claim, which the gate does not gate) replicates whenever this machine is in a
    // Pool, so a desktop without the Pool's main bot never emits unreplicated.
    // Automatic fleets carry this ledger in the complete Hub transfer. Never read a
    // previous generation's v1 replica or publish this claim as a stand-in tail.
    let replicate = !auto
        && match main_bot_thread {
            Some(tid) if pool_brain::main_bot_of(host, tid).is_some() => {
                pool_brain::gated(host, tid)
            }
            _ => pool_brain::in_pool_now(host).await,
        };

    let data_dir = host.options().data_dir.clone();
    let path = claim_file_path(&data_dir, bot_id);
    let mut log = read_claim_log(&path)?;
    // Merge any replicated claims held in `<dataDir>/pool/replica.json` fail-closed.
    if !auto {
        let replica_file = pool_sync::read_file(&data_dir)
            .map_err(|e| format!("unreadable_pool_replica_for_claims: {e}"))?;
        if let Some(raw) = replica_file
            .replica
            .as_ref()
            .and_then(|r| r.proactive_claims.as_deref())
        {
            let replicated = parse_replicated_claim_log(raw)?;
            log.merge_from(&replicated, now_ms);
        }
    }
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

    // The complete transfer carries claims. Reserve the protected revision before writing
    // and wait for its durable acknowledgment before allowing the briefing to appear.
    let write = if auto {
        Some(host.bot_runtime().begin_bot_write(host).await?)
    } else {
        None
    };
    // Re-check fence immediately before committing the claim.
    if let Some(tid) = main_bot_thread
        && let Err(refused) = pool_brain::output_still_valid(host, tid)
    {
        return Ok(ClaimDecision::PoolNotPrimary(format!("{refused:?}")));
    }

    log.claimed_firings.insert(firing_id.to_owned(), now_ms);
    for key in &fresh_causes {
        log.unclaimed_causes.remove(key);
        log.claimed_causes.insert(key.clone(), now_ms);
    }
    log.updated_at_ms = now_ms;
    write_claim_log_atomic(&path, &log)?;
    if let Some(write) = write {
        write.finish(host).await?;
        verify_fence_now(host, main_bot_thread)?;
    }

    // In a Pool, replicate the claim under our live brain fence to a quorum of Pool desktops
    // BEFORE emitting any user-visible output (fail-closed on partition/replication error).
    if replicate {
        if let Err(why) =
            pool_sync::replicate_proactive_claims_quorum(host, &pool_sync::MeshLink(host.clone()))
                .await
        {
            return Ok(ClaimDecision::PoolNotPrimary(why));
        }
        if let Some(tid) = main_bot_thread
            && let Err(refused) = pool_brain::output_still_valid(host, tid)
        {
            return Ok(ClaimDecision::PoolNotPrimary(format!("{refused:?}")));
        }
    }

    Ok(ClaimDecision::Claimed(fresh_causes))
}

/// Records a versioned snooze tombstone for `cause_key` and removes its prior claim so the
/// item can resurface once after its snooze deadline even if an older Pool replica is merged.
pub fn unclaim_cause(
    data_dir: &Path,
    bot_id: &str,
    cause_key: &str,
    now_ms: i64,
) -> Result<(), String> {
    let path = claim_file_path(data_dir, bot_id);
    if !path.exists() {
        return Ok(());
    }
    let mut log = read_claim_log(&path)?;
    log.claimed_causes.remove(cause_key);
    log.unclaimed_causes
        .entry(cause_key.to_owned())
        .and_modify(|cur| *cur = (*cur).max(now_ms))
        .or_insert(now_ms);
    log.updated_at_ms = log.updated_at_ms.max(now_ms);
    write_claim_log_atomic(&path, &log)?;
    Ok(())
}

/// Verifies the Pool write fence immediately before any side effect lands.
pub fn verify_fence_now(host: &Host, main_bot_thread: Option<&ThreadId>) -> Result<(), String> {
    if crate::bot::pool::automatic(host)
        && crate::bot::pool::mapped_main(host)
            .is_none_or(|b| Some(&b.session_thread_id) != main_bot_thread)
    {
        return Err("missing or stale Hub main".into());
    }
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
        let mut log = read_claim_log(&path).expect("empty log on missing file");
        log.version = 1;
        log.claimed_firings
            .insert("morning:goat:2026-12-12:08:30".into(), now);
        log.claimed_causes
            .insert("thread_needs:thr_1:hash1".into(), now);
        write_claim_log_atomic(&path, &log).expect("write");

        let reloaded = read_claim_log(&path).expect("reload");
        assert!(reloaded.is_firing_claimed("morning:goat:2026-12-12:08:30", now + 1000));
        assert!(reloaded.is_cause_claimed("thread_needs:thr_1:hash1", now + 1000));
    }

    #[test]
    fn corrupt_claim_log_fails_closed_instead_of_returning_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = claim_file_path(dir.path(), "goat");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, "{not valid json").expect("write corrupt");

        let err = read_claim_log(&path).expect_err("corrupt claim log must fail closed");
        assert!(err.contains("corrupt_claim_log"), "got: {err}");
    }

    #[test]
    fn two_host_pool_replica_failover_prevents_duplicate_claim() {
        let host_a = tempfile::tempdir().expect("host_a");
        let host_b = tempfile::tempdir().expect("host_b");
        let now = 1_800_000_000_000i64;

        // Host A (primary) records a pre-emit claim.
        let path_a = claim_file_path(host_a.path(), "goat");
        let mut log_a = read_claim_log(&path_a).expect("init A");
        log_a
            .claimed_firings
            .insert("morning:goat:2026-12-12:08:30".into(), now);
        log_a
            .claimed_causes
            .insert("gh_pr:org/repo#42:abc".into(), now);
        write_claim_log_atomic(&path_a, &log_a).expect("write A");

        // Primary serializes claims into PoolReplica; stand-in Host B absorbs on replica receive.
        let serialized = serialize_claims_for_replica(host_a.path(), "goat", None, now)
            .expect("serialize")
            .expect("some claims");
        absorb_replicated_claims(host_b.path(), "goat", Some(&serialized), now + 500)
            .expect("absorb on B");

        // Host A crashes; Host B takes over and reads its claim log -> already claimed!
        let log_b = read_claim_log(&claim_file_path(host_b.path(), "goat")).expect("read B");
        assert!(log_b.is_firing_claimed("morning:goat:2026-12-12:08:30", now + 1000));
        assert!(log_b.is_cause_claimed("gh_pr:org/repo#42:abc", now + 1000));

        // Snoozing a cause records a newer tombstone that wins over older replicated claims.
        unclaim_cause(host_b.path(), "goat", "gh_pr:org/repo#42:abc", now + 2000)
            .expect("unclaim on B");
        absorb_replicated_claims(host_b.path(), "goat", Some(&serialized), now + 2500)
            .expect("absorb stale replica on B");
        let log_b_after_snooze =
            read_claim_log(&claim_file_path(host_b.path(), "goat")).expect("read B after snooze");
        assert!(!log_b_after_snooze.is_cause_claimed("gh_pr:org/repo#42:abc", now + 3000));
    }
}
