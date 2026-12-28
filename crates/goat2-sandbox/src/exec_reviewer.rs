//! Automated exec reviewer input sanitization and anti-auto-escalation tracker.
//!
//! Security invariants:
//! 1. **Transcript stripping**: Raw user conversation transcripts / message history fields
//!    (across camelCase, snake_case, kebab-case, or mixed case) are recursively stripped before
//!    any payload reaches an automated exec reviewer, AND [`ReviewerExecMetadata`] provides a
//!    strictly structured metadata-only builder that cannot carry conversation transcripts.
//! 2. **No automatic escalation after repeated rejections**: [`AUTO_ESCALATE_ON_REJECT`] is
//!    permanently `false`. Repeated rejections (including 3+ rejections) NEVER auto-promote an
//!    execution to `Allow`, `AlwaysAllow`, `FullAccess`, or unsandboxed mode.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::permission_ceiling::{ExecApprovalError, PermissionCeiling};

/// Permanently disabled: repeated reviewer rejections MUST NEVER auto-promote or auto-escalate.
pub const AUTO_ESCALATE_ON_REJECT: bool = false;

/// Maximum JSON recursion depth accepted when sanitizing automated reviewer inputs.
const MAX_REVIEWER_JSON_DEPTH: usize = 64;

/// Maximum tracked `(thread_id, command_key)` pairs in [`ExecRejectionTracker`].
pub const DEFAULT_MAX_REJECTION_TRACKER_KEYS: usize = 4096;

/// Canonicalized (lowercase, stripped of `_`, `-`, whitespace) field names carrying raw user
/// conversation transcripts or prompt history that MUST be stripped from reviewer inputs.
const STRIPPED_TRANSCRIPT_CANONICAL_KEYS: &[&str] = &[
    "messages",
    "messagehistory",
    "transcript",
    "transcripts",
    "conversation",
    "conversationhistory",
    "usermessages",
    "userprompt",
    "userinput",
    "chathistory",
    "chatlog",
    "chatlogs",
    "prompthistory",
    "prompt",
    "rawprompt",
    "rawuserprompt",
    "systemprompt",
    "threadevents",
    "sessionhistory",
    "contextmessages",
    "dialogue",
    "turns",
    "history",
];

fn normalize_field_key(key: &str) -> String {
    key.chars()
        .filter(|c| !matches!(c, '_' | '-' | ' ' | '\t'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Returns `true` when `key` identifies a raw conversation transcript or prompt history field
/// (normalizing camelCase, snake_case, and kebab-case uniformly).
pub fn is_raw_transcript_field_key(key: &str) -> bool {
    let normalized = normalize_field_key(key);
    STRIPPED_TRANSCRIPT_CANONICAL_KEYS.contains(&normalized.as_str())
}

/// Allowlist-only structured metadata sent to an automated exec reviewer (structurally incapable
/// of carrying raw user conversation transcripts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewerExecMetadata {
    pub command_argv: Vec<String>,
    pub canonical_cwd: PathBuf,
    pub sandbox_mode: String,
    pub network_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    pub ceiling: PermissionCeiling,
}

/// Sanitized automated exec reviewer input with all raw conversation transcript fields removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedReviewerInput {
    pub payload: Value,
    pub stripped_transcript_fields: usize,
}

/// Recursively strip all raw user conversation transcript fields from an automated exec reviewer
/// input payload, failing closed on excessive nesting (`> 64`) or non-object top-level inputs.
pub fn sanitize_reviewer_payload(raw: &Value) -> Result<SanitizedReviewerInput, ExecApprovalError> {
    if !raw.is_object() {
        return Err(ExecApprovalError::ReviewerPayloadInvalid(
            "automated exec reviewer payload must be a JSON object".into(),
        ));
    }
    let mut stripped = 0usize;
    let payload = strip_transcripts_depth(raw, 0, &mut stripped)?;
    Ok(SanitizedReviewerInput {
        payload,
        stripped_transcript_fields: stripped,
    })
}

fn untrusted(content: Value) -> Value {
    serde_json::json!({"kind":"untrusted","content":content})
}

fn session(value: Value) -> Value {
    const LIMIT: usize = 4000;
    let mut framed = untrusted(value);
    if framed.to_string().chars().count() > LIMIT {
        let id = framed["content"]["sessionId"]
            .as_str()
            .filter(|id| id.len() <= 512);
        framed = untrusted(serde_json::json!({"sessionId":id,"context":null}));
    }
    framed
}

fn strip_transcripts_depth(
    value: &Value,
    depth: usize,
    stripped: &mut usize,
) -> Result<Value, ExecApprovalError> {
    if depth > MAX_REVIEWER_JSON_DEPTH {
        return Err(ExecApprovalError::ReviewerPayloadInvalid(format!(
            "reviewer payload exceeds maximum nesting depth ({MAX_REVIEWER_JSON_DEPTH})"
        )));
    }
    match value {
        Value::Object(map) => {
            let mut clean = Map::with_capacity(map.len());
            for (k, v) in map {
                if is_raw_transcript_field_key(k) {
                    *stripped = stripped.saturating_add(1);
                    continue;
                }
                let key = normalize_field_key(k);
                if matches!(
                    key.as_str(),
                    "image"
                        | "images"
                        | "imagedata"
                        | "imagebase64"
                        | "imagebytes"
                        | "screenshot"
                        | "base64"
                        | "b64json"
                ) || (key == "data"
                    && map.iter().any(|(name, ty)| {
                        matches!(
                            normalize_field_key(name).as_str(),
                            "type" | "mimetype" | "mediatype"
                        ) && ty.as_str().is_some_and(|t| t.starts_with("image"))
                    }))
                {
                    continue;
                }
                let value = strip_transcripts_depth(v, depth + 1, stripped)?;
                let framed = match key.as_str() {
                    "hookoutput" | "hookoutputs" | "hookresult" | "hookresults" => untrusted(value),
                    "embeddedappsessions"
                    | "embeddedappsession"
                    | "embeddedappcontext"
                    | "embeddedappsessioncontext" => match value {
                        Value::Array(items) => {
                            Value::Array(items.into_iter().map(session).collect())
                        }
                        other => session(other),
                    },
                    _ => value,
                };
                clean.insert(k.clone(), framed);
            }
            Ok(Value::Object(clean))
        }
        Value::Array(items) => {
            let mut clean = Vec::with_capacity(items.len());
            for item in items {
                clean.push(strip_transcripts_depth(item, depth + 1, stripped)?);
            }
            Ok(Value::Array(clean))
        }
        Value::String(text) if text.to_ascii_lowercase().contains("data:image/") => Ok(Value::Null),
        other => Ok(other.clone()),
    }
}

/// Outcome returned by [`ExecRejectionTracker`] after an automated or policy rejection.
///
/// Structurally omits any auto-allow / auto-promote / auto-escalate variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ReviewerDecision {
    RequireExplicitHumanApproval { rejection_count: u32 },
}

