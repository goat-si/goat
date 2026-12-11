//! Request idempotency ledger preventing duplicate paid media generation on retries.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use goat2_contracts::MediaGenerationResult;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::error::MediaGenError;
use crate::providers::ProviderMediaOutput;

/// How long a paid provider output that could not be stored waits for its retry.
const RECOVERY_TTL: Duration = Duration::from_secs(60 * 60);
const MAX_RECOVERY: usize = 16;

const IDEMPOTENCY_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_ENTRIES: usize = 512;

#[derive(Debug)]
enum Entry {
    InFlight {
        fingerprint: String,
        /// Flips to `true` when the owner gives up without a result (failure or cancellation).
        signal: watch::Sender<bool>,
    },
    Completed {
        fingerprint: String,
        result: Box<MediaGenerationResult>,
        stored_at: Instant,
    },
}

#[derive(Debug, Default)]
pub struct IdempotencyCache {
    entries: Mutex<HashMap<String, Entry>>,
    /// Provider outputs that were generated (and paid for) but not stored, by request key: a retry
    /// with the same key and payload stores them again instead of calling the provider twice.
    recovery: Mutex<HashMap<String, (String, ProviderMediaOutput, Instant)>>,
}

impl IdempotencyCache {
    /// Keeps a generated output whose storage failed for the next attempt with the same key.
    pub fn stash_output(&self, key: &str, fingerprint: &str, output: ProviderMediaOutput) {
        let mut stash = self.recovery.lock().unwrap_or_else(|p| p.into_inner());
        stash.retain(|_, (_, _, at)| at.elapsed() < RECOVERY_TTL);
        if stash.len() >= MAX_RECOVERY && !stash.contains_key(key) {
            let oldest = stash
                .iter()
                .min_by_key(|(_, (_, _, at))| *at)
                .map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                stash.remove(&oldest);
            }
        }
        stash.insert(
            key.to_owned(),
            (fingerprint.to_owned(), output, Instant::now()),
        );
    }

    /// The stored-failed output for this key when the payload matches (taken once).
    pub fn take_output(&self, key: &str, fingerprint: &str) -> Option<ProviderMediaOutput> {
        let mut stash = self.recovery.lock().unwrap_or_else(|p| p.into_inner());
        match stash.get(key) {
            Some((fp, _, at)) if fp == fingerprint && at.elapsed() < RECOVERY_TTL => {
                stash.remove(key).map(|(_, output, _)| output)
            }
            _ => None,
        }
    }
}

pub enum Begin<'a> {
    Cached(Box<MediaGenerationResult>),
    Reserved(InFlightGuard<'a>),
}

pub struct InFlightGuard<'a> {
    cache: &'a IdempotencyCache,
    key: String,
    fingerprint: String,
    completed: bool,
}

impl InFlightGuard<'_> {
    pub fn complete(mut self, result: MediaGenerationResult) {
        let mut entries = self.cache.entries.lock().unwrap_or_else(|p| p.into_inner());
        if entries
            .values()
            .filter(|e| matches!(e, Entry::Completed { .. }))
            .count()
            >= MAX_ENTRIES
        {
            let oldest = entries
                .iter()
                .filter_map(|(key, entry)| match entry {
                    Entry::Completed { stored_at, .. } => Some((key.clone(), *stored_at)),
                    Entry::InFlight { .. } => None,
                })
                .min_by_key(|(_, time)| *time)
                .map(|(key, _)| key);
            if let Some(key) = oldest {
                entries.remove(&key);
            }
        }
        entries.insert(
            self.key.clone(),
            Entry::Completed {
                fingerprint: self.fingerprint.clone(),
                result: Box::new(result),
                stored_at: Instant::now(),
            },
        );
        self.completed = true;
    }
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut entries = self.cache.entries.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(Entry::InFlight { signal, .. }) = entries.remove(&self.key) {
                signal.send_replace(true);
            }
        }
    }
}

impl IdempotencyCache {
    pub fn fingerprint(payload: &serde_json::Value) -> String {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(&bytes);
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// One owner per key. A duplicate with the same fingerprint waits for the owner: it gets the
    /// owner's result, or an [MediaGenError::IdempotencyConflict] when the owner failed or was
    /// cancelled. Waiters never re-submit on their own, because the vendor may already have
    /// accepted (and billed) the owner's job; the key is free again for an explicit client retry.
    pub async fn begin<'a>(
        &'a self,
        key: &str,
        fingerprint: &str,
    ) -> Result<Begin<'a>, MediaGenError> {
        loop {
            let mut waiter = {
                let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
                let now = Instant::now();
                entries.retain(|_, entry| match entry {
                    Entry::InFlight { .. } => true,
                    Entry::Completed { stored_at, .. } => {
                        now.duration_since(*stored_at) < IDEMPOTENCY_TTL
                    }
                });
                match entries.get(key) {
                    Some(Entry::Completed {
                        fingerprint: old,
                        result,
                        ..
                    }) if old == fingerprint => return Ok(Begin::Cached(result.clone())),
                    // Same request already running: wait for it to complete or give up.
                    Some(Entry::InFlight {
                        fingerprint: old,
                        signal,
                    }) if old == fingerprint => signal.subscribe(),
                    Some(_) => {
                        return Err(MediaGenError::IdempotencyConflict(
                            "clientRequestId was already used with different media generation parameters."
                                .into(),
                        ));
                    }
                    None => {
                        let (signal, _) = watch::channel(false);
                        entries.insert(
                            key.to_owned(),
                            Entry::InFlight {
                                fingerprint: fingerprint.to_owned(),
                                signal,
                            },
                        );
                        return Ok(Begin::Reserved(InFlightGuard {
                            cache: self,
                            key: key.to_owned(),
                            fingerprint: fingerprint.to_owned(),
                            completed: false,
                        }));
                    }
                }
            };
            // Completion replaces the owner's entry (dropping the sender) and the loop then reads
            // the cached result; an abandoned owner flags the channel before removing its entry.
            let _ = waiter.changed().await;
            if *waiter.borrow() {
                return Err(MediaGenError::IdempotencyConflict(
                    "An earlier request with this clientRequestId did not finish; retry to submit it again."
                        .into(),
                ));
            }
        }
    }
}
