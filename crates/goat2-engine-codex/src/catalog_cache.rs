//! Dynamic Codex model catalog refresh state (debounced `model/list` on `model/list/changed`)
//! and per-instance `model_catalog_json` cache invalidation across client reconnects.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use goat2_contracts::ServerProviderModel;
use serde_json::Value;
use tokio::time::Instant;

/// Default debounce window coalescing bursts of `model/list/changed` notifications.
pub const DEFAULT_CATALOG_REFRESH_DEBOUNCE: Duration = Duration::from_millis(250);

/// Per-session debounce state machine for `model/list/changed` -> `model/list (cursor: null)`.
#[derive(Debug, Default)]
pub struct CatalogRefreshState {
    debounce_deadline: Option<Instant>,
    in_flight: bool,
    pending_again: bool,
    generation: u64,
    last_provider: Option<String>,
    latest_models: Option<Vec<ServerProviderModel>>,
}

impl CatalogRefreshState {
    /// Record a `model/list/changed` notification, arming or resetting the debounce timer.
    pub fn on_changed(&mut self, model_provider: Option<String>, now: Instant, debounce: Duration) {
        self.last_provider = model_provider;
        if self.in_flight {
            self.pending_again = true;
        } else {
            self.debounce_deadline = Some(now + debounce);
        }
    }

    /// Next debounce deadline for the actor's select loop.
    pub fn deadline(&self) -> Option<Instant> {
        self.debounce_deadline
    }

    /// When the debounce timer has elapsed, claim one refresh generation to run `model/list`.
    pub fn take_due(&mut self, now: Instant) -> Option<u64> {
        let due = self.debounce_deadline?;
        if now < due {
            return None;
        }
        self.debounce_deadline = None;
        if self.in_flight {
            self.pending_again = true;
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = true;
        Some(self.generation)
    }

    /// Finish an in-flight `model/list` refresh. Returns `true` if a new catalog was accepted.
    pub fn on_refreshed(
        &mut self,
        generation: u64,
        models: Option<Vec<ServerProviderModel>>,
        now: Instant,
        debounce: Duration,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.in_flight = false;
        let accepted = if let Some(models) = models {
            self.latest_models = Some(models);
            true
        } else {
            false
        };
        if std::mem::take(&mut self.pending_again) {
            self.debounce_deadline = Some(now + debounce);
        }
        accepted
    }

    /// Most recently refreshed model catalog on this connection.
    pub fn latest_models(&self) -> Option<&[ServerProviderModel]> {
        self.latest_models.as_deref()
    }

    /// Last `modelProvider` hint seen in `model/list/changed`.
    pub fn last_provider(&self) -> Option<&str> {
        self.last_provider.as_deref()
    }
}

#[derive(Debug, Default, Clone)]
struct InstanceCatalogSlot {
    reconnect_epoch: u64,
    model_catalog_json: Option<Value>,
    models: Option<Vec<ServerProviderModel>>,
}

/// Shared per-instance cache of `model_catalog_json` and discovered models, invalidated whenever
/// a client reconnects so stale catalog JSON never survives across app-server restarts.
#[derive(Debug, Default)]
pub struct ModelCatalogCache {
    slots: Mutex<HashMap<String, InstanceCatalogSlot>>,
}

impl ModelCatalogCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, InstanceCatalogSlot>> {
        self.slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Invalidate cached `model_catalog_json` and models on client reconnect for `instance_id`.
    /// Returns the new reconnect epoch.
    pub fn invalidate_on_reconnect(&self, instance_id: &str) -> u64 {
        let mut slots = self.lock();
        let slot = slots.entry(instance_id.to_owned()).or_default();
        slot.reconnect_epoch = slot.reconnect_epoch.saturating_add(1);
        slot.model_catalog_json = None;
        slot.models = None;
        slot.reconnect_epoch
    }

    /// Current reconnect epoch for `instance_id`.
    pub fn reconnect_epoch(&self, instance_id: &str) -> u64 {
        self.lock()
            .get(instance_id)
            .map(|slot| slot.reconnect_epoch)
            .unwrap_or(0)
    }

    /// Store raw `model_catalog_json` bound to `epoch`; ignores stale writes from prior connections.
    pub fn record_catalog_json(&self, instance_id: &str, epoch: u64, catalog: Value) -> bool {
        let mut slots = self.lock();
        let slot = slots.entry(instance_id.to_owned()).or_default();
        if slot.reconnect_epoch != epoch {
            return false;
        }
        slot.model_catalog_json = Some(catalog);
        true
    }

    /// Read cached `model_catalog_json` for `instance_id`, if valid for the current connection.
    pub fn cached_catalog_json(&self, instance_id: &str) -> Option<Value> {
        self.lock()
            .get(instance_id)
            .and_then(|slot| slot.model_catalog_json.clone())
    }

    /// Store refreshed models bound to `epoch`; ignores stale writes from prior connections.
    pub fn record_models(
        &self,
        instance_id: &str,
        epoch: u64,
        models: Vec<ServerProviderModel>,
    ) -> bool {
        let mut slots = self.lock();
        let slot = slots.entry(instance_id.to_owned()).or_default();
        if slot.reconnect_epoch != epoch {
            return false;
        }
        slot.models = Some(models);
        true
    }

    /// Read cached models for `instance_id`.
    pub fn cached_models(&self, instance_id: &str) -> Option<Vec<ServerProviderModel>> {
        self.lock()
            .get(instance_id)
            .and_then(|slot| slot.models.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_refresh_debounces_bursts_and_reconnect_invalidates_model_catalog_json() {
        let mut state = CatalogRefreshState::default();
        let t0 = Instant::now();
        let debounce = Duration::from_millis(50);

        state.on_changed(Some("openai".into()), t0, debounce);
        state.on_changed(
            Some("openai".into()),
            t0 + Duration::from_millis(20),
            debounce,
        );
        assert_eq!(state.take_due(t0 + Duration::from_millis(55)), None);
        let gen1 = state
            .take_due(t0 + Duration::from_millis(75))
            .expect("fires once after burst settles");
        state.on_changed(
            Some("openai".into()),
            t0 + Duration::from_millis(80),
            debounce,
        );
        assert_eq!(state.take_due(t0 + Duration::from_millis(200)), None);
        assert!(state.on_refreshed(
            gen1,
            Some(Vec::new()),
            t0 + Duration::from_millis(90),
            debounce
        ));
        assert!(state.deadline().is_some());

        let cache = ModelCatalogCache::default();
        let ep1 = cache.invalidate_on_reconnect("codex");
        assert!(cache.record_catalog_json("codex", ep1, json!({"models": [{"slug": "a"}]})));
        assert!(cache.cached_catalog_json("codex").is_some());

        let ep2 = cache.invalidate_on_reconnect("codex");
        assert_ne!(ep1, ep2);
        assert_eq!(cache.cached_catalog_json("codex"), None);
        assert!(!cache.record_catalog_json("codex", ep1, json!({"stale": true})));
        assert_eq!(cache.cached_catalog_json("codex"), None);
        assert!(cache.record_catalog_json("codex", ep2, json!({"fresh": true})));
        assert_eq!(
            cache.cached_catalog_json("codex"),
            Some(json!({"fresh": true}))
        );
    }
}
