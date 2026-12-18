//! Revision-guarded edit/delete mutation state machine for [`crate::domains::memory::MemoryStore`].

use std::collections::BTreeSet;

use serde_json::json;

use crate::domains::memory::store::{
    MAX_FAILURE_REASON_BYTES, MAX_MEMORY_CONTENT_BYTES, MAX_MUTATION_QUEUE, MAX_REVISION_BYTES,
    MemoryStore,
};
use crate::domains::memory::types::{
    MemoryBucket, MemoryChange, MemoryDomainError, MemoryEntry, MemoryMutationKind,
    MemoryMutationStatus, MemoryScope, PendingMemoryMutation,
};

impl MemoryStore {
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
        let (target_bucket, target_scope) = {
            let entry = self.require_writable_matching_revision(entry_id, expected_revision)?;
            (entry.bucket.clone(), entry.scope)
        };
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
                "bucket": target_bucket,
                "scope": target_scope,
                "expectedRevision": expected_revision,
                "title": title.trim(),
                "content": content,
                "tags": tags,
            }),
        );
        Ok(self.insert_mutation(NewMutation {
            entry_id,
            target_bucket,
            target_scope,
            expected_revision,
            kind: MemoryMutationKind::Edit {
                title: title.trim().to_owned(),
                content,
                tags,
            },
            request,
            now_ms,
        }))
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
        let (target_bucket, target_scope) = {
            let entry = self.require_writable_matching_revision(entry_id, expected_revision)?;
            (entry.bucket.clone(), entry.scope)
        };
        let cleaned_reason = reason.and_then(|r| {
            let trimmed = r.trim().to_owned();
            (!trimmed.is_empty()).then_some(trimmed)
        });
        let request = self.rpc(
            "memory.forget",
            json!({
                "entryId": entry_id,
                "bucket": target_bucket,
                "scope": target_scope,
                "expectedRevision": expected_revision,
                "reason": cleaned_reason,
            }),
        );
        Ok(self.insert_mutation(NewMutation {
            entry_id,
            target_bucket,
            target_scope,
            expected_revision,
            kind: MemoryMutationKind::Delete {
                reason: cleaned_reason,
            },
            request,
            now_ms,
        }))
    }

    /// Cancel (undo) a queued mutation before host dispatch.
    pub fn cancel_mutation(&mut self, mutation_id: &str) -> Result<(), MemoryDomainError> {
        let Some(mutation) = self.mutations.get_mut(mutation_id) else {
            return Err(MemoryDomainError::MutationNotFound {
                mutation_id: mutation_id.to_owned(),
            });
        };
        if !matches!(mutation.status, MemoryMutationStatus::Queued) {
            return Err(MemoryDomainError::InvalidMutationTransition {
                mutation_id: mutation_id.to_owned(),
                reason: "only queued mutations may be cancelled".into(),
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

    /// Mark a queued mutation as in-flight when dispatched over host RPC, re-verifying target
    /// writability, `(bucket, scope)` identity, and `expected_revision`.
    pub fn mark_mutation_in_flight(&mut self, mutation_id: &str) -> Result<(), MemoryDomainError> {
        let (entry_id, target_bucket, target_scope, expected_revision, is_queued) = {
            let Some(mutation) = self.mutations.get(mutation_id) else {
                return Err(MemoryDomainError::MutationNotFound {
                    mutation_id: mutation_id.to_owned(),
                });
            };
            (
                mutation.entry_id.clone(),
                mutation.target_bucket.clone(),
                mutation.target_scope,
                mutation.expected_revision.clone(),
                matches!(mutation.status, MemoryMutationStatus::Queued),
            )
        };
        if !is_queued {
            return Err(MemoryDomainError::InvalidMutationTransition {
                mutation_id: mutation_id.to_owned(),
                reason: "only queued mutations may enter in-flight state".into(),
            });
        }
        let Some(entry) = self.entries.get(&entry_id) else {
            return Err(MemoryDomainError::NotFound { entry_id });
        };
        if entry.read_only {
            self.set_mutation_status(
                mutation_id,
                &entry_id,
                MemoryMutationStatus::Failed {
                    reason: "entry became read-only".into(),
                },
            );
            return Err(MemoryDomainError::ReadOnlyEntry { entry_id });
        }
        if entry.bucket != target_bucket
            || entry.scope != target_scope
            || entry.revision != expected_revision
        {
            let actual_revision = entry.revision.clone();
            self.set_mutation_status(
                mutation_id,
                &entry_id,
                MemoryMutationStatus::Conflict {
                    actual_revision: actual_revision.clone(),
                },
            );
            return Err(MemoryDomainError::RevisionMismatch {
                entry_id,
                expected_revision,
                actual_revision,
            });
        }
        self.set_mutation_status(mutation_id, &entry_id, MemoryMutationStatus::InFlight);
        Ok(())
    }

    /// Commit an acknowledged `InFlight` mutation after re-verifying live target existence (for edits),
    /// writability, `(bucket, scope)` identity, and revision.
    /// Duplicate acknowledgments on already-committed mutations are idempotent no-ops.
    pub fn ack_mutation(
        &mut self,
        mutation_id: &str,
        new_revision: Option<&str>,
        committed_at_ms: u64,
    ) -> Result<(), MemoryDomainError> {
        if let Some(rev) = new_revision
            && (rev.trim().is_empty() || rev.len() > MAX_REVISION_BYTES)
        {
            return Err(MemoryDomainError::InvalidEntryId {
                reason: format!("new_revision must be 1..={MAX_REVISION_BYTES} bytes"),
            });
        }
        let (entry_id, target_bucket, target_scope, expected_revision, kind) = {
            let Some(mutation) = self.mutations.get(mutation_id) else {
                return Err(MemoryDomainError::MutationNotFound {
                    mutation_id: mutation_id.to_owned(),
                });
            };
            match mutation.status {
                MemoryMutationStatus::Committed => return Ok(()),
                MemoryMutationStatus::InFlight => (
                    mutation.entry_id.clone(),
                    mutation.target_bucket.clone(),
                    mutation.target_scope,
                    mutation.expected_revision.clone(),
                    mutation.kind.clone(),
                ),
                _ => {
                    return Err(MemoryDomainError::InvalidMutationTransition {
                        mutation_id: mutation_id.to_owned(),
                        reason: "only in-flight mutations may be acknowledged".into(),
                    });
                }
            }
        };

        match self.entries.get(&entry_id) {
            Some(live_entry) => {
                if live_entry.read_only {
                    self.set_mutation_status(
                        mutation_id,
                        &entry_id,
                        MemoryMutationStatus::Failed {
                            reason: "entry became read-only".into(),
                        },
                    );
                    return Err(MemoryDomainError::ReadOnlyEntry { entry_id });
                }
                if live_entry.bucket != target_bucket
                    || live_entry.scope != target_scope
                    || live_entry.revision != expected_revision
                {
                    let actual_revision = live_entry.revision.clone();
                    self.set_mutation_status(
                        mutation_id,
                        &entry_id,
                        MemoryMutationStatus::Conflict {
                            actual_revision: actual_revision.clone(),
                        },
                    );
                    return Err(MemoryDomainError::RevisionMismatch {
                        entry_id,
                        expected_revision,
                        actual_revision,
                    });
                }
            }
            None if matches!(kind, MemoryMutationKind::Edit { .. }) => {
                self.set_mutation_status(
                    mutation_id,
                    &entry_id,
                    MemoryMutationStatus::Failed {
                        reason: "entry no longer exists".into(),
                    },
                );
                return Err(MemoryDomainError::NotFound { entry_id });
            }
            None => {}
        }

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
                if self.entries.remove(&entry_id).is_some() {
                    self.push_change(MemoryChange::EntryRemoved {
                        entry_id: entry_id.clone(),
                    });
                }
            }
        }
        self.set_mutation_status(mutation_id, &entry_id, MemoryMutationStatus::Committed);
        Ok(())
    }

    /// Record a host-side failure or revision conflict for a queued or in-flight mutation.
    pub fn fail_mutation(
        &mut self,
        mutation_id: &str,
        reason: impl Into<String>,
        actual_revision: Option<String>,
    ) -> Result<(), MemoryDomainError> {
        if let Some(ref actual) = actual_revision
            && (actual.trim().is_empty() || actual.len() > MAX_REVISION_BYTES)
        {
            return Err(MemoryDomainError::InvalidEntryId {
                reason: format!("actual_revision must be 1..={MAX_REVISION_BYTES} bytes"),
            });
        }
        let entry_id = {
            let Some(mutation) = self.mutations.get(mutation_id) else {
                return Err(MemoryDomainError::MutationNotFound {
                    mutation_id: mutation_id.to_owned(),
                });
            };
            if !matches!(
                mutation.status,
                MemoryMutationStatus::Queued | MemoryMutationStatus::InFlight
            ) {
                return Err(MemoryDomainError::InvalidMutationTransition {
                    mutation_id: mutation_id.to_owned(),
                    reason: "terminal mutations cannot transition to failed".into(),
                });
            }
            mutation.entry_id.clone()
        };
        let status = match actual_revision {
            Some(actual) => MemoryMutationStatus::Conflict {
                actual_revision: actual,
            },
            None => MemoryMutationStatus::Failed {
                reason: truncate_utf8(&reason.into(), MAX_FAILURE_REASON_BYTES),
            },
        };
        self.set_mutation_status(mutation_id, &entry_id, status);
        Ok(())
    }

    fn set_mutation_status(
        &mut self,
        mutation_id: &str,
        entry_id: &str,
        status: MemoryMutationStatus,
    ) {
        if let Some(mutation) = self.mutations.get_mut(mutation_id) {
            mutation.status = status.clone();
        }
        self.push_change(MemoryChange::MutationUpdated {
            mutation_id: mutation_id.to_owned(),
            entry_id: entry_id.to_owned(),
            status,
        });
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

    fn insert_mutation(&mut self, args: NewMutation<'_>) -> PendingMemoryMutation {
        self.next_mutation_seq = self.next_mutation_seq.saturating_add(1);
        let mutation_id = format!("memmut_{:06}", self.next_mutation_seq);
        let mutation = PendingMemoryMutation {
            mutation_id: mutation_id.clone(),
            entry_id: args.entry_id.to_owned(),
            target_bucket: args.target_bucket,
            target_scope: args.target_scope,
            expected_revision: args.expected_revision.to_owned(),
            kind: args.kind,
            status: MemoryMutationStatus::Queued,
            request: args.request,
            queued_at_ms: args.now_ms,
        };
        self.mutations.insert(mutation_id.clone(), mutation.clone());
        self.push_change(MemoryChange::MutationQueued {
            mutation_id,
            entry_id: args.entry_id.to_owned(),
        });
        mutation
    }
}

struct NewMutation<'a> {
    entry_id: &'a str,
    target_bucket: MemoryBucket,
    target_scope: MemoryScope,
    expected_revision: &'a str,
    kind: MemoryMutationKind,
    request: crate::contracts::RpcRequestSpec,
    now_ms: u64,
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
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
