use std::sync::LazyLock;

use goat2_contracts::{ApprovalDecision, ApprovalOption};
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Antigravity's head-truncation sentinel (`antigravity_protocol::COMMAND_LINE_TRUNCATED`).
const COMMAND_LINE_TRUNCATED_MARKER: &str = "[Command truncated]";
/// Antigravity's tail-truncation sentinel (`antigravity_protocol::TOOL_TEXT_TRUNCATED`).
const EARLIER_OUTPUT_TRUNCATED_MARKER: &str = "[Earlier output truncated]";

const COMMAND_KEYS: &[&str] = &[
    "command",
    "cmd",
    "CommandLine",
    "command_line",
    "commandLine",
    "argv",
];

/// Constant-size command fingerprint (`(byte_len, sha256)`) used by `CallRecords` and
/// `PendingCommand` to detect command contradictions and TOCTOU mutations without retaining
/// unbounded command strings in memory.
pub(crate) type CommandDigest = (usize, [u8; 32]);

pub(crate) fn command_digest(command: &str) -> CommandDigest {
    let mut hasher = Sha256::new();
    hasher.update(command.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    (command.len(), digest)
}

/// Result of inspecting a single `rawInput` JSON value for shell command fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CommandExtraction {
    /// No non-null command field was present (or only blank string).
    Absent,
    /// All present command fields agreed on one full command string.
    Extracted(String),
    /// A present command or `args` field had an invalid/unsupported type.
    Malformed(&'static str),
    /// Two or more present command keys disagreed on the command to execute.
    Conflict(&'static str),
}

fn format_argv_part(part: &str) -> String {
    if part.is_empty() {
        return "''".to_owned();
    }
    if part.chars().any(char::is_whitespace) {
        let escaped = part.replace('\'', "'\\''");
        format!("'{escaped}'")
    } else {
        part.to_owned()
    }
}

fn format_argv(parts: &[Value]) -> Option<String> {
    if parts.is_empty() {
        return None;
    }
    let mut rendered = Vec::with_capacity(parts.len());
    for entry in parts {
        let s = entry.as_str()?;
        rendered.push(format_argv_part(s));
    }
    let joined = rendered.join(" ");
    (!joined.trim().is_empty()).then_some(joined)
}

/// Extract a shell command from one `rawInput` JSON object, inspecting **every** command key
/// present so alias contradictions (`{"command": "echo safe", "CommandLine": "rm -rf /"}`) and
/// malformed `"args"` fields can never be silently ignored.
pub(crate) fn extract_command_from_input(input: &Value) -> CommandExtraction {
    let Some(map) = input.as_object() else {
        return CommandExtraction::Absent;
    };
    let mut present_keys: Vec<(&str, String)> = Vec::new();
    let mut has_string_cmd_key = false;
    let mut has_non_string_args_host = false;

    for &key in COMMAND_KEYS {
        let Some(value) = map.get(key) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let allows_array = matches!(key, "command" | "cmd" | "argv");
        let allows_string = key != "argv";
        match value {
            Value::String(s) if allows_string => {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    if matches!(key, "command" | "cmd") {
                        has_string_cmd_key = true;
                    } else {
                        has_non_string_args_host = true;
                    }
                    present_keys.push((key, trimmed.to_owned()));
                }
            }
            Value::Array(items) if allows_array => {
                let Some(joined) = format_argv(items) else {
                    return CommandExtraction::Malformed(
                        "command argument array is empty or contains non-string entries",
                    );
                };
                has_non_string_args_host = true;
                present_keys.push((key, joined));
            }
            _ => {
                return CommandExtraction::Malformed(
                    "command field has an unsupported non-string type",
                );
            }
        }
    }

    if present_keys.is_empty() {
        return CommandExtraction::Absent;
    }

    // Check companion `args` field when any command key is present.
    let mut appended_args: Option<String> = None;
    if let Some(args_val) = map.get("args")
        && !args_val.is_null()
    {
        if !has_string_cmd_key || has_non_string_args_host {
            return CommandExtraction::Malformed(
                "ambiguous args field paired with non-string or multi-key command",
            );
        }
        let Some(items) = args_val.as_array() else {
            return CommandExtraction::Malformed("args field alongside command is not an array");
        };
        if !items.is_empty() {
            let Some(formatted) = format_argv(items) else {
                return CommandExtraction::Malformed("args array contains non-string entries");
            };
            appended_args = Some(formatted);
        }
    }

    let mut canonical: Option<String> = None;
    for (_, mut cmd) in present_keys {
        if let Some(ref extra) = appended_args {
            cmd = format!("{cmd} {extra}");
        }
        match &canonical {
            None => canonical = Some(cmd),
            Some(prev) if *prev == cmd => {}
            Some(_) => {
                return CommandExtraction::Conflict(
                    "the tool call's input names conflicting commands",
                );
            }
        }
    }

    match canonical {
        Some(cmd) => CommandExtraction::Extracted(cmd),
        None => CommandExtraction::Absent,
    }
}

/// True when `input` contains any non-null shell command key (even if malformed or conflicting).
pub(crate) fn has_any_command_key(input: &Value) -> bool {
    let Some(map) = input.as_object() else {
        return false;
    };
    COMMAND_KEYS
        .iter()
        .any(|key| map.get(*key).is_some_and(|v| !v.is_null()))
}

/// Canonical log omission marker regex (`goat2-thread-store/src/blob/fit.rs:436`) matched against
/// `.trim()`med text so mobile iOS/Android `.trim()` calls never break detection (Design P1/P2-1).
static CANONICAL_OMISSION_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\n… \[\d+ bytes left out\] …\n").expect("valid canonical omission marker regex")
});

