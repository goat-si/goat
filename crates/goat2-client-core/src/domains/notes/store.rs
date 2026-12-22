//! Pure deterministic reducer for Notes & Artifacts catalog, optimistic concurrency, and drafts.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::json;

use crate::contracts::{DEFAULT_DRAIN_BATCH_BYTES, RpcRequestSpec};
use crate::domains::notes::types::{
    NoteConflict, NoteConflictOutcome, NoteConflictResolution, NoteDraft, NoteFilter, NoteItemKind,
    NoteRecord, NotesChange, NotesChangeBatch, NotesDomainError,
};

/// Maximum characters allowed in a note title.
pub const MAX_NOTE_TITLE_CHARS: usize = 256;
/// Maximum UTF-8 bytes allowed in a note body (`256 KiB`).
pub const MAX_NOTE_BODY_BYTES: usize = 256 * 1024;
/// Maximum length of a single normalized tag.
const MAX_TAG_CHARS: usize = 64;
/// Maximum UTF-8 bytes allowed for a note identifier (keeps individual change events bounded << 64 KiB).
const MAX_NOTE_ID_BYTES: usize = 1_024;
/// Maximum queued changes retained in memory.
const MAX_PENDING_CHANGES: usize = 2_048;

/// Deterministic notes/artifacts catalog store with `expected_version` optimistic concurrency.
#[derive(Debug, Clone)]
pub struct NotesStore {
    environment_id: String,
    notes: BTreeMap<String, NoteRecord>,
    drafts: BTreeMap<String, NoteDraft>,
    conflicts: BTreeMap<String, NoteConflict>,
    filter: NoteFilter,
    changes: VecDeque<(u64, NotesChange)>,
    revision: u64,
    delivered_revision: u64,
}

