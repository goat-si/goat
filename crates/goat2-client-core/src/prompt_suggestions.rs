//! Live next-prompt suggestion validation and bounded per-run dismissal store (Issue #7117).
//!
//! Consolidates the duplicated iOS (`LiveGoatCoreClientFrames+PromptSuggestion.swift`) and
//! Android (`PromptSuggestionFrameStore.kt`) live suggestion state machines into one pure-Rust
//! store mirroring [`goat2_contracts::PromptSuggestion`]:
//! - Enforces wire bounds: non-blank, single line (no `\n`/`\r`), `<= 160` UTF-16 code units.
//! - Keys entries canonically by `(environment_id, raw_thread_id)` with remote/scoped ID unwrapping.
//! - Suppresses re-delivery of a dismissed `source_run_id` on write (no spurious change events)
//!   while allowing any subsequent run's suggestion to appear.
//! - Bounds memory to [`MAX_TRACKED_PROMPT_SUGGESTION_THREADS`] (256) entries via LRU eviction and
//!   reports evicted keys so native UIs can refresh evicted rows.
//!
//! Staged Issue #7117 cutover: this PR exposes the pure-Rust core + UniFFI handle first (same
//! Rust-first pattern as #7968); follow-up mobile PRs wire Swift/Kotlin to `PromptSuggestionStoreHandle`
//! and delete the duplicated platform stores.

use std::collections::{HashMap, VecDeque};

use goat2_contracts::{PROMPT_SUGGESTION_MAX_UTF16 as CONTRACT_MAX_UTF16, PromptSuggestion};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::indexes::decode_remote_machine_thread_id;
use crate::routing::is_valid_host_environment_id;

/// Maximum UTF-16 code units accepted in a prompt suggestion (mirrors `goat2-contracts`).
pub const PROMPT_SUGGESTION_MAX_UTF16: usize = CONTRACT_MAX_UTF16;

/// Maximum tracked `(environment_id, thread_id)` entries retained in [`PromptSuggestionStore`].
pub const MAX_TRACKED_PROMPT_SUGGESTION_THREADS: usize = 256;

/// Maximum JSON byte length accepted for a single `prompt_suggestion` / `thread_reset` frame.
pub const MAX_PROMPT_SUGGESTION_FRAME_BYTES: usize = 64 * 1024;

/// Validated live next-prompt suggestion received on `HostFrame::PromptSuggestion`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSuggestionRecord {
    pub text: String,
    pub source_run_id: String,
    pub generated_at: String,
}

/// Canonical `(environment_id, thread_id)` lookup key for [`PromptSuggestionStore`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSuggestionKey {
    pub environment_id: String,
    pub thread_id: String,
}

/// Outcome of applying an update, dismissal, clear, or wire frame to [`PromptSuggestionStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSuggestionApplyResult {
    /// `true` iff the externally visible active suggestion changed for `key`.
    pub changed: bool,
    pub key: Option<PromptSuggestionKey>,
    pub suggestion: Option<PromptSuggestionRecord>,
    /// Keys whose active suggestion was dropped by LRU eviction during this operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evicted_keys: Vec<PromptSuggestionKey>,
}

impl PromptSuggestionApplyResult {
    fn unchanged(
        key: Option<PromptSuggestionKey>,
        suggestion: Option<PromptSuggestionRecord>,
    ) -> Self {
        Self {
            changed: false,
            key,
            suggestion,
            evicted_keys: Vec::new(),
        }
    }
}

/// Returns `true` iff `text` satisfies [`PromptSuggestion::text_fits`]: non-empty after trim,
/// single line (no `\n`/`\r`), and at most [`PROMPT_SUGGESTION_MAX_UTF16`] (160) UTF-16 units.
pub fn prompt_suggestion_text_fits(text: &str) -> bool {
    PromptSuggestion::text_fits(text)
}

