//! [`ArtifactStore`] with an offline copy behind it: writes go through to a key-value store, reads fall back to it.
//!
//! - A write that the store refuses never fails the live view. It is counted, and what must not be lost (a new list, a
//!   delete, a clear) is written again on the next call. Only an explicit remove or clear reports the error.
//! - Memory decides what exists. A stored row of an artifact that memory does not list is never returned.
//! - Filling memory from the store does not change the epoch, because nothing was invalidated.

use std::collections::BTreeMap;

use serde::Serialize;

use super::cache_rows::{
    ArtifactCacheBatch, ArtifactCacheKv, EnvironmentRows, Keys, Saved, TextRef,
};
use super::export_and_validate::validate_artifact_id;
use super::store::{ArtifactStore, same_versions};
use super::types::{
    ARTIFACT_ENVELOPE_SCHEMA_VERSION, ArtifactApplyOutcome, ArtifactCacheLimits,
    ArtifactChangedEvent, ArtifactDetail, ArtifactListFilter, ArtifactRecord, ArtifactStoreError,
};

/// How long a reply that was on its way when its artifact was deleted is still ignored. Requests end before this.
const LATE_REPLY_MS: i64 = 60_000;

/// Where a read found its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactCacheTier {
    Memory,
    Persistent,
    Miss,
}

/// One read through both tiers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCacheRead<T> {
    pub schema_version: i32,
    pub environment_id: String,
    pub epoch: i64,
    pub tier: ArtifactCacheTier,
    /// When the computer last sent this value.
    pub saved_at_ms: Option<i64>,
    /// The artifact has changed since this copy was saved. Show it only while the computer cannot be reached.
    pub stale: bool,
    pub value: Option<T>,
}

/// State of one environment's offline copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCacheStatus {
    pub schema_version: i32,
    pub environment_id: String,
    pub attached: bool,
    /// The stored list was read, so memory and store can be merged.
    pub hydrated: bool,
    pub retired: bool,
    /// Rows that should be gone may still be on disk.
    pub delete_pending: bool,
    /// Store operations that failed, for all environments.
    pub failures: i64,
    pub last_failure: Option<String>,
}

/// How a delete became known. It decides what makes the artifact exist again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Removal {
    /// The computer said so. Only an event or time ends it.
    Event,
    /// The app forgot it, also to clear a whole environment. An empty complete list ends it too.
    Call,
    /// A complete list left it out. The list may have been older than the artifact, so any list ends it.
    List,
}

#[derive(Debug, Default)]
struct Sync {
    hydrated: bool,
    /// The host was removed. Late replies are dropped until it is added again.
    retired: bool,
    /// Every stored row must go before anything else happens.
    clear_pending: bool,
    list_dirty: bool,
    prune_dirty: bool,
    /// A complete list was applied, so memory knows every artifact and stored extras are deleted ones.
    complete: bool,
    /// The list came from the computer in this process.
    live: bool,
    list_saved_at_ms: Option<i64>,
    /// Latest time a caller gave, for the calls that carry none.
    clock_ms: i64,
    /// Deleted artifacts, with the time their late replies started to be watched for.
    removed: BTreeMap<String, (Removal, Option<i64>)>,
}

impl Sync {
    /// True when `artifact_id` was deleted so recently that this reply must have started before.
    fn is_late(&mut self, artifact_id: &str, now_ms: i64) -> bool {
        let Some((_, since)) = self.removed.get_mut(artifact_id) else {
            return false;
        };
        let late = now_ms.saturating_sub(*since.get_or_insert(now_ms)) < LATE_REPLY_MS;
        if !late {
            self.removed.remove(artifact_id);
        }
        late
    }

    fn cleared(&mut self) {
        *self = Self {
            hydrated: true,
            retired: self.retired,
            clock_ms: self.clock_ms,
            ..Self::default()
        };
    }
}

/// Artifact store with an optional offline copy.
#[derive(Debug)]
pub struct PersistentArtifactStore<K> {
    store: ArtifactStore,
    kv: Option<K>,
    environments: BTreeMap<String, Sync>,
    failures: i64,
    last_failure: Option<String>,
}

impl<K> Default for PersistentArtifactStore<K> {
    /// Default limits and no offline copy.
    fn default() -> Self {
        Self {
            store: ArtifactStore::new(),
            kv: None,
            environments: BTreeMap::new(),
            failures: 0,
            last_failure: None,
        }
    }
}

