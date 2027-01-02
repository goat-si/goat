//! Read flushed Codex rollout usage records at turn end to capture completed remote-compaction
//! model calls omitted from `thread/tokenUsage/updated`, without double-counting incomplete or
//! duplicate responses.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use goat2_usage::usage::ThreadTokenUsageSnapshot;
use serde_json::{Map, Value};

/// Maximum bytes read from a rollout file in a single turn-end reconciliation pass.
const MAX_ROLLOUT_READ_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum directory entries visited when locating a thread's rollout JSONL file.
const MAX_ROLLOUT_SCAN_ENTRIES: usize = 4096;
/// Maximum safe wire integer (JS `Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_TOKENS: u64 = goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;

/// Cumulative tokens extracted from completed remote-compaction rollout records.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CompactionTokenDelta {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub total_tokens: u64,
}

impl CompactionTokenDelta {
    pub fn is_zero(self) -> bool {
        self.total_tokens == 0
            && self.input_tokens == 0
            && self.cached_input_tokens == 0
            && self.output_tokens == 0
            && self.reasoning_output_tokens == 0
    }

    fn saturating_add_assign(&mut self, other: Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(other.cached_input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_output_tokens = self
            .reasoning_output_tokens
            .saturating_add(other.reasoning_output_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
    }
}

/// Incremental turn-end reader for flushed Codex rollout JSONL usage records.
#[derive(Debug, Default)]
pub struct RolloutUsageTracker {
    codex_home: Option<PathBuf>,
    codex_thread_id: String,
    rollout_path: Option<PathBuf>,
    byte_offset: u64,
    start_at_eof_on_discover: bool,
    seen_record_keys: HashSet<String>,
    accumulated_compaction: CompactionTokenDelta,
    last_streamed_usage: Option<ThreadTokenUsageSnapshot>,
}

impl RolloutUsageTracker {
    pub fn new(codex_home: Option<PathBuf>, codex_thread_id: String, resumed: bool) -> Self {
        Self {
            codex_home,
            codex_thread_id,
            rollout_path: None,
            byte_offset: 0,
            start_at_eof_on_discover: resumed,
            seen_record_keys: HashSet::new(),
            accumulated_compaction: CompactionTokenDelta::default(),
            last_streamed_usage: None,
        }
    }

    /// Construct a tracker bound directly to a known rollout file path.
    pub fn with_rollout_path(path: PathBuf, codex_thread_id: String) -> Self {
        Self {
            codex_home: None,
            codex_thread_id,
            rollout_path: Some(path),
            byte_offset: 0,
            start_at_eof_on_discover: false,
            seen_record_keys: HashSet::new(),
            accumulated_compaction: CompactionTokenDelta::default(),
            last_streamed_usage: None,
        }
    }

    /// Record the latest `thread/tokenUsage/updated` snapshot observed during a turn.
    pub fn observe_streamed_usage(&mut self, snapshot: &ThreadTokenUsageSnapshot) {
        self.last_streamed_usage = Some(snapshot.clone());
    }

    /// Read newly flushed, complete JSONL lines from the thread's rollout file at turn end and
    /// return a reconciled [ThreadTokenUsageSnapshot] when completed remote-compaction model calls
    /// omitted from `thread/tokenUsage/updated` were captured.
    pub fn reconcile_turn_end(&mut self) -> Option<ThreadTokenUsageSnapshot> {
        let path = self.resolve_rollout_path()?;
        let delta = self.read_new_compaction_records(&path)?;
        if delta.is_zero() {
            return None;
        }
        self.accumulated_compaction.saturating_add_assign(delta);
        Some(self.build_reconciled_snapshot(self.accumulated_compaction))
    }

    fn resolve_rollout_path(&mut self) -> Option<PathBuf> {
        if let Some(path) = &self.rollout_path
            && path.is_file()
        {
            return Some(path.clone());
        }
        let home = self.codex_home.as_ref()?;
        if self.codex_thread_id.trim().is_empty() {
            return None;
        }
        let found = find_rollout_file(&home.join("sessions"), &self.codex_thread_id)?;
        if self.start_at_eof_on_discover {
            self.start_at_eof_on_discover = false;
            if let Ok(meta) = std::fs::metadata(&found) {
                self.byte_offset = meta.len();
            }
        }
        self.rollout_path = Some(found.clone());
        Some(found)
    }

    fn read_new_compaction_records(&mut self, path: &Path) -> Option<CompactionTokenDelta> {
        let mut file = File::open(path).ok()?;
        let file_len = file.metadata().ok()?.len();
        if file_len < self.byte_offset {
            // File was truncated/rewritten; restart from the beginning while keeping dedup keys.
            self.byte_offset = 0;
        }
        if file_len == self.byte_offset {
            return None;
        }
        file.seek(SeekFrom::Start(self.byte_offset)).ok()?;
        let mut raw = Vec::new();
        file.take(MAX_ROLLOUT_READ_BYTES)
            .read_to_end(&mut raw)
            .ok()?;
        // Only consume complete newline-terminated lines so an unflushed partial write is never
        // skipped or misparsed; if a single line exceeds MAX_ROLLOUT_READ_BYTES, advance past the
        // oversized chunk so the tracker cannot stall permanently.
        let Some(last_newline) = raw.iter().rposition(|&b| b == b'\n') else {
            if raw.len() as u64 >= MAX_ROLLOUT_READ_BYTES {
                self.byte_offset = self.byte_offset.saturating_add(raw.len() as u64);
            }
            return None;
        };
        let consumed = last_newline + 1;
        let text = String::from_utf8_lossy(&raw[..consumed]);
        let mut delta = CompactionTokenDelta::default();
        for (line_idx, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(record) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if let Some((dedup_key, usage)) = parse_completed_compaction_record(
                &record,
                self.byte_offset.saturating_add(line_idx as u64),
            ) && self.seen_record_keys.insert(dedup_key)
            {
                delta.saturating_add_assign(usage);
            }
        }
        self.byte_offset = self.byte_offset.saturating_add(consumed as u64);
        (!delta.is_zero()).then_some(delta)
    }

    fn build_reconciled_snapshot(&self, delta: CompactionTokenDelta) -> ThreadTokenUsageSnapshot {
        let add = |base: Option<u64>, extra: u64| -> Option<u64> {
            let sum = base.unwrap_or(0).saturating_add(extra);
            (sum > 0 && sum <= MAX_SAFE_TOKENS).then_some(sum)
        };
        match &self.last_streamed_usage {
            Some(base) => {
                let mut reconciled = base.clone();
                let base_total = base.total_processed_tokens.unwrap_or(base.used_tokens);
                reconciled.total_processed_tokens = add(Some(base_total), delta.total_tokens);
                reconciled.input_tokens = add(base.input_tokens, delta.input_tokens);
                reconciled.cached_input_tokens =
                    add(base.cached_input_tokens, delta.cached_input_tokens);
                reconciled.output_tokens = add(base.output_tokens, delta.output_tokens);
                reconciled.reasoning_output_tokens =
                    add(base.reasoning_output_tokens, delta.reasoning_output_tokens);
                reconciled
            }
            None => ThreadTokenUsageSnapshot {
                used_tokens: delta.total_tokens.min(MAX_SAFE_TOKENS),
                total_processed_tokens: add(None, delta.total_tokens),
                max_tokens: None,
                input_tokens: add(None, delta.input_tokens),
                cached_input_tokens: add(None, delta.cached_input_tokens),
                output_tokens: add(None, delta.output_tokens),
                reasoning_output_tokens: add(None, delta.reasoning_output_tokens),
                last_used_tokens: add(None, delta.total_tokens),
                last_input_tokens: add(None, delta.input_tokens),
                last_cached_input_tokens: add(None, delta.cached_input_tokens),
                last_output_tokens: add(None, delta.output_tokens),
                last_reasoning_output_tokens: add(None, delta.reasoning_output_tokens),
                tool_uses: None,
                duration_ms: None,
                auto_compact_threshold: None,
                cache_miss_cause: None,
                compacts_automatically: None,
                cost: None,
            },
        }
    }
}

/// Extract `(dedup_key, CompactionTokenDelta)` from one flushed rollout JSONL record when it
/// represents a **completed** remote-compaction model call. Incomplete, in-progress, failed, or
/// cancelled responses return `None` so they are never double-counted.
pub fn parse_completed_compaction_record(
    record: &Value,
    fallback_seq: u64,
) -> Option<(String, CompactionTokenDelta)> {
    let record_type = record.get("type").and_then(Value::as_str)?;
    let payload = record.get("payload");
    let container = match record_type {
        "token_usage_record" => {
            let body = payload.unwrap_or(record);
            if !is_compaction_record(record, body) {
                return None;
            }
            body
        }
        "compaction" | "remote_compaction" | "context_compaction" => payload.unwrap_or(record),
        "event_msg" => {
            let p = payload?;
            let sub = p.get("type").and_then(Value::as_str)?;
            let is_compaction_event = matches!(
                sub,
                "remote_compaction" | "compaction_usage" | "context_compaction"
            ) || (sub == "token_usage_record"
                && is_compaction_record(record, p));
            if !is_compaction_event {
                return None;
            }
            p
        }
        _ => return None,
    };

    if is_incomplete_response(record, container) {
        return None;
    }

    let usage_obj = container
        .get("usage")
        .or_else(|| container.get("token_usage"))
        .or_else(|| container.get("tokenUsage"))
        .or_else(|| record.get("usage"))
        .or_else(|| record.get("token_usage"))
        .or_else(|| record.get("tokenUsage"))
        .and_then(Value::as_object)
        .or_else(|| container.as_object())?;

    let delta = parse_delta(usage_obj)?;
    if delta.is_zero() {
        return None;
    }

    let id_key = extract_response_dedup_id(record, container).unwrap_or_else(|| {
        let ts = record
            .get("timestamp")
            .or_else(|| container.get("timestamp"))
            .and_then(Value::as_str)
            .unwrap_or("");
        format!(
            "anon:{ts}:{fallback_seq}:{}:{}:{}",
            delta.input_tokens, delta.output_tokens, delta.total_tokens
        )
    });
    Some((id_key, delta))
}

fn is_compaction_record(record: &Value, body: &Value) -> bool {
    if body.get("remote_compaction").and_then(Value::as_bool) == Some(true)
        || body.get("remoteCompaction").and_then(Value::as_bool) == Some(true)
        || body.get("is_compaction").and_then(Value::as_bool) == Some(true)
        || body.get("isCompaction").and_then(Value::as_bool) == Some(true)
    {
        return true;
    }
    for key in [
        "kind",
        "call_type",
        "callType",
        "purpose",
        "phase",
        "operation",
        "source",
    ] {
        for obj in [body, record] {
            if let Some(val) = obj.get(key).and_then(Value::as_str)
                && val.to_ascii_lowercase().contains("compact")
            {
                return true;
            }
        }
    }
    false
}

fn is_incomplete_response(record: &Value, body: &Value) -> bool {
    for obj in [body, record] {
        if obj.get("incomplete").and_then(Value::as_bool) == Some(true)
            || obj.get("completed").and_then(Value::as_bool) == Some(false)
            || obj.get("is_final").and_then(Value::as_bool) == Some(false)
            || obj.get("isFinal").and_then(Value::as_bool) == Some(false)
        {
            return true;
        }
        if let Some(status) = obj.get("status").and_then(Value::as_str) {
            let lower = status.trim().to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "incomplete"
                    | "in_progress"
                    | "inprogress"
                    | "streaming"
                    | "pending"
                    | "partial"
                    | "cancelled"
                    | "canceled"
                    | "failed"
                    | "error"
            ) {
                return true;
            }
        }
    }
    false
}

fn extract_response_dedup_id(record: &Value, body: &Value) -> Option<String> {
    for key in [
        "response_id",
        "responseId",
        "request_id",
        "requestId",
        "call_id",
        "callId",
        "id",
    ] {
        for obj in [body, record] {
            if let Some(id) = obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(format!("resp:{id}"));
            }
        }
    }
    None
}

