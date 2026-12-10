//! Request idempotency ledger preventing duplicate paid media generation on retries.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use goat2_contracts::MediaGenerationResult;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::error::MediaGenError;

const IDEMPOTENCY_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_ENTRIES: usize = 512;

#[derive(Debug)]
enum Entry {
    InFlight {
        fingerprint: String,
        signal: watch::Sender<()>,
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
            self.cache
                .entries
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&self.key);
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

    /// A failed or cancelled owner releases its reservation; waiters retry and one becomes owner.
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
                        let (signal, _) = watch::channel(());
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
            // The owner's entry (and with it the sender) is replaced on completion or removed when
            // its guard drops, so this wakes on either outcome; the loop then reads the new state.
            let _ = waiter.changed().await;
        }
    }
}