impl NotesStore {
    pub fn new(environment_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            notes: BTreeMap::new(),
            drafts: BTreeMap::new(),
            conflicts: BTreeMap::new(),
            filter: NoteFilter::default(),
            changes: VecDeque::new(),
            revision: 0,
            delivered_revision: 0,
        }
    }

    pub fn environment_id(&self) -> &str {
        &self.environment_id
    }

    pub fn note(&self, note_id: &str) -> Option<&NoteRecord> {
        self.notes.get(note_id)
    }

    pub fn draft(&self, note_id: &str) -> Option<&NoteDraft> {
        self.drafts.get(note_id)
    }

    pub fn conflict(&self, note_id: &str) -> Option<&NoteConflict> {
        self.conflicts.get(note_id)
    }

    pub fn active_conflicts(&self) -> Vec<NoteConflict> {
        self.conflicts.values().cloned().collect()
    }

    pub fn filter(&self) -> &NoteFilter {
        &self.filter
    }

    /// Hydrate full catalog snapshot from host while rejecting foreign environments atomically
    /// and preserving dirty drafts & detecting conflicts.
    pub fn hydrate_catalog(&mut self, records: Vec<NoteRecord>) -> Result<(), NotesDomainError> {
        for record in &records {
            self.validate_incoming_record(record)?;
        }
        let mut incoming_ids = BTreeSet::new();
        for mut record in records {
            record.tags = normalize_tags_lossy(&record.tags);
            incoming_ids.insert(record.note_id.clone());
            self.detect_conflict_against_draft(&record);
            self.notes.insert(record.note_id.clone(), record);
        }
        self.notes.retain(|id, _| incoming_ids.contains(id));
        self.conflicts.retain(|id, _| incoming_ids.contains(id));
        self.push_change(NotesChange::CatalogHydrated {
            note_count: self.notes.len() as u64,
            conflict_count: self.conflicts.len() as u64,
        });
        Ok(())
    }

    /// Upsert one remote note revision, rejecting foreign environments and flagging draft conflicts.
    pub fn upsert_remote_note(&mut self, mut record: NoteRecord) -> Result<(), NotesDomainError> {
        self.validate_incoming_record(&record)?;
        record.tags = normalize_tags_lossy(&record.tags);
        let note_id = record.note_id.clone();
        let version = record.version;
        let conflicted = self.detect_conflict_against_draft(&record);
        self.notes.insert(note_id.clone(), record);
        self.push_change(NotesChange::NoteUpserted {
            note_id: note_id.clone(),
            version,
        });
        if let Some((base_version, remote_version)) = conflicted {
            self.push_change(NotesChange::ConflictDetected {
                note_id,
                base_version,
                remote_version,
            });
        }
        Ok(())
    }

    /// Remove a deleted note from the catalog and clean up any conflict state.
    pub fn remove_remote_note(&mut self, note_id: &str) -> bool {
        let existed = self.notes.remove(note_id).is_some();
        self.conflicts.remove(note_id);
        if existed {
            self.push_change(NotesChange::NoteDeleted {
                note_id: note_id.to_owned(),
            });
        }
        existed
    }

    /// Forget everything held for this host after it was removed: notes, drafts and conflicts. The search filter is
    /// the person's and stays. Returns how many notes and drafts were dropped.
    pub fn clear_host(&mut self) -> usize {
        let dropped = self.notes.len() + self.drafts.len();
        self.notes.clear();
        self.drafts.clear();
        self.conflicts.clear();
        if dropped > 0 {
            self.push_change(NotesChange::CatalogHydrated {
                note_count: 0,
                conflict_count: 0,
            });
        }
        dropped
    }

    /// Start or edit a local draft for an existing note.
    pub fn edit_draft(
        &mut self,
        note_id: &str,
        title: impl Into<String>,
        body: impl Into<String>,
        tags: Vec<String>,
        now_ms: u64,
    ) -> Result<NoteDraft, NotesDomainError> {
        let Some(existing) = self.notes.get(note_id) else {
            return Err(NotesDomainError::NotFound {
                note_id: note_id.to_owned(),
            });
        };
        let title = title.into();
        let body = body.into();
        let normalized_tags = validate_and_normalize_tags(&tags)?;
        validate_title_and_body(&title, &body)?;
        let base_version = self
            .drafts
            .get(note_id)
            .map_or(existing.version, |d| d.base_version);
        let dirty =
            title != existing.title || body != existing.body || normalized_tags != existing.tags;
        let draft = NoteDraft {
            note_id: note_id.to_owned(),
            base_version,
            title,
            body,
            tags: normalized_tags,
            updated_at_ms: now_ms,
            dirty,
        };
        self.drafts.insert(note_id.to_owned(), draft.clone());
        // Keep any active conflict's local snapshot synchronized with the newest draft edits.
        if let Some(conflict) = self.conflicts.get_mut(note_id) {
            conflict.local_title = draft.title.clone();
            conflict.local_body = draft.body.clone();
            conflict.local_tags = draft.tags.clone();
        }
        self.push_change(NotesChange::DraftUpdated {
            note_id: note_id.to_owned(),
            base_version,
            dirty,
        });
        Ok(draft)
    }

    /// Discard an uncommitted local draft and any conflict tied to it.
    pub fn discard_draft(&mut self, note_id: &str) -> bool {
        let removed = self.drafts.remove(note_id).is_some();
        self.conflicts.remove(note_id);
        if removed {
            self.push_change(NotesChange::DraftUpdated {
                note_id: note_id.to_owned(),
                base_version: self.notes.get(note_id).map_or(0, |n| n.version),
                dirty: false,
            });
        }
        removed
    }

    /// Build a `notes.create` RPC request for a new note or artifact.
    pub fn build_create_request(
        &self,
        kind: NoteItemKind,
        title: &str,
        body: &str,
        tags: &[String],
    ) -> Result<RpcRequestSpec, NotesDomainError> {
        validate_title_and_body(title, body)?;
        let normalized_tags = validate_and_normalize_tags(tags)?;
        Ok(self.rpc(
            "notes.create",
            json!({
                "kind": kind,
                "title": title.trim(),
                "body": body,
                "tags": normalized_tags,
            }),
        ))
    }

    /// Optimistic-concurrency checked update request builder (`expected_version` MUST match current).
    pub fn build_save_request(
        &self,
        note_id: &str,
        expected_version: u64,
        title: &str,
        body: &str,
        tags: &[String],
    ) -> Result<RpcRequestSpec, NotesDomainError> {
        let Some(existing) = self.notes.get(note_id) else {
            return Err(NotesDomainError::NotFound {
                note_id: note_id.to_owned(),
            });
        };
        if existing.version != expected_version {
            return Err(NotesDomainError::RevisionConflict {
                note_id: note_id.to_owned(),
                expected_version,
                actual_version: existing.version,
            });
        }
        validate_title_and_body(title, body)?;
        let normalized_tags = validate_and_normalize_tags(tags)?;
        Ok(self.rpc(
            "notes.update",
            json!({
                "noteId": note_id,
                "expectedVersion": expected_version,
                "title": title.trim(),
                "body": body,
                "tags": normalized_tags,
            }),
        ))
    }

    /// Build a save request directly from the note's active draft, checking `base_version`.
    pub fn build_save_draft_request(
        &self,
        note_id: &str,
    ) -> Result<RpcRequestSpec, NotesDomainError> {
        let Some(draft) = self.drafts.get(note_id) else {
            return Err(NotesDomainError::NotFound {
                note_id: note_id.to_owned(),
            });
        };
        self.build_save_request(
            note_id,
            draft.base_version,
            &draft.title,
            &draft.body,
            &draft.tags,
        )
    }

    /// Resolve an active draft/remote conflict with `KeepLocal`, `KeepRemote`, or `SaveAsCopy`.
    pub fn resolve_conflict(
        &mut self,
        note_id: &str,
        strategy: NoteConflictResolution,
        now_ms: u64,
    ) -> Result<NoteConflictOutcome, NotesDomainError> {
        let Some(conflict) = self.conflicts.remove(note_id) else {
            return Err(NotesDomainError::ConflictNotActive {
                note_id: note_id.to_owned(),
            });
        };
        let kind = self
            .notes
            .get(note_id)
            .map_or(NoteItemKind::Note, |n| n.kind);
        // Resolve against the latest live draft content if still present so edits made after
        // conflict detection are never silently discarded.
        let (local_title, local_body, local_tags) = self.drafts.get(note_id).map_or_else(
            || {
                (
                    conflict.local_title.clone(),
                    conflict.local_body.clone(),
                    conflict.local_tags.clone(),
                )
            },
            |draft| (draft.title.clone(), draft.body.clone(), draft.tags.clone()),
        );
        let outcome = match strategy {
            NoteConflictResolution::KeepLocal => {
                // Rebase draft onto latest remote version so the explicit overwrite succeeds.
                self.drafts.insert(
                    note_id.to_owned(),
                    NoteDraft {
                        note_id: note_id.to_owned(),
                        base_version: conflict.remote_version,
                        title: local_title.clone(),
                        body: local_body.clone(),
                        tags: local_tags.clone(),
                        updated_at_ms: now_ms,
                        dirty: true,
                    },
                );
                let req = self.rpc(
                    "notes.update",
                    json!({
                        "noteId": note_id,
                        "expectedVersion": conflict.remote_version,
                        "title": local_title.trim(),
                        "body": local_body,
                        "tags": local_tags,
                    }),
                );
                NoteConflictOutcome {
                    note_id: note_id.to_owned(),
                    resolution: strategy,
                    request: Some(req),
                    copy_title: None,
                }
            }
            NoteConflictResolution::KeepRemote => {
                self.drafts.remove(note_id);
                NoteConflictOutcome {
                    note_id: note_id.to_owned(),
                    resolution: strategy,
                    request: None,
                    copy_title: None,
                }
            }
            NoteConflictResolution::SaveAsCopy => {
                // Keep the local draft recoverable until the caller confirms the copy write
                // succeeded and explicitly discards the draft.
                let copy_title = make_copy_title(&local_title);
                let req = self.rpc(
                    "notes.create",
                    json!({
                        "kind": kind,
                        "title": copy_title,
                        "body": local_body,
                        "tags": local_tags,
                    }),
                );
                NoteConflictOutcome {
                    note_id: note_id.to_owned(),
                    resolution: strategy,
                    request: Some(req),
                    copy_title: Some(copy_title),
                }
            }
        };
        self.push_change(NotesChange::ConflictResolved {
            note_id: note_id.to_owned(),
            resolution: strategy,
        });
        Ok(outcome)
    }

    /// Update active search and tag filter and emit change notification.
    pub fn set_filter(&mut self, mut filter: NoteFilter) {
        filter.required_tags = normalize_tags_lossy(&filter.required_tags);
        self.filter = filter;
        let matched = self.filtered_notes().len() as u64;
        self.push_change(NotesChange::FilterUpdated {
            matched_count: matched,
        });
    }

    /// Return filtered notes in deterministic order: pinned first, then `updated_at_ms` desc, then `note_id` asc.
    pub fn filtered_notes(&self) -> Vec<NoteRecord> {
        let query = self.filter.query.trim().to_ascii_lowercase();
        let mut results: Vec<NoteRecord> = self
            .notes
            .values()
            .filter(|note| {
                if self.filter.pinned_only && !note.pinned {
                    return false;
                }
                if let Some(kind) = self.filter.kind
                    && note.kind != kind
                {
                    return false;
                }
                if !self
                    .filter
                    .required_tags
                    .iter()
                    .all(|tag| note.tags.iter().any(|t| t == tag))
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                note.title.to_ascii_lowercase().contains(&query)
                    || note.body.to_ascii_lowercase().contains(&query)
                    || note.tags.iter().any(|t| t.contains(&query))
            })
            .cloned()
            .collect();
        results.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                .then_with(|| a.note_id.cmp(&b.note_id))
        });
        results
    }

    /// Return all unique normalized tags across the catalog in ascending order.
    pub fn all_tags(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for note in self.notes.values() {
            for tag in &note.tags {
                set.insert(tag.clone());
            }
        }
        set.into_iter().collect()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    /// Drain queued changes within `byte_budget` (`0` defaults to `DEFAULT_DRAIN_BATCH_BYTES`).
    pub fn drain_changes(&mut self, byte_budget: u64) -> NotesChangeBatch {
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
        NotesChangeBatch {
            from_revision,
            revision: self.delivered_revision,
            changes: drained,
            has_more: !self.changes.is_empty(),
        }
    }

    fn detect_conflict_against_draft(&mut self, remote: &NoteRecord) -> Option<(u64, u64)> {
        let draft = self.drafts.get(&remote.note_id)?;
        if !draft.dirty || remote.version <= draft.base_version {
            return None;
        }
        let differs =
            draft.title != remote.title || draft.body != remote.body || draft.tags != remote.tags;
        if !differs {
            // Remote matches local draft; fast-forward draft cleanly.
            self.drafts.remove(&remote.note_id);
            self.conflicts.remove(&remote.note_id);
            return None;
        }
        let base_version = draft.base_version;
        let remote_version = remote.version;
        self.conflicts.insert(
            remote.note_id.clone(),
            NoteConflict {
                note_id: remote.note_id.clone(),
                base_version,
                remote_version,
                local_title: draft.title.clone(),
                local_body: draft.body.clone(),
                local_tags: draft.tags.clone(),
                remote_title: remote.title.clone(),
                remote_body: remote.body.clone(),
                remote_tags: remote.tags.clone(),
            },
        );
        Some((base_version, remote_version))
    }

    fn validate_incoming_record(&self, record: &NoteRecord) -> Result<(), NotesDomainError> {
        if record.environment_id != self.environment_id {
            return Err(NotesDomainError::EnvironmentMismatch {
                expected: self.environment_id.clone(),
                actual: record.environment_id.clone(),
            });
        }
        if record.note_id.trim().is_empty() || record.note_id.len() > MAX_NOTE_ID_BYTES {
            return Err(NotesDomainError::InvalidNoteId {
                reason: format!("note_id must be 1..={MAX_NOTE_ID_BYTES} bytes"),
            });
        }
        Ok(())
    }

    fn rpc(&self, method: &str, params: serde_json::Value) -> RpcRequestSpec {
        RpcRequestSpec {
            environment_id: self.environment_id.clone(),
            method: method.to_owned(),
            params_json: params.to_string(),
            timeout_ms: None,
        }
    }

    fn push_change(&mut self, change: NotesChange) {
        self.revision = self.revision.saturating_add(1);
        if self.changes.len() >= MAX_PENDING_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back((self.revision, change));
    }
}

