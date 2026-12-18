//! Pure deterministic reducer for Memory scope browsing, search, and revision-checked mutations.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::json;

use crate::contracts::{DEFAULT_DRAIN_BATCH_BYTES, RpcRequestSpec};
use crate::domains::memory::types::{
    MemoryBucket, MemoryChange, MemoryChangeBatch, MemoryDomainError, MemoryEntry, MemoryEntryKind,
    MemoryMutationKind, MemoryMutationStatus, MemoryScope, MemorySearchState,
    PendingMemoryMutation,
};

/// Maximum UTF-8 bytes allowed for a single memory entry edit (`64 KiB`, matching MEM topic cap).
pub const MAX_MEMORY_CONTENT_BYTES: usize = 64 * 1024;
/// Maximum number of active queued mutations before rejecting new writes.
pub const MAX_MUTATION_QUEUE: usize = 128;
/// Maximum retained undrained change events.
const MAX_PENDING_CHANGES: usize = 2_048;

/// Deterministic Memory v2 browser and revision-guarded mutation queue.
#[derive(Debug, Clone)]
pub struct MemoryStore {
    environment_id: String,
    entries: BTreeMap<String, MemoryEntry>,
    search: MemorySearchState,
    mutations: BTreeMap<String, PendingMemoryMutation>,
    next_mutation_seq: u64,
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

    /// Hydrate a listing or search snapshot from the host and mark stale queued mutations conflicted.
    pub fn hydrate_entries(
        &mut self,
        entries: Vec<MemoryEntry>,
        incomplete: bool,
        incomplete_reason: Option<String>,
    ) {
        let mut incoming = BTreeSet::new();
        for entry in entries {
            incoming.insert(entry.entry_id.clone());
            self.flag_stale_mutations(&entry.entry_id, &entry.revision);
            self.entries.insert(entry.entry_id.clone(), entry);
        }
        self.entries.retain(|id, _| incoming.contains(id));
        self.search.incomplete = incomplete;
        self.search.incomplete_reason = incomplete_reason;
        self.push_change(MemoryChange::EntriesHydrated {
            entry_count: self.entries.len() as u64,
            incomplete,
        });
    }

