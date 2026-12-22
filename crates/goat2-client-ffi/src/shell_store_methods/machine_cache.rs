//! Offline cache sizes per machine, and clearing them (`NativeClientHandle`).
//!
//! Both databases mix copies the host sends again with things only this phone has: unsent notes and bot
//! messages, drafts, the paired machine catalog, removed-machine markers, migration markers. So nothing here
//! clears a table, a namespace of unknown content or "everything volatile". It deletes the rows listed in
//! this file and no others:
//!
//! | database | rows |
//! |---|---|
//! | `conversations.sqlite` | thread baselines, shell cards, card cursors, the React Native app's cache keys |
//! | `shell-store.sqlite` | shell cards, host snapshots (`shell_snapshot`), offline artifacts (`artifacts`, on Android `artifacts.cache.v1.{machine id}`) |

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use goat2_client_cache::kv::is_protected_durable;
use goat2_client_cache::{CacheWrite, MAX_OPS_PER_BATCH, MAX_SHELL_CARDS_PAGE};
use goat2_client_core::domains::artifacts::{ARTIFACT_CACHE_KEY_PREFIX, ARTIFACT_CACHE_NAMESPACE};
use goat2_client_core::pipeline::types::SHELL_SNAPSHOT_NAMESPACE;

use crate::cache::{
    CARD_CURSOR_PREFIX, CacheReadClass, CacheWriteClass, ConversationCache, card_cursor_machine,
    remove_card_cursor,
};
use crate::cache_shell_ffi::{
    CacheShellError, CacheShellHandle, FfiKvEntry, FfiShellCardCountFilter, FfiShellCardPageQuery,
};
use crate::native_client_ffi::{FfiNativeClientError, NativeClientHandle};
use crate::shell_store_ffi::FfiCardQueryFilter;

/// Cache keys the React Native app left in `conversations.sqlite`, or the importer moved to
/// `legacy_kv`. This is that app's own list (`DISPOSABLE_CACHE_KV_PREFIXES` and
/// `DISPOSABLE_CACHE_KV_KEYS` in `apps/mobile/src/persistence/rustShellStoreTypes.ts`).
const REACT_NATIVE_CACHE_PREFIXES: [&str; 4] = [
    "goat2:shell-",
    "goat2:thread-",
    "goat2:conversation-cache-",
    "hot-shell:v1",
];
const BOT_ROSTER_SCOPE: &str = "[\"bot-roster\",";
const LEGACY_KV_NAMESPACE: &str = "legacy_kv";
/// Snapshot rows are `{kind}:{machine id}` (`goat2_client_core::pipeline::runtime`).
const SNAPSHOT_KINDS: [&str; 8] = [
    "inbox",
    "projects",
    "fleet",
    "fleet_summary",
    "host_status",
    "bot_roster",
    "usage",
    "settings",
];
/// Values reach 1 MiB, so rows are read a few at a time.
const KV_PAGE: u32 = 16;
const SHELL_CARD_PAGE: u32 = 100;
/// Reads rows whatever their expiry: an expired copy still takes space.
const ANY_EXPIRY: i64 = 0;

