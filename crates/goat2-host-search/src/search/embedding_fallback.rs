//! Process-local negative cache for unsupported embedding endpoints (PRD Part 3 §2.1).
//!
//! When an embedding endpoint answers HTTP `404`, `405`, or `501`, `(provider_id, endpoint_url)`
//! is recorded for [`UNSUPPORTED_EMBEDDING_TTL`] (24 hours) so callers fall back immediately to
//! FTS5 trigram/keyword search with zero repeated failed HTTP requests. Settings changes clear
//! the cache via [`EmbeddingUnsupportedCache::invalidate_provider`] or
//! [`EmbeddingUnsupportedCache::invalidate_all`].

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Default TTL for unsupported embedding endpoint entries (24 hours).
pub const UNSUPPORTED_EMBEDDING_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Hard upper bound on cached `(provider_id, endpoint_url)` pairs.
const MAX_CACHE_ENTRIES: usize = 256;

/// Returns `true` when an HTTP status code indicates the endpoint does not support embeddings.
#[must_use]
pub const fn is_unsupported_embedding_status(status: u16) -> bool {
    matches!(status, 404 | 405 | 501)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    provider_id: String,
    endpoint_url: String,
}

impl CacheKey {
    fn new(provider_id: &str, endpoint_url: &str) -> Self {
        Self {
            provider_id: provider_id.trim().to_owned(),
            endpoint_url: endpoint_url.trim().trim_end_matches('/').to_owned(),
        }
    }
}

/// Process-local negative cache tracking `(provider_id, endpoint_url)` pairs that returned
/// HTTP 404, 405, or 501.
pub struct EmbeddingUnsupportedCache {
    ttl: Duration,
    entries: Mutex<HashMap<CacheKey, Instant>>,
}

impl Default for EmbeddingUnsupportedCache {
    fn default() -> Self {
        Self::new(UNSUPPORTED_EMBEDDING_TTL)
    }
}

impl EmbeddingUnsupportedCache {
    /// Returns the process-wide shared negative cache.
    pub fn shared() -> &'static Self {
        static CACHE: OnceLock<EmbeddingUnsupportedCache> = OnceLock::new();
        CACHE.get_or_init(Self::default)
    }

    /// Creates a cache with a custom TTL (useful for tests).
    #[must_use]
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Records an HTTP status for `(provider_id, endpoint_url)`. Returns `true` if the status
    /// was cached (`404`, `405`, or `501`), `false` otherwise.
    pub fn record_status(&self, provider_id: &str, endpoint_url: &str, status: u16) -> bool {
        self.record_status_at(provider_id, endpoint_url, status, Instant::now())
    }

    fn record_status_at(
        &self,
        provider_id: &str,
        endpoint_url: &str,
        status: u16,
        now: Instant,
    ) -> bool {
        if !is_unsupported_embedding_status(status) {
            return false;
        }
        let key = CacheKey::new(provider_id, endpoint_url);
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|_, &mut recorded| now.saturating_duration_since(recorded) < self.ttl);
        if !guard.contains_key(&key)
            && guard.len() >= MAX_CACHE_ENTRIES
            && let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, recorded)| **recorded)
                .map(|(k, _)| k.clone())
        {
            guard.remove(&oldest);
        }
        guard.insert(key, now);
        true
    }

    /// Returns `true` when `(provider_id, endpoint_url)` is currently marked unsupported
    /// within the cache TTL, so the caller should skip HTTP and fall back to FTS5 search.
    #[must_use]
    pub fn should_fallback_to_fts(&self, provider_id: &str, endpoint_url: &str) -> bool {
        self.should_fallback_to_fts_at(provider_id, endpoint_url, Instant::now())
    }

    fn should_fallback_to_fts_at(
        &self,
        provider_id: &str,
        endpoint_url: &str,
        now: Instant,
    ) -> bool {
        let key = CacheKey::new(provider_id, endpoint_url);
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(&recorded) = guard.get(&key) else {
            return false;
        };
        if now.saturating_duration_since(recorded) < self.ttl {
            true
        } else {
            guard.remove(&key);
            false
        }
    }

    /// Invalidates all entries for `provider_id` (call when provider settings change).
    pub fn invalidate_provider(&self, provider_id: &str) {
        let trimmed = provider_id.trim();
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|k, _| k.provider_id != trimmed);
    }

    /// Clears the entire negative cache (call on global settings change).
    pub fn invalidate_all(&self) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_404_405_501_and_ignores_transient_statuses() {
        let cache = EmbeddingUnsupportedCache::new(UNSUPPORTED_EMBEDDING_TTL);
        let now = Instant::now();

        for status in [404, 405, 501] {
            let endpoint = format!("https://api.example.com/v1/embed/{status}");
            assert!(!cache.should_fallback_to_fts_at("openai", &endpoint, now));
            assert!(cache.record_status_at("openai", &endpoint, status, now));
            assert!(
                cache.should_fallback_to_fts_at("openai", &endpoint, now),
                "HTTP {status} must trigger immediate FTS5 fallback"
            );
            // Trailing slash normalization hits the same entry.
            assert!(cache.should_fallback_to_fts_at("openai", &format!("{endpoint}/"), now));
        }

        for transient in [200, 401, 403, 429, 500, 502, 503] {
            let endpoint = format!("https://api.example.com/v1/embed/{transient}");
            assert!(!cache.record_status_at("openai", &endpoint, transient, now));
            assert!(
                !cache.should_fallback_to_fts_at("openai", &endpoint, now),
                "HTTP {transient} must not be negatively cached"
            );
        }
    }

    #[test]
    fn ttl_expires_after_24_hours_and_settings_invalidation_clears_entries() {
        let cache = EmbeddingUnsupportedCache::new(UNSUPPORTED_EMBEDDING_TTL);
        let t0 = Instant::now();
        assert!(cache.record_status_at("prov-a", "https://a.test/embed", 404, t0));
        assert!(cache.record_status_at("prov-b", "https://b.test/embed", 501, t0));

        // Still cached just before 24h.
        let before_expiry = t0 + UNSUPPORTED_EMBEDDING_TTL - Duration::from_secs(1);
        assert!(cache.should_fallback_to_fts_at("prov-a", "https://a.test/embed", before_expiry));

        // Expired at 24h.
        let at_expiry = t0 + UNSUPPORTED_EMBEDDING_TTL;
        assert!(!cache.should_fallback_to_fts_at("prov-a", "https://a.test/embed", at_expiry));

        // Provider-specific invalidation only clears that provider.
        assert!(cache.record_status_at("prov-a", "https://a.test/embed", 405, t0));
        cache.invalidate_provider("prov-a");
        assert!(!cache.should_fallback_to_fts_at("prov-a", "https://a.test/embed", t0));
        assert!(cache.should_fallback_to_fts_at("prov-b", "https://b.test/embed", t0));

        // Global invalidation clears everything.
        cache.invalidate_all();
        assert!(!cache.should_fallback_to_fts_at("prov-b", "https://b.test/embed", t0));
    }

    #[test]
    fn cache_evicts_oldest_beyond_capacity() {
        let cache = EmbeddingUnsupportedCache::new(UNSUPPORTED_EMBEDDING_TTL);
        let base = Instant::now();
        for i in 0..(MAX_CACHE_ENTRIES + 8) {
            let url = format!("https://api.example.com/e/{i}");
            assert!(cache.record_status_at("p", &url, 404, base + Duration::from_millis(i as u64)));
        }
        let guard = cache.entries.lock().unwrap();
        assert!(guard.len() <= MAX_CACHE_ENTRIES);
    }
}
