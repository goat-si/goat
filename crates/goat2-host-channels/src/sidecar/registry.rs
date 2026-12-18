//! Registry managing multiple named pluggable external bot sidecar slots.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use futures_util::future::join_all;
use goat2_contracts::sidecar::{SidecarEventEnvelope, SidecarSlotSummary};
use tokio::sync::mpsc;

use super::SidecarError;
use super::config::SidecarSlotConfig;
use super::slot::{SidecarCursorProvider, SidecarSlot};

/// Hard upper bound on concurrently registered external bot sidecar slots per host.
pub const MAX_SIDECAR_SLOTS: usize = 32;

struct RegistryState {
    closed: bool,
    slots: BTreeMap<String, Arc<SidecarSlot>>,
}

/// Thread-safe registry of supervised external bot sidecar slots.
pub struct SidecarRegistry {
    max_slots: usize,
    inner: RwLock<RegistryState>,
}

impl std::fmt::Debug for SidecarRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SidecarRegistry")
            .field("max_slots", &self.max_slots)
            .field("summaries", &self.list_summaries())
            .finish()
    }
}

impl Default for SidecarRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SidecarRegistry {
    /// Creates an empty registry bounded by [`MAX_SIDECAR_SLOTS`].
    pub fn new() -> Self {
        Self {
            max_slots: MAX_SIDECAR_SLOTS,
            inner: RwLock::new(RegistryState {
                closed: false,
                slots: BTreeMap::new(),
            }),
        }
    }

    /// Creates an empty registry with a custom slot cap (clamped to `1..=MAX_SIDECAR_SLOTS`).
    pub fn with_max_slots(max_slots: usize) -> Self {
        Self {
            max_slots: max_slots.clamp(1, MAX_SIDECAR_SLOTS),
            inner: RwLock::new(RegistryState {
                closed: false,
                slots: BTreeMap::new(),
            }),
        }
    }

    /// Validates `config`, registers a new [`SidecarSlot`], and starts its background tasks.
    pub fn register(
        &self,
        config: SidecarSlotConfig,
    ) -> Result<(Arc<SidecarSlot>, mpsc::Receiver<SidecarEventEnvelope>), SidecarError> {
        self.register_with_cursor(config, None)
    }

    /// Like [`SidecarRegistry::register`], resuming every SSE connect of the slot from `cursor`.
    pub fn register_with_cursor(
        &self,
        config: SidecarSlotConfig,
        cursor: Option<Arc<dyn SidecarCursorProvider>>,
    ) -> Result<(Arc<SidecarSlot>, mpsc::Receiver<SidecarEventEnvelope>), SidecarError> {
        let validated = config.validate()?;
        let slot_id = validated.slot_id.clone();

        let mut guard = self.inner.write().expect("sidecar registry lock poisoned");
        if guard.closed {
            return Err(SidecarError::SlotStopped);
        }
        if guard.slots.contains_key(&slot_id) {
            return Err(SidecarError::DuplicateSlot(slot_id));
        }
        if guard.slots.len() >= self.max_slots {
            return Err(SidecarError::RegistryFull {
                max_slots: self.max_slots,
            });
        }

        let (slot, rx) = SidecarSlot::start_with_cursor(config, cursor)?;
        guard.slots.insert(slot_id, Arc::clone(&slot));
        Ok((slot, rx))
    }

    /// Looks up a registered slot by identifier.
    pub fn get(&self, slot_id: &str) -> Option<Arc<SidecarSlot>> {
        let guard = self.inner.read().expect("sidecar registry lock poisoned");
        guard.slots.get(slot_id).cloned()
    }

    /// Returns deterministic, sorted summaries for all currently registered slots.
    pub fn list_summaries(&self) -> Vec<SidecarSlotSummary> {
        let guard = self.inner.read().expect("sidecar registry lock poisoned");
        guard.slots.values().map(|slot| slot.summary()).collect()
    }

    /// Number of currently registered slots.
    pub fn len(&self) -> usize {
        self.inner
            .read()
            .expect("sidecar registry lock poisoned")
            .slots
            .len()
    }

    /// Returns `true` when no slots are registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Removes `slot_id` from the registry and gracefully stops it.
    ///
    /// Returns `Ok(true)` if the slot existed and was stopped, or `Ok(false)` if not found.
    pub async fn unregister_and_stop(&self, slot_id: &str) -> Result<bool, SidecarError> {
        let removed = {
            let mut guard = self.inner.write().expect("sidecar registry lock poisoned");
            guard.slots.remove(slot_id)
        };
        match removed {
            Some(slot) => {
                slot.stop().await?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Removes `slot_id` and stops its tasks without `POST /shutdown`; the sidecar keeps running.
    /// Returns whether the slot was registered.
    pub async fn unregister_and_halt(&self, slot_id: &str) -> bool {
        let removed = {
            let mut guard = self.inner.write().expect("sidecar registry lock poisoned");
            guard.slots.remove(slot_id)
        };
        match removed {
            Some(slot) => {
                slot.halt().await;
                true
            }
            None => false,
        }
    }

    /// Closes the registry and halts every slot without `POST /shutdown` (host shutdown: the
    /// sidecar processes are not the host's to stop).
    pub async fn halt_all(&self) {
        let drained: Vec<Arc<SidecarSlot>> = {
            let mut guard = self.inner.write().expect("sidecar registry lock poisoned");
            guard.closed = true;
            std::mem::take(&mut guard.slots).into_values().collect()
        };
        join_all(drained.iter().map(|slot| slot.halt())).await;
    }

    /// Unregisters and gracefully stops all slots concurrently, closing the registry
    /// against further registrations.
    pub async fn shutdown_all(&self) -> Result<(), SidecarError> {
        let drained: Vec<Arc<SidecarSlot>> = {
            let mut guard = self.inner.write().expect("sidecar registry lock poisoned");
            guard.closed = true;
            std::mem::take(&mut guard.slots).into_values().collect()
        };

        let results = join_all(
            drained
                .into_iter()
                .map(|slot| async move { slot.stop().await }),
        )
        .await;
        for result in results {
            result?;
        }
        Ok(())
    }
}
