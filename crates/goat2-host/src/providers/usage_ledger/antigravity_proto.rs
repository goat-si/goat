//! Zero-dependency, fail-safe Protobuf wire decoder and SQLite WAL scanner for
//! Antigravity conversation databases.
//!
//! Reads `<conversations>/*.db` strictly read-only with live WAL visibility
//! (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`, never `immutable=1`), decodes
//! `steps.metadata` and optional `steps.gen_metadata` protobuf blobs with strict
//! bounds checking, deduplicates by `ModelUsageStats.response_id` (field 7), and maps
//! token counts into strictly non-overlapping [`TokenCounts`].

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, types::ValueRef};

use super::types::{TokenCounts, UsageEvent, UsageProvider};

const SQLITE_BUSY_TIMEOUT_MS: u64 = 100;
const MAX_PROTO_DEPTH: usize = 16;
const MAX_VARINT_BYTES: usize = 10;

/// Decoded timestamp fields from a protobuf `Timestamp` message (`field 1: seconds`, `field 2: nanos`).
#[derive(Debug, Default, Clone, Copy)]
struct ProtoTimestamp {
    seconds: Option<i64>,
    nanos: u32,
}

impl ProtoTimestamp {
    fn to_datetime(self) -> Option<DateTime<Utc>> {
        let secs = self.seconds?;
        if self.nanos >= 1_000_000_000 {
            return DateTime::from_timestamp(secs, 0);
        }
        DateTime::from_timestamp(secs, self.nanos)
    }
}

/// Decoded `ModelUsageStats` (`steps.metadata` field 9).
#[derive(Debug, Default, Clone)]
struct ProtoModelUsageStats {
    model_enum: Option<u64>,
    input_tokens: u64,
    total_output_tokens: u64,
    cache_creation_tokens: u64,
    cache_read_tokens: u64,
    response_id: Option<String>,
    reasoning_tokens: u64,
    response_output_tokens: u64,
}

/// Decoded `steps.metadata` message.
#[derive(Debug, Default, Clone)]
struct ProtoStepMetadata {
    created_at: Option<ProtoTimestamp>,
    completed_at: Option<ProtoTimestamp>,
    usage: Option<ProtoModelUsageStats>,
}

/// Scan an Antigravity SQLite conversation database in read-only live-WAL mode.
///
/// Dynamically inspects `steps` table columns via `PRAGMA table_info(steps)` so missing
/// tables or optional columns fail safely without panicking.
pub(crate) fn scan_antigravity_sqlite_db(
    path: &Path,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Result<Vec<UsageEvent>, String> {
    // Open strictly read-only WITHOUT immutable=1 so live -wal frames are visible.
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|err| format!("failed to open antigravity sqlite db: {err}"))?;
    let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));

    let tables = list_tables(&conn)?;
    if !tables.contains("steps") {
        return Err("antigravity sqlite db missing steps table".to_owned());
    }

    let cols = list_columns(&conn, "steps")?;
    if !cols.contains("metadata") {
        return Err("antigravity steps table missing metadata column".to_owned());
    }

    let gen_meta_expr = if cols.contains("gen_metadata") {
        "gen_metadata"
    } else if cols.contains("generation_metadata") {
        "generation_metadata"
    } else {
        "NULL"
    };
    let session_expr = if cols.contains("conversation_id") {
        "conversation_id"
    } else if cols.contains("session_id") {
        "session_id"
    } else {
        "NULL"
    };

    let session_fallback = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown");

    let sql = format!("SELECT metadata, {gen_meta_expr}, {session_expr} FROM steps");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| format!("failed to prepare antigravity steps query: {err}"))?;
    let mut rows = stmt
        .query([])
        .map_err(|err| format!("failed to query antigravity steps: {err}"))?;

    let mut events = Vec::new();
    while let Ok(Some(row)) = rows.next() {
        let Some(meta_bytes) = read_blob_ref(row.get_ref(0).ok()) else {
            continue;
        };
        let gen_meta_bytes = read_blob_ref(row.get_ref(1).ok());
        let row_session = read_text_ref(row.get_ref(2).ok());
        let session_id = row_session.as_deref().unwrap_or(session_fallback);

        if let Some(ev) =
            decode_step_usage_event(meta_bytes, gen_meta_bytes, session_id, fallback_mtime)
        {
            events.push(ev);
        }
    }

    Ok(events)
}

