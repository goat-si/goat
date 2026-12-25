//! Native Rust Antigravity SQLite WAL + Protobuf usage scanner.
//!
//! Reads conversation SQLite databases in live read-only WAL mode (`SQLITE_OPEN_READ_ONLY`,
//! never `immutable=1`) across `gen_metadata(idx, data)`, `steps(idx, metadata)`, and
//! `trajectory_metadata_blob(data)` tables using a zero-dependency, bounds-checked protobuf
//! wire decoder.
//!
//! Key guarantees:
//! - Accepts databases with only `gen_metadata`, only `steps`, or both; ignores non-conversation
//!   index databases that contain neither table.
//! - Decodes both primary usage and retry usages (`steps` field 28, `gen_metadata` field 17).
//! - Resolves concrete model names from `steps` field 24 (`12`/`8`), `gen_metadata` (`19`/`21`),
//!   learned `model_id -> model` mappings across rows, and an offline `MODEL_IDS` table.
//! - Computes non-overlapping output/reasoning counts as `total = max(f3, f9 + f10)`,
//!   `reasoning = min(total, f9)`, `output = total - reasoning` (zero undercounting, zero double-count).
//! - Deduplicates across fields `11`, `12`, and `7` (with union-find within a database and
//!   deterministic fallback keys per session/source/index when all three keys are absent).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};

use super::types::{TokenCounts, UsageEvent, UsageProvider};

/// Maximum protobuf nesting depth for bounded recursive decoding.
const MAX_PROTO_DEPTH: usize = 16;
/// Maximum protobuf fields accepted from a single message slice.
const MAX_PROTO_FIELDS: usize = 8_192;
/// Page size when scanning `gen_metadata`. Rows can hold large context blobs, but each blob is
/// decoded in place from SQLite's row buffer (never copied) and dropped before the next row, so a
/// page costs one query, not one blob of memory per row.
const GENERATION_PAGE_ROWS: i64 = 64;
/// Page size when scanning `steps`.
const STEP_PAGE_ROWS: i64 = 64;

/// Fields `decode_row_metadata` reads from a `gen_metadata` root (the inner message).
const GEN_ROOT_FIELDS: &[u32] = &[1];
/// Fields it reads from a `gen_metadata` inner message: model id, usage, timestamp, retries
/// and the two model names.
const GEN_DATA_FIELDS: &[u32] = &[3, 4, 9, 17, 19, 21];
/// Fields it reads from a `steps` row: timestamps, usage, model message and retries.
const STEP_DATA_FIELDS: &[u32] = &[1, 8, 9, 24, 28];
/// Fields it reads from a step's model message (field 24): model id and the two names.
const STEP_MODEL_FIELDS: &[u32] = &[1, 8, 12];
/// Fields of a `ModelUsageStats` message.
const USAGE_FIELDS: &[u32] = &[1, 2, 3, 4, 5, 7, 9, 10, 11, 12];
/// Fields of a timestamp message, and of a retry message (its usage is field 2).
const PAIR_FIELDS: &[u32] = &[1, 2];
/// Field 4 (the timestamp) of a `gen_metadata` field 9 message.
const GEN_TIME_FIELDS: &[u32] = &[4];

