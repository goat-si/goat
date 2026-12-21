//! Internal Megazord coordinator (`MegazordInner`) state, wake delivery, surface focus & sockets.
//!
//! Enforces strict non-nested lock ordering: no two subsystem mutexes are ever held at the same
//! time, and foreign [`NativeClientWakeListener`] callbacks and drops execute unlocked inside
//! `catch_unwind`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};

use goat2_client_core::pipeline::NativeClientRuntime;

use crate::cache::ConversationCache;
use crate::cache_shell_ffi::{CacheShellHandle, FfiShellCard};
use crate::composer_outbox_ffi::ComposerOutboxHandle;
use crate::core_platform_ffi::{
    DeepLinkRouterHandle, DiagnosticsCollectorHandle, PreferencesStoreHandle,
};
use crate::domains_mvp_ffi::{
    DiffReadStoreHandle, FilesStoreHandle, PrStoreHandle, TerminalStoreHandle,
};
use crate::domains_parity_ffi::{
    GitWriteStoreHandle, LiveViewStoreHandle, MediaStudioStoreHandle, MemoryStoreHandle,
    NotesStoreHandle,
};
use crate::engine::ClientCoreEngine;
use crate::indexes::CardIndexes;
use crate::markdown_ffi::StreamingMarkdownSession;
use crate::notifications_ffi::NotificationCoordinatorHandle;
use crate::pen_transport_ffi::PenTransportManager;
use crate::rpc_ffi::HostRpcClientHandle;
use crate::supervisor_ffi::{FfiSupervisorCommand, SupervisorHandle};
use crate::thread_session_ffi::ThreadSessionHandle;
use crate::workspace_ffi::WorkspaceHandle;

pub(crate) const MAX_DIRTY_SHELL_CARDS: usize = 2_048;
pub(crate) const MAX_KNOWN_SHELL_CARDS: usize = 4_096;
pub(crate) const MAX_ENV_EPOCHS: usize = 256;
pub(crate) const MAX_ACTIVE_MARKDOWN_SLOTS: usize = 64;
const MAX_MANAGED_SOCKETS: usize = 256;
const MAX_DEFERRED_SUPERVISOR_COMMANDS: usize = 64;
const MAX_PENDING_DB_BASELINES: usize = 128;
const MAX_TRACKED_BASELINE_SCOPES: usize = 512;

use super::metrics::AtomicBoundaryMetrics;
use super::types::{FfiManagedSocketInfo, FfiNativeWakeSignal, NativeClientWakeListener};

mod db_persist;
mod inner;

#[cfg(test)]
mod bounds_tests;

pub(crate) struct PendingWake {
    listener: Arc<dyn NativeClientWakeListener>,
    signal: FfiNativeWakeSignal,
    generation: u64,
}

pub(crate) struct RuntimeState {
    pub(crate) runtime: NativeClientRuntime,
    next_listener_id: u64,
    listener: Option<(u64, Arc<dyn NativeClientWakeListener>)>,
    pub(crate) wake_armed: bool,
    pub(crate) wake_generation: u64,
    touch_seq: u64,
    pub(crate) dirty_shell_cards: BTreeMap<(String, String), (u64, u64, FfiShellCard)>,
    pub(crate) shell_flush_epoch: u64,
    pub(crate) dirty_flush_enqueued: bool,
    pub(crate) known_shell_cards: BTreeMap<(String, String), (u64, bool, bool)>,
    stream_epochs: BTreeMap<(String, String), (u64, u64)>,
    env_min_epochs: BTreeMap<String, (u64, u64)>,
    global_min_epoch: u64,
    completed_items: BTreeMap<(String, String, String), (u64, u64)>,
    managed_sockets: BTreeMap<String, (u64, FfiManagedSocketInfo)>,
    managed_socket_policies: BTreeMap<String, (u64, u64, bool, bool)>,
    active_attachments: BTreeMap<String, (String, u64)>,
    pub(crate) failed_card_persist_envs: BTreeSet<String>,
    pub(crate) global_card_persist_dirty: bool,
    pub(crate) deferred_supervisor_commands: VecDeque<FfiSupervisorCommand>,
}