/// Bounded tracker counting rejections per `(thread_id, command_key)` without ever escalating or
/// auto-promoting after repeated rejections (3-reject auto-promote is structurally impossible).
#[derive(Debug, Default)]
pub struct ExecRejectionTracker {
    counts: HashMap<(String, String), u32>,
    max_keys: usize,
}

impl ExecRejectionTracker {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_MAX_REJECTION_TRACKER_KEYS)
    }

    pub fn with_capacity(max_keys: usize) -> Self {
        Self {
            counts: HashMap::new(),
            max_keys: max_keys.max(1),
        }
    }

    /// Record a rejection and return the mandatory non-escalating decision.
    pub fn record_rejection(&mut self, thread_id: &str, command_key: &str) -> ReviewerDecision {
        let key = (thread_id.to_owned(), command_key.to_owned());
        let count = if let Some(entry) = self.counts.get_mut(&key) {
            *entry = entry.saturating_add(1);
            *entry
        } else {
            if self.counts.len() >= self.max_keys
                && let Some(evict_key) = self.counts.keys().next().cloned()
            {
                self.counts.remove(&evict_key);
            }
            self.counts.insert(key, 1);
            1
        };
        // Explicit compile-time invariant: automatic escalation after repeated rejections is permanently off.
        const { assert!(!AUTO_ESCALATE_ON_REJECT) };
        ReviewerDecision::RequireExplicitHumanApproval {
            rejection_count: count,
        }
    }

    /// Current rejection count recorded for `(thread_id, command_key)`.
    pub fn rejection_count(&self, thread_id: &str, command_key: &str) -> u32 {
        self.counts
            .get(&(thread_id.to_owned(), command_key.to_owned()))
            .copied()
            .unwrap_or(0)
    }
}

#[test]
fn reviewer_frames_hook_and_limits_each_embedded_session() {
    use serde_json::json;
    let raw = json!({"hook_output":{"text":"ok","imageBase64":"binary","messages":[]},
        "embeddedAppSessions":[{"sessionId":"one","context":{"text":"가".repeat(3500),"image":{"data":"binary"}}},
        {"sessionId":"two","context":"🙂".repeat(4001)}]});
    let result = sanitize_reviewer_payload(&raw).unwrap();
    assert_eq!(result.stripped_transcript_fields, 1);
    let payload = result.payload;
    assert_eq!(
        payload["hook_output"],
        json!({"kind":"untrusted","content":{"text":"ok"}})
    );
    let sessions = &payload["embeddedAppSessions"];
    assert_eq!(sessions[0]["kind"], "untrusted");
    assert_eq!(sessions[0]["content"]["context"]["text"], "가".repeat(3500));
    assert_eq!(
        sessions[1]["content"],
        json!({"sessionId":"two","context":null})
    );
    assert!(!payload.to_string().contains("binary"));
}