/// Offline fallback table mapping numeric Antigravity model enum IDs to canonical model slugs.
pub fn lookup_antigravity_model_id(model_id: u64) -> Option<&'static str> {
    match model_id {
        246 => Some("gemini-2.5-pro"),
        312 => Some("gemini-2.5-flash"),
        313 | 329 => Some("gemini-2.5-flash-thinking"),
        330 => Some("gemini-2.5-flash-lite"),
        281 | 282 => Some("claude-sonnet-4"),
        290 | 291 => Some("claude-opus-4"),
        333 | 334 => Some("claude-sonnet-4-5"),
        340 | 341 => Some("claude-haiku-4-5"),
        342 => Some("gpt-oss-120b-medium"),
        1026 => Some("claude-opus-4-6"),
        1035 => Some("claude-sonnet-4-6"),
        1016 | 1036 | 1037 => Some("gemini-3.1-pro"),
        1018 | 1047 | 1084 => Some("gemini-3-flash-preview"),
        1020 => Some("gemini-3.5-flash-medium"),
        1021 => Some("gemini-3.1-flash-image"),
        1050 => Some("gemini-3.1-flash-lite"),
        1071 => Some("gemini-3.6-flash-high"),
        1072 => Some("gemini-3.6-flash-medium"),
        1073 => Some("gemini-3.6-flash-low"),
        1132 | 1133 => Some("gemini-3.5-flash-high"),
        1187 => Some("gemini-3.5-flash-extra-low"),
        1196 | 1266 => Some("gemini-3.6-flash"),
        1298 => Some("gemini-3.7-flash-high"),
        1299 => Some("gemini-3.7-flash-medium"),
        1300 => Some("gemini-3.7-flash-low"),
        1301 => Some("gemini-3.7-flash-tiered"),
        1318 => Some("gemini-3.8-flash-high"),
        1319 => Some("gemini-3.8-flash-medium"),
        1320 => Some("gemini-3.8-flash-low"),
        1322 => Some("gemini-3.8-flash-tiered"),
        1402 => Some("claude-opus-5-5"),
        1417..=1419 => Some("gemini-4-argon"),
        1427 | 1437 => Some("gemini-4-carbon"),
        1525..=1527 => Some("gemini-4-hydrogen"),
        1532 | 1533 => Some("gemini-4-neon"),
        1537 => Some("gemini-pro-orchestrator-neon"),
        1667 => Some("gemini-pro-orchestrator"),
        1669 => Some("gemini-4-hydrogen-orchestrator"),
        _ => None,
    }
}

/// Map Antigravity effort/routing model variants to their shared base pricing slug.
pub fn antigravity_rate_model(model: &str) -> String {
    let lower = model.trim().to_ascii_lowercase();
    let base = strip_effort_suffix(&lower);
    if is_gemini_3_flash_agent_alias(&lower) {
        "gemini-3.5-flash".to_owned()
    } else if lower == "gemini-3.7-flash-safety-le" {
        "gemini-3.7-flash".to_owned()
    } else if lower == "gemini-pro-orchestrator-neon" {
        "gemini-4-neon".to_owned()
    } else if lower == "gemini-pro-orchestrator-g1-pro" {
        "gemini-4-argon".to_owned()
    } else if lower == "gemini-pro-orchestrator" {
        "gemini-4-carbon".to_owned()
    } else if base == "gemini-3-flash" {
        "gemini-3-flash-preview".to_owned()
    } else {
        base.to_owned()
    }
}

fn strip_effort_suffix(slug: &str) -> &str {
    const SUFFIXES: &[&str] = &[
        "-extra-low",
        "-orchestrator",
        "-thinking",
        "-control",
        "-medium",
        "-tiered",
        "-agent",
        "-trial",
        "-high",
        "-low",
        "-n",
        "-r",
    ];
    for suffix in SUFFIXES {
        if let Some(stripped) = slug.strip_suffix(suffix)
            && !stripped.is_empty()
        {
            return stripped;
        }
    }
    slug
}

fn is_gemini_3_flash_agent_alias(slug: &str) -> bool {
    matches!(
        slug,
        "gemini-3-flash-agent"
            | "gemini-3-flash-agent-a"
            | "gemini-3-flash-agent-b"
            | "gemini-3-flash-a"
            | "gemini-3-flash-b"
    )
}