impl RuntimeState {
    fn new() -> Self {
        Self {
            runtime: NativeClientRuntime::new(),
            next_listener_id: 0,
            listener: None,
            wake_armed: true,
            wake_generation: 0,
            touch_seq: 0,
            dirty_shell_cards: BTreeMap::new(),
            shell_flush_epoch: 0,
            dirty_flush_enqueued: false,
            known_shell_cards: BTreeMap::new(),
            stream_epochs: BTreeMap::new(),
            env_min_epochs: BTreeMap::new(),
            global_min_epoch: 0,
            completed_items: BTreeMap::new(),
            managed_sockets: BTreeMap::new(),
            managed_socket_policies: BTreeMap::new(),
            active_attachments: BTreeMap::new(),
            failed_card_persist_envs: BTreeSet::new(),
            global_card_persist_dirty: false,
            deferred_supervisor_commands: VecDeque::new(),
        }
    }

    pub(crate) fn record_active_attachment(
        &mut self,
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
    ) {
        if !self.active_attachments.contains_key(&environment_id)
            && self.active_attachments.len() >= MAX_ENV_EPOCHS
            && let Some(first_key) = self.active_attachments.keys().next().cloned()
        {
            self.active_attachments.remove(&first_key);
        }
        self.active_attachments
            .insert(environment_id, (socket_id, attachment_epoch));
    }

    pub(crate) fn clear_active_attachment(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) {
        if self
            .active_attachments
            .get(environment_id)
            .is_some_and(|(s, e)| s == socket_id && *e == attachment_epoch)
        {
            self.active_attachments.remove(environment_id);
        }
    }

    pub(crate) fn is_attachment_cached_active(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) -> bool {
        self.active_attachments
            .get(environment_id)
            .is_some_and(|(s, e)| s == socket_id && *e == attachment_epoch)
    }