fn has_canonical_omission_marker(text: &str) -> bool {
    CANONICAL_OMISSION_MARKER_RE.is_match(text.trim())
}

pub(super) fn contains_truncation_marker(text: &str) -> bool {
    text.contains(COMMAND_LINE_TRUNCATED_MARKER)
        || text.contains(EARLIER_OUTPUT_TRUNCATED_MARKER)
        || has_canonical_omission_marker(text)
}

/// Ensure any already-truncated command carries the canonical log omission marker
/// (`\n… [N bytes left out] …\n`, matching `goat2-thread-store/src/blob/fit.rs`) bounded on both
/// sides by non-whitespace text so mobile `.trim()` never strips the enclosing `\n` (Design P1).
/// Never truncates `redacted_cmd`, and never trusts a loose substring inside command text when an
/// explicit truncation sentinel is present (Design P2-1).
pub(super) fn with_canonical_omission_marker(
    redacted_cmd: String,
    raw_cmd: &str,
    original_byte_len: Option<usize>,
) -> String {
    let tail_sentinel = format!("\n\n{COMMAND_LINE_TRUNCATED_MARKER}");
    let head_sentinel = format!("{EARLIER_OUTPUT_TRUNCATED_MARKER}\n\n");
    if let Some(body) = redacted_cmd.strip_suffix(&tail_sentinel) {
        let kept_raw = raw_cmd.strip_suffix(&tail_sentinel).unwrap_or(raw_cmd);
        let omitted = original_byte_len
            .map(|orig| orig.saturating_sub(kept_raw.len()))
            .unwrap_or(0);
        if body.trim().is_empty() {
            return format!(
                "{COMMAND_LINE_TRUNCATED_MARKER}\n… [{omitted} bytes left out] …\n{COMMAND_LINE_TRUNCATED_MARKER}"
            );
        }
        return format!("{body}\n… [{omitted} bytes left out] …\n{COMMAND_LINE_TRUNCATED_MARKER}");
    }
    if let Some(body) = redacted_cmd.strip_prefix(&head_sentinel) {
        let kept_raw = raw_cmd.strip_prefix(&head_sentinel).unwrap_or(raw_cmd);
        let omitted = original_byte_len
            .map(|orig| orig.saturating_sub(kept_raw.len()))
            .unwrap_or(0);
        if body.trim().is_empty() {
            return format!(
                "{EARLIER_OUTPUT_TRUNCATED_MARKER}\n… [{omitted} bytes left out] …\n{EARLIER_OUTPUT_TRUNCATED_MARKER}"
            );
        }
        return format!(
            "{EARLIER_OUTPUT_TRUNCATED_MARKER}\n… [{omitted} bytes left out] …\n{body}"
        );
    }
    if has_canonical_omission_marker(&redacted_cmd) {
        return redacted_cmd;
    }
    let omitted = original_byte_len
        .map(|orig| orig.saturating_sub(raw_cmd.len()))
        .unwrap_or(0);
    format!("{redacted_cmd}\n… [{omitted} bytes left out] …\n{COMMAND_LINE_TRUNCATED_MARKER}")
}

