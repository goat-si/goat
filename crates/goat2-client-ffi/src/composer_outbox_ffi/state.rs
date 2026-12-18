//! Internal state container, budget clamping, and standalone pure UniFFI helpers for
//! `composer_outbox_ffi`.

use goat2_client_core::composer::{
    ComposerStore, extract_trigger, rebase_ios_container_attachment_path, replace_trigger_token,
};
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::outbox_delivery::{OutboxDeliveryEngine, RetryPolicy};

use crate::composer_outbox_ffi::outbox_types::FfiComposerOutboxWakeSignal;
use crate::composer_outbox_ffi::types::{
    FfiComposerError, FfiComposerTriggerMatch, FfiTokenReplacement,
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

pub(crate) struct ComposerOutboxState {
    pub(crate) composer: ComposerStore,
    pub(crate) outbox: OutboxDeliveryEngine,
    pub(crate) wake_armed: bool,
}

impl ComposerOutboxState {
    pub(crate) fn new(policy: RetryPolicy) -> Self {
        Self {
            composer: ComposerStore::new(),
            outbox: OutboxDeliveryEngine::new(policy),
            wake_armed: true,
        }
    }

    pub(crate) fn take_wake(&mut self) -> Option<FfiComposerOutboxWakeSignal> {
        let composer_pending = self.composer.pending_changes();
        let outbox_pending = self.outbox.pending_changes();
        if (composer_pending == 0 && outbox_pending == 0) || !self.wake_armed {
            return None;
        }
        self.wake_armed = false;
        Some(FfiComposerOutboxWakeSignal {
            composer_revision: self.composer.revision(),
            composer_pending_changes: composer_pending,
            outbox_revision: self.outbox.revision(),
            outbox_pending_changes: outbox_pending,
        })
    }
}

pub(crate) fn clamp_drain_budget(byte_budget: u64) -> u64 {
    if byte_budget == 0 {
        DEFAULT_DRAIN_BATCH_BYTES
    } else {
        byte_budget.min(MAX_DRAIN_BUDGET_BYTES)
    }
}
