//! Parsing and provenance checks for v1 provider replay transcripts.
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Record {
    #[serde(rename = "transcript_start")]
    Start {
        provider: String,
        protocol: String,
        version: String,
        scenario: String,
        metadata: Option<serde_json::Map<String, Value>>,
    },
    #[serde(rename = "expect_outbound")]
    ExpectOutbound {
        label: Option<String>,
        frame: Value,
        /// The text is written by the host (a child result, a restart wake), so the fake does
        /// not compare it whole; it must contain each of these strings (at least one, none empty).
        /// Demo fixtures only; v1 recordings never carry it.
        #[serde(rename = "hostTextContains", default)]
        host_text_contains: Option<Vec<String>>,
        /// ACP recordings (crate::fake_acp): strings the frame GOAT sends must carry somewhere in
        /// its text, and strings it must not carry anywhere.
        #[serde(rename = "textContains", default)]
        text_contains: Option<Vec<String>>,
        #[serde(rename = "textExcludes", default)]
        text_excludes: Option<Vec<String>>,
    },
    #[serde(rename = "emit_inbound")]
    EmitInbound {
        label: Option<String>,
        frame: Value,
        #[serde(rename = "afterMs")]
        after_ms: Option<u64>,
    },
    /// The fake codex calls the host's MCP endpoint here (the bearer and URL GOAT gave it in
    /// thread/start), as an agent's tool call would. Demo fixtures only.
    #[serde(rename = "goat_mcp_call")]
    GoatMcpCall { name: String, arguments: Value },
    /// ACP recordings (crate::fake_acp): GOAT may stop the agent process from here on, before
    /// the rest of this session is replayed, and that is no mismatch. For a driver that restarts
    /// the agent right after `session/cancel` (Antigravity and Grok `restart_after_interrupt`),
    /// whether the agent reads the cancel before it is stopped is timing.
    #[serde(rename = "process_may_stop")]
    ProcessMayStop { reason: String },
    #[serde(rename = "runtime_exit")]
    RuntimeExit {
        status: ExitStatus,
        error: Option<Value>,
    },
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitStatus {
    Success,
    Error,
    Cancelled,
}
#[derive(Debug, thiserror::Error)]
pub enum TranscriptError {
    #[error("line {line}: {message}")]
    Invalid { line: usize, message: String },
    #[error("sha256 mismatch: expected {expected}, got {actual}")]
    Hash { expected: String, actual: String },
}
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn verify_hash(bytes: &[u8], expected: &str) -> Result<(), TranscriptError> {
    let actual = sha256(bytes);
    if actual != expected {
        return Err(TranscriptError::Hash {
            expected: expected.to_owned(),
            actual,
        });
    }
    Ok(())
}
pub fn parse(bytes: &[u8]) -> Result<Vec<Record>, TranscriptError> {
    let input = std::str::from_utf8(bytes).map_err(|e| TranscriptError::Invalid {
        line: 1,
        message: e.to_string(),
    })?;
    let mut records = Vec::new();
    for (i, line) in input.lines().enumerate() {
        let record: Record = serde_json::from_str(line).map_err(|e| TranscriptError::Invalid {
            line: i + 1,
            message: e.to_string(),
        })?;
        match &record {
            Record::Start {
                provider,
                protocol,
                version,
                scenario,
                ..
            } if i == 0
                && [provider, protocol, version, scenario]
                    .iter()
                    .all(|s| !s.trim().is_empty()) => {}
            Record::Start { .. } => {
                return Err(TranscriptError::Invalid {
                    line: i + 1,
                    message: "header must be first and nonempty".into(),
                });
            }
            _ if i == 0 => {
                return Err(TranscriptError::Invalid {
                    line: 1,
                    message: "missing transcript_start".into(),
                });
            }
            Record::ExpectOutbound {
                label: Some(label), ..
            }
            | Record::EmitInbound {
                label: Some(label), ..
            } if label.trim().is_empty() => {
                return Err(TranscriptError::Invalid {
                    line: i + 1,
                    message: "empty label".into(),
                });
            }
            Record::ExpectOutbound {
                host_text_contains: Some(want),
                ..
            } if want.is_empty() || want.iter().any(|s| s.is_empty()) => {
                return Err(TranscriptError::Invalid {
                    line: i + 1,
                    message: "hostTextContains must name at least one nonempty string".into(),
                });
            }
            Record::ExpectOutbound {
                text_contains,
                text_excludes,
                ..
            } if [text_contains, text_excludes]
                .into_iter()
                .flatten()
                .any(|want| want.is_empty() || want.iter().any(|s| s.is_empty())) =>
            {
                return Err(TranscriptError::Invalid {
                    line: i + 1,
                    message: "textContains and textExcludes must name nonempty strings".into(),
                });
            }
            _ => {}
        }
        records.push(record);
    }
    if records.is_empty() {
        return Err(TranscriptError::Invalid {
            line: 1,
            message: "empty transcript".into(),
        });
    }
    Ok(records)
}
pub fn outbound_count(records: &[Record]) -> usize {
    records
        .iter()
        .filter(|r| matches!(r, Record::ExpectOutbound { .. }))
        .count()
}
/// The expected frames of a recording that come after a `process_may_stop` point in their
/// session: GOAT may stop the agent before sending them.
pub fn outbound_after_stop_points(records: &[Record]) -> usize {
    let mut past_stop = false;
    let mut count = 0;
    for record in records {
        match record {
            Record::ProcessMayStop { .. } => past_stop = true,
            Record::RuntimeExit { .. } => past_stop = false,
            Record::ExpectOutbound { .. } if past_stop => count += 1,
            _ => {}
        }
    }
    count
}
