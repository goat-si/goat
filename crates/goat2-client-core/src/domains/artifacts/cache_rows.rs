//! Stored form of the offline artifact cache: keys, rows, limits and eviction.
//!
//! Keys, row shapes and limits are those of `apps/mobile/src/features/artifacts/artifactsCache.ts` and the iOS
//! `ArtifactPersistentCache`, so copies already on a phone stay readable. The key-value store is a trait: this crate
//! does no I/O.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::export_and_validate::validate_artifact_id;
use super::types::{ArtifactCacheLimits, ArtifactDetail, ArtifactRecord, ArtifactStoreError};

/// Key-value namespace of the cache.
pub const ARTIFACT_CACHE_NAMESPACE: &str = "artifacts";
/// First part of every key.
pub const ARTIFACT_CACHE_KEY_PREFIX: &str = "artifacts:v1";
/// How long a copy lives after it was last written.
pub const ARTIFACT_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

/// Rows deleted at once when an environment is cleared.
const CLEAR_PAGE: u32 = 8;

/// One row to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactCachePut {
    pub key: String,
    pub value: String,
    pub updated_at_ms: i64,
    pub expires_at_ms: i64,
}

/// Changes that must all happen or none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtifactCacheBatch {
    pub puts: Vec<ArtifactCachePut>,
    pub deletes: Vec<String>,
    /// Something was deleted, so the store takes this even while the app is leaving the foreground.
    pub essential: bool,
}

impl ArtifactCacheBatch {
    pub fn is_empty(&self) -> bool {
        self.puts.is_empty() && self.deletes.is_empty()
    }
}

/// The key-value store behind the cache.
pub trait ArtifactCacheKv {
    /// The value of `key`, unless it is missing or expired at `now_ms`.
    fn get(&self, key: &str, now_ms: i64) -> Result<Option<String>, ArtifactStoreError>;
    /// The first `limit` keys that start with `prefix`, expired ones included until they are deleted.
    fn keys(&self, prefix: &str, limit: u32) -> Result<Vec<String>, ArtifactStoreError>;
    /// Applies the whole batch or nothing.
    fn commit(&self, batch: ArtifactCacheBatch) -> Result<(), ArtifactStoreError>;
}

/// A cached value and when it was read from the computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Saved<T> {
    pub value: T,
    pub saved_at_ms: i64,
}

/// Keys in the order they were last used, oldest first, with their stored sizes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct TextIndex {
    keys: Vec<String>,
    #[serde(default)]
    sizes: Vec<usize>,
}

impl TextIndex {
    fn entries(self, unknown_size: usize) -> Vec<(String, usize)> {
        let mut sizes = self.sizes.into_iter();
        self.keys
            .into_iter()
            .map(|key| (key, sizes.next().unwrap_or(unknown_size)))
            .collect()
    }

    fn from_entries(entries: &[(String, usize)]) -> Self {
        let (keys, sizes) = entries.iter().cloned().unzip();
        Self { keys, sizes }
    }
}

/// Which text a key names.
#[derive(Debug, Clone, Copy)]
pub(super) struct TextRef<'a> {
    pub artifact_id: &'a str,
    pub version_id: &'a str,
    pub content_sha256: &'a str,
}

/// Keys of one environment.
#[derive(Debug, Clone)]
pub(super) struct Keys {
    base: String,
}

impl Keys {
    pub fn new(environment_id: &str) -> Self {
        Self {
            base: format!("{ARTIFACT_CACHE_KEY_PREFIX}:{environment_id}:"),
        }
    }

    pub fn list(&self) -> String {
        format!("{}list", self.base)
    }

    fn details(&self) -> String {
        format!("{}details", self.base)
    }

    pub fn detail(&self, artifact_id: &str) -> String {
        format!("{}detail:{artifact_id}", self.base)
    }

    fn text_index(&self) -> String {
        format!("{}text-index", self.base)
    }

    pub fn text(&self, text: TextRef<'_>) -> Result<String, ArtifactStoreError> {
        if [text.version_id, text.content_sha256]
            .iter()
            .any(|part| part.is_empty() || part.contains(':'))
        {
            return Err(ArtifactStoreError::InvalidInput {
                field: "versionId",
                reason: "a cache key part is empty or has a colon".to_owned(),
            });
        }
        Ok(format!(
            "{}text:{}:{}:{}",
            self.base, text.artifact_id, text.version_id, text.content_sha256
        ))
    }

    /// The artifact a detail or text key belongs to.
    fn artifact_of<'k>(&self, key: &'k str) -> Option<&'k str> {
        let rest = key.strip_prefix(&self.base)?;
        let id = match rest.strip_prefix("detail:") {
            Some(id) => id,
            None => {
                let mut parts = rest.strip_prefix("text:")?.split(':');
                let id = parts.next()?;
                (parts.count() == 2).then_some(id)?
            }
        };
        validate_artifact_id(id).ok()
    }

    /// True for a key of this environment. Another environment's id may start with this one's and a colon.
    fn owns(&self, key: &str) -> bool {
        key.strip_prefix(&self.base)
            .is_some_and(|rest| matches!(rest, "list" | "details" | "text-index"))
            || self.artifact_of(key).is_some()
    }
}