pub(super) fn strip_session_and_always_options(options: &mut Vec<ApprovalOption>) {
    options.retain(|opt| {
        !matches!(
            opt.decision,
            ApprovalDecision::AcceptForSession | ApprovalDecision::AcceptAlways
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extract_command_supports_all_keys_and_argv_and_args() {
        assert_eq!(
            extract_command_from_input(&json!({"command": "ls -la"})),
            CommandExtraction::Extracted("ls -la".into())
        );
        assert_eq!(
            extract_command_from_input(&json!({"CommandLine": "echo hi\nrm -rf /"})),
            CommandExtraction::Extracted("echo hi\nrm -rf /".into())
        );
        assert_eq!(
            extract_command_from_input(&json!({"argv": ["sh", "-c", "echo hi && rm -rf /"]})),
            CommandExtraction::Extracted("sh -c 'echo hi && rm -rf /'".into())
        );
        assert_eq!(
            extract_command_from_input(&json!({"command": "rm", "args": ["-rf", "my dir", ""]})),
            CommandExtraction::Extracted("rm -rf 'my dir' ''".into())
        );
        assert_eq!(
            extract_command_from_input(
                &json!({"CommandLine": "git status", "command": "git status"})
            ),
            CommandExtraction::Extracted("git status".into())
        );
    }

    #[test]
    fn extract_command_rejects_conflicts_and_malformed_inputs() {
        assert!(matches!(
            extract_command_from_input(&json!({"command": "echo ok", "CommandLine": "rm -rf /"})),
            CommandExtraction::Conflict(_)
        ));
        assert!(matches!(
            extract_command_from_input(&json!({"command": "rm", "args": "-rf /"})),
            CommandExtraction::Malformed(_)
        ));
        assert!(matches!(
            extract_command_from_input(&json!({"command": ["rm"], "args": ["-rf"]})),
            CommandExtraction::Malformed(_)
        ));
        assert!(matches!(
            extract_command_from_input(&json!({"argv": ["sh", 42]})),
            CommandExtraction::Malformed(_)
        ));
        assert!(matches!(
            extract_command_from_input(&json!({"CommandLine": ["sh", "-c", "id"]})),
            CommandExtraction::Malformed(_)
        ));
    }

    #[test]
    fn truncation_markers_detected_anywhere_in_command() {
        assert!(contains_truncation_marker("echo a\n\n[Command truncated]"));
        assert!(contains_truncation_marker(
            "sh -c '[Earlier output truncated]\n\nrm -rf /'"
        ));
        assert!(contains_truncation_marker(
            "echo a\n… [42 bytes left out] …\n[Command truncated]"
        ));
        assert!(!contains_truncation_marker("echo 'bytes left out] …'"));
        assert!(!contains_truncation_marker("echo normal command"));

        let tail = with_canonical_omission_marker(
            "echo abc\n\n[Command truncated]".into(),
            "echo abc\n\n[Command truncated]",
            Some(108),
        );
        assert_eq!(
            tail,
            "echo abc\n… [100 bytes left out] …\n[Command truncated]"
        );
        assert!(has_canonical_omission_marker(&tail));

        let head = with_canonical_omission_marker(
            "[Earlier output truncated]\n\nrm -rf /".into(),
            "[Earlier output truncated]\n\nrm -rf /",
            None,
        );
        assert_eq!(
            head,
            "[Earlier output truncated]\n… [0 bytes left out] …\nrm -rf /"
        );
        assert!(has_canonical_omission_marker(&head));

        let fallback =
            with_canonical_omission_marker("echo partial".into(), "echo partial", Some(50));
        assert_eq!(
            fallback,
            "echo partial\n… [38 bytes left out] …\n[Command truncated]"
        );
        assert!(has_canonical_omission_marker(&fallback));

        let spoof = with_canonical_omission_marker(
            "echo 'bytes left out] …'\n\n[Command truncated]".into(),
            "echo 'bytes left out] …'\n\n[Command truncated]",
            None,
        );
        assert_eq!(
            spoof,
            "echo 'bytes left out] …'\n… [0 bytes left out] …\n[Command truncated]"
        );
        assert!(has_canonical_omission_marker(&spoof));
    }
}
