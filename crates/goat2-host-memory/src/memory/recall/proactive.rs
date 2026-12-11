//! Memory v3 proactive recall (docs/design/memory-v3-personal-assistant.md §5): external read-only
//! folder hits as candidates, ranking boosts for entities named in the message, playbooks on action
//! requests, open tasks and named work pages, and the category tags rendered next to each line.
//! Every externally derived field is neutralized and bounded like a snippet.

use chrono::NaiveDate;
use goat2_contracts::MemorySearchHit;
use goat2_memory::taxonomy::{self, TaskState, TaxonomyCategory};

use super::render::{chunk_section_hash, neutralize_recall_snippet};
use super::{RecallScopeTag, RecalledChunk};

/// Most external folder lines in one turn's recall block.
pub(super) const MAX_EXTERNAL_RECALL: usize = 2;
/// Most characters of an external source label in a rendered tag.
const LABEL_TAG_MAX_CHARS: usize = 40;
const ENTITY_MENTION_BOOST: i64 = 3_000;
const WORK_MENTION_BOOST: i64 = 1_500;
const PLAYBOOK_ACTION_BOOST: i64 = 1_500;
const OPEN_TASK_BOOST: i64 = 1_500;
const DUE_SOON_BOOST: i64 = 500;
const DUE_SOON_DAYS: i64 = 7;

const ACTION_WORDS: &[&str] = &[
    "how",
    "can you",
    "could you",
    "please",
    "help me",
    "book",
    "renew",
    "apply",
    "send",
    "pay",
    "schedule",
    "submit",
    "file",
    "order",
    "cancel",
    "set up",
    "sign up",
    "register",
    "contact",
    "email",
    "call",
    "어떻게",
    "해줘",
    "해 줘",
    "하려면",
    "신청",
    "예약",
    "보내",
    "결제",
    "등록",
    "취소",
    "연락",
];