impl<K: ArtifactCacheKv> PersistentArtifactStore<K> {
    pub fn new(limits: ArtifactCacheLimits, kv: Option<K>) -> Result<Self, ArtifactStoreError> {
        Ok(Self {
            store: ArtifactStore::with_limits(limits)?,
            kv,
            ..Self::default()
        })
    }

    /// The memory tier, for projections and frames.
    pub fn memory(&self) -> &ArtifactStore {
        &self.store
    }

    pub fn memory_mut(&mut self) -> &mut ArtifactStore {
        &mut self.store
    }

    /// Puts `kv` behind the store. What memory learned before, including deletes and clears, is applied to it on the
    /// next call for each environment.
    pub fn attach(&mut self, kv: K) {
        self.kv = Some(kv);
        for sync in self.environments.values_mut() {
            sync.hydrated = false;
            sync.list_dirty = true;
            sync.prune_dirty = sync.prune_dirty || !sync.removed.is_empty();
        }
    }

    fn sync(&mut self, environment_id: &str) -> &mut Sync {
        self.environments
            .entry(environment_id.to_owned())
            .or_default()
    }

    fn sync_at(&mut self, environment_id: &str, now_ms: i64) -> &mut Sync {
        let sync = self.sync(environment_id);
        sync.clock_ms = now_ms;
        sync
    }

    fn is_retired(&self, environment_id: &str) -> bool {
        self.environments
            .get(environment_id)
            .is_some_and(|sync| sync.retired)
    }

    fn failed(&mut self, error: &ArtifactStoreError) {
        self.failures = self.failures.saturating_add(1);
        self.last_failure = Some(error.to_string());
    }