pub(crate) fn decode_step_usage_event(
    metadata_blob: &[u8],
    gen_metadata_blob: Option<&[u8]>,
    session_id: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let meta = decode_step_metadata(metadata_blob, 0);
    let stats = meta.usage?;

    // Map into strictly non-overlapping TokenCounts:
    //   field 2 = uncached input tokens (excludes field 5 cache reads)
    //   field 4 = cache write tokens
    //   field 5 = cache read tokens
    //   field 9 = reasoning/thinking output tokens
    //   field 3 = total output tokens (field 9 + field 10)
    //   output_tokens = non-reasoning visible output so output_tokens + reasoning_tokens == field 3.
    let reasoning_tokens = stats.reasoning_tokens;
    let output_tokens = if stats.total_output_tokens >= reasoning_tokens {
        stats.total_output_tokens - reasoning_tokens
    } else if stats.response_output_tokens > 0 {
        stats.response_output_tokens
    } else {
        0
    };

    let tokens = TokenCounts {
        input_tokens: stats.input_tokens,
        cache_read_tokens: stats.cache_read_tokens,
        cache_write_tokens: stats.cache_creation_tokens,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens,
        reasoning_tokens,
    };

    if tokens.is_zero() {
        return None;
    }

    let model = gen_metadata_blob
        .and_then(|blob| decode_gen_metadata_model_name(blob, 0))
        .or_else(|| {
            stats
                .model_enum
                .filter(|&n| n > 0)
                .map(|n| format!("antigravity-model-{n}"))
        })
        .unwrap_or_else(|| "unknown".to_owned());

    // Prefer completed_at (field 8), then created_at (field 1), then file mtime.
    let timestamp = meta
        .completed_at
        .and_then(ProtoTimestamp::to_datetime)
        .or_else(|| meta.created_at.and_then(ProtoTimestamp::to_datetime))
        .or(fallback_mtime);

    let dedup_key = stats
        .response_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| format!("antigravity:{id}"));

    Some(UsageEvent {
        provider: UsageProvider::Antigravity,
        model,
        session_id: session_id.to_owned(),
        dedup_key,
        timestamp,
        tokens,
        reported_cost_usd: None,
    })
}

