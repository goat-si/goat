//! Pure deterministic reducer for Memory scope browsing, search, and revision-checked mutations.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::contracts::{DEFAULT_DRAIN_BATCH_BYTES, RpcRequestSpec};
use crate::domains::memory::types::{
    MemoryBucket, MemoryChange, MemoryChangeBatch, MemoryDomainError, MemoryEntry, MemoryEntryKind,
    MemoryMutationStatus, MemoryScope, MemorySearchState, PendingMemoryMutation,
};

/// Maximum UTF-8 bytes allowed for a single memory entry edit (`64 KiB`, matching MEM topic cap).
pub const MAX_MEMORY_CONTENT_BYTES: usize = 64 * 1024;
/// Maximum number of active queued mutations before rejecting new writes.
pub const MAX_MUTATION_QUEUE: usize = 128;
/// Maximum UTF-8 bytes allowed for a memory entry identifier or revision token.
const MAX_ENTRY_ID_BYTES: usize = 1_024;
pub(super) const MAX_REVISION_BYTES: usize = 1_024;
/// Maximum UTF-8 bytes retained in a mutation failure reason so single events stay bounded << 64 KiB.
pub(super) const MAX_FAILURE_REASON_BYTES: usize = 1_024;
/// Maximum retained undrained change events.
const MAX_PENDING_CHANGES: usize = 2_048;

/// Deterministic Memory v2 browser and revision-guarded mutation queue.
#[derive(Debug, Clone)]
pub struct MemoryStore {
    pub(super) environment_id: String,
    pub(super) entries: BTreeMap<String, MemoryEntry>,
    pub(super) search: MemorySearchState,
    pub(super) mutations: BTreeMap<String, PendingMemoryMutation>,
    pub(super) next_mutation_seq: u64,
    changes: VecDeque<(u64, MemoryChange)>,
    revision: u64,
    delivered_revision: u64,
}

