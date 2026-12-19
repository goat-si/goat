//! Single-use confirmation challenge fence for destructive Git actions (`DiscardChanges`, `Stash`).

use std::collections::{BTreeMap, BTreeSet};

use crate::domains::git_write::types::{
    GitConfirmationChallenge, GitWriteAction, GitWriteDomainError,
};
use crate::domains::git_write::validation::{fnv1a_64, validate_repo_relative_path};

/// Validity window for a destructive confirmation challenge (`60 s`).
pub const CONFIRMATION_TTL_MS: u64 = 60_000;
/// Upper bound on concurrent outstanding confirmation challenges.
const MAX_PENDING_CONFIRMATIONS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingConfirmation {
    environment_id: String,
    repo_path: String,
    action: GitWriteAction,
    target_fingerprint: String,
    issued_at_ms: u64,
    expires_at_ms: u64,
}

/// Verification context required to consume a single-use destructive confirmation token.
pub(crate) struct ConsumeConfirmationRequest<'a> {
    pub(crate) environment_id: &'a str,
    pub(crate) repo_path: &'a str,
    pub(crate) action: GitWriteAction,
    pub(crate) expected_fp: &'a str,
    pub(crate) target_summary: &'a str,
    pub(crate) token: Option<&'a str>,
    pub(crate) now_ms: u64,
}

/// Deterministic, single-use confirmation token registry bound to `(environment_id, repo_path, action, targets)`.
#[derive(Debug, Clone, Default)]
pub(crate) struct ConfirmationFence {
    pending: BTreeMap<String, PendingConfirmation>,
    next_seq: u64,
}

impl ConfirmationFence {
    /// Invalidate every outstanding confirmation challenge (e.g. on repository switch).
    pub(crate) fn clear(&mut self) {
        self.pending.clear();
    }

    /// Mint a single-use token bound to `(environment_id, repo_path, action, canonical_target_fingerprint, ttl)`.
    pub(crate) fn issue(
        &mut self,
        environment_id: &str,
        repo_path: &str,
        action: GitWriteAction,
        targets: &[String],
        now_ms: u64,
    ) -> Result<GitConfirmationChallenge, GitWriteDomainError> {
        if !action.requires_confirmation() {
            return Err(GitWriteDomainError::InvalidConfirmationToken);
        }
        let (canonical_fp, summary) = match action {
            GitWriteAction::DiscardChanges => {
                if targets.is_empty() {
                    return Err(GitWriteDomainError::EmptySelection { action });
                }
                let mut sorted: BTreeSet<String> = BTreeSet::new();
                for path in targets {
                    validate_repo_relative_path(path)?;
                    sorted.insert(path.clone());
                }
                let joined = sorted.iter().cloned().collect::<Vec<_>>().join("\0");
                let summary = format!("discard {} file(s)", sorted.len());
                (format!("discard:{joined}"), summary)
            }
            GitWriteAction::Stash => {
                let include_untracked = targets.iter().any(|t| t == "include_untracked");
                let summary = if include_untracked {
                    "stash working tree + untracked files".to_owned()
                } else {
                    "stash working tree changes".to_owned()
                };
                (format!("stash:untracked={include_untracked}"), summary)
            }
            _ => return Err(GitWriteDomainError::InvalidConfirmationToken),
        };

        self.prune_expired(now_ms);
        if self.pending.len() >= MAX_PENDING_CONFIRMATIONS
            && let Some(oldest_key) = self.pending.keys().next().cloned()
        {
            self.pending.remove(&oldest_key);
        }
        self.next_seq = self.next_seq.saturating_add(1);
        let digest = fnv1a_64(&format!(
            "{}:{}:{}:{}:{}",
            environment_id, repo_path, self.next_seq, now_ms, canonical_fp
        ));
        let token = format!("gitc_{}_{:016x}", self.next_seq, digest);
        let expires_at_ms = now_ms.saturating_add(CONFIRMATION_TTL_MS);
        self.pending.insert(
            token.clone(),
            PendingConfirmation {
                environment_id: environment_id.to_owned(),
                repo_path: repo_path.to_owned(),
                action,
                target_fingerprint: canonical_fp,
                issued_at_ms: now_ms,
                expires_at_ms,
            },
        );
        Ok(GitConfirmationChallenge {
            token,
            action,
            target_summary: summary,
            issued_at_ms: now_ms,
            expires_at_ms,
        })
    }

    /// Verify and atomically consume a single-use token matching `(environment_id, repo_path, action, expected_fp)`.
    pub(crate) fn consume(
        &mut self,
        req: ConsumeConfirmationRequest<'_>,
    ) -> Result<(), GitWriteDomainError> {
        let Some(tok) = req.token.map(str::trim).filter(|t| !t.is_empty()) else {
            return Err(GitWriteDomainError::ConfirmationRequired {
                action: req.action,
                target: req.target_summary.to_owned(),
            });
        };
        let Some(pending) = self.pending.get(tok) else {
            return Err(GitWriteDomainError::InvalidConfirmationToken);
        };
        if req.now_ms < pending.issued_at_ms || req.now_ms > pending.expires_at_ms {
            self.pending.remove(tok);
            return Err(GitWriteDomainError::ConfirmationExpired);
        }
        if pending.environment_id != req.environment_id
            || pending.repo_path != req.repo_path
            || pending.action != req.action
            || pending.target_fingerprint != req.expected_fp
        {
            return Err(GitWriteDomainError::InvalidConfirmationToken);
        }
        self.pending.remove(tok);
        Ok(())
    }

    fn prune_expired(&mut self, now_ms: u64) {
        self.pending
            .retain(|_, pending| now_ms >= pending.issued_at_ms && now_ms <= pending.expires_at_ms);
    }
}
