//! Deterministic `PrStore` projecting PR list/detail, CI checks, review comments, watch state, and filters.

use std::collections::{BTreeMap, VecDeque};

use crate::domains::{DomainError, DomainKind};

use super::rollup::compute_check_rollup;
use super::{
    PrChange, PrChangeBatch, PrCheckRollup, PrCheckRun, PrDetail, PrDetailInput, PrFilter,
    PrMergeableState, PrReviewComment, PrSnapshot, PrSummary, PullRequestDomainError,
};

#[derive(Debug)]
struct QueuedPrChange {
    revision: u64,
    change: PrChange,
}

/// Pure, deterministic pull request domain store.
#[derive(Debug, Default)]
pub struct PrStore {
    prs: BTreeMap<String, PrDetail>,
    filter: PrFilter,
    revision: u64,
    delivered_revision: u64,
    pending: VecDeque<QueuedPrChange>,
}

impl PrStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or replace a pull request detail record and recompute its CI check rollup.
    pub fn upsert_pr(&mut self, input: PrDetailInput) -> Result<PrDetail, PullRequestDomainError> {
        validate_non_empty("pr_id", &input.pr_id)?;
        validate_non_empty("repo", &input.repo)?;
        validate_non_empty("head_sha", &input.head_sha)?;

        if let Some(existing) = self.prs.get(&input.pr_id) {
            if input.observed_seq < existing.summary.observed_seq {
                return Err(PullRequestDomainError::StaleObservation {
                    pr_id: input.pr_id,
                    current: existing.summary.observed_seq,
                    got: input.observed_seq,
                });
            }
            if input.observed_seq == existing.summary.observed_seq
                && input.head_sha != existing.summary.head_sha
            {
                return Err(PullRequestDomainError::StaleHeadSha { pr_id: input.pr_id });
            }
        }

        let watched = input.watched.unwrap_or_else(|| {
            self.prs
                .get(&input.pr_id)
                .is_some_and(|existing| existing.summary.watched)
        });

        let mut checks = input.checks;
        checks.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.check_id.cmp(&b.check_id))
        });
        let check_rollup = compute_check_rollup(&checks);

        let mut comments = input.review_comments;
        sort_comments(&mut comments);
        let (comment_count, unresolved_comment_count) = count_comments(&comments);

        let detail = PrDetail {
            summary: PrSummary {
                pr_id: input.pr_id.clone(),
                repo: input.repo.clone(),
                number: input.number,
                title: input.title,
                author: input.author,
                state: input.state,
                mergeable: input.mergeable,
                head_ref: input.head_ref,
                base_ref: input.base_ref,
                head_sha: input.head_sha,
                observed_seq: input.observed_seq,
                watched,
                check_rollup,
                comment_count,
                unresolved_comment_count,
                updated_at_ms: input.updated_at_ms,
            },
            body: input.body,
            url: input.url,
            checks,
            review_comments: comments,
        };

        self.prs.insert(input.pr_id.clone(), detail.clone());
        self.push_change(PrChange::PrUpserted {
            pr_id: input.pr_id,
            repo: input.repo,
            state: detail.summary.state,
            mergeable: detail.summary.mergeable,
            rollup_state: detail.summary.check_rollup.state,
        });
        Ok(detail)
    }

    /// Replace CI checks for `pr_id`, strictly requiring `expected_head_sha` to match current head.
    pub fn upsert_checks(
        &mut self,
        pr_id: &str,
        expected_head_sha: &str,
        mut checks: Vec<PrCheckRun>,
    ) -> Result<PrCheckRollup, PullRequestDomainError> {
        validate_non_empty("expected_head_sha", expected_head_sha)?;
        let pr = self.pr_mut(pr_id)?;
        if pr.summary.head_sha != expected_head_sha {
            return Err(PullRequestDomainError::StaleHeadSha {
                pr_id: pr_id.to_owned(),
            });
        }

        checks.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.check_id.cmp(&b.check_id))
        });
        let rollup = compute_check_rollup(&checks);
        let head_sha = pr.summary.head_sha.clone();
        pr.checks = checks;
        pr.summary.check_rollup = rollup;

        self.push_change(PrChange::ChecksUpdated {
            pr_id: pr_id.to_owned(),
            head_sha,
            rollup,
        });
        Ok(rollup)
    }

    /// Replace review comments for `pr_id`, maintaining deterministic ordering and counts.
    pub fn upsert_review_comments(
        &mut self,
        pr_id: &str,
        mut comments: Vec<PrReviewComment>,
    ) -> Result<u32, PullRequestDomainError> {
        let pr = self.pr_mut(pr_id)?;
        sort_comments(&mut comments);
        let (comment_count, unresolved_count) = count_comments(&comments);
        pr.review_comments = comments;
        pr.summary.comment_count = comment_count;
        pr.summary.unresolved_comment_count = unresolved_count;

        self.push_change(PrChange::CommentsUpdated {
            pr_id: pr_id.to_owned(),
            comment_count,
            unresolved_count,
        });
        Ok(comment_count)
    }

    /// Update mergeable/conflict state for `pr_id` after verifying the head SHA matches.
    pub fn set_mergeable_state(
        &mut self,
        pr_id: &str,
        expected_head_sha: &str,
        mergeable: PrMergeableState,
    ) -> Result<(), PullRequestDomainError> {
        let pr = self.pr_mut(pr_id)?;
        if pr.summary.head_sha != expected_head_sha {
            return Err(PullRequestDomainError::StaleHeadSha {
                pr_id: pr_id.to_owned(),
            });
        }
        if pr.summary.mergeable == mergeable {
            return Ok(());
        }
        pr.summary.mergeable = mergeable;
        let head_sha = pr.summary.head_sha.clone();

        self.push_change(PrChange::MergeableChanged {
            pr_id: pr_id.to_owned(),
            head_sha,
            mergeable,
        });
        Ok(())
    }

    /// Update watch state for `pr_id`. Returns the resulting watch state.
    pub fn set_watched(
        &mut self,
        pr_id: &str,
        watched: bool,
    ) -> Result<bool, PullRequestDomainError> {
        let pr = self.pr_mut(pr_id)?;
        if pr.summary.watched == watched {
            return Ok(watched);
        }
        pr.summary.watched = watched;
        self.push_change(PrChange::WatchChanged {
            pr_id: pr_id.to_owned(),
            watched,
        });
        Ok(watched)
    }

    /// Remove a pull request from the store.
    pub fn remove_pr(&mut self, pr_id: &str) -> bool {
        if self.prs.remove(pr_id).is_none() {
            return false;
        }
        self.push_change(PrChange::PrRemoved {
            pr_id: pr_id.to_owned(),
        });
        true
    }

    /// Update the store's active list filter and return the matching summaries.
    pub fn set_filter(&mut self, filter: PrFilter) -> Vec<PrSummary> {
        if self.filter != filter {
            self.filter = filter;
            self.push_change(PrChange::FilterChanged);
        }
        self.filtered_list(&self.filter)
    }

    /// Project summaries matching `filter`, ordered newest-first with deterministic `pr_id` tie-break.
    pub fn filtered_list(&self, filter: &PrFilter) -> Vec<PrSummary> {
        let repo_filter = filter
            .repo
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let query = filter
            .search_query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);

        let mut out: Vec<PrSummary> = self
            .prs
            .values()
            .filter(|pr| {
                let s = &pr.summary;
                if let Some(state) = filter.state
                    && s.state != state
                {
                    return false;
                }
                if filter.watched_only && !s.watched {
                    return false;
                }
                if let Some(ref repo) = repo_filter
                    && s.repo.to_ascii_lowercase() != *repo
                {
                    return false;
                }
                if let Some(ref q) = query {
                    let num = format!("#{}", s.number);
                    let matches = s.title.to_ascii_lowercase().contains(q)
                        || s.repo.to_ascii_lowercase().contains(q)
                        || s.author.to_ascii_lowercase().contains(q)
                        || s.head_ref.to_ascii_lowercase().contains(q)
                        || num.contains(q);
                    if !matches {
                        return false;
                    }
                }
                true
            })
            .map(|pr| pr.summary.clone())
            .collect();

        out.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.pr_id.cmp(&b.pr_id))
        });
        out
    }

    /// Fetch full detail for `pr_id`.
    pub fn detail(&self, pr_id: &str) -> Result<PrDetail, PullRequestDomainError> {
        self.prs
            .get(pr_id)
            .cloned()
            .ok_or_else(|| PullRequestDomainError::NotFound {
                pr_id: pr_id.to_owned(),
            })
    }

    /// Complete snapshot respecting the active filter.
    pub fn snapshot(&self) -> PrSnapshot {
        let watched_count = self.prs.values().filter(|p| p.summary.watched).count() as u32;
        PrSnapshot {
            revision: self.revision,
            filter: self.filter.clone(),
            total_count: self.prs.len() as u32,
            watched_count,
            items: self.filtered_list(&self.filter),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.pending.len() as u64
    }

    /// Drain queued changes within `byte_budget`.
    pub fn drain_changes(&mut self, byte_budget: u64) -> PrChangeBatch {
        let from_revision = self.delivered_revision;
        let mut changes = Vec::new();
        let mut used: u64 = 0;
        let mut last_rev = from_revision;

        while let Some(front) = self.pending.front() {
            let cost = front.change.byte_cost();
            if !changes.is_empty() && used.saturating_add(cost) > byte_budget {
                break;
            }
            if let Some(popped) = self.pending.pop_front() {
                used = used.saturating_add(cost);
                last_rev = popped.revision;
                changes.push(popped.change);
            }
        }

        let revision = if self.pending.is_empty() {
            self.revision
        } else {
            last_rev
        };
        self.delivered_revision = revision;

        PrChangeBatch {
            from_revision,
            revision,
            changes,
            has_more: !self.pending.is_empty(),
        }
    }

    fn pr_mut(&mut self, pr_id: &str) -> Result<&mut PrDetail, PullRequestDomainError> {
        self.prs
            .get_mut(pr_id)
            .ok_or_else(|| PullRequestDomainError::NotFound {
                pr_id: pr_id.to_owned(),
            })
    }

    fn push_change(&mut self, change: PrChange) {
        self.revision = self.revision.saturating_add(1);
        self.pending.push_back(QueuedPrChange {
            revision: self.revision,
            change,
        });
    }
}

fn validate_non_empty(field: &str, value: &str) -> Result<(), PullRequestDomainError> {
    if value.trim().is_empty() {
        return Err(PullRequestDomainError::Domain(DomainError::InvalidInput {
            domain: DomainKind::Prs,
            field: field.to_owned(),
            reason: "must not be empty".into(),
        }));
    }
    Ok(())
}

fn sort_comments(comments: &mut [PrReviewComment]) {
    comments.sort_by(|a, b| {
        a.created_at_ms
            .cmp(&b.created_at_ms)
            .then_with(|| a.comment_id.cmp(&b.comment_id))
    });
}

fn count_comments(comments: &[PrReviewComment]) -> (u32, u32) {
    let total = comments.len() as u32;
    let unresolved = comments.iter().filter(|c| !c.resolved).count() as u32;
    (total, unresolved)
}