    pub(crate) fn upsert_managed_socket_info(&mut self, info: FfiManagedSocketInfo) {
        let key = info.socket_id.clone();
        if !self.managed_sockets.contains_key(&key)
            && self.managed_sockets.len() >= MAX_MANAGED_SOCKETS
            && let Some(oldest) = self
                .managed_sockets
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.managed_sockets.remove(&oldest);
        }
        let touch = self.next_touch();
        self.managed_sockets.insert(key, (touch, info));
    }

    pub(crate) fn managed_socket_info(&self, socket_id: &str) -> Option<FfiManagedSocketInfo> {
        self.managed_sockets
            .get(socket_id)
            .map(|(_, info)| info.clone())
    }

    /// Insert per-socket policy ONLY if no entry currently exists for `socket_id`, preventing a
    /// duplicate `open_managed_socket_with_options` call from clobbering a live socket's policy.
    pub(crate) fn record_managed_socket_policy_if_absent(
        &mut self,
        socket_id: String,
        token: u64,
        include_schema_binary: bool,
        is_speech: bool,
    ) -> bool {
        if self.managed_socket_policies.contains_key(&socket_id) {
            return false;
        }
        if self.managed_socket_policies.len() >= MAX_MANAGED_SOCKETS
            && let Some(oldest) = self
                .managed_socket_policies
                .iter()
                .min_by_key(|(_, (t, _, _, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.managed_socket_policies.remove(&oldest);
        }
        let touch = self.next_touch();
        self.managed_socket_policies
            .insert(socket_id, (touch, token, include_schema_binary, is_speech));
        true
    }

    /// Upsert per-socket policy fenced by monotonic `token` (never regresses a newer open).
    pub(crate) fn upsert_managed_socket_policy_fenced(
        &mut self,
        socket_id: String,
        token: u64,
        include_schema_binary: bool,
        is_speech: bool,
    ) {
        if let Some((_, existing_token, _, _)) = self.managed_socket_policies.get(&socket_id)
            && *existing_token > token
        {
            return;
        }
        if !self.managed_socket_policies.contains_key(&socket_id)
            && self.managed_socket_policies.len() >= MAX_MANAGED_SOCKETS
            && let Some(oldest) = self
                .managed_socket_policies
                .iter()
                .min_by_key(|(_, (t, _, _, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.managed_socket_policies.remove(&oldest);
        }
        let touch = self.next_touch();
        self.managed_socket_policies
            .insert(socket_id, (touch, token, include_schema_binary, is_speech));
    }

    /// Clear per-socket policy ONLY when its stored `token` matches `expected_token`, so a delayed
    /// `on_close` or failed duplicate `open_socket` can never wipe a reused live socket's policy.
    pub(crate) fn clear_managed_socket_policy_if_token(
        &mut self,
        socket_id: &str,
        expected_token: u64,
    ) {
        if self
            .managed_socket_policies
            .get(socket_id)
            .is_some_and(|(_, tok, _, _)| *tok == expected_token)
        {
            self.managed_socket_policies.remove(socket_id);
        }
    }

    pub(crate) fn managed_socket_policy(&self, socket_id: &str) -> Option<(bool, bool)> {
        self.managed_socket_policies
            .get(socket_id)
            .map(|(_, _, include_sb, is_speech)| (*include_sb, *is_speech))
    }

    pub(crate) fn mark_env_card_persist_failed(&mut self, environment_id: &str) {
        if environment_id.is_empty() {
            self.global_card_persist_dirty = true;
            return;
        }
        if !self.failed_card_persist_envs.contains(environment_id)
            && self.failed_card_persist_envs.len() >= MAX_ENV_EPOCHS
        {
            // Never silently lose a failure fence under cap pressure: escalate to global dirty.
            self.global_card_persist_dirty = true;
            return;
        }
        self.failed_card_persist_envs
            .insert(environment_id.to_owned());
    }

    pub(crate) fn clear_env_card_persist_failed(&mut self, environment_id: &str) {
        self.failed_card_persist_envs.remove(environment_id);
        if self.failed_card_persist_envs.is_empty() {
            self.global_card_persist_dirty = false;
        }
    }

    pub(crate) fn is_env_card_persist_failed(&self, environment_id: &str) -> bool {
        self.global_card_persist_dirty || self.failed_card_persist_envs.contains(environment_id)
    }

    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    pub(crate) fn insert_known_shell_card(
        &mut self,
        key: (String, String),
        is_running: bool,
        needs_you: bool,
    ) -> Option<(bool, bool)> {
        if !self.known_shell_cards.contains_key(&key)
            && self.known_shell_cards.len() >= MAX_KNOWN_SHELL_CARDS
            && let Some(oldest) = self
                .known_shell_cards
                .iter()
                .min_by_key(|(_, (t, _, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.known_shell_cards.remove(&oldest);
        }
        let touch = self.next_touch();
        self.known_shell_cards
            .insert(key, (touch, is_running, needs_you))
            .map(|(_, r, n)| (r, n))
    }

    pub(crate) fn insert_dirty_shell_card(&mut self, key: (String, String), card: FfiShellCard) {
        let epoch = self.shell_flush_epoch;
        self.insert_dirty_shell_card_with_epoch(key, epoch, card);
    }

    pub(crate) fn insert_dirty_shell_card_with_epoch(
        &mut self,
        key: (String, String),
        epoch: u64,
        card: FfiShellCard,
    ) {
        if !self.dirty_shell_cards.contains_key(&key)
            && self.dirty_shell_cards.len() >= MAX_DIRTY_SHELL_CARDS
            && let Some(oldest) = self
                .dirty_shell_cards
                .iter()
                .min_by_key(|(_, (t, _, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.dirty_shell_cards.remove(&oldest);
        }
        let touch = self.next_touch();
        self.dirty_shell_cards.insert(key, (touch, epoch, card));
    }

    pub(crate) fn requeue_dirty_shell_card_if_absent(
        &mut self,
        key: (String, String),
        epoch: u64,
        card: FfiShellCard,
    ) {
        if self.dirty_shell_cards.contains_key(&key) {
            return;
        }
        self.insert_dirty_shell_card_with_epoch(key, epoch, card);
    }

    pub(crate) fn current_stream_epoch(&self, key: &(String, String)) -> u64 {
        let key_epoch = self.stream_epochs.get(key).map_or(0, |(_, e)| *e);
        let env_epoch = self.env_min_epochs.get(&key.0).map_or(0, |(_, e)| *e);
        key_epoch.max(env_epoch).max(self.global_min_epoch)
    }

    pub(crate) fn is_item_completed(
        &self,
        key: &(String, String),
        item_id: &str,
        stream_epoch: u64,
    ) -> bool {
        self.completed_items
            .get(&(key.0.clone(), key.1.clone(), item_id.to_owned()))
            .is_some_and(|(_, completed_epoch)| *completed_epoch >= stream_epoch)
    }

    pub(crate) fn record_completed_item(
        &mut self,
        key: &(String, String),
        item_id: &str,
        stream_epoch: u64,
    ) {
        let item_key = (key.0.clone(), key.1.clone(), item_id.to_owned());
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.completed_items.get_mut(&item_key) {
            *entry_touch = touch;
            if stream_epoch > *existing {
                *existing = stream_epoch;
            }
            return;
        }
        if self.completed_items.len() >= MAX_KNOWN_SHELL_CARDS
            && let Some(oldest) = self
                .completed_items
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.completed_items.remove(&oldest);
        }
        self.completed_items.insert(item_key, (touch, stream_epoch));
    }

    pub(crate) fn advance_stream_epoch(&mut self, key: (String, String), epoch: u64) {
        let touch = self.next_touch();
        self.completed_items
            .retain(|(env, thr, _), (_, e)| !(env == &key.0 && thr == &key.1 && *e < epoch));
        if let Some((entry_touch, existing)) = self.stream_epochs.get_mut(&key) {
            *entry_touch = touch;
            if epoch > *existing {
                *existing = epoch;
            }
            return;
        }
        if self.stream_epochs.len() >= MAX_KNOWN_SHELL_CARDS
            && let Some(oldest) = self
                .stream_epochs
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.stream_epochs.remove(&oldest);
        }
        self.stream_epochs.insert(key, (touch, epoch));
    }

    pub(crate) fn advance_env_epoch(&mut self, environment_id: &str, epoch: u64) {
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.env_min_epochs.get_mut(environment_id) {
            *entry_touch = touch;
            if epoch > *existing {
                *existing = epoch;
            }
        } else {
            if self.env_min_epochs.len() >= MAX_ENV_EPOCHS
                && let Some(oldest) = self
                    .env_min_epochs
                    .iter()
                    .min_by_key(|(_, (t, _))| *t)
                    .map(|(k, _)| k.clone())
            {
                self.env_min_epochs.remove(&oldest);
            }
            self.env_min_epochs
                .insert(environment_id.to_owned(), (touch, epoch));
        }
        self.stream_epochs
            .retain(|(env, _), (_, e)| !(env == environment_id && *e < epoch));
        self.completed_items
            .retain(|(env, _, _), (_, e)| !(env == environment_id && *e < epoch));
    }

    pub(crate) fn advance_global_epoch(&mut self, epoch: u64) {
        if epoch > self.global_min_epoch {
            self.global_min_epoch = epoch;
        }
        self.stream_epochs.retain(|_, (_, e)| *e >= epoch);
        self.env_min_epochs.retain(|_, (_, e)| *e >= epoch);
        self.completed_items.retain(|_, (_, e)| *e >= epoch);
    }

    #[cfg(test)]
    pub(crate) fn stream_epochs_len(&self) -> usize {
        self.stream_epochs.len()
    }

    #[cfg(test)]
    pub(crate) fn completed_items_len(&self) -> usize {
        self.completed_items.len()
    }

    pub(crate) fn push_deferred_supervisor_command(&mut self, cmd: FfiSupervisorCommand) {
        if self.deferred_supervisor_commands.len() >= MAX_DEFERRED_SUPERVISOR_COMMANDS {
            self.deferred_supervisor_commands.pop_front();
        }
        self.deferred_supervisor_commands.push_back(cmd);
    }

    pub(crate) fn take_wake(&mut self) -> Option<PendingWake> {
        let pending = self.runtime.pending_changes();
        if pending == 0 || !self.wake_armed {
            return None;
        }
        let (_, listener) = self.listener.as_ref()?;
        self.wake_armed = false;
        self.wake_generation = self.wake_generation.saturating_add(1);
        Some(PendingWake {
            listener: Arc::clone(listener),
            signal: FfiNativeWakeSignal {
                revision: self.runtime.revision(),
                pending_changes: pending,
            },
            generation: self.wake_generation,
        })
    }

    fn rearm_if_generation(&mut self, generation: u64) {
        if self.wake_generation == generation {
            self.wake_armed = true;
        }
    }
}

pub(crate) struct ActiveMarkdownSlot {
    pub(crate) item_id: Option<String>,
    pub(crate) next_offset_utf16: u64,
    pub(crate) stream_epoch: u64,
    pub(crate) session: Arc<StreamingMarkdownSession>,
}

/// Bounded per-`(environment_id, thread_id)` active streaming Markdown table with monotonic
/// stream-epoch fencing and item-scoped completion fencing preventing any cross-environment,
/// cross-thread, or concurrent flush-vs-finish TOCTOU bleed without ever nesting locks.
#[derive(Default)]
pub(crate) struct ActiveMarkdownMap {
    touch_seq: u64,
    slots: BTreeMap<(String, String), (u64, ActiveMarkdownSlot)>,
    min_epochs: BTreeMap<(String, String), (u64, u64)>,
    env_min_epochs: BTreeMap<String, (u64, u64)>,
    global_min_epoch: u64,
    /// Per-item completion fence `(environment_id, thread_id, item_id) -> (touch, completed_epoch)`
    /// so `item.completed` fences only the completed item without disturbing sibling items or
    /// bumping the thread-wide `stream_epoch`.
    completed_items: BTreeMap<(String, String, String), (u64, u64)>,
}

impl ActiveMarkdownMap {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    pub(crate) fn min_epoch_for(&self, key: &(String, String)) -> u64 {
        let key_min = self.min_epochs.get(key).map_or(0, |(_, e)| *e);
        let env_min = self.env_min_epochs.get(&key.0).map_or(0, |(_, e)| *e);
        key_min.max(env_min).max(self.global_min_epoch)
    }

    pub(crate) fn is_item_fenced(
        &self,
        key: &(String, String),
        item_id: &str,
        stream_epoch: u64,
    ) -> bool {
        if stream_epoch < self.min_epoch_for(key) {
            return true;
        }
        self.completed_items
            .get(&(key.0.clone(), key.1.clone(), item_id.to_owned()))
            .is_some_and(|(_, completed_epoch)| *completed_epoch >= stream_epoch)
    }

    fn record_completed_item(&mut self, key: &(String, String), item_id: &str, stream_epoch: u64) {
        let item_key = (key.0.clone(), key.1.clone(), item_id.to_owned());
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.completed_items.get_mut(&item_key) {
            *entry_touch = touch;
            if stream_epoch > *existing {
                *existing = stream_epoch;
            }
            return;
        }
        if self.completed_items.len() >= MAX_KNOWN_SHELL_CARDS
            && let Some(oldest) = self
                .completed_items
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.completed_items.remove(&oldest);
        }
        self.completed_items.insert(item_key, (touch, stream_epoch));
    }

    fn record_min_epoch(&mut self, key: (String, String), epoch: u64) {
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.min_epochs.get_mut(&key) {
            *entry_touch = touch;
            if epoch > *existing {
                *existing = epoch;
            }
            return;
        }
        if self.min_epochs.len() >= MAX_KNOWN_SHELL_CARDS
            && let Some(oldest) = self
                .min_epochs
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.min_epochs.remove(&oldest);
        }
        self.min_epochs.insert(key, (touch, epoch));
    }

    pub(crate) fn get(&self, key: &(String, String)) -> Option<&ActiveMarkdownSlot> {
        self.slots.get(key).map(|(_, slot)| slot)
    }

    /// Fence `(environment_id, thread_id)` at `epoch` and remove any existing slot whose
    /// `stream_epoch < epoch` (preserving any newer slot already inserted at `>= epoch`).
    pub(crate) fn fence_key(
        &mut self,
        key: &(String, String),
        epoch: u64,
    ) -> Option<ActiveMarkdownSlot> {
        self.record_min_epoch(key.clone(), epoch);
        self.completed_items
            .retain(|(env, thr, _), (_, e)| !(env == &key.0 && thr == &key.1 && *e < epoch));
        if self
            .slots
            .get(key)
            .is_some_and(|(_, slot)| slot.stream_epoch < epoch)
        {
            self.slots.remove(key).map(|(_, slot)| slot)
        } else {
            None
        }
    }

    /// Item-scoped completion fence: records `(key, item_id)` completed at `stream_epoch` without
    /// advancing the thread-wide epoch (so sibling buffered/live items continue undisturbed) and
    /// removes the active markdown slot if it belongs to `item_id` or `is_assistant_message`.
    pub(crate) fn finish_item(
        &mut self,
        key: &(String, String),
        item_id: &str,
        is_assistant_message: bool,
        stream_epoch: u64,
    ) -> Option<ActiveMarkdownSlot> {
        self.record_completed_item(key, item_id, stream_epoch);
        let matches = self.slots.get(key).is_some_and(|(_, slot)| {
            slot.stream_epoch <= stream_epoch
                && (is_assistant_message
                    || slot.item_id.is_none()
                    || slot.item_id.as_deref() == Some(item_id))
        });
        if !matches {
            return None;
        }
        let removed = self.slots.remove(key).map(|(_, slot)| slot);
        if let Some(ref slot) = removed
            && let Some(ref slot_item_id) = slot.item_id
            && slot_item_id != item_id
        {
            self.record_completed_item(key, slot_item_id, slot.stream_epoch);
        }
        removed
    }

    pub(crate) fn fence_environment(
        &mut self,
        environment_id: &str,
        epoch: u64,
    ) -> Vec<ActiveMarkdownSlot> {
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.env_min_epochs.get_mut(environment_id) {
            *entry_touch = touch;
            if epoch > *existing {
                *existing = epoch;
            }
        } else {
            if self.env_min_epochs.len() >= MAX_ENV_EPOCHS
                && let Some(oldest) = self
                    .env_min_epochs
                    .iter()
                    .min_by_key(|(_, (t, _))| *t)
                    .map(|(k, _)| k.clone())
            {
                self.env_min_epochs.remove(&oldest);
            }
            self.env_min_epochs
                .insert(environment_id.to_owned(), (touch, epoch));
        }
        self.min_epochs
            .retain(|(env, _), (_, e)| !(env == environment_id && *e < epoch));
        self.completed_items
            .retain(|(env, _, _), (_, e)| !(env == environment_id && *e < epoch));

        let keys: Vec<(String, String)> = self
            .slots
            .iter()
            .filter(|((env, _), (_, slot))| env == environment_id && slot.stream_epoch < epoch)
            .map(|(k, _)| k.clone())
            .collect();
        let mut removed = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((_, slot)) = self.slots.remove(&key) {
                removed.push(slot);
            }
        }
        removed
    }

    pub(crate) fn fence_all(&mut self, epoch: u64) -> Vec<ActiveMarkdownSlot> {
        if epoch > self.global_min_epoch {
            self.global_min_epoch = epoch;
        }
        self.min_epochs.retain(|_, (_, e)| *e >= epoch);
        self.env_min_epochs.retain(|_, (_, e)| *e >= epoch);
        self.completed_items.retain(|_, (_, e)| *e >= epoch);

        let keys: Vec<(String, String)> = self
            .slots
            .iter()
            .filter(|(_, (_, slot))| slot.stream_epoch < epoch)
            .map(|(k, _)| k.clone())
            .collect();
        let mut removed = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((_, slot)) = self.slots.remove(&key) {
                removed.push(slot);
            }
        }
        removed
    }

    pub(crate) fn clear_all(&mut self) -> Vec<ActiveMarkdownSlot> {
        std::mem::take(&mut self.slots)
            .into_values()
            .map(|(_, slot)| slot)
            .collect()
    }

    pub(crate) fn retain_only(
        &mut self,
        keep_key: Option<&(String, String)>,
    ) -> Vec<ActiveMarkdownSlot> {
        let keys: Vec<(String, String)> = self
            .slots
            .keys()
            .filter(|k| keep_key != Some(*k))
            .cloned()
            .collect();
        let mut removed = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((_, slot)) = self.slots.remove(&key) {
                removed.push(slot);
            }
        }
        removed
    }

    /// Atomically check both thread-wide `min_epoch_for(&key)` AND per-item `completed_items`
    /// under the `active_markdown` lock, rejecting any stale chunk racing with finish/reset/switch.
    pub(crate) fn upsert_for_chunk_fenced(
        &mut self,
        key: (String, String),
        item_id: &str,
        next_offset_utf16: u64,
        stream_epoch: u64,
    ) -> Option<Arc<StreamingMarkdownSession>> {
        if self.is_item_fenced(&key, item_id, stream_epoch) {
            return None;
        }
        let touch = self.next_touch();
        let same_item = self.slots.get(&key).is_some_and(|(_, slot)| {
            slot.stream_epoch == stream_epoch
                && slot
                    .item_id
                    .as_deref()
                    .is_none_or(|existing| existing == item_id)
        });
        if same_item && let Some((entry_touch, slot)) = self.slots.get_mut(&key) {
            *entry_touch = touch;
            if slot.item_id.is_none() {
                slot.item_id = Some(item_id.to_owned());
            }
            slot.next_offset_utf16 = next_offset_utf16;
            return Some(Arc::clone(&slot.session));
        }

        if !self.slots.contains_key(&key)
            && self.slots.len() >= MAX_ACTIVE_MARKDOWN_SLOTS
            && let Some(oldest) = self
                .slots
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.slots.remove(&oldest);
        }

        let session = StreamingMarkdownSession::new();
        let cloned = Arc::clone(&session);
        self.slots.insert(
            key,
            (
                touch,
                ActiveMarkdownSlot {
                    item_id: Some(item_id.to_owned()),
                    next_offset_utf16,
                    stream_epoch,
                    session,
                },
            ),
        );
        Some(cloned)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }
}

