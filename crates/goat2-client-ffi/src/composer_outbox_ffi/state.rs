//! Internal state container, independent per-queue wake arming, handle locking helpers, and
//! standalone pure UniFFI helpers for `composer_outbox_ffi`.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard, PoisonError};

use goat2_client_core::composer::{
    ComposerDraftKey, ComposerStore, extract_trigger, rebase_ios_container_attachment_path,
    replace_trigger_token,
};
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::outbox_delivery::{OutboxDeliveryEngine, RetryPolicy};

use crate::composer_outbox_ffi::edit_session::ActiveEditSession;
use crate::composer_outbox_ffi::handle::ComposerOutboxHandle;
use crate::composer_outbox_ffi::outbox_types::{FfiComposerOutboxWakeSignal, FfiOutboxError};
use crate::composer_outbox_ffi::types::{
    ComposerOutboxWakeListener, FfiComposerError, FfiComposerTriggerMatch, FfiTokenReplacement,
};

const MAX_DRAIN_BUDGET_BYTES: u64 = 1024 * 1024;

/// Standalone pure `@mention` / `/slash` / `$skill` trigger extractor for Swift & Kotlin editors.
#[uniffi::export]
pub fn composer_extract_trigger(
    text: String,
    cursor_utf16: u32,
) -> Option<FfiComposerTriggerMatch> {
    extract_trigger(&text, cursor_utf16).map(Into::into)
}

/// Standalone pure trigger token replacer preventing mid-sentence double spaces.
#[uniffi::export]
pub fn composer_replace_trigger_token(
    text: String,
    range_start_utf16: u32,
    range_end_utf16: u32,
    insertion: String,
    append_space: bool,
    swallow_trailing_space: bool,
) -> FfiTokenReplacement {
    replace_trigger_token(
        &text,
        range_start_utf16,
        range_end_utf16,
        &insertion,
        append_space,
        swallow_trailing_space,
    )
    .into()
}

/// Standalone pure iOS container-UUID attachment path rebaser.
#[uniffi::export]
pub fn composer_rebase_ios_attachment_path(
    attachment_uri: String,
    current_documents_uri: String,
) -> Result<String, FfiComposerError> {
    rebase_ios_container_attachment_path(&attachment_uri, &current_documents_uri)
        .map_err(Into::into)
}

/// Wake payload paired with which independent queue flag(s) were disarmed for this wake.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingWake {
    pub(crate) signal: FfiComposerOutboxWakeSignal,
    pub(crate) disarmed_composer: bool,
    pub(crate) disarmed_outbox: bool,
}

pub(crate) struct ComposerOutboxState {
    pub(crate) composer: ComposerStore,
    pub(crate) outbox: OutboxDeliveryEngine,
    pub(crate) active_edits: BTreeMap<ComposerDraftKey, ActiveEditSession>,
    /// Independently armed per queue so draining composer vs outbox in any order never permanently
    /// suppresses wakes for the other queue.
    pub(crate) composer_wake_armed: bool,
    pub(crate) outbox_wake_armed: bool,
}

impl ComposerOutboxState {
    pub(crate) fn new(policy: RetryPolicy) -> Self {
        Self {
            composer: ComposerStore::new(),
            outbox: OutboxDeliveryEngine::new(policy),
            active_edits: BTreeMap::new(),
            composer_wake_armed: true,
            outbox_wake_armed: true,
        }
    }

    pub(crate) fn take_wake(&mut self) -> Option<PendingWake> {
        let composer_pending = self.composer.pending_changes();
        let outbox_pending = self.outbox.pending_changes();
        let trigger_composer = composer_pending > 0 && self.composer_wake_armed;
        let trigger_outbox = outbox_pending > 0 && self.outbox_wake_armed;
        if !trigger_composer && !trigger_outbox {
            return None;
        }
        if trigger_composer {
            self.composer_wake_armed = false;
        }
        if trigger_outbox {
            self.outbox_wake_armed = false;
        }
        Some(PendingWake {
            signal: FfiComposerOutboxWakeSignal {
                composer_revision: self.composer.revision(),
                composer_pending_changes: composer_pending,
                outbox_revision: self.outbox.revision(),
                outbox_pending_changes: outbox_pending,
            },
            disarmed_composer: trigger_composer,
            disarmed_outbox: trigger_outbox,
        })
    }

    pub(crate) fn rearm_failed_wake(&mut self, pending: PendingWake) {
        if pending.disarmed_composer {
            self.composer_wake_armed = true;
        }
        if pending.disarmed_outbox {
            self.outbox_wake_armed = true;
        }
    }
}

pub(crate) fn clamp_drain_budget(byte_budget: u64) -> u64 {
    if byte_budget == 0 {
        DEFAULT_DRAIN_BATCH_BYTES
    } else {
        byte_budget.min(MAX_DRAIN_BUDGET_BYTES)
    }
}

impl ComposerOutboxHandle {
    pub(crate) fn lock_state_composer(
        &self,
    ) -> Result<MutexGuard<'_, ComposerOutboxState>, FfiComposerError> {
        self.state.lock().map_err(|_| FfiComposerError::Poisoned)
    }

    pub(crate) fn lock_state_outbox(
        &self,
    ) -> Result<MutexGuard<'_, ComposerOutboxState>, FfiOutboxError> {
        self.state.lock().map_err(|_| FfiOutboxError::Poisoned)
    }

    pub(crate) fn lock_listener(
        &self,
    ) -> MutexGuard<'_, Option<(u64, Arc<dyn ComposerOutboxWakeListener>)>> {
        self.listener.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn mutate_composer<R>(
        &self,
        op: impl FnOnce(&mut ComposerStore) -> Result<R, FfiComposerError>,
    ) -> Result<R, FfiComposerError> {
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let result = op(&mut guard.composer)?;
            let wake = guard.take_wake();
            (result, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub(crate) fn mutate_outbox<R>(
        &self,
        op: impl FnOnce(&mut OutboxDeliveryEngine) -> Result<R, FfiOutboxError>,
    ) -> Result<R, FfiOutboxError> {
        let (result, wake) = {
            let mut guard = self.lock_state_outbox()?;
            let result = op(&mut guard.outbox)?;
            let wake = guard.take_wake();
            (result, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub(crate) fn notify_wake(&self, pending: PendingWake) {
        let listener = { self.lock_listener().as_ref().map(|(_, l)| Arc::clone(l)) };
        let Some(listener) = listener else {
            if let Ok(mut guard) = self.state.lock() {
                guard.rearm_failed_wake(pending);
            }
            return;
        };

        let outcome = catch_unwind(AssertUnwindSafe(|| {
            listener.on_composer_outbox_wake(pending.signal)
        }));
        drop(listener);
        if !matches!(outcome, Ok(Ok(()))) {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut guard) = self.state.lock() {
                guard.rearm_failed_wake(pending);
            }
        }
    }
}