fn normalize_antigravity_model_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lowered = trimmed.to_ascii_lowercase();
    let with_paren = if let Some(open) = lowered.rfind('(')
        && let Some(rest) = lowered[open + 1..].strip_suffix(')')
    {
        let head = lowered[..open].trim_end();
        if head.is_empty() {
            rest.trim().to_owned()
        } else {
            format!("{head}-{}", rest.trim())
        }
    } else {
        lowered
    };
    let collapsed: String = with_paren
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if let Some(rest) = collapsed.strip_prefix("claude-") {
        let parts: Vec<&str> = rest.split('-').collect();
        if parts.len() >= 2
            && parts[0].bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && matches!(parts[1], "sonnet" | "opus" | "haiku")
        {
            let version = parts[0].replace('.', "-");
            let mut out = format!("claude-{}-{version}", parts[1]);
            for tail in &parts[2..] {
                out.push('-');
                out.push_str(tail);
            }
            return out;
        }
        return collapsed.replace('.', "-");
    }
    collapsed
}

fn is_concrete_model(model: &str) -> bool {
    if is_gemini_3_flash_agent_alias(model) {
        return false;
    }
    let starts_gemini = model
        .strip_prefix("gemini-")
        .and_then(|s| s.as_bytes().first())
        .is_some_and(u8::is_ascii_digit);
    let starts_claude = ["claude-sonnet-", "claude-opus-", "claude-haiku-"]
        .iter()
        .any(|p| {
            model
                .strip_prefix(p)
                .and_then(|s| s.as_bytes().first())
                .is_some_and(u8::is_ascii_digit)
        });
    let starts_gpt = model.starts_with("gpt-");
    starts_gemini || starts_claude || starts_gpt
}

fn remember_model(models: &mut HashMap<u64, Option<String>>, id: u64, model: &str) {
    match models.get(&id) {
        None => {
            models.insert(id, Some(model.to_owned()));
        }
        Some(Some(prev)) => {
            if prev != model && antigravity_rate_model(prev) != antigravity_rate_model(model) {
                models.insert(id, None);
            }
        }
        Some(None) => {}
    }
}

/// Decoded usage stats from a single `ModelUsageStats` protobuf message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecodedModelUsage {
    pub model_enum: u64,
    pub input_tokens: u64,
    pub total_output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub response_id: Option<String>,
    pub key_11: Option<String>,
    pub key_12: Option<String>,
    pub reasoning_tokens: u64,
    pub response_output_tokens: u64,
}

impl DecodedModelUsage {
    /// Convert into strictly non-overlapping [`TokenCounts`]:
    /// `total_output = max(field_3, field_9 + field_10)`,
    /// `reasoning = min(total_output, field_9)`,
    /// `output = total_output - reasoning`.
    pub fn to_token_counts(&self) -> TokenCounts {
        let total_output = self.total_output_tokens.max(
            self.reasoning_tokens
                .saturating_add(self.response_output_tokens),
        );
        let reasoning = total_output.min(self.reasoning_tokens);
        let output = total_output.saturating_sub(reasoning);
        TokenCounts {
            input_tokens: self.input_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_creation_tokens,
            cache_write_5m_tokens: None,
            cache_write_1h_tokens: None,
            output_tokens: output,
            reasoning_tokens: reasoning,
        }
    }

    /// All deduplication keys present on this usage message, ordered `11`, `12`, `7`.
    pub fn dedup_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        if let Some(k) = self.key_11.as_deref() {
            keys.push(format!("antigravity:11:{k}"));
        }
        if let Some(k) = self.key_12.as_deref() {
            keys.push(format!("antigravity:12:{k}"));
        }
        if let Some(k) = self.response_id.as_deref() {
            keys.push(format!("antigravity:7:{k}"));
        }
        keys
    }
}

#[derive(Debug, Clone, PartialEq)]
struct DecodedRowMetadata {
    model: String,
    model_id: u64,
    timestamp: Option<DateTime<Utc>>,
    usages: Vec<DecodedModelUsage>,
}

#[derive(Debug, Clone)]
enum ProtoValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    for _ in 0..10 {
        let byte = *buf.get(*pos)?;
        *pos += 1;
        if shift == 63 && byte > 1 {
            return None;
        }
        result |= u64::from(byte & 0x7f) << shift;
        if (byte & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn decode_message_fields<'a>(buf: &'a [u8], depth: usize) -> Option<Vec<(u32, ProtoValue<'a>)>> {
    decode_fields(buf, depth, None)
}

/// Decodes one message, validating every field exactly like [`decode_message_fields`] (the same
/// depth, field-count and bounds limits decide `None`) but keeping only the `wanted` field
/// numbers, in order. Skipped fields are stepped over without being collected.
fn decode_wanted_fields<'a>(
    buf: &'a [u8],
    depth: usize,
    wanted: &[u32],
) -> Option<Vec<(u32, ProtoValue<'a>)>> {
    decode_fields(buf, depth, Some(wanted))
}