struct DbPersistQueue {
    /// Bounded coalesced conversation baseline writes (keyed by scope -> `(touch, submitted_gen, seq, payload)`).
    baselines: BTreeMap<String, (u64, u64, u64, Vec<u8>)>,
    /// Bounded monotonic high-water committed sequence per scope (`scope -> (touch, highest_seq)`),
    /// preventing delayed offloaded writes from regressing newer writes.
    committed_seqs: BTreeMap<String, (u64, u64)>,
    touch_seq: u64,
    in_flight: bool,
    shutdown: bool,
}

impl DbPersistQueue {
    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    fn committed_seq(&self, scope: &str) -> Option<u64> {
        self.committed_seqs.get(scope).map(|(_, seq)| *seq)
    }

    fn record_committed_seq(&mut self, scope: &str, seq: u64) {
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.committed_seqs.get_mut(scope) {
            *entry_touch = touch;
            if seq > *existing {
                *existing = seq;
            }
            return;
        }
        if self.committed_seqs.len() >= MAX_TRACKED_BASELINE_SCOPES
            && let Some(oldest) = self
                .committed_seqs
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.committed_seqs.remove(&oldest);
        }
        self.committed_seqs.insert(scope.to_owned(), (touch, seq));
    }
}

struct DbPersistShared {
    queue: Mutex<DbPersistQueue>,
    work_cv: Condvar,
    idle_cv: Condvar,
}