/// Validates and normalizes a [`PromptSuggestionRecord`]: keeps untrimmed `text` if it satisfies
/// [`prompt_suggestion_text_fits`], trims `source_run_id` (required non-empty), and trims
/// `generated_at`.
fn validate_prompt_suggestion(record: PromptSuggestionRecord) -> Option<PromptSuggestionRecord> {
    if !prompt_suggestion_text_fits(&record.text) {
        return None;
    }
    let source_run_id = record.source_run_id.trim();
    if source_run_id.is_empty() {
        return None;
    }
    let source_run_id = if source_run_id.len() == record.source_run_id.len() {
        record.source_run_id
    } else {
        source_run_id.to_owned()
    };
    let generated_at_trimmed = record.generated_at.trim();
    let generated_at = if generated_at_trimmed.len() == record.generated_at.len() {
        record.generated_at
    } else {
        generated_at_trimmed.to_owned()
    };
    Some(PromptSuggestionRecord {
        text: record.text,
        source_run_id,
        generated_at,
    })
}

/// Parses a `suggestion` JSON object using wire contract bounds. Preserves untrimmed `text` when
/// valid, trims `sourceRunId` (required non-empty), and trims optional `generatedAt` (default `""`).
pub fn parse_prompt_suggestion_value(value: &Value) -> Option<PromptSuggestionRecord> {
    let obj = value.as_object()?;
    let text = obj.get("text").and_then(Value::as_str)?;
    let source_run_id = obj.get("sourceRunId").and_then(Value::as_str)?;
    let generated_at = obj
        .get("generatedAt")
        .and_then(Value::as_str)
        .unwrap_or_default();
    validate_prompt_suggestion(PromptSuggestionRecord {
        text: text.to_owned(),
        source_run_id: source_run_id.to_owned(),
        generated_at: generated_at.to_owned(),
    })
}

/// Normalizes `(environment_id, thread_id)` by unwrapping `<scopedEnv>::<rest>` and
/// `goat2-remote:<enc(nodeId)>:<rawThreadId>` encodings.
///
/// Environment resolution precedence:
/// 1. Decoded remote `nodeId` from `goat2-remote:` prefix
/// 2. Explicit non-empty trimmed `environment_id`
/// 3. Scoped `<env>::` prefix on `thread_id`
/// 4. `"default"`
pub fn normalize_prompt_suggestion_key(
    environment_id: &str,
    thread_id: &str,
) -> Option<PromptSuggestionKey> {
    let trimmed_thread = thread_id.trim();
    if trimmed_thread.is_empty() {
        return None;
    }
    let (scoped_env, candidate) = match trimmed_thread.split_once("::") {
        Some((env_part, rest)) if !env_part.trim().is_empty() && !rest.trim().is_empty() => {
            (Some(env_part.trim()), rest.trim())
        }
        _ => (None, trimmed_thread),
    };
    let (remote_node, raw_thread_id) = match decode_remote_machine_thread_id(candidate) {
        Some(decoded) if !decoded.thread_id.trim().is_empty() => {
            (Some(decoded.node_id), decoded.thread_id.trim().to_owned())
        }
        _ => (None, candidate.to_owned()),
    };
    let explicit_env = environment_id.trim();
    let resolved_env = if let Some(remote) = remote_node.filter(|r| !r.is_empty()) {
        remote
    } else if !explicit_env.is_empty() {
        explicit_env.to_owned()
    } else if let Some(scoped) = scoped_env {
        scoped.to_owned()
    } else {
        "default".to_owned()
    };
    Some(PromptSuggestionKey {
        environment_id: resolved_env,
        thread_id: raw_thread_id,
    })
}

/// Bounded LRU store for live next-prompt suggestions keyed by `(environment_id, raw_thread_id)`.
#[derive(Debug, Default)]
pub struct PromptSuggestionStore {
    suggestions: HashMap<PromptSuggestionKey, PromptSuggestionRecord>,
    dismissed_run_ids: HashMap<PromptSuggestionKey, String>,
    lru_order: VecDeque<PromptSuggestionKey>,
}