fn read_u64(map: &Map<String, Value>, keys: &[&str]) -> u64 {
    keys.iter()
        .find_map(|key| map.get(*key).and_then(Value::as_u64))
        .filter(|&v| v <= MAX_SAFE_TOKENS)
        .unwrap_or(0)
}

fn parse_delta(map: &Map<String, Value>) -> Option<CompactionTokenDelta> {
    let input_tokens = read_u64(map, &["input_tokens", "inputTokens", "input"]);
    let cached_input_tokens = read_u64(
        map,
        &[
            "cached_input_tokens",
            "cachedInputTokens",
            "cache_read_input_tokens",
        ],
    );
    let output_tokens = read_u64(map, &["output_tokens", "outputTokens", "output"]);
    let reasoning_output_tokens = read_u64(
        map,
        &[
            "reasoning_output_tokens",
            "reasoningOutputTokens",
            "reasoning_tokens",
        ],
    );
    let explicit_total = read_u64(map, &["total_tokens", "totalTokens", "total"]);
    let total_tokens = if explicit_total > 0 {
        explicit_total
    } else {
        input_tokens.saturating_add(output_tokens)
    };
    let delta = CompactionTokenDelta {
        input_tokens,
        cached_input_tokens,
        output_tokens,
        reasoning_output_tokens,
        total_tokens,
    };
    (!delta.is_zero()).then_some(delta)
}

