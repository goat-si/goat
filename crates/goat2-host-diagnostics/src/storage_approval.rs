//! Exact, host-derived storage cleanup plans.

pub mod file_store;
pub mod request;

use goat2_contracts::{RequestKind, RequestOutcome};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::{Component, Path},
};

/// Host-resolved identity and metadata for one cleanup candidate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub item_id: String,
    pub path: String,
    pub bytes: u64,
    pub mtime_hash: String,
}

/// Hash a bounded plan with a versioned domain and host identity.
pub fn plan_hash(environment: &str, items: &[PlanItem]) -> Result<String, &'static str> {
    fn valid(s: &str, limit: usize) -> bool {
        !s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control)
    }
    if !valid(environment, 256) || items.is_empty() || items.len() > 256 {
        return Err("invalid host or item count");
    }
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    for item in items {
        let path = Path::new(&item.path);
        if !valid(&item.item_id, 256)
            || !valid(&item.path, 4096)
            || !valid(&item.mtime_hash, 256)
            || !path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
            || path
                .components()
                .collect::<std::path::PathBuf>()
                .as_os_str()
                != path.as_os_str()
            || path == Path::new("/")
            || paths.iter().any(|existing: &&str| {
                let existing = Path::new(existing);
                path.starts_with(existing) || existing.starts_with(path)
            })
            || !ids.insert(&item.item_id)
            || !paths.insert(item.path.as_str())
        {
            return Err("invalid or duplicate plan item");
        }
    }
    let mut sorted: Vec<_> = items.iter().collect();
    sorted.sort_unstable_by(|a, b| a.item_id.cmp(&b.item_id));
    let mut digest = Sha256::new();
    fn field(digest: &mut Sha256, value: &[u8]) {
        digest.update((value.len() as u64).to_be_bytes());
        digest.update(value);
    }
    field(&mut digest, b"goat2-storage-approval-v1");
    field(&mut digest, environment.as_bytes());
    field(&mut digest, &(sorted.len() as u64).to_be_bytes());
    for item in sorted {
        field(&mut digest, item.item_id.as_bytes());
        field(&mut digest, item.path.as_bytes());
        field(&mut digest, &item.bytes.to_be_bytes());
        field(&mut digest, item.mtime_hash.as_bytes());
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// One hour in milliseconds; callers supply a trusted wall clock.
pub const CONSENT_TTL_MS: u64 = 3_600_000;
pub const CONSENT_STALE: &str = "CONSENT_STALE";
pub const MAX_CONSENT_RECORDS: usize = 256;
/// Matches the file store limit, including JSON escaping and all records.
pub const MAX_LEDGER_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Status {
    Issued,
    Executing,
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    token: String,
    environment: String,
    thread_id: String,
    request_id: String,
    plan_hash: String,
    items: Vec<PlanItem>,
    expires_at_ms: u64,
    status: Status,
}

/// Serialize and mutate under the enclosing store's exclusive transaction lock.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsentLedger {
    records: Vec<Record>,
}

/// These values must come from the matching authoritative host request, never from a tool caller.
pub struct AuthoritativeApproval<'a> {
    pub thread_id: &'a str,
    pub request_id: &'a str,
    pub kind: &'a RequestKind,
    pub outcome: &'a RequestOutcome,
}

/// Host-only view of the exact issued plan and the request that authorized it.
#[derive(Debug, PartialEq, Eq)]
pub struct IssuedPlan<'a> {
    pub environment: &'a str,
    pub thread_id: &'a str,
    pub request_id: &'a str,
    pub plan_hash: &'a str,
    pub items: &'a [PlanItem],
}

/// `observed_plan_hash` must be recomputed by the host from current resolved items,
/// never taken from a caller or from the stored hash without rechecking the items.
pub struct Claim<'a> {
    pub token: &'a str,
    pub environment: &'a str,
    pub thread_id: &'a str,
    pub observed_plan_hash: &'a str,
    pub now_ms: u64,
    pub approval: AuthoritativeApproval<'a>,
}

