//! Pricing override application, LiteLLM catalog refresh, and pricing status helpers.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::super::UsageLedger;
use super::super::pricing_catalog::{
    ModelPriceOverride, PricingCatalog, PricingCatalogStatus, PricingFetcher, PricingOverridesFile,
    parse_litellm_catalog,
};
use super::{BlockingGuard, Inner, UsageLedgerService, to_wire_snapshot};

/// Minimum retry backoff after a failed remote pricing catalog fetch (avoids tight offline retries).
pub const PRICING_REFRESH_ERROR_BACKOFF: Duration = Duration::from_secs(60 * 60);

impl UsageLedgerService {
    /// Applies `update` to the resident [`UsageLedger`] (opening it if needed), updates idle
    /// tracking, and rebuilds/publishes the wire snapshot if a scan has already completed.
    fn with_resident_ledger_and_republish<T>(
        &self,
        update: impl FnOnce(&mut UsageLedger) -> Result<T, String>,
    ) -> Result<T, String> {
        let _blocking = BlockingGuard::enter(&self.inner);
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let mut guard = self.inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let ledger = guard.get_or_insert_with(|| UsageLedger::open(self.inner.config.clone()));
        self.inner.touch_ledger();
        let outcome = update(ledger)?;
        self.inner.wire_cache_dirty.store(true, Ordering::Release);
        if self.has_scanned() && !self.inner.is_shutting_down() {
            let snap = ledger.try_snapshot_local_with_cancel(&self.inner.shutting_down)?;
            let wire = to_wire_snapshot(&snap);
            let saved = ledger.save_cached_wire_snapshot(&wire);
            self.inner.wire_cache_dirty.store(!saved, Ordering::Release);
            let _pub_guard = self
                .inner
                .publish_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.inner.tx.send_replace(wire);
        }
        Ok(outcome)
    }

    /// Validate, persist (when configured), and apply per-host model price overrides,
    /// immediately rebuilding the cached snapshot when a scan has already run.
    pub fn set_pricing_overrides(
        &self,
        overrides: BTreeMap<String, ModelPriceOverride>,
    ) -> Result<(), String> {
        self.with_resident_ledger_and_republish(|ledger| ledger.set_pricing_overrides(overrides))
    }

    /// Parse per-host pricing overrides from a JSON settings value (accepting either
    /// `{ "overrides": { "<model>": ... } }` or a bare `{ "<model>": ... }` map) and apply them.
    pub fn apply_pricing_overrides_json(&self, raw: &Value) -> Result<(), String> {
        let overrides: BTreeMap<String, ModelPriceOverride> = if raw.get("overrides").is_some() {
            serde_json::from_value::<PricingOverridesFile>(raw.clone())
                .map_err(|err| format!("invalid usage pricing overrides: {err}"))?
                .overrides
        } else {
            serde_json::from_value::<BTreeMap<String, ModelPriceOverride>>(raw.clone())
                .map_err(|err| format!("invalid usage pricing overrides: {err}"))?
        };
        self.set_pricing_overrides(overrides)
    }

    /// Reload per-host pricing overrides from `<data_dir>/usage-pricing-overrides.json` (merged
    /// with static config overrides) and rebuild the cached wire snapshot if already scanned.
    pub fn reload_pricing_overrides_from_disk(&self) -> Result<usize, String> {
        let mut merged = BTreeMap::new();
        if let Some(path) = self.inner.config.pricing_overrides_path.as_deref()
            && let Some(file) = PricingOverridesFile::load(path)
        {
            merged.extend(file.overrides);
        }
        for (model, ov) in &self.inner.config.pricing_overrides {
            if !model.trim().is_empty() && ov.validate().is_ok() {
                merged.insert(model.clone(), ov.clone());
            }
        }
        let count = merged.len();
        self.set_pricing_overrides(merged)?;
        Ok(count)
    }