impl MemoryStore {
    pub fn new(environment_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            entries: BTreeMap::new(),
            search: MemorySearchState::default(),
            mutations: BTreeMap::new(),
            next_mutation_seq: 0,
            changes: VecDeque::new(),
            revision: 0,
            delivered_revision: 0,
        }
    }

    pub fn environment_id(&self) -> &str {
        &self.environment_id
    }

    pub fn entry(&self, entry_id: &str) -> Option<&MemoryEntry> {
        self.entries.get(entry_id)
    }

    pub fn search_state(&self) -> &MemorySearchState {
        &self.search
    }

    pub fn mutation(&self, mutation_id: &str) -> Option<&PendingMemoryMutation> {
        self.mutations.get(mutation_id)
    }

    pub fn pending_mutations(&self) -> Vec<PendingMemoryMutation> {
        self.mutations
            .values()
            .filter(|m| {
                matches!(
                    m.status,
                    MemoryMutationStatus::Queued | MemoryMutationStatus::InFlight
                )
            })
            .cloned()
            .collect()
    }

    /// Hydrate a listing or search snapshot from the host, rejecting foreign environments atomically,
    /// marking stale queued mutations conflicted, and invalidating queued mutations for removed entries.
    pub fn hydrate_entries(
        &mut self,
        entries: Vec<MemoryEntry>,
        incomplete: bool,
        incomplete_reason: Option<String>,
    ) -> Result<(), MemoryDomainError> {
        for entry in &entries {
            self.validate_incoming_entry(entry)?;
        }
        let mut incoming = BTreeSet::new();
        for entry in entries {
            incoming.insert(entry.entry_id.clone());
            self.flag_stale_mutations(&entry.entry_id, &entry.bucket, entry.scope, &entry.revision);
            self.entries.insert(entry.entry_id.clone(), entry);
        }
        self.entries.retain(|id, _| incoming.contains(id));
        if !incomplete {
            // Authoritative snapshot: fail EVERY queued mutation whose target entry is absent,
            // even if the entry had already been evicted during an earlier incomplete hydration.
            let missing_targets: Vec<String> = self
                .mutations
                .values()
                .filter(|m| {
                    matches!(m.status, MemoryMutationStatus::Queued)
                        && !self.entries.contains_key(&m.entry_id)
                })
                .map(|m| m.entry_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            for missing_id in missing_targets {
                self.invalidate_removed_entry_mutations(&missing_id);
            }
        }
        self.search.incomplete = incomplete;
        self.search.incomplete_reason = incomplete_reason;
        self.push_change(MemoryChange::EntriesHydrated {
            entry_count: self.entries.len() as u64,
            incomplete,
        });
        Ok(())
    }

    /// Upsert one remote memory entry, rejecting foreign environments and detecting revision drift.
    pub fn upsert_remote_entry(&mut self, entry: MemoryEntry) -> Result<(), MemoryDomainError> {
        self.validate_incoming_entry(&entry)?;
        let entry_id = entry.entry_id.clone();
        let rev = entry.revision.clone();
        self.flag_stale_mutations(&entry_id, &entry.bucket, entry.scope, &rev);
        self.entries.insert(entry_id.clone(), entry);
        self.push_change(MemoryChange::EntryUpserted {
            entry_id,
            revision: rev,
        });
        Ok(())
    }

    /// Update browser filter (`shared` vs `bot`, scope, kind, search query).
    pub fn set_search_state(
        &mut self,
        bucket_filter: Option<MemoryBucket>,
        scope: MemoryScope,
        kind_filter: Option<MemoryEntryKind>,
        query: impl Into<String>,
    ) -> Result<(), MemoryDomainError> {
        if let Some(MemoryBucket::Bot { ref bot_id }) = bucket_filter
            && bot_id.trim().is_empty()
        {
            return Err(MemoryDomainError::InvalidBotId);
        }
        self.search.bucket_filter = bucket_filter;
        self.search.scope = scope;
        self.search.kind_filter = kind_filter;
        self.search.query = query.into();
        let matched_count = self.list_entries().len() as u64;
        self.push_change(MemoryChange::SearchStateUpdated {
            matched_count,
            incomplete: self.search.incomplete,
        });
        Ok(())
    }

    /// Deterministically list entries matching active bucket (`shared` vs `bot`), scope, kind, and query.
    pub fn list_entries(&self) -> Vec<MemoryEntry> {
        let query = self.search.query.trim().to_ascii_lowercase();
        let mut out: Vec<MemoryEntry> = self
            .entries
            .values()
            .filter(|entry| {
                if let Some(ref bucket) = self.search.bucket_filter
                    && &entry.bucket != bucket
                {
                    return false;
                }
                if self.search.scope != MemoryScope::All && entry.scope != self.search.scope {
                    return false;
                }
                if let Some(kind) = self.search.kind_filter
                    && entry.kind != kind
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                entry.title.to_ascii_lowercase().contains(&query)
                    || entry.content.to_ascii_lowercase().contains(&query)
                    || entry
                        .tags
                        .iter()
                        .any(|t| t.to_ascii_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.entry_id.cmp(&b.entry_id))
        });
        out
    }

    /// List all distinct bot IDs currently present in bot-scoped entries.
    pub fn known_bot_ids(&self) -> Vec<String> {
        let mut bots = BTreeSet::new();
        for entry in self.entries.values() {
            if let MemoryBucket::Bot { ref bot_id } = entry.bucket {
                bots.insert(bot_id.clone());
            }
        }
        bots.into_iter().collect()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    /// Drain queued changes within `byte_budget` (`0` defaults to `DEFAULT_DRAIN_BATCH_BYTES`).
    pub fn drain_changes(&mut self, byte_budget: u64) -> MemoryChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let from_revision = self.delivered_revision;
        let mut drained = Vec::new();
        let mut used = 0u64;
        while let Some((_, front)) = self.changes.front() {
            let cost = front.byte_cost();
            if !drained.is_empty() && used.saturating_add(cost) > budget {
                break;
            }
            if let Some((rev, change)) = self.changes.pop_front() {
                used = used.saturating_add(cost);
                self.delivered_revision = rev;
                drained.push(change);
            }
        }
        MemoryChangeBatch {
            from_revision,
            revision: self.delivered_revision,
            changes: drained,
            has_more: !self.changes.is_empty(),
        }
    }

    fn flag_stale_mutations(
        &mut self,
        entry_id: &str,
        actual_bucket: &MemoryBucket,
        actual_scope: MemoryScope,
        actual_revision: &str,
    ) {
        let mut updates = Vec::new();
        for mutation in self.mutations.values_mut() {
            if mutation.entry_id == entry_id
                && matches!(mutation.status, MemoryMutationStatus::Queued)
                && (mutation.expected_revision != actual_revision
                    || &mutation.target_bucket != actual_bucket
                    || mutation.target_scope != actual_scope)
            {
                let status = MemoryMutationStatus::Conflict {
                    actual_revision: actual_revision.to_owned(),
                };
                mutation.status = status.clone();
                updates.push((mutation.mutation_id.clone(), status));
            }
        }
        for (mutation_id, status) in updates {
            self.push_change(MemoryChange::MutationUpdated {
                mutation_id,
                entry_id: entry_id.to_owned(),
                status,
            });
        }
    }

    fn validate_incoming_entry(&self, entry: &MemoryEntry) -> Result<(), MemoryDomainError> {
        if entry.environment_id != self.environment_id {
            return Err(MemoryDomainError::EnvironmentMismatch {
                expected: self.environment_id.clone(),
                actual: entry.environment_id.clone(),
            });
        }
        if entry.entry_id.trim().is_empty() || entry.entry_id.len() > MAX_ENTRY_ID_BYTES {
            return Err(MemoryDomainError::InvalidEntryId {
                reason: format!("entry_id must be 1..={MAX_ENTRY_ID_BYTES} bytes"),
            });
        }
        if entry.revision.trim().is_empty() || entry.revision.len() > MAX_REVISION_BYTES {
            return Err(MemoryDomainError::InvalidEntryId {
                reason: format!("revision must be 1..={MAX_REVISION_BYTES} bytes"),
            });
        }
        Ok(())
    }

    fn invalidate_removed_entry_mutations(&mut self, entry_id: &str) {
        let mut updates = Vec::new();
        for mutation in self.mutations.values_mut() {
            if mutation.entry_id == entry_id
                && matches!(mutation.status, MemoryMutationStatus::Queued)
            {
                let status = MemoryMutationStatus::Failed {
                    reason: "entry removed remotely".into(),
                };
                mutation.status = status.clone();
                updates.push((mutation.mutation_id.clone(), status));
            }
        }
        for (mutation_id, status) in updates {
            self.push_change(MemoryChange::MutationUpdated {
                mutation_id,
                entry_id: entry_id.to_owned(),
                status,
            });
        }
    }

    pub(super) fn rpc(&self, method: &str, params: serde_json::Value) -> RpcRequestSpec {
        RpcRequestSpec {
            environment_id: self.environment_id.clone(),
            method: method.to_owned(),
            params_json: params.to_string(),
            timeout_ms: None,
        }
    }

    pub(super) fn push_change(&mut self, change: MemoryChange) {
        self.revision = self.revision.saturating_add(1);
        if self.changes.len() >= MAX_PENDING_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back((self.revision, change));
    }
}