fn decode_fields<'a>(
    buf: &'a [u8],
    depth: usize,
    wanted: Option<&[u32]>,
) -> Option<Vec<(u32, ProtoValue<'a>)>> {
    if depth > MAX_PROTO_DEPTH {
        return None;
    }
    let mut pos = 0usize;
    let mut out = Vec::new();
    let mut seen = 0usize;
    while pos < buf.len() {
        if seen >= MAX_PROTO_FIELDS {
            return None;
        }
        let tag = read_varint(buf, &mut pos)?;
        let wire_type = (tag & 0x07) as u8;
        let field_num = u32::try_from(tag >> 3).ok()?;
        if field_num == 0 {
            return None;
        }
        let keep = wanted.is_none_or(|wanted| wanted.contains(&field_num));
        match wire_type {
            0 => {
                let val = read_varint(buf, &mut pos)?;
                seen += 1;
                if keep {
                    out.push((field_num, ProtoValue::Varint(val)));
                }
            }
            1 => {
                if pos.checked_add(8)? > buf.len() {
                    return None;
                }
                pos += 8;
            }
            2 => {
                let len = usize::try_from(read_varint(buf, &mut pos)?).ok()?;
                let end = pos.checked_add(len)?;
                if end > buf.len() {
                    return None;
                }
                seen += 1;
                if keep {
                    out.push((field_num, ProtoValue::Bytes(&buf[pos..end])));
                }
                pos = end;
            }
            5 => {
                if pos.checked_add(4)? > buf.len() {
                    return None;
                }
                pos += 4;
            }
            _ => return None,
        }
    }
    Some(out)
}

fn first_varint(fields: &[(u32, ProtoValue<'_>)], key: u32) -> u64 {
    fields
        .iter()
        .find_map(|(num, val)| match val {
            ProtoValue::Varint(v) if *num == key => Some(*v),
            _ => None,
        })
        .unwrap_or(0)
}

/// The first length-delimited field `key`, borrowed from the decoded buffer (not from `fields`).
fn first_bytes<'a>(fields: &[(u32, ProtoValue<'a>)], key: u32) -> Option<&'a [u8]> {
    fields.iter().find_map(|(num, val)| match val {
        ProtoValue::Bytes(b) if *num == key => Some(*b),
        _ => None,
    })
}

