//! SQLite `card_sync_cursor` KV persistence in `conversations.sqlite` (`kv_entries`).
//!
//! Eliminates the legacy 256–512 KiB flat-file cap so 21-host / 10,000+ card fleets always resume
//! via fast delta sync (`subscribe_cards(after: cursor)`) after cold start:
//! - Single-row fast path (`version = 1`) for cursors `<= 512 KiB`.
//! - Crash-safe nonce-versioned chunked path (`version = 2`) for cursors `> 512 KiB` up to
//!   `CURSOR_MAX_BYTES`: records a 0-byte nonce-index key with the first chunk batch, writes chunks in
//!   bounded `<= 4 MiB` batches, atomically swaps the manifest last, and prunes ALL stale/orphaned
//!   nonces (including any left by mid-write crashes or concurrent writes).
//! - Causal durability: `set_card_sync_cursor` refuses commits while writes are paused/suspended
//!   or after any dropped/failed card persistence for `environment_id`, drains pending v3
//!   `shell_cards` writes BEFORE committing, and writes cursors with `CacheWriteClass::Optional`
//!   (matching v3 `shell_cards` so `Quiescing` can never advance a cursor past dropped cards).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_client_cache::{CacheWrite, MAX_KV_LIST_LIMIT};
use serde::{Deserialize, Serialize};

use crate::cache::{CacheReadClass, CacheWriteClass};

use super::super::pipeline::MegazordInner;
use super::super::types::FfiNativeClientError;

const CURSOR_KV_SINGLE_MAX_BYTES: usize = 512 * 1024;
pub(super) const CURSOR_KV_CHUNK_BYTES: usize = 512 * 1024;
/// Largest cursor that is written or read, about 50 times that of 10,000 cards. A damaged manifest can name any size,
/// and a phone that runs out of memory ends the app.
pub(super) const CURSOR_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Chunks read at once (4 MiB of whole ones).
const CURSOR_READ_PAGE_CHUNKS: u32 = 8;
const CURSOR_KV_BATCH_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Bounded stale-nonce cleanup pairs per batch (`256 * 2 = 512 <= MAX_OPS_PER_BATCH = 1024`).
const CURSOR_STALE_NONCE_CLEANUP_BATCH: usize = 256;
const MAX_CURSOR_ENV_ID_BYTES: usize = 256;
const CURSOR_VERSION_SINGLE: u64 = 1;
const CURSOR_VERSION_CHUNKED: u64 = 2;

static NEXT_CURSOR_NONCE: AtomicU64 = AtomicU64::new(0);

fn next_cursor_nonce(avoid: Option<u64>) -> u64 {
    let prev = NEXT_CURSOR_NONCE.load(Ordering::Relaxed);
    if prev == 0 {
        let mut seed_bytes = [0u8; 8];
        let _ = getrandom::fill(&mut seed_bytes);
        let rand_seed = u64::from_le_bytes(seed_bytes);
        let time_seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map_or(1, |d| d.as_nanos() as u64);
        let init = (rand_seed ^ time_seed).max(1);
        let _ = NEXT_CURSOR_NONCE.compare_exchange(0, init, Ordering::SeqCst, Ordering::Relaxed);
    }
    loop {
        let candidate = NEXT_CURSOR_NONCE.fetch_add(1, Ordering::SeqCst).max(1);
        if avoid != Some(candidate) {
            return candidate;
        }
    }
}

pub(super) fn system_now_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

#[derive(Debug, Serialize, Deserialize)]
struct ChunkedCursorManifest {
    chunked: bool,
    nonce: u64,
    chunks: u32,
    total_bytes: usize,
}

fn validate_cursor_env_id(environment_id: &str) -> Result<(), FfiNativeClientError> {
    let trimmed = environment_id.trim();
    if trimmed.is_empty()
        || environment_id != trimmed
        || environment_id.len() > MAX_CURSOR_ENV_ID_BYTES
        || environment_id.chars().any(char::is_control)
    {
        return Err(FfiNativeClientError::InvalidInput {
            field: "environment_id".into(),
            reason: format!(
                "must be 1..={MAX_CURSOR_ENV_ID_BYTES} trimmed printable bytes without control chars"
            ),
        });
    }
    Ok(())
}