fn find_rollout_file(root: &Path, codex_thread_id: &str) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0usize;
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_ROLLOUT_SCAN_ENTRIES {
                return best.map(|(_, p)| p);
            }
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.ends_with(".jsonl")
                && name.contains("rollout")
                && name.contains(codex_thread_id)
            {
                let mtime = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                if best.as_ref().is_none_or(|(prev, _)| mtime >= *prev) {
                    best = Some((mtime, path));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn rollout_usage_captures_flushed_remote_compaction_without_double_counting_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let rollout_path = dir.path().join("rollout-2027-01-01-thr-compact.jsonl");
        let mut tracker =
            RolloutUsageTracker::with_rollout_path(rollout_path.clone(), "thr-compact".into());

        let streamed = goat2_usage::codex::usage::parse_token_usage(&json!({
            "last": {"totalTokens": 1200, "inputTokens": 1000, "cachedInputTokens": 200, "outputTokens": 200},
            "total": {"totalTokens": 1200, "inputTokens": 1000, "cachedInputTokens": 200, "outputTokens": 200},
            "modelContextWindow": 200000
        }))
        .unwrap();
        tracker.observe_streamed_usage(&streamed);

        let lines = concat!(
            r#"{"type":"token_usage_record","payload":{"response_id":"resp-inc","kind":"remote_compaction","status":"incomplete","usage":{"input_tokens":500,"output_tokens":100,"total_tokens":600}}}"#,
            "\n",
            r#"{"type":"token_usage_record","payload":{"response_id":"resp-ok-1","kind":"remote_compaction","status":"completed","usage":{"input_tokens":3000,"cached_input_tokens":500,"output_tokens":400,"reasoning_output_tokens":50,"total_tokens":3400}}}"#,
            "\n",
            r#"{"type":"token_usage_record","payload":{"response_id":"resp-ok-1","kind":"remote_compaction","status":"completed","usage":{"input_tokens":3000,"cached_input_tokens":500,"output_tokens":400,"reasoning_output_tokens":50,"total_tokens":3400}}}"#,
            "\n",
            r#"{"type":"token_usage_record","payload":{"response_id":"resp-part","kind":"remote_compaction""#
        );
        std::fs::write(&rollout_path, lines).unwrap();

        let reconciled = tracker
            .reconcile_turn_end()
            .expect("reconciled compaction snapshot");
        assert_eq!(reconciled.total_processed_tokens, Some(1200 + 3400));
        assert_eq!(reconciled.input_tokens, Some(1000 + 3000));
        assert_eq!(reconciled.cached_input_tokens, Some(200 + 500));
        assert_eq!(reconciled.output_tokens, Some(200 + 400));
        assert_eq!(reconciled.reasoning_output_tokens, Some(50));
        assert_eq!(tracker.reconcile_turn_end(), None);

        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&rollout_path)
            .unwrap();
        writeln!(
            f,
            r#","status":"completed","usage":{{"input_tokens":1000,"output_tokens":200,"total_tokens":1200}}}}}}"#
        )
        .unwrap();
        let second = tracker
            .reconcile_turn_end()
            .expect("newly flushed compaction record captured");
        assert_eq!(second.total_processed_tokens, Some(1200 + 3400 + 1200));
        assert_eq!(tracker.reconcile_turn_end(), None);
    }
}