fn first_string(fields: &[(u32, ProtoValue<'_>)], key: u32) -> Option<String> {
    let bytes = first_bytes(fields, key)?;
    let s = std::str::from_utf8(bytes).ok()?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

fn decode_timestamp(buf: &[u8], depth: usize) -> Option<DateTime<Utc>> {
    let fields = decode_wanted_fields(buf, depth + 1, PAIR_FIELDS)?;
    let seconds = first_varint(&fields, 1) as i64;
    if seconds <= 0 {
        return None;
    }
    let nanos = u32::try_from(first_varint(&fields, 2)).ok()?;
    if nanos >= 1_000_000_000 {
        return None;
    }
    DateTime::from_timestamp(seconds, nanos)
}

fn decode_model_usage_stats(buf: &[u8], depth: usize) -> Option<DecodedModelUsage> {
    let fields = decode_wanted_fields(buf, depth + 1, USAGE_FIELDS)?;
    let mut stats = DecodedModelUsage::default();
    for (num, val) in fields {
        match (num, val) {
            (1, ProtoValue::Varint(v)) => stats.model_enum = v,
            (2, ProtoValue::Varint(v)) => stats.input_tokens = v,
            (3, ProtoValue::Varint(v)) => stats.total_output_tokens = v,
            (4, ProtoValue::Varint(v)) => stats.cache_creation_tokens = v,
            (5, ProtoValue::Varint(v)) => stats.cache_read_tokens = v,
            (7, ProtoValue::Bytes(b)) => {
                if let Ok(s) = std::str::from_utf8(b) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        stats.response_id = Some(trimmed.to_owned());
                    }
                }
            }
            (9, ProtoValue::Varint(v)) => stats.reasoning_tokens = v,
            (10, ProtoValue::Varint(v)) => stats.response_output_tokens = v,
            (11, ProtoValue::Bytes(b)) => {
                if let Ok(s) = std::str::from_utf8(b) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        stats.key_11 = Some(trimmed.to_owned());
                    }
                }
            }
            (12, ProtoValue::Bytes(b)) => {
                if let Ok(s) = std::str::from_utf8(b) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        stats.key_12 = Some(trimmed.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    Some(stats)
}

fn pick_best_model_name(a: Option<String>, b: Option<String>) -> String {
    let names: Vec<String> = [a, b]
        .into_iter()
        .flatten()
        .map(|raw| normalize_antigravity_model_name(&raw))
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(concrete) = names.iter().find(|n| is_concrete_model(n)) {
        return concrete.clone();
    }
    if let Some(named) = names
        .iter()
        .find(|n| !n.starts_with("model_") && !n.starts_with("model-"))
    {
        return named.clone();
    }
    String::new()
}

fn decode_row_metadata(buf: &[u8], is_step: bool) -> Option<DecodedRowMetadata> {
    let data = if is_step {
        decode_wanted_fields(buf, 0, STEP_DATA_FIELDS)?
    } else {
        let root = decode_wanted_fields(buf, 0, GEN_ROOT_FIELDS)?;
        let inner = first_bytes(&root, 1)?;
        decode_wanted_fields(inner, 1, GEN_DATA_FIELDS)?
    };

    let step_model_fields;
    let model_fields: &[(u32, ProtoValue<'_>)] = if is_step {
        step_model_fields = first_bytes(&data, 24)
            .and_then(|b| decode_wanted_fields(b, 2, STEP_MODEL_FIELDS))
            .unwrap_or_default();
        &step_model_fields
    } else {
        &data
    };

    let primary_usage = first_bytes(&data, if is_step { 9 } else { 4 })
        .and_then(|b| decode_model_usage_stats(b, 2));

    let mut usages = Vec::new();
    if let Some(u) = primary_usage.clone() {
        usages.push(u);
    }

    let retry_field_num = if is_step { 28 } else { 17 };
    for (num, val) in &data {
        if *num == retry_field_num
            && let ProtoValue::Bytes(retry_bytes) = val
            && let Some(retry_fields) = decode_wanted_fields(retry_bytes, 2, PAIR_FIELDS)
            && let Some(retry_usage_bytes) = first_bytes(&retry_fields, 2)
            && let Some(retry_usage) = decode_model_usage_stats(retry_usage_bytes, 3)
        {
            usages.push(retry_usage);
        }
    }

    let (name_a, name_b) = if is_step {
        (
            first_string(model_fields, 12),
            first_string(model_fields, 8),
        )
    } else {
        (
            first_string(model_fields, 19),
            first_string(model_fields, 21),
        )
    };
    let model = pick_best_model_name(name_a, name_b);

    let model_id_from_meta = first_varint(model_fields, if is_step { 1 } else { 3 });
    let model_id = if model_id_from_meta > 0 {
        model_id_from_meta
    } else {
        primary_usage.as_ref().map_or(0, |u| u.model_enum)
    };

    let timestamp = if is_step {
        first_bytes(&data, 8)
            .and_then(|b| decode_timestamp(b, 2))
            .or_else(|| first_bytes(&data, 1).and_then(|b| decode_timestamp(b, 2)))
    } else {
        first_bytes(&data, 9)
            .and_then(|b| decode_wanted_fields(b, 2, GEN_TIME_FIELDS))
            .and_then(|f9| first_bytes(&f9, 4).and_then(|b| decode_timestamp(b, 3)))
    };

    Some(DecodedRowMetadata {
        model,
        model_id,
        timestamp,
        usages,
    })
}

#[derive(Debug, Clone)]
struct UsageCandidate {
    event: UsageEvent,
    model_quality: u8,
    timestamp_quality: u8,
    keys: Vec<String>,
}

struct UnionGroup {
    parent: usize,
    size: usize,
    owner: usize,
    candidate: UsageCandidate,
}

fn uf_find(groups: &mut [UnionGroup], mut idx: usize) -> usize {
    let mut root = idx;
    while groups[root].parent != root {
        root = groups[root].parent;
    }
    while idx != root {
        let next = groups[idx].parent;
        groups[idx].parent = root;
        idx = next;
    }
    root
}

fn uf_merge(groups: &mut [UnionGroup], left: usize, right: usize) -> usize {
    let mut a = uf_find(groups, left);
    let mut b = uf_find(groups, right);
    if a == b {
        return a;
    }
    if groups[a].size < groups[b].size {
        std::mem::swap(&mut a, &mut b);
    }

    let b_cand = groups[b].candidate.clone();
    let b_owner = groups[b].owner;
    let b_size = groups[b].size;
    let a_group = &mut groups[a];

    // Prefer higher-quality model, then earlier owner.
    if b_cand.model_quality > a_group.candidate.model_quality
        || (b_cand.model_quality == a_group.candidate.model_quality
            && a_group.candidate.event.model == "unknown"
            && b_cand.event.model != "unknown")
    {
        a_group.candidate.event.model = b_cand.event.model;
        a_group.candidate.model_quality = b_cand.model_quality;
    }

    // Prefer higher-quality timestamp, else latest timestamp.
    if b_cand.timestamp_quality > a_group.candidate.timestamp_quality {
        a_group.candidate.event.timestamp = b_cand.event.timestamp;
        a_group.candidate.timestamp_quality = b_cand.timestamp_quality;
    } else if b_cand.timestamp_quality == a_group.candidate.timestamp_quality {
        a_group.candidate.event.timestamp =
            match (a_group.candidate.event.timestamp, b_cand.event.timestamp) {
                (Some(x), Some(y)) => Some(x.max(y)),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            };
    }

    // Component-wise max on non-overlapping tokens so merging step + generation rows never double-counts.
    a_group
        .candidate
        .event
        .tokens
        .merge_max(&b_cand.event.tokens);

    // Keep deterministic primary dedup key (lexicographically smallest key among 11/12/7).
    for k in b_cand.keys {
        if !a_group.candidate.keys.contains(&k) {
            a_group.candidate.keys.push(k);
        }
    }
    if let Some(best_key) = a_group.candidate.keys.first().cloned() {
        a_group.candidate.event.dedup_key = Some(best_key);
    }

    a_group.owner = a_group.owner.min(b_owner);
    a_group.size += b_size;
    groups[b].parent = a;
    a
}

fn read_metadata_table(
    conn: &Connection,
    sql: &str,
    page_rows: i64,
    is_step: bool,
    cancel: &AtomicBool,
) -> Result<Vec<(i64, DecodedRowMetadata)>, String> {
    let mut entries = Vec::new();
    let mut after: i64 = i64::MIN;
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("failed to prepare Antigravity query: {e}"))?;

    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled".to_owned());
        }
        #[cfg(test)]
        tests::note_page_query();
        let mut rows = stmt
            .query(rusqlite::params![after, page_rows])
            .map_err(|e| format!("failed to query Antigravity table: {e}"))?;
        let mut batch_count: i64 = 0;
        let mut last_rowid: i64 = after;

        while let Some(row) = rows
            .next()
            .map_err(|e| format!("failed to read Antigravity row: {e}"))?
        {
            if cancel.load(Ordering::Acquire) {
                return Err("cancelled".to_owned());
            }
            batch_count += 1;
            let row_id: i64 = row.get(0).unwrap_or(after);
            last_rowid = row_id;
            let idx: i64 = match row.get(1) {
                Ok(v) => v,
                Err(_) => continue,
            };
            // Borrow the blob from SQLite's row buffer: only a BLOB carries metadata (NULL, text
            // and numbers are skipped, as `Option<Vec<u8>>` did), and nothing is copied.
            let blob = match row.get_ref(2) {
                Ok(rusqlite::types::ValueRef::Blob(blob)) if !blob.is_empty() => blob,
                _ => continue,
            };
            if let Some(decoded) = decode_row_metadata(blob, is_step) {
                entries.push((idx, decoded));
            }
        }

        if batch_count < page_rows || last_rowid <= after {
            break;
        }
        after = last_rowid;
    }

    entries.sort_by_key(|(idx, _)| *idx);
    Ok(entries)
}

/// Scan an Antigravity SQLite conversation database in live read-only WAL mode (`mode=ro`,
/// NEVER `immutable=1`) and return deduplicated normalized [`UsageEvent`]s.
#[cfg(test)]
pub fn scan_antigravity_sqlite_db(
    path: &Path,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Result<Vec<UsageEvent>, String> {
    scan_antigravity_sqlite_db_with_cancel(path, fallback_mtime, &super::scanner::NEVER_CANCELLED)
}

pub(crate) fn scan_antigravity_sqlite_db_with_cancel(
    path: &Path,
    fallback_mtime: Option<DateTime<Utc>>,
    cancel: &AtomicBool,
) -> Result<Vec<UsageEvent>, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("cancelled".to_owned());
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)
        .map_err(|e| format!("failed to open Antigravity SQLite DB: {e}"))?;
    let _ = conn.busy_timeout(Duration::from_millis(250));

    let mut tables = HashSet::new();
    {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .map_err(|e| format!("failed to inspect Antigravity sqlite_master: {e}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| format!("failed to query Antigravity sqlite_master: {e}"))?;
        while let Some(row) = rows
            .next()
            .map_err(|e| format!("failed to read Antigravity table list: {e}"))?
        {
            if let Ok(name) = row.get::<_, String>(0) {
                tables.insert(name);
            }
        }
    }

    // Non-conversation index DBs (e.g. conversation_summaries.db) have neither table.
    let has_gen_metadata = tables.contains("gen_metadata");
    let has_steps = tables.contains("steps");
    if !has_gen_metadata && !has_steps {
        return Ok(Vec::new());
    }

    let generations = if has_gen_metadata {
        read_metadata_table(
            &conn,
            "SELECT rowid AS row_id, idx, data FROM gen_metadata WHERE rowid > ?1 ORDER BY rowid LIMIT ?2",
            GENERATION_PAGE_ROWS,
            false,
            cancel,
        )?
    } else {
        Vec::new()
    };

    let mut trajectory_ts: Option<DateTime<Utc>> = None;
    if tables.contains("trajectory_metadata_blob")
        && let Ok(mut stmt) = conn.prepare("SELECT data FROM trajectory_metadata_blob")
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(row)) = rows.next() {
            if trajectory_ts.is_some() {
                break;
            }
            if let Ok(Some(blob)) = row.get::<_, Option<Vec<u8>>>(0)
                && let Some(root) = decode_message_fields(&blob, 0)
                && let Some(ts_bytes) = first_bytes(&root, 2)
            {
                trajectory_ts = decode_timestamp(ts_bytes, 1);
            }
        }
    }

    let steps = if has_steps {
        read_metadata_table(
            &conn,
            "SELECT rowid AS row_id, idx, metadata AS data FROM steps WHERE rowid > ?1 ORDER BY rowid LIMIT ?2",
            STEP_PAGE_ROWS,
            true,
            cancel,
        )?
    } else {
        Vec::new()
    };

    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_owned();

    // Learn model_id -> concrete model mappings across all generation & step rows in this DB.
    let mut learned_models: HashMap<u64, Option<String>> = HashMap::new();
    for (_, entry) in generations.iter().chain(steps.iter()) {
        if entry.model_id > 0 && is_concrete_model(&entry.model) {
            remember_model(&mut learned_models, entry.model_id, &entry.model);
        }
    }

    let gen_by_idx: HashMap<i64, &DecodedRowMetadata> = generations
        .iter()
        .map(|(idx, entry)| (*idx, entry))
        .collect();

    let mut candidates = Vec::new();
    for (source_name, entries) in [("step", &steps), ("generation", &generations)] {
        for (row_pos, (idx, entry)) in entries.iter().enumerate() {
            for (usage_idx, usage) in entry.usages.iter().enumerate() {
                let tokens = usage.to_token_counts();
                if tokens.is_zero() {
                    continue;
                }
                let model_id = if usage.model_enum > 0 {
                    usage.model_enum
                } else {
                    entry.model_id
                };
                let matching_gen = if source_name == "step" {
                    gen_by_idx.get(idx).copied()
                } else {
                    None
                };
                let matches_meta = |m: &DecodedRowMetadata| model_id == 0 || m.model_id == model_id;

                let raw_model = if matches_meta(entry) && !entry.model.is_empty() {
                    entry.model.clone()
                } else if let Some(gen_meta) = matching_gen
                    && matches_meta(gen_meta)
                    && !gen_meta.model.is_empty()
                {
                    gen_meta.model.clone()
                } else {
                    String::new()
                };

                let learned = learned_models.get(&model_id);
                let fallback = match learned {
                    Some(None) => None,
                    _ => lookup_antigravity_model_id(model_id),
                };
                let learned_name = learned.and_then(|opt| opt.as_deref());

                let (resolved_model, model_quality) = if is_concrete_model(&raw_model) {
                    (raw_model, 4u8)
                } else if let Some(name) = learned_name {
                    (name.to_owned(), 3u8)
                } else if let Some(name) = fallback {
                    (name.to_owned(), 2u8)
                } else if !raw_model.is_empty() {
                    (raw_model, 1u8)
                } else if model_id > 0 {
                    (format!("antigravity-model-{model_id}"), 0u8)
                } else {
                    ("unknown".to_owned(), 0u8)
                };

                let (timestamp, timestamp_quality) = if let Some(ts) = entry.timestamp {
                    (Some(ts), 2u8)
                } else if let Some(ts) = trajectory_ts {
                    (Some(ts), 1u8)
                } else {
                    (fallback_mtime, 0u8)
                };

                let keys = usage.dedup_keys();
                let primary_dedup_key = keys.first().cloned().unwrap_or_else(|| {
                    format!("antigravity:{session_id}:{source_name}:{row_pos}:{usage_idx}")
                });

                candidates.push(UsageCandidate {
                    event: UsageEvent {
                        provider: UsageProvider::Antigravity,
                        model: resolved_model,
                        session_id: session_id.clone(),
                        dedup_key: Some(primary_dedup_key),
                        timestamp,
                        tokens,
                        reported_cost_usd: None,
                        accepted: true,
                        credential_header_id: None,
                    },
                    model_quality,
                    timestamp_quality,
                    keys,
                });
            }
        }
    }

    // Deduplicate across steps + gen_metadata using union-find on keys 11, 12, 7.
    let mut groups: Vec<UnionGroup> = Vec::with_capacity(candidates.len());
    let mut identities: HashMap<String, usize> = HashMap::new();
    for candidate in candidates {
        let idx = groups.len();
        let keys = candidate.keys.clone();
        groups.push(UnionGroup {
            parent: idx,
            size: 1,
            owner: idx,
            candidate,
        });
        for key in keys {
            if let Some(&existing) = identities.get(&key) {
                uf_merge(&mut groups, idx, existing);
            } else {
                identities.insert(key, idx);
            }
        }
    }

    let mut out = Vec::new();
    for (idx, group) in groups.iter().enumerate() {
        if group.parent == idx {
            out.push(group.candidate.event.clone());
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "antigravity_proto_tests.rs"]
mod tests;