/// Dedicated lazy single-thread SQLite persistence worker offloading blocking WAL writes off the
/// 2-thread Pen Tokio worker pool (`goat-pen-rs`) so heartbeats and frames never stall.
pub(crate) struct DbPersistWorker {
    shared: Arc<DbPersistShared>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

pub(crate) struct MegazordInner {
    /// Lightweight Level 1 lock serializing non-blocking dual-SQLite lifecycle flag/generation
    /// transitions. NEVER held across blocking SQLite drains, Pen shutdown, or foreign callbacks.
    pub(crate) lifecycle: Mutex<()>,
    /// Monotonic epoch incremented on every lifecycle transition so stale post-drain stages and
    /// reports can never clobber a newer `resume_writes` or return a false `safe_to_suspend`.
    pub(crate) lifecycle_epoch: AtomicU64,
    /// Latched once `shutdown_internal` begins so re-entrant `resume_writes` / `will_resign_active`
    /// cannot resurrect supervisor/failback state after terminal shutdown started.
    pub(crate) shutdown_started: AtomicBool,
    /// Set only after both SQLite pools finish closing in `shutdown_internal`.
    pub(crate) shutdown_complete: AtomicBool,
    pub(crate) self_weak: Weak<MegazordInner>,
    pub(crate) db_worker: DbPersistWorker,
    pub(crate) default_include_schema_binary: bool,
    pub(crate) shell_store_path: PathBuf,
    pub(crate) pen: Arc<PenTransportManager>,
    pub(crate) supervisor: Arc<SupervisorHandle>,
    pub(crate) rpc: Arc<HostRpcClientHandle>,
    pub(crate) engine: Arc<ClientCoreEngine>,
    pub(crate) card_indexes: Arc<CardIndexes>,
    pub(crate) workspace: Arc<WorkspaceHandle>,
    pub(crate) thread_session: Arc<ThreadSessionHandle>,
    pub(crate) composer_outbox: Arc<ComposerOutboxHandle>,
    pub(crate) conversation_cache: Arc<ConversationCache>,
    pub(crate) shell_cache: Arc<CacheShellHandle>,
    pub(crate) diff_read: Arc<DiffReadStoreHandle>,
    pub(crate) files: Arc<FilesStoreHandle>,
    pub(crate) terminal: Arc<TerminalStoreHandle>,
    pub(crate) prs: Arc<PrStoreHandle>,
    pub(crate) git_write: Arc<GitWriteStoreHandle>,
    pub(crate) notes: Arc<NotesStoreHandle>,
    pub(crate) memory: Arc<MemoryStoreHandle>,
    pub(crate) media_studio: Arc<MediaStudioStoreHandle>,
    pub(crate) live_view: Arc<LiveViewStoreHandle>,
    pub(crate) deep_links: Arc<DeepLinkRouterHandle>,
    pub(crate) preferences: Arc<PreferencesStoreHandle>,
    pub(crate) diagnostics: Arc<DiagnosticsCollectorHandle>,
    pub(crate) notifications: Arc<NotificationCoordinatorHandle>,
    pub(crate) runtime: Mutex<RuntimeState>,
    pub(crate) active_markdown: Mutex<ActiveMarkdownMap>,
    /// Monotonic lock-free epoch generator fencing `RuntimeState` and `ActiveMarkdownMap` without
    /// ever nesting locks across concurrent `ingest_raw_frame` / `flush_coalesced` / lifecycle calls.
    pub(crate) stream_epoch_counter: AtomicU64,
    pub(crate) metrics: AtomicBoundaryMetrics,
    pub(crate) listener_failures: AtomicU64,
    pub(crate) cache_writes_enabled: AtomicBool,
    pub(crate) v2_migration_sealed: AtomicBool,
}

impl Drop for MegazordInner {
    fn drop(&mut self) {
        self.cache_writes_enabled.store(false, Ordering::SeqCst);
        self.db_worker.begin_shutdown();
        self.db_worker.join_if_idle();
        // Extract any remaining foreign listener before dropping unlocked inside `catch_unwind`
        // so a panicking foreign destructor can never unwind across Rust drop paths.
        let listener = self
            .runtime
            .get_mut()
            .ok()
            .and_then(|state| state.listener.take().map(|(_, cb)| cb));
        if let Some(cb) = listener {
            let _ = catch_unwind(AssertUnwindSafe(move || drop(cb)));
        }
    }
}