/// Neutralized, single-line, bounded form of an externally derived field (label, path).
pub(super) fn neutralize_meta(raw: &str, max_chars: usize) -> String {
    let safe = neutralize_recall_snippet(raw);
    let safe = safe.replace(['[', ']'], "");
    let mut out: String = safe.chars().take(max_chars).collect();
    if safe.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// Recall candidate for one external folder hit (no page enrichment: the text is the indexed
/// excerpt).
pub(super) fn external_chunk(hit: MemorySearchHit) -> RecalledChunk {
    let (source_id, label) = hit
        .external_source
        .as_ref()
        .map(|s| (s.source_id.clone(), s.label.clone()))
        .unwrap_or_default();
    let sec_hash = chunk_section_hash(None, &hit.excerpt);
    RecalledChunk {
        chunk_key: (hit.path.clone(), sec_hash),
        scope: RecallScopeTag::External,
        scope_label: format!("external:{source_id}"),
        path: hit.path,
        line: hit.line.max(1),
        section: None,
        is_history: false,
        observed_date: None,
        superseded_date: None,
        snippet: hit.excerpt,
        revision: hit.revision,
        score: hit.score,
        // Every external hit is a substring match of query terms on its line (ExternalIndex::search
        // keeps only lines that contain a term), so it is a lexical exact hit for the gate.
        exact_match: true,
        match_kind: hit.match_kind,
        semantic_cosine_bps: None,
        source_label: Some(label),
        entity_kind: None,
    }
}

fn stem_words(path: &str) -> String {
    let rel = taxonomy::strip_bot_prefix(path);
    rel.split('/')
        .nth(1)
        .and_then(|f| f.strip_suffix(".md"))
        .unwrap_or("")
        .replace(['-', '_'], " ")
}

fn task_of(chunk: &RecalledChunk) -> Option<(TaskState, Option<String>)> {
    let text = chunk.snippet.trim();
    let text = text.strip_prefix("- ").unwrap_or(text);
    taxonomy::parse_task_bullet(text)
}

fn days_until(due: &str, today: NaiveDate) -> Option<i64> {
    NaiveDate::parse_from_str(due, "%Y-%m-%d")
        .ok()
        .map(|d| (d - today).num_days())
}

/// Marks an `entities/` or `work/` chunk whose page name appears in the message as an exact hit: the
/// person named the subject, which is the strongest lexical evidence the gate can get.
pub(super) fn mark_name_match(chunk: &mut RecalledChunk, message: &str) {
    if matches!(
        TaxonomyCategory::from_path(&chunk.path),
        Some(TaxonomyCategory::Entity | TaxonomyCategory::Work)
    ) {
        let name = stem_words(&chunk.path);
        if name.trim().chars().count() >= 3 && taxonomy::text_mentions(message, &name) {
            chunk.exact_match = true;
        }
    }
}

/// Ranking boost for a gated candidate given the person's message.
pub(super) fn proactive_boost(chunk: &RecalledChunk, message: &str, today: NaiveDate) -> i64 {
    if chunk.scope == RecallScopeTag::External || chunk.is_history {
        return 0;
    }
    match TaxonomyCategory::from_path(&chunk.path) {
        Some(TaxonomyCategory::Entity) => {
            let name = stem_words(&chunk.path);
            if !name.trim().is_empty() && taxonomy::text_mentions(message, &name) {
                ENTITY_MENTION_BOOST
            } else {
                0
            }
        }
        Some(TaxonomyCategory::Work) => {
            let name = stem_words(&chunk.path);
            if !name.trim().is_empty() && taxonomy::text_mentions(message, &name) {
                WORK_MENTION_BOOST
            } else {
                0
            }
        }
        Some(TaxonomyCategory::Playbook) => {
            if ACTION_WORDS
                .iter()
                .any(|w| taxonomy::text_mentions(message, w))
            {
                PLAYBOOK_ACTION_BOOST
            } else {
                0
            }
        }
        Some(TaxonomyCategory::Task) => match task_of(chunk) {
            Some((TaskState::Open, due)) => {
                let soon = due
                    .as_deref()
                    .and_then(|d| days_until(d, today))
                    .is_some_and(|days| days <= DUE_SOON_DAYS);
                OPEN_TASK_BOOST + if soon { DUE_SOON_BOOST } else { 0 }
            }
            _ => 0,
        },
        None => 0,
    }
}

/// Tag rendered before a line: `External:<label> · read-only`, `Entity:<kind>`, `Work`, `Playbook`,
/// `Task due YYYY-MM-DD overdue`.
pub(super) fn category_tag(chunk: &RecalledChunk, today: NaiveDate) -> Option<String> {
    if chunk.scope == RecallScopeTag::External {
        let label = neutralize_meta(
            chunk.source_label.as_deref().unwrap_or("folder"),
            LABEL_TAG_MAX_CHARS,
        );
        return Some(format!("External:{label} · read-only"));
    }
    match TaxonomyCategory::from_path(&chunk.path)? {
        TaxonomyCategory::Entity => Some(match chunk.entity_kind.as_deref() {
            Some(kind) if !kind.is_empty() => format!("Entity:{}", neutralize_meta(kind, 24)),
            _ => "Entity".to_owned(),
        }),
        TaxonomyCategory::Work => Some("Work".to_owned()),
        TaxonomyCategory::Playbook => Some("Playbook".to_owned()),
        TaxonomyCategory::Task => Some(match task_of(chunk) {
            Some((TaskState::Open, Some(due))) => {
                let overdue = days_until(&due, today).is_some_and(|d| d < 0);
                if overdue {
                    format!("Task due {due} overdue")
                } else {
                    format!("Task due {due}")
                }
            }
            Some((TaskState::Done, _)) => "Task done".to_owned(),
            Some((TaskState::Cancelled, _)) => "Task cancelled".to_owned(),
            _ => "Task".to_owned(),
        }),
    }
}