impl PromptSuggestionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.suggestions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.suggestions.is_empty()
    }

    /// Returns the active suggestion for `(environment_id, thread_id)`, if present.
    pub fn get(&self, environment_id: &str, thread_id: &str) -> Option<&PromptSuggestionRecord> {
        let key = normalize_prompt_suggestion_key(environment_id, thread_id)?;
        self.suggestions.get(&key)
    }

    /// Sets or clears the active suggestion for `(environment_id, thread_id)`.
    ///
    /// - Validates `Some(suggestion)` against contract bounds (`prompt_suggestion_text_fits` +
    ///   non-empty trimmed `source_run_id`); invalid records are ignored without mutating state.
    /// - Re-delivering a `source_run_id` already dismissed for this thread is suppressed without
    ///   mutating state (`changed: false`).
    /// - Setting `None` clears the active suggestion while preserving the dismissed `source_run_id`
    ///   so a later replay of the dismissed run stays hidden.
    pub fn update(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        suggestion: Option<PromptSuggestionRecord>,
    ) -> PromptSuggestionApplyResult {
        let Some(key) = normalize_prompt_suggestion_key(environment_id, thread_id) else {
            return PromptSuggestionApplyResult::unchanged(None, None);
        };
        match suggestion {
            Some(raw_next) => {
                let Some(next) = validate_prompt_suggestion(raw_next) else {
                    let current = self.suggestions.get(&key).cloned();
                    return PromptSuggestionApplyResult::unchanged(Some(key), current);
                };
                if self.dismissed_run_ids.get(&key).map(String::as_str)
                    == Some(next.source_run_id.as_str())
                {
                    return PromptSuggestionApplyResult::unchanged(Some(key), None);
                }
                let changed = self.suggestions.get(&key) != Some(&next);
                self.suggestions.insert(key.clone(), next.clone());
                let evicted_keys = self.touch_key(&key);
                PromptSuggestionApplyResult {
                    changed,
                    key: Some(key),
                    suggestion: Some(next),
                    evicted_keys,
                }
            }
            None => {
                let removed = self.suggestions.remove(&key).is_some();
                PromptSuggestionApplyResult {
                    changed: removed,
                    key: Some(key),
                    suggestion: None,
                    evicted_keys: Vec::new(),
                }
            }
        }
    }

    /// Dismisses the active suggestion for its current `source_run_id`.
    pub fn dismiss(
        &mut self,
        environment_id: &str,
        thread_id: &str,
    ) -> PromptSuggestionApplyResult {
        let Some(key) = normalize_prompt_suggestion_key(environment_id, thread_id) else {
            return PromptSuggestionApplyResult::unchanged(None, None);
        };
        let Some(existing) = self.suggestions.remove(&key) else {
            return PromptSuggestionApplyResult::unchanged(Some(key), None);
        };
        self.dismissed_run_ids
            .insert(key.clone(), existing.source_run_id);
        let evicted_keys = self.touch_key(&key);
        PromptSuggestionApplyResult {
            changed: true,
            key: Some(key),
            suggestion: None,
            evicted_keys,
        }
    }

    /// Clears the active suggestion for a thread (e.g. on `thread_reset`), preserving dismissals.
    pub fn clear_thread(
        &mut self,
        environment_id: &str,
        thread_id: &str,
    ) -> PromptSuggestionApplyResult {
        self.update(environment_id, thread_id, None)
    }

    /// Drops all active suggestions and dismissals for `environment_id`, returning the sorted keys
    /// whose active suggestions were removed. Ignores blank `environment_id`.
    pub fn clear_environment(&mut self, environment_id: &str) -> Vec<PromptSuggestionKey> {
        let trimmed = environment_id.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let mut removed_keys: Vec<PromptSuggestionKey> = self
            .suggestions
            .keys()
            .filter(|k| k.environment_id == trimmed)
            .cloned()
            .collect();
        removed_keys.sort();
        self.suggestions.retain(|k, _| k.environment_id != trimmed);
        self.dismissed_run_ids
            .retain(|k, _| k.environment_id != trimmed);
        self.lru_order.retain(|k| k.environment_id != trimmed);
        removed_keys
    }

    /// Clears all tracked suggestions and dismissals.
    pub fn reset(&mut self) {
        self.suggestions.clear();
        self.dismissed_run_ids.clear();
        self.lru_order.clear();
    }

    /// Applies a raw JSON `HostFrame::PromptSuggestion` or `HostFrame::ThreadReset` frame.
    ///
    /// Ignores any frame whose `"type"` is not `"prompt_suggestion"` or `"thread_reset"`.
    /// Routes to `machine.nodeId` when present and valid (`is_valid_host_environment_id`),
    /// otherwise `transport_environment_id`. Invalid suggestion payloads are ignored without
    /// clobbering existing state.
    pub fn apply_frame_json(
        &mut self,
        transport_environment_id: &str,
        frame_json: &str,
    ) -> PromptSuggestionApplyResult {
        if frame_json.len() > MAX_PROMPT_SUGGESTION_FRAME_BYTES {
            return PromptSuggestionApplyResult::unchanged(None, None);
        }
        let Ok(Value::Object(root)) = serde_json::from_str::<Value>(frame_json) else {
            return PromptSuggestionApplyResult::unchanged(None, None);
        };
        let Some(frame_type) = root.get("type").and_then(Value::as_str) else {
            return PromptSuggestionApplyResult::unchanged(None, None);
        };
        if !matches!(frame_type, "prompt_suggestion" | "thread_reset") {
            return PromptSuggestionApplyResult::unchanged(None, None);
        }
        let Some(raw_thread_id) = root
            .get("threadId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return PromptSuggestionApplyResult::unchanged(None, None);
        };

        let remote_node = root
            .get("machine")
            .and_then(Value::as_object)
            .and_then(|m| m.get("nodeId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty() && is_valid_host_environment_id(id));
        let target_env = remote_node.unwrap_or(transport_environment_id);

        if frame_type == "thread_reset" {
            return self.clear_thread(target_env, raw_thread_id);
        }

        match root.get("suggestion") {
            None | Some(Value::Null) => self.update(target_env, raw_thread_id, None),
            Some(val) => match parse_prompt_suggestion_value(val) {
                Some(parsed) => self.update(target_env, raw_thread_id, Some(parsed)),
                None => {
                    let key = normalize_prompt_suggestion_key(target_env, raw_thread_id);
                    let current = key.as_ref().and_then(|k| self.suggestions.get(k)).cloned();
                    PromptSuggestionApplyResult::unchanged(key, current)
                }
            },
        }
    }

    fn touch_key(&mut self, key: &PromptSuggestionKey) -> Vec<PromptSuggestionKey> {
        if let Some(pos) = self.lru_order.iter().position(|k| k == key) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push_back(key.clone());
        let mut evicted_keys = Vec::new();
        while self.lru_order.len() > MAX_TRACKED_PROMPT_SUGGESTION_THREADS {
            if let Some(evicted) = self.lru_order.pop_front() {
                let had_active = self.suggestions.remove(&evicted).is_some();
                self.dismissed_run_ids.remove(&evicted);
                if had_active {
                    evicted_keys.push(evicted);
                }
            }
        }
        evicted_keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexes::encode_remote_machine_thread_id;

    #[test]
    fn text_fits_matches_goat2_contracts_utf16_and_newline_rules() {
        assert!(prompt_suggestion_text_fits("Run cargo test"));
        assert!(prompt_suggestion_text_fits(&"가".repeat(160)));
        assert!(!prompt_suggestion_text_fits(&"가".repeat(161)));
        // Non-BMP emoji counts as 2 UTF-16 code units.
        assert!(prompt_suggestion_text_fits(&"🚀".repeat(80)));
        assert!(!prompt_suggestion_text_fits(&"🚀".repeat(81)));
        assert!(!prompt_suggestion_text_fits(""));
        assert!(!prompt_suggestion_text_fits("   \t "));
        assert!(!prompt_suggestion_text_fits("line1\nline2"));
        assert!(!prompt_suggestion_text_fits("line1\rline2"));
    }

    #[test]
    fn dismissal_suppresses_same_run_without_spurious_change_and_allows_next_run() {
        let mut store = PromptSuggestionStore::new();
        let frame1 = r#"{
            "type": "prompt_suggestion",
            "subId": "s1",
            "threadId": "thr_1",
            "suggestion": {
                "text": "  Run tests  ",
                "sourceRunId": " run_1 ",
                "generatedAt": " 2026-12-20T00:00:00Z "
            }
        }"#;
        let applied = store.apply_frame_json("env-hub", frame1);
        assert!(applied.changed);
        // Preserves untrimmed text while trimming sourceRunId and generatedAt.
        let rec = applied.suggestion.expect("active suggestion");
        assert_eq!(rec.text, "  Run tests  ");
        assert_eq!(rec.source_run_id, "run_1");
        assert_eq!(rec.generated_at, "2026-12-20T00:00:00Z");

        // Unrelated frames (e.g., thread_event) never clear the active suggestion.
        let unrelated = r#"{"type":"thread_event","threadId":"thr_1","line":{"seq":9}}"#;
        assert!(!store.apply_frame_json("env-hub", unrelated).changed);
        assert_eq!(
            store.get("env-hub", "thr_1").map(|s| s.text.as_str()),
            Some("  Run tests  ")
        );

        // Direct update() enforces the same bounds and rejects multi-line or blank source_run_id.
        let invalid_update = store.update(
            "env-hub",
            "thr_1",
            Some(PromptSuggestionRecord {
                text: "bad\nline".into(),
                source_run_id: "run_x".into(),
                generated_at: String::new(),
            }),
        );
        assert!(!invalid_update.changed);
        assert_eq!(
            invalid_update.suggestion.as_ref().map(|s| s.text.as_str()),
            Some("  Run tests  ")
        );
        let blank_run = store.update(
            "env-hub",
            "thr_1",
            Some(PromptSuggestionRecord {
                text: "Valid text".into(),
                source_run_id: "   ".into(),
                generated_at: String::new(),
            }),
        );
        assert!(!blank_run.changed);

        // Re-delivering identical suggestion is a no-op.
        let dup = store.apply_frame_json("env-hub", frame1);
        assert!(!dup.changed);

        // Dismiss removes active suggestion and records run_1.
        let dismissed = store.dismiss("env-hub", "thr_1");
        assert!(dismissed.changed);
        assert!(store.get("env-hub", "thr_1").is_none());

        // Re-delivering run_1 stays hidden and reports changed == false.
        let replay = store.apply_frame_json("env-hub", frame1);
        assert!(!replay.changed);
        assert!(replay.suggestion.is_none());
        assert!(store.get("env-hub", "thr_1").is_none());

        // Null suggestion frame clears active state without erasing run_1 dismissal.
        let null_frame = r#"{"type":"prompt_suggestion","threadId":"thr_1","suggestion":null}"#;
        assert!(!store.apply_frame_json("env-hub", null_frame).changed);
        assert!(!store.apply_frame_json("env-hub", frame1).changed);

        // Next run resurrects the chip.
        let frame2 = r#"{
            "type": "prompt_suggestion",
            "threadId": "thr_1",
            "suggestion": { "text": "Open PR", "sourceRunId": "run_2" }
        }"#;
        let next = store.apply_frame_json("env-hub", frame2);
        assert!(next.changed);
        assert_eq!(next.suggestion.unwrap().text, "Open PR");
        assert_eq!(store.get("env-hub", "thr_1").unwrap().generated_at, "");
    }

    #[test]
    fn remote_machine_routing_scoped_keys_and_thread_reset() {
        let mut store = PromptSuggestionStore::new();
        // machine.nodeId routes away from Hub transport env, while Pen 26-char base32 IDs are rejected.
        let remote_frame = r#"{
            "type": "prompt_suggestion",
            "machine": { "nodeId": "studio-mac", "name": "Mac Studio" },
            "threadId": "thr_remote",
            "suggestion": { "text": "Check logs", "sourceRunId": "r1", "generatedAt": "" }
        }"#;
        let res = store.apply_frame_json("env-hub", remote_frame);
        assert!(res.changed);
        assert_eq!(
            res.key,
            Some(PromptSuggestionKey {
                environment_id: "studio-mac".into(),
                thread_id: "thr_remote".into(),
            })
        );

        // Lookup works with bare + env, scoped env::tid, or goat2-remote: encoding.
        let encoded = encode_remote_machine_thread_id("studio-mac", "thr_remote");
        assert_eq!(
            store
                .get("studio-mac", "thr_remote")
                .map(|s| s.text.as_str()),
            Some("Check logs")
        );
        assert_eq!(
            store
                .get("", "studio-mac::thr_remote")
                .map(|s| s.text.as_str()),
            Some("Check logs")
        );
        assert_eq!(
            store.get("env-hub", &encoded).map(|s| s.text.as_str()),
            Some("Check logs")
        );

        // Invalid suggestion payload does not clobber existing active suggestion.
        let bad_frame = r#"{
            "type": "prompt_suggestion",
            "machine": { "nodeId": "studio-mac" },
            "threadId": "thr_remote",
            "suggestion": { "text": "bad\nline", "sourceRunId": "r2" }
        }"#;
        let bad = store.apply_frame_json("env-hub", bad_frame);
        assert!(!bad.changed);
        assert_eq!(
            store
                .get("studio-mac", "thr_remote")
                .map(|s| s.text.as_str()),
            Some("Check logs")
        );

        // thread_reset clears the active suggestion.
        let reset_frame = r#"{
            "type": "thread_reset",
            "machine": { "nodeId": "studio-mac" },
            "threadId": "thr_remote"
        }"#;
        let cleared = store.apply_frame_json("env-hub", reset_frame);
        assert!(cleared.changed);
        assert!(store.get("studio-mac", "thr_remote").is_none());
    }

    #[test]
    fn lru_eviction_caps_at_256_reports_evicted_and_clear_environment_ignores_blank() {
        let mut store = PromptSuggestionStore::new();
        let mut last_evicted = Vec::new();
        for i in 0..=MAX_TRACKED_PROMPT_SUGGESTION_THREADS {
            let tid = format!("thr_{i}");
            let rec = PromptSuggestionRecord {
                text: format!("Prompt {i}"),
                source_run_id: format!("run_{i}"),
                generated_at: String::new(),
            };
            let res = store.update("env-a", &tid, Some(rec));
            assert!(res.changed);
            last_evicted = res.evicted_keys;
        }
        assert_eq!(store.len(), MAX_TRACKED_PROMPT_SUGGESTION_THREADS);
        // Oldest thread (thr_0) was evicted and reported; newest (thr_256) remains.
        assert_eq!(
            last_evicted,
            vec![PromptSuggestionKey {
                environment_id: "env-a".into(),
                thread_id: "thr_0".into(),
            }]
        );
        assert!(store.get("env-a", "thr_0").is_none());
        assert!(store.get("env-a", "thr_256").is_some());

        // Blank environment_id does nothing.
        assert!(store.clear_environment("   ").is_empty());
        assert_eq!(store.len(), MAX_TRACKED_PROMPT_SUGGESTION_THREADS);

        let removed = store.clear_environment("env-a");
        assert_eq!(removed.len(), MAX_TRACKED_PROMPT_SUGGESTION_THREADS);
        assert!(store.is_empty());
    }
}
