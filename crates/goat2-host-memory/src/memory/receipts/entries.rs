//! Receipt entry helpers: normalization, bounded strings, turn ids and same-memory merging.

use goat2_contracts::{
    MemoryFileKind, TurnMemoryEntryKind, TurnMemoryReceipt, TurnMemoryReceiptEntry,
};
use serde_json::{Value, json};

use super::{
    DEFAULT_TURN_ID, MAX_RECEIPT_ENTRIES_PER_TURN, MAX_RECEIPT_EXCERPT_CHARS,
    MAX_RECEIPT_PATH_CHARS, MAX_RECEIPT_QUERY_CHARS, ThreadReceiptState,
};

/// Wraps a [`TurnMemoryReceipt`] in the `{ "turnMemory": ... }` envelope consumed by the UI.
pub fn to_turn_memory_envelope(receipt: &TurnMemoryReceipt) -> Value {
    json!({ "turnMemory": receipt })
}

/// Truncates `input` safely on a UTF-8 character boundary to at most `max_chars` Unicode scalar
/// values, appending an ellipsis when content was shortened.
pub fn truncate_excerpt(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if max_chars == 0 || trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let keep = max_chars - 1;
    let byte_end = trimmed
        .char_indices()
        .nth(keep)
        .map_or(trimmed.len(), |(idx, _)| idx);
    let mut out = trimmed[..byte_end].trim_end().to_owned();
    out.push('…');
    out
}

pub(super) fn normalize_turn_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        DEFAULT_TURN_ID.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn resolve_turn_id_from_thread(
    thread: &ThreadReceiptState,
    explicit: Option<&str>,
) -> String {
    if let Some(raw) = explicit {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    thread
        .active_turn
        .clone()
        .unwrap_or_else(|| DEFAULT_TURN_ID.to_owned())
}

pub(super) fn clean_opt_str(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

pub(super) fn first_excerpt_line(content: &str) -> Option<String> {
    let line = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && *line != "---")?;
    let truncated = truncate_excerpt(line, MAX_RECEIPT_EXCERPT_CHARS);
    (!truncated.is_empty()).then_some(truncated)
}

pub(super) fn file_kind_label(kind: MemoryFileKind) -> &'static str {
    match kind {
        MemoryFileKind::L1 => "l1",
        MemoryFileKind::Project => "project",
        MemoryFileKind::Machine => "machine",
        MemoryFileKind::Company => "company",
        MemoryFileKind::Concept => "concept",
        MemoryFileKind::Agent => "agent",
        MemoryFileKind::People => "people",
        MemoryFileKind::Site => "site",
        MemoryFileKind::Bot => "bot",
        MemoryFileKind::Routine => "routine",
        MemoryFileKind::Thread => "thread",
        MemoryFileKind::Episodic => "episodic",
        MemoryFileKind::Conflict => "conflict",
        MemoryFileKind::Tombstone => "tombstone",
        MemoryFileKind::Entity => "entity",
        MemoryFileKind::Work => "work",
        MemoryFileKind::Playbook => "playbook",
        MemoryFileKind::Task => "task",
        MemoryFileKind::External => "external",
    }
}

fn entry_reference_id(entry: &TurnMemoryReceiptEntry) -> String {
    entry
        .memory_id
        .as_deref()
        .or(entry.path.as_deref())
        .or(entry.source.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| entry.id.clone(), ToOwned::to_owned)
}

fn normalize_entry(mut entry: TurnMemoryReceiptEntry, now: &str) -> TurnMemoryReceiptEntry {
    if entry.id.trim().is_empty() {
        entry.id = crate::util::new_id("tmr");
    } else {
        entry.id = entry.id.trim().to_owned();
    }
    if entry.recorded_at.trim().is_empty() {
        entry.recorded_at = now.to_owned();
    }
    entry.memory_id = clean_bounded_opt_str(entry.memory_id.as_deref(), MAX_RECEIPT_PATH_CHARS);
    entry.path = clean_bounded_opt_str(entry.path.as_deref(), MAX_RECEIPT_PATH_CHARS);
    entry.scope = clean_bounded_opt_str(entry.scope.as_deref(), MAX_RECEIPT_QUERY_CHARS);
    entry.source = clean_bounded_opt_str(entry.source.as_deref(), MAX_RECEIPT_PATH_CHARS);
    entry.query = clean_bounded_opt_str(entry.query.as_deref(), MAX_RECEIPT_QUERY_CHARS);
    entry.revision_id =
        clean_bounded_opt_str(entry.revision_id.as_deref(), MAX_RECEIPT_QUERY_CHARS);
    entry.excerpt = entry
        .excerpt
        .as_deref()
        .map(|text| truncate_excerpt(text, MAX_RECEIPT_EXCERPT_CHARS))
        .filter(|text| !text.is_empty());
    entry
}