fn cursor_manifest_key(environment_id: &str) -> String {
    format!(
        "goat2:card_sync_cursor:{}:{environment_id}",
        environment_id.len()
    )
}

fn cursor_env_chunk_prefix(environment_id: &str) -> String {
    format!(
        "goat2:card_sync_cursor_chunk:{}:{environment_id}:",
        environment_id.len()
    )
}

fn cursor_nonce_chunk_prefix(environment_id: &str, nonce: u64) -> String {
    format!(
        "goat2:card_sync_cursor_chunk:{}:{environment_id}:{nonce:016x}:",
        environment_id.len()
    )
}

fn cursor_env_nonce_index_prefix(environment_id: &str) -> String {
    format!(
        "goat2:card_sync_cursor_nonce:{}:{environment_id}:",
        environment_id.len()
    )
}

fn cursor_nonce_index_key(environment_id: &str, nonce: u64) -> String {
    format!(
        "{}{nonce:016x}",
        cursor_env_nonce_index_prefix(environment_id)
    )
}

fn parse_nonce_from_index_key(prefix: &str, key: &str) -> Option<u64> {
    let suffix = key.strip_prefix(prefix)?;
    u64::from_str_radix(suffix, 16).ok()
}

/// Adds a chunk, or returns false without copying it when the cursor would pass the size its manifest names.
pub(super) fn push_cursor_chunk(out: &mut Vec<u8>, chunk: &[u8], total_bytes: usize) -> bool {
    let fits = out
        .len()
        .checked_add(chunk.len())
        .is_some_and(|len| len <= total_bytes);
    if fits {
        out.extend_from_slice(chunk);
    }
    fits
}

fn cursor_chunk_key(prefix: &str, index: u32) -> String {
    format!("{prefix}{index:06}")
}

impl MegazordInner {
    fn collect_stale_cursor_nonces(
        &self,
        conv_gen: u64,
        environment_id: &str,
        keep_nonce: u64,
        extra_prev: Option<u64>,
    ) -> Vec<u64> {
        let prefix = cursor_env_nonce_index_prefix(environment_id);
        let mut stale = Vec::new();
        let mut after_key: Option<String> = None;
        while let Ok(rows) = self.conversation_cache.list_kv_prefix(
            conv_gen,
            CacheReadClass::Required,
            prefix.clone(),
            after_key.clone(),
            None,
            MAX_KV_LIST_LIMIT,
        ) {
            if rows.is_empty() {
                break;
            }
            let fetched = rows.len();
            for row in rows {
                if let Some(n) = parse_nonce_from_index_key(&prefix, &row.key)
                    && n != keep_nonce
                {
                    stale.push(n);
                }
                after_key = Some(row.key);
            }
            if fetched < MAX_KV_LIST_LIMIT as usize {
                break;
            }
        }
        if let Some(prev) = extra_prev
            && prev != keep_nonce
            && !stale.contains(&prev)
        {
            stale.push(prev);
        }
        stale
    }

