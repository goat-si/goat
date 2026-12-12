//! A short-lived in-memory cache of secret values (P15-PR5): process starts that need the same
//! value within [VALUE_CACHE_TTL] read the password manager once. Values are [SecretValue]s, so an
//! entry's bytes are zeroed when it expires, is replaced, is cleared or the cache drops. Nothing here
//! is ever written to disk.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use super::requests::SecretValue;

/// How long a value read for a process start may answer the next one.
pub const VALUE_CACHE_TTL: Duration = Duration::from_secs(60);
/// At most this many values; the oldest goes first.
const MAX_ENTRIES: usize = 256;

#[derive(Default)]
pub(crate) struct ValueCache {
    entries: Mutex<HashMap<String, (SecretValue, Instant)>>,
}

impl ValueCache {
    /// The value under `key` while it is younger than [VALUE_CACHE_TTL]. Expired entries are dropped.
    pub(crate) fn get(&self, key: &str) -> Option<SecretValue> {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        entries.retain(|_, (_, at)| now.duration_since(*at) < VALUE_CACHE_TTL);
        entries.get(key).map(|(value, _)| value.clone())
    }

    pub(crate) fn put(&self, key: String, value: SecretValue) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        entries.retain(|_, (_, at)| now.duration_since(*at) < VALUE_CACHE_TTL);
        if entries.len() >= MAX_ENTRIES
            && !entries.contains_key(&key)
            && let Some(oldest) = (entries.iter())
                .min_by_key(|(_, (_, at))| *at)
                .map(|(key, _)| key.clone())
        {
            entries.remove(&oldest);
        }
        entries.insert(key, (value, Instant::now()));
    }

    pub(crate) fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn entries_expire_after_the_ttl_and_the_oldest_goes_when_full() {
        let cache = ValueCache::default();
        cache.put("a".into(), SecretValue::new("value-a"));
        tokio::time::advance(VALUE_CACHE_TTL - Duration::from_millis(1)).await;
        assert_eq!(cache.get("a").unwrap().expose(), "value-a");
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(cache.get("a").is_none());
        assert_eq!(cache.len(), 0, "an expired value is dropped, not kept");

        for i in 0..MAX_ENTRIES {
            cache.put(format!("k{i}"), SecretValue::new("v"));
            tokio::time::advance(Duration::from_millis(1)).await;
        }
        cache.put("newest".into(), SecretValue::new("v"));
        assert_eq!(cache.len(), MAX_ENTRIES);
        assert!(cache.get("k0").is_none() && cache.get("newest").is_some());
        cache.clear();
        assert_eq!(cache.len(), 0);
    }
}