fn clean_bounded_opt_str(value: Option<&str>, max_chars: usize) -> Option<String> {
    let raw = clean_opt_str(value)?;
    let bounded = truncate_excerpt(&raw, max_chars);
    (!bounded.is_empty()).then_some(bounded)
}

pub(super) fn record_reference(ids: &mut Vec<String>, id: String, truncated: &mut bool) {
    if !ids.contains(&id) {
        if ids.len() < MAX_RECEIPT_ENTRIES_PER_TURN {
            ids.push(id);
        } else {
            *truncated = true;
        }
    }
}

pub(super) fn push_entry_to_receipt(
    receipt: &mut TurnMemoryReceipt,
    entry: TurnMemoryReceiptEntry,
    now: &str,
) {
    let entry = normalize_entry(entry, now);
    receipt.updated_at = now.to_owned();

    if let Some(existing) = find_same_memory(receipt, &entry) {
        let ref_id = entry_reference_id(&entry);
        merge_same_memory(&mut receipt.entries[existing], entry);
        record_reference(&mut receipt.recalled_ids, ref_id, &mut receipt.truncated);
        return;
    }

    if receipt.entries.len() >= MAX_RECEIPT_ENTRIES_PER_TURN {
        receipt.truncated = true;
        return;
    }

    let ref_id = entry_reference_id(&entry);
    let ids = match entry.kind {
        TurnMemoryEntryKind::Recalled
        | TurnMemoryEntryKind::Provided
        | TurnMemoryEntryKind::Read => &mut receipt.recalled_ids,
        TurnMemoryEntryKind::Write | TurnMemoryEntryKind::Forgotten => &mut receipt.written_ids,
    };
    record_reference(ids, ref_id, &mut receipt.truncated);
    receipt.entries.push(entry);
}

/// The memory file a `Recalled` or `Provided` entry points at: its path (else source) without
/// the `#L<line>` chunk anchor. Paths are memory-root relative (`bots/<id>/...` for bot memory),
/// so scope labels, which differ by producer, are not part of the identity.
fn shown_memory_identity(entry: &TurnMemoryReceiptEntry) -> Option<&str> {
    if !matches!(
        entry.kind,
        TurnMemoryEntryKind::Recalled | TurnMemoryEntryKind::Provided
    ) {
        return None;
    }
    let raw = entry.path.as_deref().or(entry.source.as_deref())?;
    let base = match raw.rsplit_once("#L") {
        Some((base, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => raw,
    };
    (!base.is_empty()).then_some(base)
}

/// Index of the entry already showing the same memory file this turn, if any. Repeated
/// `memory.search` hits, several hits or recall chunks in one file, and a recall of a file that
/// was already provided as context all count as one memory.
fn find_same_memory(receipt: &TurnMemoryReceipt, entry: &TurnMemoryReceiptEntry) -> Option<usize> {
    let identity = shown_memory_identity(entry)?;
    receipt
        .entries
        .iter()
        .position(|existing| shown_memory_identity(existing) == Some(identity))
}

/// Fills gaps in the first entry for a memory from a repeat. The excerpt moves only between
/// entries with the same `memory_id` (both absent counts as the same) and the id itself never
/// moves, so an entry never holds text under an id that text does not belong to and forget
/// scrubbing by `memory_id` stays exact (the id list has its own cap).
fn merge_same_memory(existing: &mut TurnMemoryReceiptEntry, repeat: TurnMemoryReceiptEntry) {
    if existing.excerpt.is_none() && existing.memory_id == repeat.memory_id {
        existing.excerpt = repeat.excerpt;
    }
    if existing.revision_id.is_none() {
        existing.revision_id = repeat.revision_id;
    }
    if existing.query.is_none() {
        existing.query = repeat.query;
    }
}
