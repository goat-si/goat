//! `POST /api/artifacts/storage/{op}`: the operations behind `window.goat.storage`, for the frames of
//! artifacts and of apps.

use goat2_contracts::ArtifactId;
use goat2_host_kit::primitives::sha256_hex;
use goat2_host_store::artifacts::KvRefusal;
use goat2_host_store::artifacts::kv::{ArtifactKv, KvError, KvErrorCode, KvPut};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ArtifactRenderService, Handle, StorageAnswer, StorageRefusal};

/// The op of the live feed ([ArtifactRenderService::events]).
pub(super) const EVENTS: &str = "events";

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StorageBody {
    frame_generation: u64,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    expected_rev: Option<u64>,
    /// Keep a value that lost against a newer one as `conflict/<key>/<ms>`.
    #[serde(default)]
    keep_conflict: bool,
    /// The position of the last event the shell saw.
    #[serde(default)]
    pub(super) since: Option<u64>,
}

/// How the feed names the frame of `handle`, without giving the handle away.
pub(super) fn frame_source(handle: &str) -> String {
    format!("frame:{}", &sha256_hex(handle.as_bytes())[..16])
}

impl ArtifactRenderService {
    /// The live handle and the body of a call from its current frame.
    pub(super) fn frame_call(
        &self,
        bearer: Option<&str>,
        body: &[u8],
    ) -> Result<(Handle, StorageBody), StorageRefusal> {
        let (handle, current) = self.handle(bearer)?;
        let body: StorageBody =
            serde_json::from_slice(body).map_err(|_| StorageRefusal::INVALID)?;
        if body.frame_generation != handle.generation || current != Some(handle.generation) {
            return Err(StorageRefusal::STALE);
        }
        Ok((handle, body))
    }

    /// One `window.goat.storage` call (blocking: SQLite). Checks, in order: the handle (an owner's,
    /// live, unexpired), the body, the frame generation, the granted bridge, then the operation.
    pub fn storage(
        &self,
        bearer: Option<&str>,
        op: &str,
        body: &[u8],
    ) -> Result<StorageAnswer, StorageRefusal> {
        let (handle, body) = self.frame_call(bearer, body)?;
        if !handle.capabilities.storage {
            return Err(StorageRefusal::NOT_GRANTED);
        }
        let complete = match op {
            "get" | "getWithRev" | "delete" => body.key.is_some(),
            "set" => body.key.is_some() && body.value.is_some(),
            "keys" => true,
            _ => false,
        };
        if !complete {
            return Err(StorageRefusal::INVALID);
        }
        let id = &handle.artifact_id;
        let source = frame_source(bearer.unwrap_or_default());
        // Asked right before the operation, and by a write again once it holds the storage's lock:
        // a frame replaced or closed while its call waited writes nothing.
        let still_valid = || self.is_live(bearer, &handle);
        let answered = if handle.app_id.is_some() {
            let apps = self.apps.get().ok_or(StorageRefusal::NOT_FOUND)?;
            if !still_valid() {
                return Err(StorageRefusal::STALE);
            }
            run(apps.kv(), id, op, &body, &source, &still_valid)
        } else {
            self.store
                .with_kv(id, &handle.version_id, still_valid, |kv, guard| {
                    Ok(run(kv, id, op, &body, &source, guard))
                })
                .map_err(|refused| match refused {
                    KvRefusal::NotFound => StorageRefusal::NOT_FOUND,
                    KvRefusal::NotGranted => StorageRefusal::NOT_GRANTED,
                    KvRefusal::Stale => StorageRefusal::STALE,
                    KvRefusal::Busy => StorageRefusal::BUSY,
                    KvRefusal::Internal => StorageRefusal::INTERNAL,
                })?
                .map_err(kv_refusal)?
        };
        Ok(StorageAnswer {
            value: answered?,
            shell_origin: handle.shell_origin,
        })
    }
}

/// `value` is what the frame's promise resolves to; the other fields are for shells from before it.
fn run(
    kv: &ArtifactKv,
    id: &ArtifactId,
    op: &str,
    body: &StorageBody,
    source: &str,
    guard: &dyn Fn() -> bool,
) -> Result<Value, StorageRefusal> {
    let key = body.key.as_deref().unwrap_or_default();
    Ok(match op {
        "get" => json!({ "value": kv.get(id, key).map_err(kv_refusal)? }),
        "getWithRev" => {
            let entry = kv.get_with_rev(id, key).map_err(kv_refusal)?;
            json!({ "value": entry.map(|(value, rev)| json!({ "value": value, "rev": rev })) })
        }
        "set" => {
            let put = KvPut {
                key,
                value: body.value.as_deref().unwrap_or_default(),
                expected_rev: body.expected_rev,
                source,
            };
            let written = kv.put(id, put, guard);
            if body.keep_conflict && matches!(&written, Err(e) if e.code == KvErrorCode::Conflict) {
                // Still a conflict to the page, which has to know where its value is, or that it is nowhere.
                let kept = kv.keep_conflict_copy(id, put, guard);
                let kept = kept.map_err(|_| StorageRefusal::new(409, "conflict_not_kept"))?;
                return Err(StorageRefusal {
                    conflict_key: Some(kept),
                    ..StorageRefusal::new(409, "conflict")
                });
            }
            let rev = written.map_err(kv_refusal)?;
            json!({ "ok": true, "rev": rev, "value": { "rev": rev } })
        }
        "delete" => {
            let deleted = kv.delete_guarded(id, key, body.expected_rev, source, guard);
            let deleted = deleted.map_err(kv_refusal)?;
            json!({ "deleted": deleted, "value": deleted })
        }
        _ => {
            let mut keys = kv.keys(id).map_err(kv_refusal)?;
            if let Some(prefix) = &body.prefix {
                keys.retain(|key| key.starts_with(prefix));
            }
            json!({ "keys": keys, "value": keys })
        }
    })
}

fn kv_refusal(e: KvError) -> StorageRefusal {
    let refused = StorageRefusal::new;
    match e.code {
        KvErrorCode::InvalidKey => StorageRefusal::INVALID,
        KvErrorCode::ValueTooLarge => refused(400, "value_too_large"),
        KvErrorCode::QuotaExceeded => refused(400, "quota_exceeded"),
        KvErrorCode::Conflict => refused(409, "conflict"),
        KvErrorCode::RateLimited => refused(429, "rate_limited"),
        // The volume is below the store's free-space floor; reads and deletes still answer.
        KvErrorCode::DiskSpaceLow => refused(507, "disk_space_low"),
        // The frame was replaced or closed while the write waited for the KV lock.
        KvErrorCode::Refused => StorageRefusal::STALE,
        KvErrorCode::Io | KvErrorCode::Corrupt | KvErrorCode::Sqlite => StorageRefusal::INTERNAL,
    }
}