    /// Refresh the LiteLLM pricing catalog from `url` using `fetcher`, atomically persisting
    /// the cache when configured and rebuilding the cached snapshot if already scanned.
    ///
    /// Network fetch and JSON parsing execute outside the ledger mutex so concurrent scans
    /// and queries are never stalled by remote I/O.
    pub fn refresh_pricing_with(
        &self,
        url: &str,
        fetcher: &dyn PricingFetcher,
    ) -> Result<usize, String> {
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let body = fetcher.fetch(url)?;
        if self.inner.is_shutting_down() {
            return Err("usage ledger service shutting down".to_owned());
        }
        let parsed = parse_litellm_catalog(&body)?;
        self.with_resident_ledger_and_republish(|ledger| {
            ledger.install_pricing_entries(url, parsed)
        })
    }

    /// Refresh the LiteLLM pricing catalog asynchronously on Tokio's blocking pool using the
    /// service's configured `pricing_url` and `pricing_fetcher`.
    pub async fn refresh_pricing(&self) -> Result<usize, String> {
        let url = self.inner.config.pricing_url.clone();
        if url.trim().is_empty() {
            return Err("usage pricing URL is empty".to_owned());
        }
        let service = self.clone();
        let fetcher = self.inner.pricing_fetcher.clone();
        tokio::task::spawn_blocking(move || service.refresh_pricing_with(&url, fetcher.as_ref()))
            .await
            .map_err(|err| format!("pricing refresh task failed: {err}"))?
    }

    /// Refresh the LiteLLM pricing catalog if the cache is stale and not currently in-flight or
    /// within the error retry backoff window. Returns `Ok(None)` when skipped.
    pub async fn refresh_pricing_if_stale(&self) -> Result<Option<usize>, String> {
        if self.inner.is_shutting_down() || self.inner.config.pricing_url.trim().is_empty() {
            return Ok(None);
        }
        // Run `pricing_status()` on the blocking pool so an in-progress cold disk scan holding the
        // ledger mutex (or initial pricing cache read from disk) never stalls a Tokio worker.
        let blocking_guard = BlockingGuard::enter(&self.inner);
        if self.inner.is_shutting_down() {
            return Ok(None);
        }
        let service_for_status = self.clone();
        let cache_stale = tokio::task::spawn_blocking(move || {
            let _blocking = blocking_guard;
            if service_for_status.inner.is_shutting_down() {
                return false;
            }
            service_for_status.pricing_status().cache_stale
        })
        .await
        .unwrap_or(false);
        if !cache_stale || self.inner.is_shutting_down() {
            return Ok(None);
        }
        {
            let last_attempt = self
                .inner
                .last_pricing_attempt
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(at) = *last_attempt
                && at.elapsed() < PRICING_REFRESH_ERROR_BACKOFF
            {
                return Ok(None);
            }
        }
        if self
            .inner
            .pricing_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(None);
        }
        struct PricingBusyGuard<'a>(&'a Inner);
        impl Drop for PricingBusyGuard<'_> {
            fn drop(&mut self) {
                self.0.pricing_in_flight.store(false, Ordering::Release);
            }
        }
        let _busy = PricingBusyGuard(&self.inner);

        match self.refresh_pricing().await {
            Ok(count) => {
                *self
                    .inner
                    .last_pricing_attempt
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                Ok(Some(count))
            }
            Err(err) => {
                *self
                    .inner
                    .last_pricing_attempt
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                Err(err)
            }
        }
    }

    /// Return diagnostic status for the active pricing catalog layers.
    pub fn pricing_status(&self) -> PricingCatalogStatus {
        let guard = self.inner.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ledger) = guard.as_ref() {
            ledger.pricing_status()
        } else {
            PricingCatalog::load(&self.inner.config).status()
        }
    }

    pub(super) async fn pricing_refresh_loop(self) {
        let check_interval = self
            .inner
            .config
            .pricing_cache_ttl
            .min(PRICING_REFRESH_ERROR_BACKOFF)
            .max(Duration::from_secs(60));
        loop {
            if let Err(err) = self.refresh_pricing_if_stale().await {
                tracing::debug!(
                    error = %err,
                    "usage pricing catalog refresh skipped; using cached or pinned defaults"
                );
            }
            tokio::time::sleep(check_interval).await;
        }
    }
}