fn validate_title_and_body(title: &str, body: &str) -> Result<(), NotesDomainError> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(NotesDomainError::EmptyTitle);
    }
    let title_chars = trimmed.chars().count();
    if title_chars > MAX_NOTE_TITLE_CHARS {
        return Err(NotesDomainError::TitleTooLong {
            actual: title_chars as u64,
            limit: MAX_NOTE_TITLE_CHARS as u64,
        });
    }
    if body.len() > MAX_NOTE_BODY_BYTES {
        return Err(NotesDomainError::ContentTooLarge {
            bytes: body.len() as u64,
            max: MAX_NOTE_BODY_BYTES as u64,
        });
    }
    Ok(())
}

fn validate_and_normalize_tags(tags: &[String]) -> Result<Vec<String>, NotesDomainError> {
    let mut set = BTreeSet::new();
    for raw in tags {
        let tag = raw.trim().to_ascii_lowercase();
        if tag.is_empty()
            || tag.chars().count() > MAX_TAG_CHARS
            || tag.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(NotesDomainError::InvalidTag { tag: raw.clone() });
        }
        set.insert(tag);
    }
    Ok(set.into_iter().collect())
}

fn normalize_tags_lossy(tags: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for raw in tags {
        let tag = raw.trim().to_ascii_lowercase();
        if !tag.is_empty()
            && tag.chars().count() <= MAX_TAG_CHARS
            && !tag.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            set.insert(tag);
        }
    }
    set.into_iter().collect()
}

fn make_copy_title(original: &str) -> String {
    let suffix = " (Copy)";
    let trimmed = original.trim();
    let max_base = MAX_NOTE_TITLE_CHARS.saturating_sub(suffix.chars().count());
    let base: String = trimmed.chars().take(max_base).collect();
    format!("{base}{suffix}")
}
