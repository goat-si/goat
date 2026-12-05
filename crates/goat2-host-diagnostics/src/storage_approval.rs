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

/// A filesystem worktree or an exact, host-resolved Git snapshot reference.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlanTarget {
    #[default]
    Worktree,
    Snapshot {
        repository_path: String,
        ref_name: String,
        sha: String,
        owner_thread: String,
    },
}

fn is_worktree(target: &PlanTarget) -> bool {
    matches!(target, PlanTarget::Worktree)
}

/// Host-resolved identity and metadata for one cleanup candidate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub item_id: String,
    pub path: String,
    pub bytes: u64,
    pub mtime_hash: String,
    #[serde(default, skip_serializing_if = "is_worktree")]
    pub target: PlanTarget,
}

/// Hash a bounded plan with a versioned domain and host identity.
pub fn plan_hash(environment: &str, items: &[PlanItem]) -> Result<String, &'static str> {
    fn valid(s: &str, limit: usize) -> bool {
        !s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control)
    }
    if !valid(environment, 256) || items.is_empty() || items.len() > 256 {
        return Err("invalid host or item count");
    }
    let snapshots = matches!(items[0].target, PlanTarget::Snapshot { .. });
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    let mut refs = HashSet::new();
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
            || !ids.insert(&item.item_id)
        {
            return Err("invalid or duplicate plan item");
        }
        match &item.target {
            PlanTarget::Worktree if !snapshots => {
                if paths.iter().any(|existing: &&str| {
                    let existing = Path::new(existing);
                    path.starts_with(existing) || existing.starts_with(path)
                }) || !paths.insert(item.path.as_str())
                {
                    return Err("invalid or duplicate plan item");
                }
            }
            PlanTarget::Snapshot {
                repository_path,
                ref_name,
                sha,
                owner_thread,
            } if snapshots => {
                let valid_ref = valid(ref_name, 1024)
                    && ref_name.starts_with("refs/goat/snapshots/")
                    && !ref_name.contains("..")
                    && !ref_name.contains("@{")
                    && !ref_name.ends_with('/')
                    && !ref_name.ends_with('.')
                    && !ref_name
                        .bytes()
                        .any(|b| b <= b' ' || b == 127 || b"~^:?*[\\".contains(&b))
                    && ref_name.split('/').all(|part| {
                        !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock")
                    });
                if repository_path != &item.path
                    || !valid_ref
                    || !valid(owner_thread, 256)
                    || !(sha.len() == 40 || sha.len() == 64)
                    || !sha
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    || sha.bytes().all(|b| b == b'0')
                    || !refs.insert((repository_path.as_str(), ref_name.as_str()))
                {
                    return Err("invalid or duplicate snapshot target");
                }
            }
            _ => return Err("mixed cleanup target kinds"),
        }
    }
    let mut sorted: Vec<_> = items.iter().collect();
    sorted.sort_unstable_by(|a, b| a.item_id.cmp(&b.item_id));
    let mut digest = Sha256::new();
    fn field(digest: &mut Sha256, value: &[u8]) {
        digest.update((value.len() as u64).to_be_bytes());
        digest.update(value);
    }
    field(
        &mut digest,
        if snapshots {
            b"goat2-storage-approval-snapshot-v2"
        } else {
            b"goat2-storage-approval-v1"
        },
    );
    field(&mut digest, environment.as_bytes());
    field(&mut digest, &(sorted.len() as u64).to_be_bytes());
    for item in sorted {
        field(&mut digest, item.item_id.as_bytes());
        field(&mut digest, item.path.as_bytes());
        field(&mut digest, &item.bytes.to_be_bytes());
        field(&mut digest, item.mtime_hash.as_bytes());
        if let PlanTarget::Snapshot {
            repository_path,
            ref_name,
            sha,
            owner_thread,
        } = &item.target
        {
            field(&mut digest, b"snapshot");
            field(&mut digest, repository_path.as_bytes());
            field(&mut digest, ref_name.as_bytes());
            field(&mut digest, sha.as_bytes());
            field(&mut digest, owner_thread.as_bytes());
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// One hour in milliseconds; callers supply a trusted wall clock.
pub const CONSENT_TTL_MS: u64 = 3_600_000;
/// Terminal retry window measured from ticket expiry.
pub const RESULT_RETENTION_MS: u64 = 24 * 3_600_000;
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
    #[serde(default)]
    client_request_id: Option<String>,
    #[serde(default)]
    results: Option<Vec<ItemResult>>,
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
    pub expires_at_ms: u64,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemOutcome {
    Stale,
    Refused,
    Retained,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemResult {
    pub item_id: String,
    pub outcome: ItemOutcome,
    pub reason: String,
    pub measured_bytes: Option<u64>,
    pub recoverable_bytes: Option<u64>,
}

pub struct IdempotentIssue<'a> {
    pub environment: &'a str,
    pub thread_id: &'a str,
    pub client_request_id: &'a str,
    /// Fresh random host-generated request ID; ignored on an existing key. Never
    /// reuse a request ID, even after retention; each new ticket needs new approval.
    pub request_id: &'a str,
    pub items: &'a [PlanItem],
    pub now_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct IssueReceipt {
    pub created: bool,
    pub token: String,
    pub request_id: String,
    pub plan_hash: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ExecutionState<'a> {
    Issued,
    Executing,
    Finished(&'a [ItemResult]),
    /// A legacy finish or recovery without recorded item outcomes.
    FinishedWithoutResults,
}

/// Scoped host-internal token metadata. Never return stored paths to an untrusted caller.
#[derive(Debug, PartialEq, Eq)]
pub struct TokenView<'a> {
    pub environment: &'a str,
    pub thread_id: &'a str,
    pub request_id: &'a str,
    pub plan_hash: &'a str,
    pub items: &'a [PlanItem],
    pub expires_at_ms: u64,
    pub state: ExecutionState<'a>,
}

/// Host-internal client-key result. Never expose the stored paths to a client.
#[derive(Debug, PartialEq, Eq)]
pub struct ClientKeyView<'a> {
    pub token: &'a str,
    pub plan: TokenView<'a>,
}

// Reserve worst-case JSON for terminal results at issue time so finishing after effects
// does not fail merely because the ledger filled up in the meantime.
fn within_budget(ledger: &ConsentLedger) -> bool {
    let mut reserved = ledger.clone();
    for record in &mut reserved.records {
        record.status = Status::Executing;
        if record.results.is_none() {
            record.results = Some(
                record
                    .items
                    .iter()
                    .map(|item| ItemResult {
                        item_id: item.item_id.clone(),
                        outcome: ItemOutcome::Retained,
                        reason: "\\".repeat(256),
                        measured_bytes: Some(u64::MAX),
                        recoverable_bytes: Some(u64::MAX),
                    })
                    .collect(),
            );
        }
    }
    serde_json::to_vec(&reserved).is_ok_and(|bytes| bytes.len() <= MAX_LEDGER_BYTES)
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
        let mut candidate = self.clone();
        candidate.prune_expired(now_ms);
        if !valid_scope(thread_id)
            || !valid_scope(request_id)
            || candidate.records.len() >= MAX_CONSENT_RECORDS
            || candidate.records.iter().any(|r| {
                r.environment == environment
                    && r.thread_id == thread_id
                    && r.request_id == request_id
            })
        {
            return Err(CONSENT_STALE);
        }
        let token = uuid::Uuid::new_v4().to_string();
        if candidate.records.iter().any(|r| r.token == token) {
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
            client_request_id: None,
            results: None,
        };
        candidate.records.push(record);
        if !within_budget(&candidate) {
            return Err(CONSENT_STALE);
        }
        *self = candidate;
        Ok(token)
    }

    /// Persist before opening the host request; create/reconcile that request by the
    /// returned request_id. Serialize this call with approval request creation.
    /// Keys must never be reused, including after retention expires.
    pub fn issue_idempotent(
        &mut self,
        issue: IdempotentIssue<'_>,
    ) -> Result<IssueReceipt, &'static str> {
        if !valid_scope(issue.client_request_id) {
            return Err(CONSENT_STALE);
        }
        let hash = plan_hash(issue.environment, issue.items).map_err(|_| CONSENT_STALE)?;
        if let Some(record) = self.records.iter().find(|r| {
            r.environment == issue.environment
                && r.thread_id == issue.thread_id
                && r.client_request_id.as_deref() == Some(issue.client_request_id)
        }) {
            if record.plan_hash != hash
                || plan_hash(&record.environment, &record.items).map_err(|_| CONSENT_STALE)? != hash
                || issue.now_ms >= record.expires_at_ms
            {
                return Err(CONSENT_STALE);
            }
            return Ok(IssueReceipt {
                created: false,
                token: record.token.clone(),
                request_id: record.request_id.clone(),
                plan_hash: record.plan_hash.clone(),
                expires_at_ms: record.expires_at_ms,
            });
        }
        let mut candidate = self.clone();
        let token = candidate.issue(
            issue.environment,
            issue.thread_id,
            issue.request_id,
            issue.items,
            issue.now_ms,
        )?;
        let record = candidate.records.last_mut().ok_or(CONSENT_STALE)?;
        record.client_request_id = Some(issue.client_request_id.into());
        let receipt = IssueReceipt {
            created: true,
            token,
            request_id: record.request_id.clone(),
            plan_hash: record.plan_hash.clone(),
            expires_at_ms: record.expires_at_ms,
        };
        if !within_budget(&candidate) {
            return Err(CONSENT_STALE);
        }
        *self = candidate;
        Ok(receipt)
    }

    /// Scoped retry status. Executing means effects may already have happened: never rerun.
    pub fn execution_state(
        &self,
        token: &str,
        environment: &str,
        thread_id: &str,
        request_id: &str,
    ) -> Result<ExecutionState<'_>, &'static str> {
        let record = self
            .records
            .iter()
            .find(|r| {
                r.token == token
                    && r.environment == environment
                    && r.thread_id == thread_id
                    && r.request_id == request_id
            })
            .ok_or(CONSENT_STALE)?;
        Ok(match record.status {
            Status::Issued => ExecutionState::Issued,
            Status::Executing => ExecutionState::Executing,
            Status::Finished => match &record.results {
                Some(results) => ExecutionState::Finished(results),
                None => ExecutionState::FinishedWithoutResults,
            },
        })
    }

    /// Commit exactly one bounded terminal result for every approved item.
    pub fn finish_with_results(
        &mut self,
        token: &str,
        environment: &str,
        thread_id: &str,
        request_id: &str,
        mut results: Vec<ItemResult>,
    ) -> Result<(), &'static str> {
        let mut candidate = self.clone();
        let record = candidate
            .records
            .iter_mut()
            .find(|r| {
                r.token == token
                    && r.environment == environment
                    && r.thread_id == thread_id
                    && r.request_id == request_id
            })
            .ok_or(CONSENT_STALE)?;
        results.sort_unstable_by(|a, b| a.item_id.cmp(&b.item_id));
        if record.status != Status::Executing
            || results.len() != record.items.len()
            || results.iter().zip(&record.items).any(|(r, item)| {
                r.item_id != item.item_id
                    || r.reason.len() > 256
                    || r.reason.chars().any(char::is_control)
            })
        {
            return Err(CONSENT_STALE);
        }
        record.results = Some(results);
        record.status = Status::Finished;
        if !within_budget(&candidate) {
            return Err(CONSENT_STALE);
        }
        *self = candidate;
        Ok(())
    }

    /// Resolve a client key across all threads in the authenticated environment.
    /// Ambiguous keys fail before applying the optional thread check. A retained
    /// but expired request fails stale; None means there is no retained key.
    pub fn lookup_by_client_key(
        &self,
        environment: &str,
        client_request_id: &str,
        expected_thread: Option<&str>,
        now_ms: u64,
    ) -> Result<Option<ClientKeyView<'_>>, &'static str> {
        if !valid_scope(environment)
            || !valid_scope(client_request_id)
            || expected_thread.is_some_and(|thread| !valid_scope(thread))
        {
            return Err(CONSENT_STALE);
        }
        let mut matches = self.records.iter().filter(|r| {
            r.environment == environment
                && r.client_request_id.as_deref() == Some(client_request_id)
        });
        let Some(record) = matches.next() else {
            return Ok(None);
        };
        if matches.next().is_some() {
            return Err(CONSENT_STALE);
        }
        let plan = self.lookup_token(&record.token, environment, expected_thread, now_ms)?;
        Ok(Some(ClientKeyView {
            token: &record.token,
            plan,
        }))
    }

    /// Look up an opaque token after authenticating its host environment. A supplied
    /// expected thread is also enforced. Paths are for host execution only.
    pub fn lookup_token(
        &self,
        token: &str,
        environment: &str,
        expected_thread: Option<&str>,
        now_ms: u64,
    ) -> Result<TokenView<'_>, &'static str> {
        let record = self
            .records
            .iter()
            .find(|r| {
                r.token == token
                    && r.environment == environment
                    && expected_thread.is_none_or(|thread| thread == r.thread_id)
            })
            .ok_or(CONSENT_STALE)?;
        if match record.status {
            Status::Issued => now_ms >= record.expires_at_ms,
            Status::Executing => false,
            Status::Finished => now_ms >= record.expires_at_ms.saturating_add(RESULT_RETENTION_MS),
        } || plan_hash(&record.environment, &record.items).map_err(|_| CONSENT_STALE)?
            != record.plan_hash
        {
            return Err(CONSENT_STALE);
        }
        let state = match record.status {
            Status::Issued => ExecutionState::Issued,
            Status::Executing => ExecutionState::Executing,
            Status::Finished => match &record.results {
                Some(results) => ExecutionState::Finished(results),
                None => ExecutionState::FinishedWithoutResults,
            },
        };
        Ok(TokenView {
            environment: &record.environment,
            thread_id: &record.thread_id,
            request_id: &record.request_id,
            plan_hash: &record.plan_hash,
            items: &record.items,
            expires_at_ms: record.expires_at_ms,
            state,
        })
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
            expires_at_ms: record.expires_at_ms,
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

    /// Prune expired legacy issued records; retain idempotent keys and terminal
    /// outcomes for the 24-hour retry window following ticket expiry. Executing entries remain reserved across
    /// restart; recovery must never automatically rerun their effects.
    pub fn prune_expired(&mut self, now_ms: u64) {
        self.records.retain(|r| match r.status {
            Status::Issued if r.client_request_id.is_some() => {
                now_ms < r.expires_at_ms.saturating_add(RESULT_RETENTION_MS)
            }
            Status::Issued => now_ms < r.expires_at_ms,
            Status::Executing => true,
            Status::Finished => now_ms < r.expires_at_ms.saturating_add(RESULT_RETENTION_MS),
        });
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
            target: PlanTarget::Worktree,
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
            .map(|i| item(&i.to_string(), &format!("/{i}/{}", "x".repeat(3000))))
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
    #[test]
    fn storage_approval_idempotent_issue_and_terminal_recovery() {
        let items = [item("a", "/a")];
        let mut ledger = ConsentLedger::default();
        let issue = || IdempotentIssue {
            environment: "host",
            thread_id: "thread",
            client_request_id: "client",
            request_id: "request",
            items: &items,
            now_ms: 10,
        };
        let first = ledger.issue_idempotent(issue()).unwrap();
        assert!(first.created);
        let again = ledger.issue_idempotent(issue()).unwrap();
        assert!(!again.created);
        assert_eq!(first.token, again.token);
        assert_eq!(first.expires_at_ms, 10 + CONSENT_TTL_MS);
        let before = ledger.clone();
        let other = [item("b", "/b")];
        assert_eq!(
            ledger.issue_idempotent(IdempotentIssue {
                items: &other,
                ..issue()
            }),
            Err(CONSENT_STALE)
        );
        assert_eq!(ledger, before);
        let plan = ledger.lookup(&first.token, "host", "thread", 11).unwrap();
        assert_eq!(plan.expires_at_ms, first.expires_at_ms);
        let hash = plan.plan_hash.to_owned();
        let kind = RequestKind::Approval;
        let outcome = RequestOutcome::Accept;
        ledger
            .claim(Claim {
                token: &first.token,
                environment: "host",
                thread_id: "thread",
                observed_plan_hash: &hash,
                now_ms: 11,
                approval: approval("thread", "request", &kind, &outcome),
            })
            .unwrap();
        ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        assert_eq!(
            ledger
                .execution_state(&first.token, "host", "thread", "request")
                .unwrap(),
            ExecutionState::Executing
        );
        assert_eq!(
            ledger.claim(Claim {
                token: &first.token,
                environment: "host",
                thread_id: "thread",
                observed_plan_hash: &hash,
                now_ms: 12,
                approval: approval("thread", "request", &kind, &outcome)
            }),
            Err(CONSENT_STALE)
        );
        let results = vec![ItemResult {
            item_id: "a".into(),
            outcome: ItemOutcome::Deleted,
            reason: "done".into(),
            measured_bytes: Some(7),
            recoverable_bytes: Some(7),
        }];
        let snapshot = ledger.clone();
        let mut invalid = results.clone();
        invalid[0].reason = "x".repeat(257);
        assert_eq!(
            ledger.finish_with_results(&first.token, "host", "thread", "request", invalid),
            Err(CONSENT_STALE)
        );
        assert_eq!(ledger, snapshot);
        ledger
            .finish_with_results(&first.token, "host", "thread", "request", results.clone())
            .unwrap();
        ledger.prune_expired(10 + CONSENT_TTL_MS);
        ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        assert_eq!(
            ledger
                .execution_state(&first.token, "host", "thread", "request")
                .unwrap(),
            ExecutionState::Finished(&results)
        );
        assert_eq!(
            ledger.execution_state(&first.token, "other", "thread", "request"),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.finish_with_results(&first.token, "host", "thread", "request", results),
            Err(CONSENT_STALE)
        );
    }
    #[test]
    fn storage_approval_reclaims_completed_capacity_after_retry_window() {
        let plan = [item("a", "/a")];
        let mut ledger = ConsentLedger::default();
        let kind = RequestKind::Approval;
        let yes = RequestOutcome::Accept;
        let hash = plan_hash("host", &plan).unwrap();
        for i in 0..300 {
            let now = i * (CONSENT_TTL_MS + RESULT_RETENTION_MS);
            let id = format!("request-{i}");
            let client = format!("client-{i}");
            let ticket = ledger
                .issue_idempotent(IdempotentIssue {
                    environment: "host",
                    thread_id: "thread",
                    client_request_id: &client,
                    request_id: &id,
                    items: &plan,
                    now_ms: now,
                })
                .unwrap();
            ledger
                .claim(Claim {
                    token: &ticket.token,
                    environment: "host",
                    thread_id: "thread",
                    observed_plan_hash: &hash,
                    now_ms: now,
                    approval: approval("thread", &id, &kind, &yes),
                })
                .unwrap();
            ledger
                .finish_with_results(
                    &ticket.token,
                    "host",
                    "thread",
                    &id,
                    vec![ItemResult {
                        item_id: "a".into(),
                        outcome: ItemOutcome::Deleted,
                        reason: "done".into(),
                        measured_bytes: Some(7),
                        recoverable_bytes: Some(7),
                    }],
                )
                .unwrap();
        }
        assert_eq!(ledger.records.len(), 1);
    }
    #[test]
    fn storage_approval_expired_key_cannot_reissue_during_retry_window() {
        let plan = [item("a", "/a")];
        let other = [item("b", "/b")];
        let mut ledger = ConsentLedger::default();
        let issue = |items, now_ms| IdempotentIssue {
            environment: "host",
            thread_id: "thread",
            client_request_id: "client",
            request_id: "request",
            items,
            now_ms,
        };
        ledger.issue_idempotent(issue(&plan, 0)).unwrap();
        ledger.prune_expired(CONSENT_TTL_MS);
        assert_eq!(
            ledger.issue_idempotent(issue(&plan, CONSENT_TTL_MS)),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.issue_idempotent(issue(&other, CONSENT_TTL_MS)),
            Err(CONSENT_STALE)
        );
        ledger.prune_expired(CONSENT_TTL_MS + RESULT_RETENTION_MS);
        assert!(ledger.records.is_empty());
    }
    #[test]
    fn storage_approval_token_lookup_enforces_scope_and_retention() {
        let plan = [item("a", "/a")];
        let mut ledger = ConsentLedger::default();
        let token = ledger
            .issue("host", "thread", "request", &plan, 10)
            .unwrap();
        let view = ledger.lookup_token(&token, "host", None, 11).unwrap();
        assert_eq!(view.thread_id, "thread");
        assert_eq!(view.request_id, "request");
        assert_eq!(view.items, &plan);
        assert_eq!(view.expires_at_ms, 10 + CONSENT_TTL_MS);
        assert_eq!(view.state, ExecutionState::Issued);
        assert_eq!(
            ledger.lookup_token(&token, "other", None, 11),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.lookup_token(&token, "host", Some("other"), 11),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.lookup_token(&token, "host", None, 10 + CONSENT_TTL_MS),
            Err(CONSENT_STALE)
        );
        let kind = RequestKind::Approval;
        let yes = RequestOutcome::Accept;
        let hash = plan_hash("host", &plan).unwrap();
        ledger
            .claim(Claim {
                token: &token,
                environment: "host",
                thread_id: "thread",
                observed_plan_hash: &hash,
                now_ms: 11,
                approval: approval("thread", "request", &kind, &yes),
            })
            .unwrap();
        ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        assert_eq!(
            ledger
                .lookup_token(
                    &token,
                    "host",
                    Some("thread"),
                    10 + CONSENT_TTL_MS + RESULT_RETENTION_MS
                )
                .unwrap()
                .state,
            ExecutionState::Executing
        );
        let mut tampered = ledger.clone();
        tampered.records[0].items[0].bytes += 1;
        assert_eq!(
            tampered.lookup_token(&token, "host", None, 12),
            Err(CONSENT_STALE)
        );
        ledger
            .finish_with_results(
                &token,
                "host",
                "thread",
                "request",
                vec![ItemResult {
                    item_id: "a".into(),
                    outcome: ItemOutcome::Deleted,
                    reason: "done".into(),
                    measured_bytes: Some(7),
                    recoverable_bytes: Some(7),
                }],
            )
            .unwrap();
        let mut tampered = ledger.clone();
        tampered.records[0].items[0].bytes += 1;
        assert_eq!(
            tampered.lookup_token(&token, "host", None, 12),
            Err(CONSENT_STALE)
        );
        assert!(matches!(
            ledger
                .lookup_token(
                    &token,
                    "host",
                    None,
                    10 + CONSENT_TTL_MS + RESULT_RETENTION_MS - 1
                )
                .unwrap()
                .state,
            ExecutionState::Finished(_)
        ));
        assert_eq!(
            ledger.lookup_token(
                &token,
                "host",
                None,
                10 + CONSENT_TTL_MS + RESULT_RETENTION_MS
            ),
            Err(CONSENT_STALE)
        );
    }
    #[test]
    fn storage_approval_client_key_lookup_checks_scope_ambiguity_and_expiry() {
        let plan = [item("a", "/a")];
        let mut ledger = ConsentLedger::default();
        let issue = |environment, thread_id, request_id| IdempotentIssue {
            environment,
            thread_id,
            client_request_id: "client",
            request_id,
            items: &plan,
            now_ms: 10,
        };
        let receipt = ledger
            .issue_idempotent(issue("host", "thread", "request"))
            .unwrap();
        let found = ledger
            .lookup_by_client_key("host", "client", None, 11)
            .unwrap()
            .unwrap();
        assert_eq!(found.token, receipt.token);
        assert_eq!(found.plan.thread_id, "thread");
        assert_eq!(found.plan.request_id, "request");
        assert_eq!(found.plan.items, &plan);
        assert_eq!(
            ledger.lookup_by_client_key("other", "client", None, 11),
            Ok(None)
        );
        assert_eq!(
            ledger.lookup_by_client_key("host", "client", Some("other"), 11),
            Err(CONSENT_STALE)
        );
        assert_eq!(
            ledger.lookup_by_client_key("host", "client", None, 10 + CONSENT_TTL_MS),
            Err(CONSENT_STALE)
        );
        ledger
            .issue_idempotent(issue("host", "other-thread", "other-request"))
            .unwrap();
        assert_eq!(
            ledger.lookup_by_client_key("host", "client", Some("thread"), 11),
            Err(CONSENT_STALE)
        );
    }
    fn snapshot(id: &str, reference: &str) -> PlanItem {
        let mut item = item(id, "/repo");
        item.target = PlanTarget::Snapshot {
            repository_path: "/repo".into(),
            ref_name: reference.into(),
            sha: "a".repeat(40),
            owner_thread: "thread".into(),
        };
        item
    }

    #[test]
    fn storage_approval_legacy_hash_and_json_stay_unchanged() {
        let legacy = r#"{"item_id":"a","path":"/a","bytes":7,"mtime_hash":"abc"}"#;
        let plan: PlanItem = serde_json::from_str(legacy).unwrap();
        assert_eq!(plan.target, PlanTarget::Worktree);
        assert_eq!(serde_json::to_string(&plan).unwrap(), legacy);
        assert_eq!(
            plan_hash("host", std::slice::from_ref(&plan)).unwrap(),
            "2510cc1a2c70df699203fe7df31c594b94ef1b78dbc532280e910a087553dc73"
        );
        let mut ledger = ConsentLedger::default();
        let token = ledger
            .issue("host", "thread", "request", &[plan], 0)
            .unwrap();
        let persisted = serde_json::to_string(&ledger).unwrap();
        assert!(!persisted.contains("target"));
        let restored: ConsentLedger = serde_json::from_str(&persisted).unwrap();
        assert_eq!(
            restored
                .lookup(&token, "host", "thread", 1)
                .unwrap()
                .plan_hash,
            "2510cc1a2c70df699203fe7df31c594b94ef1b78dbc532280e910a087553dc73"
        );
    }

    #[test]
    fn storage_approval_snapshot_identity_and_invalid_plans() {
        let a = snapshot("a", "refs/goat/snapshots/thread/one");
        let b = snapshot("b", "refs/goat/snapshots/thread/two");
        let hash = plan_hash("host", &[a.clone(), b.clone()]).unwrap();
        assert_eq!(hash, plan_hash("host", &[b.clone(), a.clone()]).unwrap());
        assert!(
            plan_hash(
                "host",
                &[a.clone(), snapshot("c", "refs/goat/snapshots/thread/one")]
            )
            .is_err()
        );
        assert!(plan_hash("host", &[a.clone(), item("b", "/other")]).is_err());
        let baseline = plan_hash("host", std::slice::from_ref(&a)).unwrap();
        for changed in [
            snapshot("a", "refs/goat/snapshots/thread/two"),
            {
                let mut x = a.clone();
                if let PlanTarget::Snapshot { sha, .. } = &mut x.target {
                    *sha = "b".repeat(40);
                }
                x
            },
            {
                let mut x = a.clone();
                if let PlanTarget::Snapshot { owner_thread, .. } = &mut x.target {
                    *owner_thread = "other".into();
                }
                x
            },
            {
                let mut x = a.clone();
                x.path = "/other".into();
                if let PlanTarget::Snapshot {
                    repository_path, ..
                } = &mut x.target
                {
                    *repository_path = x.path.clone();
                }
                x
            },
        ] {
            assert_ne!(baseline, plan_hash("host", &[changed]).unwrap());
        }
        let mut invalid = a.clone();
        if let PlanTarget::Snapshot { sha, .. } = &mut invalid.target {
            *sha = "0".repeat(40);
        }
        assert!(plan_hash("host", &[invalid]).is_err());
        let mut invalid = a.clone();
        if let PlanTarget::Snapshot { ref_name, .. } = &mut invalid.target {
            *ref_name = "refs/goat/snapshots/../x".into();
        }
        assert!(plan_hash("host", &[invalid]).is_err());
        let mut invalid = a;
        if let PlanTarget::Snapshot {
            repository_path, ..
        } = &mut invalid.target
        {
            *repository_path = "/other".into();
        }
        assert!(plan_hash("host", &[invalid]).is_err());
    }
}
