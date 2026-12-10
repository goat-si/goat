//! Request idempotency ledger preventing duplicate paid media generation on retries.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use goat2_contracts::MediaGenerationResult;
use sha2::{Digest, Sha256};

use crate::error::MediaGenError;

const IDEMPOTENCY_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_ENTRIES: usize = 512;

#[derive(Debug, Clone)]
struct Entry {
    fingerprint: String,
    result: MediaGenerationResult,
    stored_at: Instant,
}

/// Bounded in-memory idempotency cache keyed by `(thread_id, operation, client_request_id)`.
#[derive(Debug, Default)]
pub struct IdempotencyCache {
    entries: Mutex<HashMap<String, Entry>>,
}

impl IdempotencyCache {
    pub fn fingerprint(payload: &serde_json::Value) -> String {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(&bytes);
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn lookup(
        &self,
        key: &str,
        fingerprint: &str,
    ) -> Result<Option<MediaGenerationResult>, MediaGenError> {
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        guard.retain(|_, v| now.duration_since(v.stored_at) < IDEMPOTENCY_TTL);
        if let Some(existing) = guard.get(key) {
            if existing.fingerprint == fingerprint {
                return Ok(Some(existing.result.clone()));
            }
            return Err(MediaGenError::IdempotencyConflict(
                "clientRequestId was already used with different media generation parameters."
                    .into(),
            ));
        }
        Ok(None)
    }

    pub fn store(&self, key: String, fingerprint: String, result: MediaGenerationResult) {
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if guard.len() >= MAX_ENTRIES {
            let oldest = guard
                .iter()
                .min_by_key(|(_, v)| v.stored_at)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                guard.remove(&k);
            }
        }
        guard.insert(
            key,
            Entry {
                fingerprint,
                result,
                stored_at: Instant::now(),
            },
        );
    }
}
