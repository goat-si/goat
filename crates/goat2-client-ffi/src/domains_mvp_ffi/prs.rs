//! UniFFI handle for `goat2_client_core::domains::prs`.

use std::sync::Arc;

use goat2_client_core::domains::prs::PrStore;

use super::prs_types::{
    FfiPrChangeBatch, FfiPrCheckRollup, FfiPrCheckRun, FfiPrDetail, FfiPrDetailInput, FfiPrFilter,
    FfiPrMergeableState, FfiPrReviewComment, FfiPrSnapshot, FfiPrSummary,
};
use super::wake::{GuardedStore, MvpChangeListener, MvpDomainError, MvpDomainKind, WakeableStore};

impl WakeableStore for PrStore {
    fn revision(&self) -> u64 {
        self.revision()
    }

    fn pending_changes(&self) -> u64 {
        self.pending_changes()
    }
}

/// Panic-contained, lock-safe UniFFI handle wrapping [`PrStore`].
#[derive(uniffi::Object)]
pub struct PrStoreHandle {
    inner: GuardedStore<PrStore>,
}

#[uniffi::export]
impl PrStoreHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: GuardedStore::new(MvpDomainKind::Prs, PrStore::new()),
        })
    }

    pub fn upsert_pr(&self, input: FfiPrDetailInput) -> Result<FfiPrDetail, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .upsert_pr(input.into())
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn upsert_checks(
        &self,
        pr_id: String,
        expected_head_sha: Option<String>,
        checks: Vec<FfiPrCheckRun>,
    ) -> Result<FfiPrCheckRollup, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .upsert_checks(
                    &pr_id,
                    expected_head_sha.as_deref(),
                    checks.into_iter().map(Into::into).collect(),
                )
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn upsert_review_comments(
        &self,
        pr_id: String,
        comments: Vec<FfiPrReviewComment>,
    ) -> Result<u32, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .upsert_review_comments(&pr_id, comments.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    pub fn set_mergeable_state(
        &self,
        pr_id: String,
        expected_head_sha: String,
        mergeable: FfiPrMergeableState,
    ) -> Result<(), MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .set_mergeable_state(&pr_id, &expected_head_sha, mergeable.into())
                .map_err(Into::into)
        })
    }

    pub fn set_watched(&self, pr_id: String, watched: bool) -> Result<bool, MvpDomainError> {
        self.inner
            .mutate(|store| store.set_watched(&pr_id, watched).map_err(Into::into))
    }

    pub fn remove_pr(&self, pr_id: String) -> Result<bool, MvpDomainError> {
        self.inner.mutate(|store| Ok(store.remove_pr(&pr_id)))
    }

    pub fn set_filter(&self, filter: FfiPrFilter) -> Result<Vec<FfiPrSummary>, MvpDomainError> {
        self.inner.mutate(|store| {
            Ok(store
                .set_filter(filter.into())
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn filtered_list(&self, filter: FfiPrFilter) -> Result<Vec<FfiPrSummary>, MvpDomainError> {
        self.inner.read(|store| {
            Ok(store
                .filtered_list(&filter.into())
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn detail(&self, pr_id: String) -> Result<FfiPrDetail, MvpDomainError> {
        self.inner
            .read(|store| store.detail(&pr_id).map(Into::into).map_err(Into::into))
    }

    pub fn snapshot(&self) -> Result<FfiPrSnapshot, MvpDomainError> {
        self.inner.read(|store| Ok(store.snapshot().into()))
    }

    pub fn revision(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.revision()))
    }

    pub fn pending_changes(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.pending_changes()))
    }

    pub fn drain_changes(&self, byte_budget: u64) -> Result<FfiPrChangeBatch, MvpDomainError> {
        self.inner.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn subscribe(&self, listener: Arc<dyn MvpChangeListener>) -> Result<u64, MvpDomainError> {
        self.inner.subscribe(listener)
    }

    pub fn unsubscribe(&self, listener_id: u64) -> bool {
        self.inner.unsubscribe(listener_id)
    }

    pub fn listener_failures(&self) -> u64 {
        self.inner.listener_failures()
    }
}