    /// Upsert one remote memory entry and detect revision drift on queued mutations.
    pub fn upsert_remote_entry(&mut self, entry: MemoryEntry) {
        let entry_id = entry.entry_id.clone();
        let rev = entry.revision.clone();
        self.flag_stale_mutations(&entry_id, &rev);
        self.entries.insert(entry_id.clone(), entry);
        self.push_change(MemoryChange::EntryUpserted {
            entry_id,
            revision: rev,
        });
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

    /// Enqueue an optimistic-revision-checked edit mutation for an existing writable entry.
    pub fn queue_edit(
        &mut self,
        entry_id: &str,
        expected_revision: &str,
        new_title: impl Into<String>,
        new_content: impl Into<String>,
        new_tags: Vec<String>,
        now_ms: u64,
    ) -> Result<PendingMemoryMutation, MemoryDomainError> {
        self.ensure_queue_capacity()?;
        let entry = self.require_writable_matching_revision(entry_id, expected_revision)?;
        let title = new_title.into();
        let content = new_content.into();
        if content.trim().is_empty() {
            return Err(MemoryDomainError::EmptyContent);
        }
        if content.len() > MAX_MEMORY_CONTENT_BYTES {
            return Err(MemoryDomainError::ContentTooLarge {
                bytes: content.len() as u64,
                max: MAX_MEMORY_CONTENT_BYTES as u64,
            });
        }
        let tags = normalize_tags(&new_tags);
        let request = self.rpc(
            "memory.edit",
            json!({
                "entryId": entry_id,
                "bucket": entry.bucket,
                "scope": entry.scope,
                "expectedRevision": expected_revision,
                "title": title.trim(),
                "content": content,
                "tags": tags,
            }),
        );
        let mutation = self.insert_mutation(
            entry_id,
            expected_revision,
            MemoryMutationKind::Edit {
                title: title.trim().to_owned(),
                content,
                tags,
            },
            request,
            now_ms,
        );
        Ok(mutation)
    }

    /// Enqueue an optimistic-revision-checked delete/forget mutation.
    pub fn queue_delete(
        &mut self,
        entry_id: &str,
        expected_revision: &str,
        reason: Option<String>,
        now_ms: u64,
    ) -> Result<PendingMemoryMutation, MemoryDomainError> {
        self.ensure_queue_capacity()?;
        let entry = self.require_writable_matching_revision(entry_id, expected_revision)?;
        let cleaned_reason = reason.and_then(|r| {
            let trimmed = r.trim().to_owned();
            (!trimmed.is_empty()).then_some(trimmed)
        });
        let request = self.rpc(
            "memory.forget",
            json!({
                "entryId": entry_id,
                "bucket": entry.bucket,
                "scope": entry.scope,
                "expectedRevision": expected_revision,
                "reason": cleaned_reason,
            }),
        );
        let mutation = self.insert_mutation(
            entry_id,
            expected_revision,
            MemoryMutationKind::Delete {
                reason: cleaned_reason,
            },
            request,
            now_ms,
        );
        Ok(mutation)
    }

    /// Cancel (undo) a queued mutation before host dispatch.
    pub fn cancel_mutation(&mut self, mutation_id: &str) -> Result<(), MemoryDomainError> {
        let Some(mutation) = self.mutations.get_mut(mutation_id) else {
            return Err(MemoryDomainError::MutationNotFound {
                mutation_id: mutation_id.to_owned(),
            });
        };
        if !matches!(mutation.status, MemoryMutationStatus::Queued) {
            return Err(MemoryDomainError::MutationNotFound {
                mutation_id: mutation_id.to_owned(),
            });
        }
        mutation.status = MemoryMutationStatus::Cancelled;
        let entry_id = mutation.entry_id.clone();
        self.push_change(MemoryChange::MutationUpdated {
            mutation_id: mutation_id.to_owned(),
            entry_id,
            status: MemoryMutationStatus::Cancelled,
        });
        Ok(())
    }

    /// Mark a queued mutation as in-flight when dispatched over host RPC.
    pub fn mark_mutation_in_flight(&mut self, mutation_id: &str) -> Result<(), MemoryDomainError> {
        let Some(mutation) = self.mutations.get_mut(mutation_id) else {
            return Err(MemoryDomainError::MutationNotFound {
                mutation_id: mutation_id.to_owned(),
            });
        };
        if !matches!(mutation.status, MemoryMutationStatus::Queued) {
            return Err(MemoryDomainError::MutationNotFound {
                mutation_id: mutation_id.to_owned(),
            });
        }
        mutation.status = MemoryMutationStatus::InFlight;
        let entry_id = mutation.entry_id.clone();
        self.push_change(MemoryChange::MutationUpdated {
            mutation_id: mutation_id.to_owned(),
            entry_id,
            status: MemoryMutationStatus::InFlight,
        });
        Ok(())
    }

    /// Commit an acknowledged mutation, updating or removing the entry deterministically.
    pub fn ack_mutation(
        &mut self,
        mutation_id: &str,
        new_revision: Option<&str>,
        committed_at_ms: u64,
    ) -> Result<(), MemoryDomainError> {
        let Some(mutation) = self.mutations.get_mut(mutation_id) else {
            return Err(MemoryDomainError::MutationNotFound {
                mutation_id: mutation_id.to_owned(),
            });
        };
        let entry_id = mutation.entry_id.clone();
        let kind = mutation.kind.clone();
        mutation.status = MemoryMutationStatus::Committed;

        match kind {
            MemoryMutationKind::Edit {
                title,
                content,
                tags,
            } => {
                if let Some(entry) = self.entries.get_mut(&entry_id) {
                    entry.title = title;
                    entry.content = content;
                    entry.tags = tags;
                    if let Some(rev) = new_revision {
                        entry.revision = rev.to_owned();
                    }
                    entry.updated_at_ms = committed_at_ms;
                    let rev = entry.revision.clone();
                    self.push_change(MemoryChange::EntryUpserted {
                        entry_id: entry_id.clone(),
                        revision: rev,
                    });
                }
            }
            MemoryMutationKind::Delete { .. } => {
                self.entries.remove(&entry_id);
                self.push_change(MemoryChange::EntryRemoved {
                    entry_id: entry_id.clone(),
                });
            }
        }
        self.push_change(MemoryChange::MutationUpdated {
            mutation_id: mutation_id.to_owned(),
            entry_id,
            status: MemoryMutationStatus::Committed,
        });
        Ok(())
    }

    /// Record a host-side failure or revision conflict for a mutation.
    pub fn fail_mutation(
        &mut self,
        mutation_id: &str,
        reason: impl Into<String>,
        actual_revision: Option<String>,
    ) -> Result<(), MemoryDomainError> {
        let Some(mutation) = self.mutations.get_mut(mutation_id) else {
            return Err(MemoryDomainError::MutationNotFound {
                mutation_id: mutation_id.to_owned(),
            });
        };
        let status = match actual_revision {
            Some(actual) => MemoryMutationStatus::Conflict {
                actual_revision: actual,
            },
            None => MemoryMutationStatus::Failed {
                reason: reason.into(),
            },
        };
        mutation.status = status.clone();
        let entry_id = mutation.entry_id.clone();
        self.push_change(MemoryChange::MutationUpdated {
            mutation_id: mutation_id.to_owned(),
            entry_id,
            status,
        });
        Ok(())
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

    fn ensure_queue_capacity(&self) -> Result<(), MemoryDomainError> {
        let active = self
            .mutations
            .values()
            .filter(|m| {
                matches!(
                    m.status,
                    MemoryMutationStatus::Queued | MemoryMutationStatus::InFlight
                )
            })
            .count();
        if active >= MAX_MUTATION_QUEUE {
            return Err(MemoryDomainError::MutationQueueFull {
                limit: MAX_MUTATION_QUEUE as u64,
            });
        }
        Ok(())
    }

    fn require_writable_matching_revision(
        &self,
        entry_id: &str,
        expected_revision: &str,
    ) -> Result<&MemoryEntry, MemoryDomainError> {
        let Some(entry) = self.entries.get(entry_id) else {
            return Err(MemoryDomainError::NotFound {
                entry_id: entry_id.to_owned(),
            });
        };
        if entry.read_only {
            return Err(MemoryDomainError::ReadOnlyEntry {
                entry_id: entry_id.to_owned(),
            });
        }
        if entry.revision != expected_revision {
            return Err(MemoryDomainError::RevisionMismatch {
                entry_id: entry_id.to_owned(),
                expected_revision: expected_revision.to_owned(),
                actual_revision: entry.revision.clone(),
            });
        }
        Ok(entry)
    }

    fn insert_mutation(
        &mut self,
        entry_id: &str,
        expected_revision: &str,
        kind: MemoryMutationKind,
        request: RpcRequestSpec,
        now_ms: u64,
    ) -> PendingMemoryMutation {
        self.next_mutation_seq = self.next_mutation_seq.saturating_add(1);
        let mutation_id = format!("memmut_{:06}", self.next_mutation_seq);
        let mutation = PendingMemoryMutation {
            mutation_id: mutation_id.clone(),
            entry_id: entry_id.to_owned(),
            expected_revision: expected_revision.to_owned(),
            kind,
            status: MemoryMutationStatus::Queued,
            request,
            queued_at_ms: now_ms,
        };
        self.mutations.insert(mutation_id.clone(), mutation.clone());
        self.push_change(MemoryChange::MutationQueued {
            mutation_id,
            entry_id: entry_id.to_owned(),
        });
        mutation
    }

    fn flag_stale_mutations(&mut self, entry_id: &str, actual_revision: &str) {
        let mut updates = Vec::new();
        for mutation in self.mutations.values_mut() {
            if mutation.entry_id == entry_id
                && matches!(mutation.status, MemoryMutationStatus::Queued)
                && mutation.expected_revision != actual_revision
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

    fn rpc(&self, method: &str, params: serde_json::Value) -> RpcRequestSpec {
        RpcRequestSpec {
            environment_id: self.environment_id.clone(),
            method: method.to_owned(),
            params_json: params.to_string(),
            timeout_ms: None,
        }
    }

    fn push_change(&mut self, change: MemoryChange) {
        self.revision = self.revision.saturating_add(1);
        if self.changes.len() >= MAX_PENDING_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back((self.revision, change));
    }
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for raw in tags {
        let tag = raw.trim().to_ascii_lowercase();
        if !tag.is_empty() {
            set.insert(tag);
        }
    }
    set.into_iter().collect()
}