fn valid_scope(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

impl ConsentLedger {
    /// Issue only after the host has opened a fresh approval request for this exact plan.
    pub fn issue(
        &mut self,
        environment: &str,
        thread_id: &str,
        request_id: &str,
        items: &[PlanItem],
        now_ms: u64,
    ) -> Result<String, &'static str> {
        let hash = plan_hash(environment, items).map_err(|_| CONSENT_STALE)?;
        let expires_at_ms = now_ms.checked_add(CONSENT_TTL_MS).ok_or(CONSENT_STALE)?;
        if !valid_scope(thread_id)
            || !valid_scope(request_id)
            || self.records.len() >= MAX_CONSENT_RECORDS
            || self.records.iter().any(|r| {
                r.environment == environment
                    && r.thread_id == thread_id
                    && r.request_id == request_id
            })
        {
            return Err(CONSENT_STALE);
        }
        let token = uuid::Uuid::new_v4().to_string();
        if self.records.iter().any(|r| r.token == token) {
            return Err(CONSENT_STALE);
        }
        let mut sorted = items.to_vec();
        sorted.sort_unstable_by(|a, b| a.item_id.cmp(&b.item_id));
        let record = Record {
            token: token.clone(),
            environment: environment.into(),
            thread_id: thread_id.into(),
            request_id: request_id.into(),
            plan_hash: hash,
            items: sorted,
            expires_at_ms,
            status: Status::Issued,
        };
        let mut candidate = self.clone();
        candidate.records.push(record);
        if serde_json::to_vec(&candidate)
            .map_err(|_| CONSENT_STALE)?
            .len()
            > MAX_LEDGER_BYTES
        {
            return Err(CONSENT_STALE);
        }
        *self = candidate;
        Ok(token)
    }

    /// Lookup for host execution only. A token never supplies paths from the caller.
    pub fn lookup(
        &self,
        token: &str,
        environment: &str,
        thread_id: &str,
        now_ms: u64,
    ) -> Result<IssuedPlan<'_>, &'static str> {
        let record = self
            .records
            .iter()
            .find(|r| r.token == token)
            .ok_or(CONSENT_STALE)?;
        if record.status != Status::Issued
            || now_ms >= record.expires_at_ms
            || record.environment != environment
            || record.thread_id != thread_id
            || plan_hash(&record.environment, &record.items).map_err(|_| CONSENT_STALE)?
                != record.plan_hash
        {
            return Err(CONSENT_STALE);
        }
        Ok(IssuedPlan {
            environment: &record.environment,
            thread_id: &record.thread_id,
            request_id: &record.request_id,
            plan_hash: &record.plan_hash,
            items: &record.items,
        })
    }

    /// Claim exactly once after a fresh host scan and authoritative request lookup.
    pub fn claim(&mut self, claim: Claim<'_>) -> Result<(), &'static str> {
        let record = self
            .records
            .iter_mut()
            .find(|r| r.token == claim.token)
            .ok_or(CONSENT_STALE)?;
        if record.status != Status::Issued
            || claim.now_ms >= record.expires_at_ms
            || record.environment != claim.environment
            || record.thread_id != claim.thread_id
            || claim.approval.thread_id != record.thread_id
            || claim.approval.request_id != record.request_id
            || *claim.approval.kind != RequestKind::Approval
            || *claim.approval.outcome != RequestOutcome::Accept
            || plan_hash(&record.environment, &record.items).map_err(|_| CONSENT_STALE)?
                != record.plan_hash
            || record.plan_hash != claim.observed_plan_hash
        {
            return Err(CONSENT_STALE);
        }
        record.status = Status::Executing;
        Ok(())
    }

    /// Record completion after execution, regardless of its result; never reissue a claimed token.
    pub fn finish(
        &mut self,
        token: &str,
        environment: &str,
        thread_id: &str,
        request_id: &str,
    ) -> Result<(), &'static str> {
        let record = self
            .records
            .iter_mut()
            .find(|r| r.token == token)
            .ok_or(CONSENT_STALE)?;
        if record.status != Status::Executing
            || record.environment != environment
            || record.thread_id != thread_id
            || record.request_id != request_id
        {
            return Err(CONSENT_STALE);
        }
        record.status = Status::Finished;
        Ok(())
    }

    /// Discard expired, non-executing records; request IDs must never be reused.
    /// Executing entries reserve capacity until finish, including across restart. Recovery
    /// may finish them only after the host has established no execution is still running.
    pub fn prune_expired(&mut self, now_ms: u64) {
        self.records
            .retain(|r| r.expires_at_ms > now_ms || r.status == Status::Executing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, path: &str) -> PlanItem {
        PlanItem {
            item_id: id.into(),
            path: path.into(),
            bytes: 7,
            mtime_hash: "abc".into(),
        }
    }

    #[test]
    fn storage_approval_hash_binds_host_and_all_item_fields_without_order_dependence() {
        let a = item("a", "/a");
        let b = item("b", "/b");
        let hash = plan_hash("host", &[a.clone(), b.clone()]).unwrap();
        assert_eq!(hash, plan_hash("host", &[b.clone(), a.clone()]).unwrap());
        assert_ne!(hash, plan_hash("other", &[a.clone(), b.clone()]).unwrap());
        let mut changed = a.clone();
        changed.bytes += 1;
        assert_ne!(hash, plan_hash("host", &[changed, b.clone()]).unwrap());
        let mut changed = a.clone();
        changed.mtime_hash.push('x');
        assert_ne!(hash, plan_hash("host", &[changed, b.clone()]).unwrap());
        let mut changed = a;
        changed.path.push('x');
        assert_ne!(hash, plan_hash("host", &[changed, b]).unwrap());
    }

    #[test]
    fn storage_approval_rejects_duplicates_and_invalid_fields() {
        let a = item("a", "/a");
        assert!(plan_hash("host", &[a.clone(), a.clone()]).is_err());
        assert!(plan_hash("host", &[a.clone(), item("a", "/b")]).is_err());
        assert!(plan_hash("host", &[a.clone(), item("b", "/a")]).is_err());
        assert!(plan_hash("", &[a]).is_err());
        assert!(plan_hash("host", &[]).is_err());
        assert!(plan_hash("host", &[item("b", "relative")]).is_err());
    }
    #[test]
    fn storage_approval_rejects_nested_and_alias_paths() {
        assert!(plan_hash("host", &[item("a", "/a"), item("b", "/a/b")]).is_err());
        assert!(plan_hash("host", &[item("a", "/a"), item("b", "/a//")]).is_err());
        assert!(plan_hash("host", &[item("a", "/a//b")]).is_err());
    }

    fn approval<'a>(
        thread: &'a str,
        request: &'a str,
        kind: &'a RequestKind,
        outcome: &'a RequestOutcome,
    ) -> AuthoritativeApproval<'a> {
        AuthoritativeApproval {
            thread_id: thread,
            request_id: request,
            kind,
            outcome,
        }
    }

    #[test]
    fn storage_approval_ledger_scope_expiry_restart_and_replay() {
        let plan = vec![item("b", "/b"), item("a", "/a")];
        let mut ledger = ConsentLedger::default();
        let token = ledger
            .issue("host", "thread", "request", &plan, 10)
            .unwrap();
        let before = ledger.clone();
        let hash = plan_hash("host", &plan).unwrap();
        let kind = RequestKind::Approval;
        let yes = RequestOutcome::Accept;
        let no = RequestOutcome::Decline;
        let wrong_kind = RequestKind::Question;
        let make = |environment, observed_plan_hash, now_ms, approval| Claim {
            token: &token,
            environment,
            thread_id: "thread",
            observed_plan_hash,
            now_ms,
            approval,
        };
        let auth = || approval("thread", "request", &kind, &yes);
        assert_eq!(
            ledger.claim(make("other", &hash, 11, auth())),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.claim(make("host", "changed", 11, auth())),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.claim(make(
                "host",
                &hash,
                11,
                approval("other", "request", &kind, &yes)
            )),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.claim(make(
                "host",
                &hash,
                11,
                approval("thread", "other", &kind, &yes)
            )),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.claim(make(
                "host",
                &hash,
                11,
                approval("thread", "request", &wrong_kind, &yes)
            )),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.claim(make(
                "host",
                &hash,
                11,
                approval("thread", "request", &kind, &no)
            )),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.claim(make("host", &hash, 10 + CONSENT_TTL_MS, auth())),
            Err(CONSENT_STALE)
        );
        assert_eq!(ledger, before);
        ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        let view = ledger.lookup(&token, "host", "thread", 11).unwrap();
        assert_eq!(view.request_id, "request");
        assert_eq!(view.items, &[item("a", "/a"), item("b", "/b")]);
        assert_eq!(
            ledger.lookup(&token, "host", "thread", 10 + CONSENT_TTL_MS),
            Err(CONSENT_STALE)
        );
        ledger
            .claim(make("host", &hash, 10 + CONSENT_TTL_MS - 1, auth()))
            .unwrap();
        let executing = ledger.clone();
        assert_eq!(
            ledger.claim(make("host", &hash, 12, auth())),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.finish(&token, "other", "thread", "request"),
            Err(CONSENT_STALE)
        );
        ledger.prune_expired(10 + CONSENT_TTL_MS);
        assert_eq!(ledger, executing);
        ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        ledger.finish(&token, "host", "thread", "request").unwrap();
        assert_eq!(
            ledger.finish(&token, "host", "thread", "request"),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.claim(make("host", &hash, 12, auth())),
            Err(CONSENT_STALE)
        );
    }
    #[test]
    fn storage_approval_capacity_and_duplicate_request_are_atomic() {
        let plan = [item("a", "/a")];
        let mut ledger = ConsentLedger::default();
        for i in 0..MAX_CONSENT_RECORDS {
            ledger
                .issue("host", "thread", &i.to_string(), &plan, 0)
                .unwrap();
        }
        let before = ledger.clone();
        assert_eq!(
            ledger.issue("host", "thread", "new", &plan, 1),
            Err(CONSENT_STALE)
        );
        assert_eq!(ledger, before);
        ledger.prune_expired(CONSENT_TTL_MS);
        ledger
            .issue("host", "thread", "new", &plan, CONSENT_TTL_MS)
            .unwrap();
        let before = ledger.clone();
        assert_eq!(
            ledger.issue("host", "thread", "new", &plan, CONSENT_TTL_MS),
            Err(CONSENT_STALE)
        );
        assert_eq!(ledger, before);
    }
    #[test]
    fn storage_approval_serialized_size_limit_is_atomic() {
        let plan: Vec<_> = (0..256)
            .map(|i| item(&i.to_string(), &format!("/{i}/{}", "x".repeat(3700))))
            .collect();
        let mut ledger = ConsentLedger::default();
        ledger.issue("host", "thread", "first", &plan, 0).unwrap();
        let before = ledger.clone();
        assert_eq!(
            ledger.issue("host", "thread", "second", &plan, 0),
            Err(CONSENT_STALE)
        );
        assert_eq!(ledger, before);
        assert!(serde_json::to_vec(&ledger).unwrap().len() <= MAX_LEDGER_BYTES);
    }
}