    /// Read persisted `card_sync_cursor` for `environment_id` from SQLite (`conversations.sqlite`)
    /// with transparent reassembly of multi-chunk cursors up to `CURSOR_MAX_BYTES`. Rows that do not match
    /// their manifest are no cursor, so the cards are synced again from the start.
    pub(crate) fn get_card_sync_cursor_internal(
        &self,
        environment_id: &str,
    ) -> Result<Option<String>, FfiNativeClientError> {
        validate_cursor_env_id(environment_id)?;
        let conv_gen = self.conversation_cache.generation();
        let manifest_key = cursor_manifest_key(environment_id);
        let Some(entry) = self
            .conversation_cache
            .get_kv(conv_gen, CacheReadClass::Required, manifest_key, None)
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "conversation_cache".into(),
                reason: e.to_string(),
            })?
        else {
            return Ok(None);
        };

        if entry.version == CURSOR_VERSION_SINGLE {
            return Ok(String::from_utf8(entry.value).ok());
        }
        if entry.version != CURSOR_VERSION_CHUNKED {
            return Ok(None);
        }

        let Ok(manifest) = serde_json::from_slice::<ChunkedCursorManifest>(&entry.value) else {
            return Ok(None);
        };
        let is_readable = manifest.chunked
            && (1..=CURSOR_MAX_BYTES).contains(&manifest.total_bytes)
            && u32::try_from(manifest.total_bytes.div_ceil(CURSOR_KV_CHUNK_BYTES))
                == Ok(manifest.chunks);
        if !is_readable {
            return Ok(None);
        }

        let prefix = cursor_nonce_chunk_prefix(environment_id, manifest.nonce);
        let mut out = Vec::with_capacity(manifest.total_bytes.min(16 * 1024 * 1024));
        let mut expected_idx = 0u32;
        let mut after_key: Option<String> = None;

        while expected_idx < manifest.chunks {
            let rows = self
                .conversation_cache
                .list_kv_prefix(
                    conv_gen,
                    CacheReadClass::Required,
                    prefix.clone(),
                    after_key.clone(),
                    None,
                    CURSOR_READ_PAGE_CHUNKS,
                )
                .map_err(|e| FfiNativeClientError::SubsystemFailed {
                    subsystem: "conversation_cache".into(),
                    reason: e.to_string(),
                })?;
            if rows.is_empty() {
                return Ok(None);
            }
            for row in rows {
                if expected_idx >= manifest.chunks {
                    break;
                }
                let want_key = cursor_chunk_key(&prefix, expected_idx);
                if row.key != want_key {
                    return Ok(None);
                }
                if !push_cursor_chunk(&mut out, &row.value, manifest.total_bytes) {
                    return Ok(None);
                }
                after_key = Some(row.key);
                expected_idx += 1;
            }
        }

        if expected_idx != manifest.chunks || out.len() != manifest.total_bytes {
            return Ok(None);
        }
        Ok(String::from_utf8(out).ok())
    }

    /// Persist `card_sync_cursor` for `environment_id` into SQLite (`conversations.sqlite`) with
    /// a cap of `CURSOR_MAX_BYTES` and strict causal durability: serialized on `shell_write_queue`, refuses
    /// while paused/suspended or after any dropped/failed card persistence, drains pending shell
    /// card writes first, and writes with `CacheWriteClass::Optional` so a cursor NEVER outruns
    /// the persisted v3 `shell_cards` and concurrent chunked writes can never delete each other's
    /// in-flight nonce chunks.
    pub(crate) fn set_card_sync_cursor_internal(
        &self,
        environment_id: &str,
        cursor: String,
    ) -> Result<(), FfiNativeClientError> {
        validate_cursor_env_id(environment_id)?;
        if cursor.trim().is_empty() {
            return Err(FfiNativeClientError::InvalidInput {
                field: "cursor".into(),
                reason: "must not be empty (use clear_card_sync_cursor to remove)".into(),
            });
        }
        if cursor.len() > CURSOR_MAX_BYTES {
            return Err(FfiNativeClientError::InvalidInput {
                field: "cursor".into(),
                reason: format!("must be at most {CURSOR_MAX_BYTES} bytes"),
            });
        }
        if !self.cache_writes_enabled.load(Ordering::Acquire) {
            return Err(FfiNativeClientError::SubsystemFailed {
                subsystem: "conversation_cache".into(),
                reason: "cannot advance card_sync_cursor while cache writes are paused/suspended"
                    .into(),
            });
        }

        // Serialize draining queued shell-card persistence + dirty streaming flush + cursor commit
        // under `shell_write_queue` so: (a) causal card->cursor order is strict, and (b) two
        // concurrent chunked cursor writes for the same env can never delete each other's chunks.
        let queue = self.shell_cache.shell_write_queue();
        queue.run_serialized_sync(|| {
            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                return Err(FfiNativeClientError::SubsystemFailed {
                    subsystem: "conversation_cache".into(),
                    reason:
                        "cannot advance card_sync_cursor while cache writes are paused/suspended"
                            .into(),
                });
            }

            self.flush_dirty_shell_cards_for_epoch_locked(None)?;

            let has_unflushed_dirty = self
                .lock_runtime()?
                .dirty_shell_cards
                .keys()
                .any(|(env, _)| env == environment_id);
            if has_unflushed_dirty {
                return Err(FfiNativeClientError::SubsystemFailed {
                    subsystem: "conversation_cache".into(),
                    reason:
                        "cannot advance card_sync_cursor while dirty shell cards failed to flush"
                            .into(),
                });
            }

            if !self.cache_writes_enabled.load(Ordering::Acquire) {
                return Err(FfiNativeClientError::SubsystemFailed {
                    subsystem: "conversation_cache".into(),
                    reason:
                        "cannot advance card_sync_cursor while cache writes are paused/suspended"
                            .into(),
                });
            }
            if self.is_env_card_persist_failed(environment_id) {
                return Err(FfiNativeClientError::SubsystemFailed {
                    subsystem: "conversation_cache".into(),
                    reason: "cannot advance card_sync_cursor after dropped or failed card persistence; clear cursor and resync".into(),
                });
            }

            let conv_gen = self.conversation_cache.generation();
            let now_ms = system_now_i64();
            let manifest_key = cursor_manifest_key(environment_id);
            let env_chunk_prefix = cursor_env_chunk_prefix(environment_id);
            let env_nonce_prefix = cursor_env_nonce_index_prefix(environment_id);

            let prev_chunk_nonce = self
                .conversation_cache
                .get_kv(
                    conv_gen,
                    CacheReadClass::Required,
                    manifest_key.clone(),
                    None,
                )
                .ok()
                .flatten()
                .filter(|e| e.version == CURSOR_VERSION_CHUNKED)
                .and_then(|e| serde_json::from_slice::<ChunkedCursorManifest>(&e.value).ok())
                .map(|m| m.nonce);

            let bytes = cursor.into_bytes();
            if bytes.len() <= CURSOR_KV_SINGLE_MAX_BYTES {
                let ops = vec![
                    CacheWrite::PutKv {
                        key: manifest_key,
                        value: bytes,
                        version: CURSOR_VERSION_SINGLE,
                        updated_at_ms: now_ms,
                        expires_at_ms: None,
                    },
                    CacheWrite::ClearKvPrefix {
                        prefix: env_chunk_prefix,
                    },
                    CacheWrite::ClearKvPrefix {
                        prefix: env_nonce_prefix,
                    },
                ];
                self.conversation_cache
                    .commit(conv_gen, CacheWriteClass::Optional, CacheWrite::Batch(ops))
                    .map_err(|e| FfiNativeClientError::SubsystemFailed {
                        subsystem: "conversation_cache".into(),
                        reason: e.to_string(),
                    })?;
                return Ok(());
            }

            let nonce = next_cursor_nonce(prev_chunk_nonce);
            let new_prefix = cursor_nonce_chunk_prefix(environment_id, nonce);
            let new_nonce_key = cursor_nonce_index_key(environment_id, nonce);
            let total_bytes = bytes.len();
            let total_chunks = u32::try_from(total_bytes.div_ceil(CURSOR_KV_CHUNK_BYTES)).map_err(
                |_| FfiNativeClientError::InvalidInput {
                    field: "cursor".into(),
                    reason: "cursor chunk count overflow".into(),
                },
            )?;

            let mut batch_ops: Vec<CacheWrite> = vec![CacheWrite::PutKv {
                key: new_nonce_key,
                value: Vec::new(),
                version: CURSOR_VERSION_CHUNKED,
                updated_at_ms: now_ms,
                expires_at_ms: None,
            }];
            let mut batch_bytes = 0usize;
            for (idx, slice) in bytes.chunks(CURSOR_KV_CHUNK_BYTES).enumerate() {
                let key = cursor_chunk_key(&new_prefix, idx as u32);
                let entry_bytes = key.len().saturating_add(slice.len());
                if !batch_ops.is_empty()
                    && batch_bytes.saturating_add(entry_bytes) > CURSOR_KV_BATCH_MAX_BYTES
                {
                    self.conversation_cache
                        .commit(
                            conv_gen,
                            CacheWriteClass::Optional,
                            CacheWrite::Batch(std::mem::take(&mut batch_ops)),
                        )
                        .map_err(|e| FfiNativeClientError::SubsystemFailed {
                            subsystem: "conversation_cache".into(),
                            reason: e.to_string(),
                        })?;
                    batch_bytes = 0;
                }
                batch_bytes = batch_bytes.saturating_add(entry_bytes);
                batch_ops.push(CacheWrite::PutKv {
                    key,
                    value: slice.to_vec(),
                    version: CURSOR_VERSION_CHUNKED,
                    updated_at_ms: now_ms,
                    expires_at_ms: None,
                });
            }
            if !batch_ops.is_empty() {
                self.conversation_cache
                    .commit(
                        conv_gen,
                        CacheWriteClass::Optional,
                        CacheWrite::Batch(batch_ops),
                    )
                    .map_err(|e| FfiNativeClientError::SubsystemFailed {
                        subsystem: "conversation_cache".into(),
                        reason: e.to_string(),
                    })?;
            }

            let manifest_bytes = serde_json::to_vec(&ChunkedCursorManifest {
                chunked: true,
                nonce,
                chunks: total_chunks,
                total_bytes,
            })
            .map_err(|e| FfiNativeClientError::Internal {
                reason: format!("serialize cursor manifest: {e}"),
            })?;

            let stale_nonces =
                self.collect_stale_cursor_nonces(conv_gen, environment_id, nonce, prev_chunk_nonce);

            // Commit the manifest swap atomically FIRST (never exposes a torn cursor), piggybacking
            // the first batch of stale-nonce cleanups and draining any remainder in bounded batches.
            let mut swap_ops = vec![CacheWrite::PutKv {
                key: manifest_key,
                value: manifest_bytes,
                version: CURSOR_VERSION_CHUNKED,
                updated_at_ms: now_ms,
                expires_at_ms: None,
            }];
            let mut stale_chunks = stale_nonces.chunks(CURSOR_STALE_NONCE_CLEANUP_BATCH);
            if let Some(first_stale) = stale_chunks.next() {
                for &old_nonce in first_stale {
                    swap_ops.push(CacheWrite::ClearKvPrefix {
                        prefix: cursor_nonce_chunk_prefix(environment_id, old_nonce),
                    });
                    swap_ops.push(CacheWrite::DeleteKv {
                        key: cursor_nonce_index_key(environment_id, old_nonce),
                    });
                }
            }
            self.conversation_cache
                .commit(
                    conv_gen,
                    CacheWriteClass::Optional,
                    CacheWrite::Batch(swap_ops),
                )
                .map_err(|e| FfiNativeClientError::SubsystemFailed {
                    subsystem: "conversation_cache".into(),
                    reason: e.to_string(),
                })?;

            for extra_stale in stale_chunks {
                let mut cleanup_ops = Vec::with_capacity(extra_stale.len() * 2);
                for &old_nonce in extra_stale {
                    cleanup_ops.push(CacheWrite::ClearKvPrefix {
                        prefix: cursor_nonce_chunk_prefix(environment_id, old_nonce),
                    });
                    cleanup_ops.push(CacheWrite::DeleteKv {
                        key: cursor_nonce_index_key(environment_id, old_nonce),
                    });
                }
                let _ = self.conversation_cache.commit(
                    conv_gen,
                    CacheWriteClass::Optional,
                    CacheWrite::Batch(cleanup_ops),
                );
            }
            Ok(())
        })
    }

    /// Atomically remove any persisted `card_sync_cursor` (single-row or multi-chunk) for
    /// `environment_id` from SQLite (`conversations.sqlite`) and reset its persist-failure fence.
    pub(crate) fn clear_card_sync_cursor_internal(
        &self,
        environment_id: &str,
    ) -> Result<(), FfiNativeClientError> {
        validate_cursor_env_id(environment_id)?;
        let queue = self.shell_cache.shell_write_queue();
        queue.run_serialized_sync(|| {
            let conv_gen = self.conversation_cache.generation();
            let ops = vec![
                CacheWrite::DeleteKv {
                    key: cursor_manifest_key(environment_id),
                },
                CacheWrite::ClearKvPrefix {
                    prefix: cursor_env_chunk_prefix(environment_id),
                },
                CacheWrite::ClearKvPrefix {
                    prefix: cursor_env_nonce_index_prefix(environment_id),
                },
            ];
            self.conversation_cache
                .commit(conv_gen, CacheWriteClass::Essential, CacheWrite::Batch(ops))
                .map_err(|e| FfiNativeClientError::SubsystemFailed {
                    subsystem: "conversation_cache".into(),
                    reason: e.to_string(),
                })?;
            self.clear_env_card_persist_failed(environment_id);
            Ok(())
        })
    }
}