/// What one machine's offline copies take, in stored bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiMachineCacheSize {
    /// The environment id its cards and threads are stored under.
    pub machine_id: String,
    /// Conversations that can be read offline.
    pub thread_count: u32,
    pub thread_bytes: u64,
    /// Thread and bot rows of the lists.
    pub card_count: u32,
    pub card_bytes: u64,
    /// Card cursor, host snapshots and offline artifacts.
    pub other_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiCacheSizes {
    /// Largest first.
    pub machines: Vec<FfiMachineCacheSize>,
    /// Cached rows that belong to no single machine. Only `clear_all_caches` removes them.
    pub shared_bytes: u64,
    /// What `clear_all_caches` removes: every machine plus `shared_bytes`.
    pub clearable_bytes: u64,
    /// Both database files on disk with their write-ahead logs. This also holds rows that are never
    /// cleared (unsent notes, drafts, pairings), indexes and free pages.
    pub file_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiCacheClearReport {
    /// Stored bytes of the removed rows.
    pub cleared_bytes: u64,
    /// `FfiCacheSizes::file_bytes` before and after. A database made before incremental vacuum was turned
    /// on reuses its free pages and keeps its size.
    pub file_bytes_before: u64,
    pub file_bytes_after: u64,
}

#[uniffi::export]
impl NativeClientHandle {
    /// Measures the offline cache of every machine. Reads all cached rows, so call it off the main thread.
    pub fn machine_cache_sizes(&self) -> Result<FfiCacheSizes, FfiNativeClientError> {
        self.on_caches(|caches| caches.sizes())
    }

    /// Removes one machine's offline copies and gives the space back. Unsent notes and messages, drafts,
    /// pairings and every other machine stay. Safe to repeat after an error.
    ///
    /// The saved thread list of the machine is empty afterwards. If the machine is connected, call
    /// `clear_card_sync_cursor`, drop the cursor held in memory and subscribe to its cards again. Until then its
    /// cursor is not saved, so a restart loads the full list.
    pub fn clear_machine_cache(
        &self,
        machine_id: String,
    ) -> Result<FfiCacheClearReport, FfiNativeClientError> {
        if machine_id.trim().is_empty() {
            return Err(FfiNativeClientError::InvalidInput {
                field: "machine_id".into(),
                reason: "must not be empty".into(),
            });
        }
        self.on_caches(|caches| caches.clear(Some(&machine_id)))
    }

    /// Removes the offline copies of every machine and gives the space back. Unsent notes and messages,
    /// drafts and pairings stay. Safe to repeat after an error. Afterwards every connected machine needs its
    /// cards again, as after `clear_machine_cache`.
    pub fn clear_all_caches(&self) -> Result<FfiCacheClearReport, FfiNativeClientError> {
        self.on_caches(|caches| caches.clear(None))
    }
}

impl NativeClientHandle {
    /// Runs `work` after every queued card write and before the next one.
    fn on_caches<T>(
        &self,
        work: impl FnOnce(&Caches) -> Result<T, FfiNativeClientError>,
    ) -> Result<T, FfiNativeClientError> {
        let caches = Caches {
            conversations: self.conversation_cache(),
            shell: self.shell_cache(),
        };
        let queue = caches.shell.shell_write_queue();
        catch_unwind(AssertUnwindSafe(|| {
            queue.run_serialized_sync(|| work(&caches))
        }))
        .unwrap_or_else(|_| {
            Err(FfiNativeClientError::Internal {
                reason: "panic caught while reading or clearing the offline cache".into(),
            })
        })
    }
}

fn conversations_failed(error: impl std::fmt::Display) -> FfiNativeClientError {
    FfiNativeClientError::SubsystemFailed {
        subsystem: "conversation_cache".into(),
        reason: error.to_string(),
    }
}

fn shell_failed(error: impl std::fmt::Display) -> FfiNativeClientError {
    FfiNativeClientError::SubsystemFailed {
        subsystem: "shell_cache".into(),
        reason: error.to_string(),
    }
}

fn len(text: &str) -> u64 {
    text.len() as u64
}

/// The machine of a conversation scope: `{machine}:{thread}`, or from the React Native app
/// `["machine","thread"]` and `["bot-roster",1,"machine",…]`. Both ids may hold colons, so the longest known
/// machine id wins. `None` is a scope of unknown content.
fn scope_machine(scope: &str, known: &BTreeSet<String>) -> Option<String> {
    if scope.starts_with('[') {
        let parts: Vec<serde_json::Value> = serde_json::from_str(scope).ok()?;
        let machine = match parts.as_slice() {
            [machine, thread] if thread.is_string() => machine,
            [kind, _, machine, _] if kind == "bot-roster" => machine,
            _ => return None,
        };
        return machine.as_str().map(ToOwned::to_owned);
    }
    let owned_by = |machine: &str| {
        scope
            .strip_prefix(machine)
            .and_then(|rest| rest.strip_prefix(':'))
            .is_some_and(|thread| !thread.is_empty())
    };
    known
        .iter()
        .filter(|machine| owned_by(machine))
        .max_by_key(|machine| machine.len())
        .cloned()
        .or_else(|| {
            let (machine, thread) = scope.split_once(':')?;
            (!machine.is_empty() && !thread.is_empty()).then(|| machine.to_owned())
        })
}

/// Android keeps each machine's artifacts in a namespace of its own
/// (`PrefixedArtifactKeyValueStore` in `LiveGoatRichContentArtifacts.kt`). `None` when the id is too long to be one.
fn android_artifact_namespace(machine_id: &str) -> Option<String> {
    const MAX_NAMESPACE_BYTES: usize = 256;
    let namespace = format!("artifacts.cache.v1.{machine_id}");
    (namespace.len() <= MAX_NAMESPACE_BYTES).then_some(namespace)
}

fn artifact_base(machine_id: &str) -> String {
    format!("{ARTIFACT_CACHE_KEY_PREFIX}:{machine_id}:")
}

/// The machine of an artifact row. Every machine with artifacts has a `list` or `details` row.
fn artifact_machine(key: &str) -> Option<&str> {
    let rest = key
        .strip_prefix(ARTIFACT_CACHE_KEY_PREFIX)?
        .strip_prefix(':')?;
    rest.strip_suffix(":list")
        .or_else(|| rest.strip_suffix(":details"))
        .filter(|machine| !machine.is_empty())
}

struct Caches {
    conversations: Arc<ConversationCache>,
    shell: Arc<CacheShellHandle>,
}

/// Rows of the cache, by what they belong to.
#[derive(Default)]
struct Contents {
    machines: BTreeMap<String, FfiMachineCacheSize>,
    shared_bytes: u64,
    scopes: Vec<(String, String)>,
}

impl Contents {
    fn machine(&mut self, machine_id: &str) -> &mut FfiMachineCacheSize {
        self.machines
            .entry(machine_id.to_owned())
            .or_insert_with(|| FfiMachineCacheSize {
                machine_id: machine_id.to_owned(),
                ..FfiMachineCacheSize::default()
            })
    }

    fn add_card(&mut self, machine_id: &str, bytes: u64) {
        let machine = self.machine(machine_id);
        machine.card_count = machine.card_count.saturating_add(1);
        machine.card_bytes += bytes;
    }
}

impl Caches {
    /// A phone that never needed `shell-store.sqlite` does not get one from being measured.
    fn has_shell_store(&self) -> bool {
        self.shell.open_connection_count() > 0 || Path::new(&self.shell.path()).exists()
    }

    fn file_bytes(&self) -> u64 {
        [self.conversations.path(), self.shell.path()]
            .iter()
            .flat_map(|path| [path.clone(), format!("{path}-wal")])
            .filter_map(|path| std::fs::metadata(path).ok())
            .map(|file| file.len())
            .sum()
    }

    fn sizes(&self) -> Result<FfiCacheSizes, FfiNativeClientError> {
        let contents = self.contents(None)?;
        let mut machines: Vec<FfiMachineCacheSize> = contents.machines.into_values().collect();
        machines.retain(|machine| machine.total_bytes > 0);
        machines.sort_by_key(|machine| std::cmp::Reverse(machine.total_bytes));
        let of_machines: u64 = machines.iter().map(|machine| machine.total_bytes).sum();
        Ok(FfiCacheSizes {
            machines,
            shared_bytes: contents.shared_bytes,
            clearable_bytes: of_machines + contents.shared_bytes,
            file_bytes: self.file_bytes(),
        })
    }

    /// Reads every clearable row. `target` is a machine to tell apart from longer ids even when nothing else
    /// names it.
    fn contents(&self, target: Option<&str>) -> Result<Contents, FfiNativeClientError> {
        let mut contents = Contents::default();
        if let Some(target) = target {
            contents.machine(target);
        }
        self.read_conversation_cards(&mut contents)?;
        self.read_conversation_kv(&mut contents)?;
        let has_shell_store = self.has_shell_store();
        if has_shell_store {
            self.read_shell_cards(&mut contents).map_err(shell_failed)?;
            self.find_shell_machines(&mut contents)
                .map_err(shell_failed)?;
        }
        self.read_scopes(&mut contents)?;
        if has_shell_store {
            self.read_shell_kv(&mut contents).map_err(shell_failed)?;
        }
        for machine in contents.machines.values_mut() {
            machine.total_bytes = machine.thread_bytes + machine.card_bytes + machine.other_bytes;
        }
        Ok(contents)
    }

    fn read_conversation_cards(&self, contents: &mut Contents) -> Result<(), FfiNativeClientError> {
        let mut cursor = None;
        loop {
            let page = self
                .conversations
                .query_cards(
                    self.conversations.generation(),
                    CacheReadClass::Required,
                    FfiCardQueryFilter::default(),
                    cursor,
                    MAX_SHELL_CARDS_PAGE,
                )
                .map_err(conversations_failed)?;
            for card in &page.cards {
                let text = [
                    &card.machine_id,
                    &card.thread_id,
                    &card.project_id,
                    &card.title,
                    &card.status,
                ];
                let links = [&card.parent_thread_id, &card.launcher_key];
                let bytes = text.into_iter().map(|text| len(text)).sum::<u64>()
                    + links
                        .into_iter()
                        .flatten()
                        .map(|text| len(text))
                        .sum::<u64>()
                    + card.payload.len() as u64;
                contents.add_card(&card.machine_id, bytes);
            }
            cursor = page.next_cursor;
            if !page.has_more || cursor.is_none() {
                return Ok(());
            }
        }
    }

    fn read_conversation_kv(&self, contents: &mut Contents) -> Result<(), FfiNativeClientError> {
        for prefix in [CARD_CURSOR_PREFIX]
            .iter()
            .chain(&REACT_NATIVE_CACHE_PREFIXES)
        {
            let mut after = None;
            loop {
                let rows = self
                    .conversations
                    .list_kv_prefix(
                        self.conversations.generation(),
                        CacheReadClass::Required,
                        (*prefix).to_owned(),
                        after,
                        None,
                        KV_PAGE,
                    )
                    .map_err(conversations_failed)?;
                for row in &rows {
                    let bytes = len(&row.key) + row.value.len() as u64;
                    match card_cursor_machine(&row.key) {
                        Some(machine) => contents.machine(machine).other_bytes += bytes,
                        None if *prefix != CARD_CURSOR_PREFIX => contents.shared_bytes += bytes,
                        None => {}
                    }
                }
                match rows.last() {
                    Some(row) => after = Some(row.key.clone()),
                    None => break,
                }
            }
        }
        Ok(())
    }

    fn read_scopes(&self, contents: &mut Contents) -> Result<(), FfiNativeClientError> {
        let generation = self.conversations.generation();
        let read = CacheReadClass::Required;
        let mut known: BTreeSet<String> = contents.machines.keys().cloned().collect();
        let scopes = self
            .conversations
            .list_scopes(generation, read)
            .map_err(conversations_failed)?;
        known.extend(
            scopes
                .iter()
                .filter(|scope| scope.starts_with('['))
                .filter_map(|scope| scope_machine(scope, &BTreeSet::new())),
        );
        for scope in scopes {
            let Some(machine_id) = scope_machine(&scope, &known) else {
                continue;
            };
            let Some(stored) = self
                .conversations
                .load_scope(generation, read, scope.clone())
                .map_err(conversations_failed)?
            else {
                continue;
            };
            let deltas: usize = stored.deltas.iter().map(|delta| delta.payload.len()).sum();
            let machine = contents.machine(&machine_id);
            let bytes = len(&scope) + (stored.baseline.len() + deltas) as u64;
            if scope.starts_with(BOT_ROSTER_SCOPE) {
                machine.other_bytes += bytes;
            } else {
                machine.thread_count = machine.thread_count.saturating_add(1);
                machine.thread_bytes += bytes;
            }
            contents.scopes.push((machine_id, scope));
        }
        Ok(())
    }

    fn scan(&self, namespace: &str, prefix: &str) -> Result<Vec<FfiKvEntry>, CacheShellError> {
        // One scan returns at most 8 MiB and fails above it. Fewer rows then still fit.
        let mut limit = 1_000;
        loop {
            let rows = self.shell.kv_prefix_scan(
                self.shell.generation(),
                CacheReadClass::Required,
                namespace.to_owned(),
                prefix.to_owned(),
                Some(limit),
                ANY_EXPIRY,
            );
            match rows {
                Err(CacheShellError::InvalidInput { .. }) if limit > 1 => limit /= 4,
                rows => return rows,
            }
            limit = limit.max(1);
        }
    }

    fn stored_bytes(&self, namespace: &str) -> Result<u64, CacheShellError> {
        let (generation, read) = (self.shell.generation(), CacheReadClass::Required);
        let stats =
            self.shell
                .kv_stats(generation, read, Some(namespace.to_owned()), ANY_EXPIRY)?;
        Ok(stats.total_bytes)
    }

    fn read_shell_cards(&self, contents: &mut Contents) -> Result<(), CacheShellError> {
        let mut cursor = None;
        loop {
            let page = self.shell.cards_query_page(
                self.shell.generation(),
                CacheReadClass::Required,
                FfiShellCardPageQuery {
                    environment_id: None,
                    kind: None,
                    status: None,
                    owned_only: false,
                    cursor,
                    limit: Some(SHELL_CARD_PAGE),
                },
            )?;
            for card in &page.items {
                let text = [
                    &card.environment_id,
                    &card.thread_id,
                    &card.kind,
                    &card.title,
                    &card.subtitle,
                    &card.project_id,
                    &card.status,
                    &card.json_blob,
                ];
                let bytes = text.into_iter().map(|text| len(text)).sum();
                contents.add_card(&card.environment_id, bytes);
            }
            cursor = page.next_cursor;
            if !page.has_more || cursor.is_none() {
                return Ok(());
            }
        }
    }

    /// Adds machines only a snapshot or an artifact list names. Their rows are measured later.
    fn find_shell_machines(&self, contents: &mut Contents) -> Result<(), CacheShellError> {
        for row in self.scan(SHELL_SNAPSHOT_NAMESPACE, "")? {
            if let Some((_, machine_id)) = row.key.split_once(':') {
                contents.machine(machine_id);
            }
        }
        for row in self.scan(ARTIFACT_CACHE_NAMESPACE, ARTIFACT_CACHE_KEY_PREFIX)? {
            if let Some(machine_id) = artifact_machine(&row.key) {
                contents.machine(machine_id);
            }
        }
        Ok(())
    }

    fn read_shell_kv(&self, contents: &mut Contents) -> Result<(), CacheShellError> {
        let bytes_of = |rows: &[FfiKvEntry]| -> u64 {
            rows.iter()
                .map(|row| len(&row.namespace) + len(&row.key) + len(&row.value))
                .sum()
        };
        // What no machine is found for counts as shared, so the total is always the real one.
        let mut unassigned = self.stored_bytes(SHELL_SNAPSHOT_NAMESPACE)?
            + self.stored_bytes(ARTIFACT_CACHE_NAMESPACE)?;
        for machine in contents.machines.values_mut() {
            let mut bytes = 0;
            for key in snapshot_keys(&machine.machine_id) {
                let row = self.shell.kv_get(
                    self.shell.generation(),
                    CacheReadClass::Required,
                    SHELL_SNAPSHOT_NAMESPACE.to_owned(),
                    key,
                    ANY_EXPIRY,
                )?;
                bytes += bytes_of(row.as_slice());
            }
            for prefix in artifact_rows(&machine.machine_id) {
                bytes += bytes_of(&self.scan(ARTIFACT_CACHE_NAMESPACE, &prefix)?);
            }
            unassigned = unassigned.saturating_sub(bytes);
            if let Some(namespace) = android_artifact_namespace(&machine.machine_id) {
                bytes += self.stored_bytes(&namespace)?;
            }
            machine.other_bytes += bytes;
        }
        contents.shared_bytes += unassigned;
        for prefix in REACT_NATIVE_CACHE_PREFIXES {
            contents.shared_bytes += bytes_of(&self.scan(LEGACY_KV_NAMESPACE, prefix)?);
        }
        Ok(())
    }

    /// Clears one machine, or all of them.
    fn clear(&self, target: Option<&str>) -> Result<FfiCacheClearReport, FfiNativeClientError> {
        let file_bytes_before = self.file_bytes();
        let contents = self.contents(target)?;
        let machines: Vec<&FfiMachineCacheSize> = contents
            .machines
            .values()
            .filter(|machine| target.is_none_or(|target| machine.machine_id == target))
            .collect();
        let mut cleared_bytes: u64 = machines.iter().map(|machine| machine.total_bytes).sum();
        if target.is_none() {
            cleared_bytes += contents.shared_bytes;
        }
        let machine_ids: Vec<&str> = match target {
            Some(target) => vec![target],
            None => machines.iter().map(|m| m.machine_id.as_str()).collect(),
        };

        self.clear_conversations(target, &machine_ids, &contents)?;
        if self.has_shell_store() {
            self.clear_shell_store(target, &machine_ids)
                .map_err(shell_failed)?;
            // Deleting rows only frees pages. Trimming hands them back to the file system.
            self.shell.trim_memory().map_err(shell_failed)?;
        }
        self.conversations.trim_memory();
        Ok(FfiCacheClearReport {
            cleared_bytes,
            file_bytes_before,
            file_bytes_after: self.file_bytes(),
        })
    }

    fn clear_conversations(
        &self,
        target: Option<&str>,
        machine_ids: &[&str],
        contents: &Contents,
    ) -> Result<(), FfiNativeClientError> {
        let commit = |ops: Vec<CacheWrite>| {
            self.conversations
                .commit(
                    self.conversations.generation(),
                    CacheWriteClass::Essential,
                    CacheWrite::Batch(ops),
                )
                .map_err(conversations_failed)
        };
        // One transaction, so a saved cursor never describes cards that are gone.
        let ops = match target {
            Some(machine_id) => {
                let mut ops = Vec::from(remove_card_cursor(machine_id));
                ops.push(CacheWrite::ClearShellMachine {
                    machine_id: machine_id.to_owned(),
                });
                ops
            }
            None => vec![
                CacheWrite::ClearKvPrefix {
                    prefix: CARD_CURSOR_PREFIX.to_owned(),
                },
                CacheWrite::ClearAllShellCards,
            ],
        };
        commit(ops)?;
        self.conversations.fence_card_cursors(target);
        let scopes: Vec<CacheWrite> = contents
            .scopes
            .iter()
            .filter(|(machine_id, _)| machine_ids.contains(&machine_id.as_str()))
            .map(|(_, scope)| CacheWrite::RemoveScope {
                scope: scope.clone(),
            })
            .collect();
        for ops in scopes.chunks(MAX_OPS_PER_BATCH - 1) {
            commit(ops.to_vec())?;
        }
        if target.is_none() {
            commit(
                REACT_NATIVE_CACHE_PREFIXES
                    .iter()
                    .map(|prefix| CacheWrite::ClearKvPrefix {
                        prefix: (*prefix).to_owned(),
                    })
                    .collect(),
            )?;
        }
        Ok(())
    }

    fn clear_shell_store(
        &self,
        target: Option<&str>,
        machine_ids: &[&str],
    ) -> Result<(), CacheShellError> {
        let write = CacheWriteClass::Essential;
        let environments: Vec<String> = match target {
            Some(target) => vec![target.to_owned()],
            None => self
                .shell
                .cards_counts(
                    self.shell.generation(),
                    CacheReadClass::Required,
                    FfiShellCardCountFilter {
                        environment_id: None,
                        kind: None,
                        owned_only: false,
                    },
                )?
                .by_environment
                .into_iter()
                .map(|bucket| bucket.key)
                .collect(),
        };
        for environment_id in environments {
            self.shell.cards_sync_environment(
                self.shell.generation(),
                write,
                environment_id,
                None,
                Vec::new(),
            )?;
        }
        for machine_id in machine_ids {
            if let Some(namespace) = android_artifact_namespace(machine_id) {
                self.delete_namespace(namespace)?;
            }
        }
        if target.is_none() {
            self.delete_namespace(SHELL_SNAPSHOT_NAMESPACE.to_owned())?;
            self.delete_namespace(ARTIFACT_CACHE_NAMESPACE.to_owned())?;
            for prefix in REACT_NATIVE_CACHE_PREFIXES {
                self.delete_prefix(LEGACY_KV_NAMESPACE, prefix)?;
            }
            return Ok(());
        }
        for machine_id in machine_ids {
            for key in snapshot_keys(machine_id) {
                self.delete_row(SHELL_SNAPSHOT_NAMESPACE, key)?;
            }
            for prefix in artifact_rows(machine_id) {
                self.delete_prefix(ARTIFACT_CACHE_NAMESPACE, &prefix)?;
            }
        }
        Ok(())
    }

    /// Only for namespaces that hold nothing but cached copies.
    fn delete_namespace(&self, namespace: String) -> Result<u64, CacheShellError> {
        let write = CacheWriteClass::Essential;
        self.shell
            .kv_delete_namespace(self.shell.generation(), write, namespace)
    }

    fn delete_row(&self, namespace: &str, key: String) -> Result<bool, CacheShellError> {
        if is_protected_durable(namespace, &key) {
            return Ok(false);
        }
        self.shell.kv_delete(
            self.shell.generation(),
            CacheWriteClass::Essential,
            namespace.to_owned(),
            key,
        )
    }

    fn delete_prefix(&self, namespace: &str, prefix: &str) -> Result<(), CacheShellError> {
        loop {
            let mut deleted = false;
            for row in self.scan(namespace, prefix)? {
                deleted |= self.delete_row(namespace, row.key)?;
            }
            if !deleted {
                return Ok(());
            }
        }
    }
}

fn snapshot_keys(machine_id: &str) -> [String; 8] {
    SNAPSHOT_KINDS.map(|kind| format!("{kind}:{machine_id}"))
}

/// Key prefixes of one machine's artifact rows. A bare `{machine}:` would also match a machine whose id
/// starts with this one's and a colon.
fn artifact_rows(machine_id: &str) -> [String; 5] {
    let base = artifact_base(machine_id);
    ["list", "details", "detail:", "text-index", "text:"].map(|row| format!("{base}{row}"))
}

#[cfg(test)]
#[path = "machine_cache_tests.rs"]
mod tests;