    fn rows<'a>(
        kv: &'a K,
        limits: ArtifactCacheLimits,
        environment_id: &str,
        now_ms: i64,
    ) -> EnvironmentRows<'a, K> {
        EnvironmentRows {
            kv,
            keys: Keys::new(environment_id),
            limits,
            now_ms,
        }
    }

    /// Reads the stored list once, then writes what is still owed. Afterwards memory lists every known artifact.
    fn settle(&mut self, environment_id: &str) -> Result<(), ArtifactStoreError> {
        let limits = self.store.limits();
        let Some(kv) = &self.kv else {
            return Ok(());
        };
        let sync = self
            .environments
            .entry(environment_id.to_owned())
            .or_default();
        let rows = Self::rows(kv, limits, environment_id, sync.clock_ms);
        if sync.clear_pending {
            rows.clear()?;
            sync.clear_pending = false;
            sync.hydrated = true;
            sync.list_dirty = true;
        }
        if sync.retired {
            return Ok(());
        }
        if !sync.hydrated {
            let list = rows.list()?;
            let mut details = Vec::new();
            for id in rows.detail_ids()? {
                details.extend(rows.detail(&id)?);
            }
            let list_saved_at_ms = list.as_ref().map(|saved| saved.saved_at_ms);
            if sync.clock_ms == 0 {
                let saved = details.iter().map(|saved| saved.saved_at_ms);
                sync.clock_ms = saved.chain(list_saved_at_ms).max().unwrap_or(0);
            }
            // A detail opened from a link may belong to no stored list.
            let records = list
                .into_iter()
                .flat_map(|saved| saved.value)
                .chain(details.into_iter().map(|saved| saved.value.artifact));
            for record in records {
                if self
                    .store
                    .get_record(environment_id, &record.artifact_id)
                    .is_some()
                {
                    continue;
                }
                if sync.complete || sync.removed.contains_key(&record.artifact_id) {
                    sync.prune_dirty = true;
                } else {
                    self.store.restore_record(environment_id, record);
                }
            }
            sync.list_saved_at_ms = sync.list_saved_at_ms.or(list_saved_at_ms);
            sync.hydrated = true;
        }
        if !sync.list_dirty && !sync.prune_dirty {
            return Ok(());
        }
        let records = self.store.records(environment_id);
        let rows = Self::rows(kv, limits, environment_id, sync.clock_ms);
        let mut batch = ArtifactCacheBatch::default();
        let has_list = sync.complete || !records.is_empty();
        if (sync.list_dirty && has_list) || sync.prune_dirty {
            rows.put_list(
                &mut batch,
                &Saved {
                    value: records.clone(),
                    saved_at_ms: *sync.list_saved_at_ms.get_or_insert(sync.clock_ms),
                },
            )?;
        }
        if sync.prune_dirty {
            batch.essential = true;
            rows.prune(&mut batch, |id| {
                records
                    .binary_search_by(|record| record.artifact_id.as_str().cmp(id))
                    .is_ok()
            })?;
        }
        rows.commit(batch)?;
        sync.list_dirty = false;
        sync.prune_dirty = false;
        Ok(())
    }

    /// Settles without failing the caller. False when the store cannot be used now.
    fn settled(&mut self, environment_id: &str) -> bool {
        match self.settle(environment_id) {
            Ok(()) => self.kv.is_some() && !self.is_retired(environment_id),
            Err(error) => {
                self.failed(&error);
                false
            }
        }
    }

    /// Runs one store operation and counts its failure.
    fn with_rows<T>(
        &mut self,
        environment_id: &str,
        now_ms: i64,
        run: impl FnOnce(&EnvironmentRows<'_, K>, &ArtifactStore) -> Result<T, ArtifactStoreError>,
    ) -> Option<T> {
        let result = run(
            &Self::rows(
                self.kv.as_ref()?,
                self.store.limits(),
                environment_id,
                now_ms,
            ),
            &self.store,
        );
        result.map_err(|error| self.failed(&error)).ok()
    }

    pub fn apply_changed_event(
        &mut self,
        environment_id: &str,
        event_json: &str,
        now_ms: i64,
    ) -> Result<ArtifactApplyOutcome, ArtifactStoreError> {
        let event: ArtifactChangedEvent = ArtifactStore::parse_changed_event(event_json)?;
        let environment_id = environment_id.trim();
        if self.is_retired(environment_id) {
            return Ok(ArtifactApplyOutcome {
                environment_id: environment_id.to_owned(),
                artifact_id: event.artifact.artifact_id,
                epoch: self.store.epoch_for_environment(environment_id),
                deleted: event.deleted,
                detail_invalidated: false,
                texts_evicted: 0,
            });
        }
        // Read the stored list first, or this one record would replace it.
        self.sync_at(environment_id, now_ms);
        self.settled(environment_id);
        let outcome = self
            .store
            .apply_artifact_changed_event(environment_id, event, now_ms)?;
        let sync = self.sync(environment_id);
        if outcome.deleted {
            sync.removed
                .insert(outcome.artifact_id.clone(), (Removal::Event, Some(now_ms)));
            sync.prune_dirty = true;
        } else {
            // Events arrive in order, so the artifact exists again.
            sync.removed.remove(&outcome.artifact_id);
            sync.list_dirty = true;
        }
        self.settled(environment_id);
        Ok(outcome)
    }

    pub fn apply_list_snapshot(
        &mut self,
        environment_id: &str,
        mut records: Vec<ArtifactRecord>,
        complete: bool,
        now_ms: i64,
    ) -> Result<i64, ArtifactStoreError> {
        let environment_id = environment_id.trim();
        if self.is_retired(environment_id) {
            return Ok(self.store.epoch_for_environment(environment_id));
        }
        let sync = self.sync_at(environment_id, now_ms);
        if complete && records.is_empty() {
            sync.removed
                .retain(|_, (removal, _)| *removal != Removal::Call);
        }
        records.retain(|record| {
            let id = &record.artifact_id;
            if matches!(sync.removed.get(id), Some((Removal::List, _))) {
                sync.removed.remove(id);
            }
            !sync.is_late(id, now_ms)
        });
        self.settled(environment_id);
        let known = self.store.records(environment_id).into_iter();
        let known: Vec<String> = known.map(|record| record.artifact_id.clone()).collect();
        let epoch = self
            .store
            .apply_list_snapshot(environment_id, records, complete, now_ms)?;
        let sync = self
            .environments
            .entry(environment_id.to_owned())
            .or_default();
        sync.live = true;
        sync.list_saved_at_ms = Some(now_ms);
        sync.list_dirty = true;
        if complete {
            sync.complete = true;
            sync.prune_dirty = true;
            let store = &self.store;
            let gone = known
                .into_iter()
                .filter(|id| store.get_record(environment_id, id).is_none());
            sync.removed
                .extend(gone.map(|id| (id, (Removal::List, Some(now_ms)))));
        }
        self.settled(environment_id);
        Ok(epoch)
    }

    pub fn apply_detail_snapshot(
        &mut self,
        environment_id: &str,
        detail: ArtifactDetail,
        now_ms: i64,
    ) -> Result<i64, ArtifactStoreError> {
        let environment_id = environment_id.trim();
        let artifact_id = detail.artifact.artifact_id.clone();
        if self.is_retired(environment_id)
            || self
                .sync_at(environment_id, now_ms)
                .is_late(&artifact_id, now_ms)
        {
            return Ok(self.store.epoch_for_environment(environment_id));
        }
        self.settled(environment_id);
        let epoch = self
            .store
            .apply_detail_snapshot(environment_id, detail, now_ms)?;
        self.sync(environment_id).list_dirty = true;
        if self.settled(environment_id) {
            self.with_rows(environment_id, now_ms, |rows, store| {
                let mut batch = ArtifactCacheBatch::default();
                if let Some(detail) = store.get_detail(environment_id, &artifact_id) {
                    rows.put_detail(&mut batch, detail)?;
                }
                rows.commit(batch)
            });
        }
        Ok(epoch)
    }

    /// Caches one version's text. The offline copy is kept only for an artifact that is listed.
    pub fn put_text(
        &mut self,
        environment_id: &str,
        artifact_id: &str,
        version_id: &str,
        content_sha256: &str,
        text: String,
        now_ms: i64,
    ) -> Result<bool, ArtifactStoreError> {
        let environment_id = environment_id.trim();
        if self.is_retired(environment_id)
            || self
                .sync_at(environment_id, now_ms)
                .is_late(artifact_id, now_ms)
        {
            return Ok(false);
        }
        if !self.store.put_text(
            environment_id,
            artifact_id,
            version_id,
            content_sha256,
            text.clone(),
            now_ms,
        )? {
            return Ok(false);
        }
        if self.settled(environment_id)
            && self.store.get_record(environment_id, artifact_id).is_some()
        {
            let key = TextRef {
                artifact_id,
                version_id: version_id.trim(),
                content_sha256: content_sha256.trim(),
            };
            self.with_rows(environment_id, now_ms, |rows, _| {
                let mut batch = ArtifactCacheBatch::default();
                rows.put_text(&mut batch, key, &text)?;
                rows.commit(batch)
            });
        }
        Ok(true)
    }

    fn found<T>(
        &self,
        environment_id: &str,
        tier: ArtifactCacheTier,
        saved_at_ms: Option<i64>,
        value: Option<T>,
    ) -> ArtifactCacheRead<T> {
        ArtifactCacheRead {
            schema_version: ARTIFACT_ENVELOPE_SCHEMA_VERSION,
            environment_id: environment_id.to_owned(),
            epoch: self.store.epoch_for_environment(environment_id),
            tier,
            saved_at_ms,
            stale: false,
            value,
        }
    }

    fn miss<T>(&self, environment_id: &str) -> ArtifactCacheRead<T> {
        self.found(environment_id, ArtifactCacheTier::Miss, None, None)
    }

    /// The known list, pinned first. `tier` is `persistent` until the computer sent a list in this process.
    pub fn read_list(
        &mut self,
        environment_id: &str,
        now_ms: i64,
    ) -> ArtifactCacheRead<Vec<ArtifactRecord>> {
        let environment_id = environment_id.trim();
        self.sync_at(environment_id, now_ms);
        self.settled(environment_id);
        let sync = self.sync(environment_id);
        let (live, saved_at_ms) = (sync.live, sync.list_saved_at_ms);
        let records = self
            .store
            .project_list(environment_id, &ArtifactListFilter::default())
            .ordered;
        if records.is_empty() && saved_at_ms.is_none() {
            return self.miss(environment_id);
        }
        let tier = if live {
            ArtifactCacheTier::Memory
        } else {
            ArtifactCacheTier::Persistent
        };
        self.found(environment_id, tier, saved_at_ms, Some(records))
    }

    pub fn read_detail(
        &mut self,
        environment_id: &str,
        artifact_id: &str,
        now_ms: i64,
    ) -> ArtifactCacheRead<ArtifactDetail> {
        let environment_id = environment_id.trim();
        self.sync_at(environment_id, now_ms);
        if let Some((detail, saved_at_ms)) = self.store.saved_detail(environment_id, artifact_id) {
            let detail = detail.clone();
            return self.found(
                environment_id,
                ArtifactCacheTier::Memory,
                Some(saved_at_ms),
                Some(detail),
            );
        }
        if !self.settled(environment_id) {
            return self.miss(environment_id);
        }
        let Some(record) = self.store.get_record(environment_id, artifact_id).cloned() else {
            return self.miss(environment_id);
        };
        let Some(mut saved) = self
            .with_rows(environment_id, now_ms, |rows, _| rows.detail(artifact_id))
            .flatten()
        else {
            return self.miss(environment_id);
        };
        let stale = !same_versions(&saved.value.artifact, &record);
        if !stale {
            saved.value.artifact = record;
            self.store
                .restore_detail(environment_id, saved.value.clone(), saved.saved_at_ms);
        }
        ArtifactCacheRead {
            stale,
            ..self.found(
                environment_id,
                ArtifactCacheTier::Persistent,
                Some(saved.saved_at_ms),
                Some(saved.value),
            )
        }
    }

    pub fn read_text(
        &mut self,
        environment_id: &str,
        artifact_id: &str,
        version_id: &str,
        content_sha256: &str,
        now_ms: i64,
    ) -> ArtifactCacheRead<String> {
        let environment_id = environment_id.trim();
        self.sync_at(environment_id, now_ms);
        if let Some(cached) =
            self.store
                .get_text(environment_id, artifact_id, version_id, content_sha256)
        {
            return self.found(
                environment_id,
                ArtifactCacheTier::Memory,
                Some(cached.saved_at_ms),
                Some(cached.text),
            );
        }
        if !self.settled(environment_id)
            || self.store.get_record(environment_id, artifact_id).is_none()
        {
            return self.miss(environment_id);
        }
        let key = TextRef {
            artifact_id,
            version_id,
            content_sha256,
        };
        let Some(saved) = self
            .with_rows(environment_id, now_ms, |rows, _| rows.text(key))
            .flatten()
        else {
            return self.miss(environment_id);
        };
        // Both only keep the copy warm. The text was read either way.
        self.with_rows(environment_id, now_ms, |rows, _| {
            let mut batch = ArtifactCacheBatch::default();
            rows.touch_text(&mut batch, key)?;
            rows.commit(batch)
        });
        if let Err(error) = self.store.put_text(
            environment_id,
            artifact_id,
            version_id,
            content_sha256,
            saved.value.clone(),
            saved.saved_at_ms,
        ) {
            self.failed(&error);
        }
        self.found(
            environment_id,
            ArtifactCacheTier::Persistent,
            Some(saved.saved_at_ms),
            Some(saved.value),
        )
    }

    /// Forgets one artifact in both tiers. On an error memory has forgotten it, and the stored rows go on the next call.
    pub fn remove_artifact(
        &mut self,
        environment_id: &str,
        artifact_id: &str,
    ) -> Result<i64, ArtifactStoreError> {
        let environment_id = environment_id.trim();
        validate_artifact_id(artifact_id)?;
        let read = self.settle(environment_id);
        let epoch = self.store.remove_artifact(environment_id, artifact_id)?;
        let sync = self.sync(environment_id);
        // The computer's own word stays: an empty list must not end it.
        if !matches!(sync.removed.get(artifact_id), Some((Removal::Event, _))) {
            sync.removed
                .insert(artifact_id.to_owned(), (Removal::Call, None));
        }
        sync.prune_dirty = true;
        read.and_then(|()| self.settle(environment_id))
            .inspect_err(|error| self.failed(error))?;
        Ok(epoch)
    }

    /// Forgets one environment in both tiers. On an error memory is empty, nothing stored is returned any more, and the
    /// stored rows go on the next call.
    pub fn clear_environment(&mut self, environment_id: &str) -> Result<i64, ArtifactStoreError> {
        let environment_id = environment_id.trim();
        let epoch = self.store.clear_environment(environment_id)?;
        let sync = self.sync(environment_id);
        sync.cleared();
        sync.clear_pending = true;
        self.settle(environment_id)
            .inspect_err(|error| self.failed(error))?;
        Ok(epoch)
    }

    /// Clears an environment whose host was removed, and drops replies that arrive after that.
    pub fn retire_environment(&mut self, environment_id: &str) -> Result<i64, ArtifactStoreError> {
        self.sync(environment_id.trim()).retired = true;
        self.clear_environment(environment_id)
    }

    /// Lets a host that was added again use the cache. Fails while its old rows cannot be deleted.
    pub fn reopen_environment(&mut self, environment_id: &str) -> Result<(), ArtifactStoreError> {
        let environment_id = environment_id.trim();
        self.settle(environment_id)
            .inspect_err(|error| self.failed(error))?;
        self.sync(environment_id).retired = false;
        Ok(())
    }

    pub fn status(&self, environment_id: &str) -> ArtifactCacheStatus {
        let environment_id = environment_id.trim();
        let sync = self.environments.get(environment_id);
        let is = |flag: fn(&Sync) -> bool| sync.is_some_and(flag);
        ArtifactCacheStatus {
            schema_version: ARTIFACT_ENVELOPE_SCHEMA_VERSION,
            environment_id: environment_id.to_owned(),
            attached: self.kv.is_some(),
            hydrated: is(|sync| sync.hydrated),
            retired: is(|sync| sync.retired),
            delete_pending: is(|sync| sync.clear_pending || sync.prune_dirty),
            failures: self.failures,
            last_failure: self.last_failure.clone(),
        }
    }
}