fn decode_step_metadata(bytes: &[u8], depth: usize) -> ProtoStepMetadata {
    let mut out = ProtoStepMetadata::default();
    if depth >= MAX_PROTO_DEPTH {
        return out;
    }

    let mut pos = 0usize;
    while let Some((field_number, wire_type, next_pos)) = read_tag(bytes, pos) {
        pos = next_pos;
        match wire_type {
            0 => {
                let Some((_, np)) = read_varint(bytes, pos) else {
                    break;
                };
                pos = np;
            }
            1 => {
                let Some(np) = pos.checked_add(8).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            2 => {
                let Some((slice, np)) = read_length_delimited(bytes, pos) else {
                    break;
                };
                pos = np;
                match field_number {
                    1 => {
                        out.created_at = Some(decode_timestamp(slice, depth + 1));
                    }
                    8 => {
                        out.completed_at = Some(decode_timestamp(slice, depth + 1));
                    }
                    9 => {
                        let parsed = decode_model_usage_stats(slice, depth + 1);
                        out.usage = Some(parsed);
                    }
                    _ => {}
                }
            }
            5 => {
                let Some(np) = pos.checked_add(4).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            _ => break,
        }
    }

    out
}

fn decode_timestamp(bytes: &[u8], depth: usize) -> ProtoTimestamp {
    let mut ts = ProtoTimestamp::default();
    if depth >= MAX_PROTO_DEPTH {
        return ts;
    }

    let mut pos = 0usize;
    while let Some((field_number, wire_type, next_pos)) = read_tag(bytes, pos) {
        pos = next_pos;
        match wire_type {
            0 => {
                let Some((val, np)) = read_varint(bytes, pos) else {
                    break;
                };
                pos = np;
                match field_number {
                    1 => ts.seconds = Some(val as i64),
                    2 => {
                        if let Ok(nanos) = u32::try_from(val) {
                            ts.nanos = nanos;
                        }
                    }
                    _ => {}
                }
            }
            1 => {
                let Some(np) = pos.checked_add(8).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            2 => {
                let Some((_, np)) = read_length_delimited(bytes, pos) else {
                    break;
                };
                pos = np;
            }
            5 => {
                let Some(np) = pos.checked_add(4).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            _ => break,
        }
    }

    ts
}

fn decode_model_usage_stats(bytes: &[u8], depth: usize) -> ProtoModelUsageStats {
    let mut stats = ProtoModelUsageStats::default();
    if depth >= MAX_PROTO_DEPTH {
        return stats;
    }

    let mut pos = 0usize;
    while let Some((field_number, wire_type, next_pos)) = read_tag(bytes, pos) {
        pos = next_pos;
        match wire_type {
            0 => {
                let Some((val, np)) = read_varint(bytes, pos) else {
                    break;
                };
                pos = np;
                match field_number {
                    1 => stats.model_enum = Some(val),
                    2 => stats.input_tokens = val,
                    3 => stats.total_output_tokens = val,
                    4 => stats.cache_creation_tokens = val,
                    5 => stats.cache_read_tokens = val,
                    9 => stats.reasoning_tokens = val,
                    10 => stats.response_output_tokens = val,
                    _ => {}
                }
            }
            1 => {
                let Some(np) = pos.checked_add(8).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            2 => {
                let Some((slice, np)) = read_length_delimited(bytes, pos) else {
                    break;
                };
                pos = np;
                if field_number == 7
                    && let Ok(text) = std::str::from_utf8(slice)
                {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        stats.response_id = Some(trimmed.to_owned());
                    }
                }
            }
            5 => {
                let Some(np) = pos.checked_add(4).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            _ => break,
        }
    }

    stats
}

/// Extract model display name from `gen_metadata` (`field 1 -> field 21` preferred,
/// falling back to `field 1 -> field 19`, or direct `field 21`/`field 19`).
fn decode_gen_metadata_model_name(bytes: &[u8], depth: usize) -> Option<String> {
    if depth >= MAX_PROTO_DEPTH {
        return None;
    }

    let mut nested_21: Option<String> = None;
    let mut nested_19: Option<String> = None;
    let mut direct_21: Option<String> = None;
    let mut direct_19: Option<String> = None;

    let mut pos = 0usize;
    while let Some((field_number, wire_type, next_pos)) = read_tag(bytes, pos) {
        pos = next_pos;
        match wire_type {
            0 => {
                let Some((_, np)) = read_varint(bytes, pos) else {
                    break;
                };
                pos = np;
            }
            1 => {
                let Some(np) = pos.checked_add(8).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            2 => {
                let Some((slice, np)) = read_length_delimited(bytes, pos) else {
                    break;
                };
                pos = np;
                match field_number {
                    1 => {
                        let (f21, f19) = decode_model_name_fields(slice, depth + 1);
                        if nested_21.is_none() {
                            nested_21 = f21;
                        }
                        if nested_19.is_none() {
                            nested_19 = f19;
                        }
                    }
                    21 if direct_21.is_none() => {
                        direct_21 = non_empty_utf8(slice);
                    }
                    19 if direct_19.is_none() => {
                        direct_19 = non_empty_utf8(slice);
                    }
                    _ => {}
                }
            }
            5 => {
                let Some(np) = pos.checked_add(4).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            _ => break,
        }
    }

    nested_21.or(nested_19).or(direct_21).or(direct_19)
}

fn decode_model_name_fields(bytes: &[u8], depth: usize) -> (Option<String>, Option<String>) {
    if depth >= MAX_PROTO_DEPTH {
        return (None, None);
    }

    let mut field_21: Option<String> = None;
    let mut field_19: Option<String> = None;
    let mut pos = 0usize;

    while let Some((field_number, wire_type, next_pos)) = read_tag(bytes, pos) {
        pos = next_pos;
        match wire_type {
            0 => {
                let Some((_, np)) = read_varint(bytes, pos) else {
                    break;
                };
                pos = np;
            }
            1 => {
                let Some(np) = pos.checked_add(8).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            2 => {
                let Some((slice, np)) = read_length_delimited(bytes, pos) else {
                    break;
                };
                pos = np;
                match field_number {
                    21 if field_21.is_none() => {
                        field_21 = non_empty_utf8(slice);
                    }
                    19 if field_19.is_none() => {
                        field_19 = non_empty_utf8(slice);
                    }
                    _ => {}
                }
            }
            5 => {
                let Some(np) = pos.checked_add(4).filter(|&end| end <= bytes.len()) else {
                    break;
                };
                pos = np;
            }
            _ => break,
        }
    }

    (field_21, field_19)
}

fn non_empty_utf8(slice: &[u8]) -> Option<String> {
    std::str::from_utf8(slice)
        .ok()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn read_tag(bytes: &[u8], pos: usize) -> Option<(u32, u8, usize)> {
    if pos >= bytes.len() {
        return None;
    }
    let (raw, next_pos) = read_varint(bytes, pos)?;
    let wire_type = (raw & 0x07) as u8;
    let field_number = u32::try_from(raw >> 3).ok()?;
    if field_number == 0 {
        return None;
    }
    Some((field_number, wire_type, next_pos))
}

fn read_varint(bytes: &[u8], start: usize) -> Option<(u64, usize)> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    let mut idx = start;
    let limit = start.saturating_add(MAX_VARINT_BYTES).min(bytes.len());

    while idx < limit {
        let byte = bytes[idx];
        idx += 1;
        if shift < 64 {
            result |= u64::from(byte & 0x7f) << shift;
        }
        if byte & 0x80 == 0 {
            return Some((result, idx));
        }
        shift = shift.saturating_add(7);
    }

    None
}

fn read_length_delimited(bytes: &[u8], start: usize) -> Option<(&[u8], usize)> {
    let (len_u64, content_start) = read_varint(bytes, start)?;
    let len = usize::try_from(len_u64).ok()?;
    let end = content_start.checked_add(len)?;
    if end > bytes.len() {
        return None;
    }
    Some((&bytes[content_start..end], end))
}

fn list_tables(conn: &Connection) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .map_err(|err| format!("failed to inspect sqlite_master: {err}"))?;
    let mut rows = stmt
        .query([])
        .map_err(|err| format!("failed to query sqlite_master: {err}"))?;
    let mut out = HashSet::new();
    while let Ok(Some(row)) = rows.next() {
        if let Ok(name) = row.get::<_, String>(0) {
            out.insert(name);
        }
    }
    Ok(out)
}

fn list_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| format!("failed to inspect table_info({table}): {err}"))?;
    let mut rows = stmt
        .query([])
        .map_err(|err| format!("failed to query table_info({table}): {err}"))?;
    let mut out = HashSet::new();
    while let Ok(Some(row)) = rows.next() {
        if let Ok(name) = row.get::<_, String>(1) {
            out.insert(name);
        }
    }
    Ok(out)
}

fn read_blob_ref<'a>(val: Option<ValueRef<'a>>) -> Option<&'a [u8]> {
    match val? {
        ValueRef::Blob(b) if !b.is_empty() => Some(b),
        ValueRef::Text(b) if !b.is_empty() => Some(b),
        _ => None,
    }
}

fn read_text_ref(val: Option<ValueRef<'_>>) -> Option<String> {
    match val? {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes)
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        ValueRef::Integer(n) => Some(n.to_string()),
        _ => None,
    }
}