/// iOS stored timestamps as floating-point numbers. Rounds them so they read as integers.
fn round_timestamps(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(round_timestamps),
        Value::Object(fields) => {
            for (name, field) in fields {
                if name.ends_with("AtMs")
                    && !field.is_i64()
                    && let Some(number) = field.as_f64()
                {
                    *field = Value::from(number.round() as i64);
                } else {
                    round_timestamps(field);
                }
            }
        }
        _ => {}
    }
}

pub(super) fn storage_error(reason: impl std::fmt::Display) -> ArtifactStoreError {
    ArtifactStoreError::Persistence {
        reason: reason.to_string(),
    }
}

/// Rows of one environment, read and changed through `kv`.
pub(super) struct EnvironmentRows<'a, K> {
    pub kv: &'a K,
    pub keys: Keys,
    pub limits: ArtifactCacheLimits,
    pub now_ms: i64,
}

impl<K: ArtifactCacheKv> EnvironmentRows<'_, K> {
    /// A row that no longer parses reads as missing. The next write replaces it.
    fn read<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, ArtifactStoreError> {
        let Some(raw) = self.kv.get(key, self.now_ms)? else {
            return Ok(None);
        };
        Ok(serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|mut value| {
                round_timestamps(&mut value);
                serde_json::from_value(value).ok()
            }))
    }

    fn put<T: Serialize>(
        &self,
        key: String,
        value: &T,
    ) -> Result<ArtifactCachePut, ArtifactStoreError> {
        Ok(ArtifactCachePut {
            key,
            value: serde_json::to_string(value).map_err(storage_error)?,
            updated_at_ms: self.now_ms,
            expires_at_ms: self.now_ms.saturating_add(ARTIFACT_CACHE_TTL_MS),
        })
    }

    pub fn list(&self) -> Result<Option<Saved<Vec<ArtifactRecord>>>, ArtifactStoreError> {
        let Some(saved) = self.read::<Saved<Vec<Value>>>(&self.keys.list())? else {
            return Ok(None);
        };
        // One unreadable record does not hide the others.
        let value = saved
            .value
            .into_iter()
            .filter_map(|record| serde_json::from_value::<ArtifactRecord>(record).ok())
            .filter(|record| validate_artifact_id(&record.artifact_id).is_ok())
            .collect();
        Ok(Some(Saved {
            value,
            saved_at_ms: saved.saved_at_ms,
        }))
    }

    pub fn detail(
        &self,
        artifact_id: &str,
    ) -> Result<Option<Saved<ArtifactDetail>>, ArtifactStoreError> {
        Ok(self
            .read::<Saved<ArtifactDetail>>(&self.keys.detail(artifact_id))?
            .filter(|saved| saved.value.artifact.artifact_id == artifact_id))
    }

    pub fn text(&self, text: TextRef<'_>) -> Result<Option<Saved<String>>, ArtifactStoreError> {
        self.read(&self.keys.text(text)?)
    }

    pub fn detail_ids(&self) -> Result<Vec<String>, ArtifactStoreError> {
        Ok(self.read(&self.keys.details())?.unwrap_or_default())
    }

    fn texts(&self) -> Result<Vec<(String, usize)>, ArtifactStoreError> {
        let unknown_size = usize::try_from(self.limits.max_text_bytes).unwrap_or(usize::MAX);
        Ok(self
            .read::<TextIndex>(&self.keys.text_index())?
            .unwrap_or_default()
            .entries(unknown_size))
    }

    pub fn put_list(
        &self,
        batch: &mut ArtifactCacheBatch,
        saved: &Saved<Vec<&ArtifactRecord>>,
    ) -> Result<(), ArtifactStoreError> {
        batch.puts.push(self.put(self.keys.list(), saved)?);
        Ok(())
    }

    /// Stores one detail as the newest and lets the oldest go past the limit.
    pub fn put_detail(
        &self,
        batch: &mut ArtifactCacheBatch,
        detail: &ArtifactDetail,
    ) -> Result<(), ArtifactStoreError> {
        let id = &detail.artifact.artifact_id;
        let mut ids = self.detail_ids()?;
        ids.retain(|known| known != id);
        ids.push(id.clone());
        let limit = usize::try_from(self.limits.max_details_per_env).unwrap_or(1);
        let excess = ids.len().saturating_sub(limit);
        for old in ids.drain(..excess) {
            batch.deletes.push(self.keys.detail(&old));
        }
        batch.puts.push(self.put(self.keys.details(), &ids)?);
        let saved = Saved {
            value: detail,
            saved_at_ms: self.now_ms,
        };
        batch.puts.push(self.put(self.keys.detail(id), &saved)?);
        Ok(())
    }

    /// Stores one text as the newest. Returns false when its stored form is over the limit.
    pub fn put_text(
        &self,
        batch: &mut ArtifactCacheBatch,
        text: TextRef<'_>,
        body: &str,
    ) -> Result<bool, ArtifactStoreError> {
        let key = self.keys.text(text)?;
        let row = self.put(
            key.clone(),
            &Saved {
                value: body,
                saved_at_ms: self.now_ms,
            },
        )?;
        // The limit is on what is stored: escaping can double a text.
        let size = row.value.len();
        let limit = |max: i64| usize::try_from(max).unwrap_or(0);
        if size > limit(self.limits.max_text_bytes) {
            return Ok(false);
        }
        let mut entries = self.texts()?;
        entries.retain(|(known, _)| *known != key);
        entries.push((key, size));
        // The sizes come from the store and can be anything. A sum that stops at the largest number is still over the limit.
        // It is added up again from what stays, because taking a size from a sum that stopped would leave too little.
        let stored = |from: usize| {
            entries[from..]
                .iter()
                .fold(0usize, |sum, (_, size)| sum.saturating_add(*size))
        };
        let mut excess = 0;
        while excess + 1 < entries.len()
            && (entries.len() - excess
                > usize::try_from(self.limits.max_texts_per_env).unwrap_or(1)
                || stored(excess) > limit(self.limits.max_total_text_bytes_per_env))
        {
            excess += 1;
        }
        for (old, _) in entries.drain(..excess) {
            batch.deletes.push(old);
        }
        batch
            .puts
            .push(self.put(self.keys.text_index(), &TextIndex::from_entries(&entries))?);
        batch.puts.push(row);
        Ok(true)
    }

    /// Makes a text the newest after it was read from the store.
    pub fn touch_text(
        &self,
        batch: &mut ArtifactCacheBatch,
        text: TextRef<'_>,
    ) -> Result<(), ArtifactStoreError> {
        let key = self.keys.text(text)?;
        let mut entries = self.texts()?;
        let Some(at) = entries.iter().position(|(known, _)| *known == key) else {
            return Ok(());
        };
        if at + 1 < entries.len() {
            let entry = entries.remove(at);
            entries.push(entry);
            batch
                .puts
                .push(self.put(self.keys.text_index(), &TextIndex::from_entries(&entries))?);
        }
        Ok(())
    }

    /// Drops details and texts of every artifact that `keep` refuses, whether or not memory ever held them. The indexes
    /// name the rows, so no value is read. A row in neither index is never returned and expires.
    pub fn prune(
        &self,
        batch: &mut ArtifactCacheBatch,
        keep: impl Fn(&str) -> bool,
    ) -> Result<(), ArtifactStoreError> {
        let ids = self.detail_ids()?;
        let (kept, gone): (Vec<&String>, Vec<&String>) = ids.iter().partition(|id| keep(id));
        if !gone.is_empty() {
            batch.puts.push(self.put(self.keys.details(), &kept)?);
            batch
                .deletes
                .extend(gone.iter().map(|id| self.keys.detail(id)));
        }
        let (kept, gone): (Vec<_>, Vec<_>) = self
            .texts()?
            .into_iter()
            .partition(|(key, _)| self.keys.artifact_of(key).is_some_and(&keep));
        if !gone.is_empty() {
            batch
                .puts
                .push(self.put(self.keys.text_index(), &TextIndex::from_entries(&kept))?);
            let own = gone.into_iter().filter(|(key, _)| self.keys.owns(key));
            batch.deletes.extend(own.map(|(key, _)| key));
        }
        Ok(())
    }

    /// Deletes every row of the environment, also expired ones. Goes in pages, because the store refuses to scan many
    /// large rows at once.
    pub fn clear(&self) -> Result<(), ArtifactStoreError> {
        for part in ["list", "detail", "text"] {
            let prefix = format!("{}{part}", self.keys.base);
            loop {
                let page = self.kv.keys(&prefix, CLEAR_PAGE);
                let mut deletes = page.or_else(|_| self.kv.keys(&prefix, 1))?;
                deletes.retain(|key| self.keys.owns(key));
                if deletes.is_empty() {
                    break;
                }
                self.commit(ArtifactCacheBatch {
                    deletes,
                    essential: true,
                    ..ArtifactCacheBatch::default()
                })?;
            }
        }
        Ok(())
    }

    pub fn commit(&self, batch: ArtifactCacheBatch) -> Result<(), ArtifactStoreError> {
        if batch.is_empty() {
            return Ok(());
        }
        self.kv.commit(batch)
    }
}
