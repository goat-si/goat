//! Antigravity native subagent transcripts (G25 phase 2C, owner 2026-12-01).
//!
//! Antigravity writes each subagent's whole run into GOAT's own managed profile:
//! `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/<child>.json` (its state)
//! and `<profile>/antigravity-acp/brain/<child>/.system_generated/logs/transcript.jsonl`, one JSON
//! object per step: `type` (`SYSTEM_MESSAGE`, `USER_INPUT`, `PLANNER_RESPONSE`, `GENERIC` for a
//! tool's output), `status`, `created_at`, `content`, and for planner steps `model`, token counts
//! and `tool_calls[] {name, args}` (shapes read from agy 1.5.20 transcripts, 2026-12-01). The ACP
//! session itself reports only the prompt, so this reader is how a subagent's work, model, duration
//! and final answer reach the thread.
//!
//! The reader is bounded and redacted: the child id must be a hyphenated UUID and the file must
//! resolve inside the profile; at most [MAX_READ_BYTES] are read (the newest part of a larger file);
//! system messages (the agent's own instructions) are skipped; every kept text goes through
//! `goat2_secret_redaction::redact_text` and is cut to [MAX_TEXT_CHARS]; tool arguments are never
//! kept, only tool names; at most [MAX_STEPS] steps are kept (the newest).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::items::parse_rfc3339_ms;

/// The most of one transcript the reader reads.
pub const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;
/// The most steps a transcript yields (the newest are kept).
pub const MAX_STEPS: usize = goat2_contracts::limits::SUBAGENT_ACTIVITY_MAX_STEPS;
/// The longest text one step keeps, in UTF-16 units (the contract's `SubagentStep.text` bound).
pub const MAX_TEXT_CHARS: usize = goat2_contracts::limits::SUBAGENT_STEP_TEXT_MAX_UTF16;
/// The most tool names one step keeps, and the longest one.
pub const MAX_TOOLS: usize = 16;
pub const MAX_NAME_CHARS: usize = 200;
/// The most the kept steps may weigh together (serialized), newest kept (C5-40's bound).
pub const MAX_ACTIVITY_BYTES: usize = goat2_contracts::limits::SUBAGENT_ACTIVITY_MAX_BYTES;
const CUT_MARKER: &str = goat2_contracts::limits::TOOL_OUTPUT_TRUNCATED_MARKER;

/// What a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// The task or a follow-up the parent sent.
    Input,
    /// A model turn: its text and the tools it called.
    Model,
    /// A tool's output.
    ToolOutput,
}

/// One step of a subagent's run.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptStep {
    pub kind: StepKind,
    /// RFC 3339, as the transcript wrote it.
    pub at: Option<String>,
    pub model: Option<String>,
    /// Redacted and cut.
    pub text: Option<String>,
    pub tools: Vec<String>,
    pub error: bool,
}

/// What the reader found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubagentTranscript {
    /// The newest model a step named.
    pub model: Option<String>,
    /// First to last step.
    pub duration_ms: Option<u64>,
    /// The last model answer without tool calls (else the last model text), redacted and cut.
    pub final_response: Option<String>,
    pub steps: Vec<TranscriptStep>,
    /// Older steps or bytes were left out.
    pub truncated: bool,
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The transcript of child session `child` in `profile`, when the id is a UUID and the file
/// resolves inside the profile (no link out of it).
pub fn transcript_path(profile: &Path, child: &str) -> Option<PathBuf> {
    if profile.as_os_str().is_empty() || !is_uuid(child) {
        return None;
    }
    let path = profile
        .join("antigravity-acp")
        .join("brain")
        .join(child.to_ascii_lowercase())
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let resolved = path.canonicalize().ok()?;
    let root = profile.canonicalize().ok()?;
    (resolved.starts_with(&root) && resolved.is_file()).then_some(resolved)
}

/// Read and parse the transcript at `path` (see the module docs for the bounds).
pub fn read_transcript(path: &Path) -> std::io::Result<SubagentTranscript> {
    read_transcript_with(path, &|text| text.to_owned())
}

/// [read_transcript] with the session's own secrets replaced by `scrub` in every text before it
/// is cut (a secret straddling the cut would otherwise keep its prefix; review P1).
pub fn read_transcript_with(path: &Path, scrub: Scrub<'_>) -> std::io::Result<SubagentTranscript> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut cut = false;
    if len > MAX_READ_BYTES {
        file.seek(SeekFrom::Start(len - MAX_READ_BYTES))?;
        cut = true;
    }
    let mut bytes = Vec::new();
    file.take(MAX_READ_BYTES).read_to_end(&mut bytes)?;
    if cut {
        // The first line is partial.
        let start = bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |p| p + 1);
        bytes.drain(..start);
    }
    let mut transcript = parse_transcript_with(&bytes, scrub);
    transcript.truncated |= cut;
    Ok(transcript)
}

/// `text` cut to at most `max` UTF-16 units, the marker included when it is cut.
fn bounded(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    let budget = max.saturating_sub(CUT_MARKER.encode_utf16().count());
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        used += c.len_utf16();
        if used > budget {
            break;
        }
        out.push(c);
    }
    out.push_str(CUT_MARKER);
    out
}

/// Replaces the session's own secrets in a text (its GOAT MCP token, the instance home).
pub type Scrub<'a> = &'a dyn Fn(&str) -> String;

/// The shared ruleset, then the session's own secrets, then the cut: in this order, so nothing a
/// rule or the scrub would hide is cut in half first.
fn kept_text(value: Option<&Value>, scrub: Scrub<'_>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| {
        bounded(
            &scrub(&goat2_secret_redaction::redact_text(text)),
            MAX_TEXT_CHARS,
        )
    })
}

fn one_line(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    // The contract's name rule: no control or line-separator characters.
    (!text.is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
    .then(|| text.to_owned())
    .filter(|t| t.encode_utf16().count() <= MAX_NAME_CHARS)
}

/// Parse transcript lines; a line that is not a JSON object is skipped.
pub fn parse_transcript(bytes: &[u8]) -> SubagentTranscript {
    parse_transcript_with(bytes, &|text| text.to_owned())
}

/// [parse_transcript] with `scrub` applied to every text before it is cut; a model or tool name
/// `scrub` would change is dropped (no model or tool is named by a secret).
pub fn parse_transcript_with(bytes: &[u8], scrub: Scrub<'_>) -> SubagentTranscript {
    let name = |value: Option<&Value>| one_line(value).filter(|name| scrub(name) == *name);
    let text = String::from_utf8_lossy(bytes);
    let mut transcript = SubagentTranscript::default();
    let (mut first_ms, mut last_ms): (Option<i64>, Option<i64>) = (None, None);
    let mut final_without_tools: Option<String> = None;
    let mut last_model_text: Option<String> = None;
    for line in text.lines() {
        let Ok(Value::Object(step)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let at = one_line(step.get("created_at"));
        if let Some(ms) = at.as_deref().and_then(parse_rfc3339_ms) {
            first_ms = Some(first_ms.map_or(ms, |f| f.min(ms)));
            last_ms = Some(last_ms.map_or(ms, |l| l.max(ms)));
        }
        let error = step.get("status").and_then(Value::as_str) == Some("ERROR")
            || step
                .get("error")
                .is_some_and(|e| !e.is_null() && e != &Value::Bool(false));
        let kind = match step.get("type").and_then(Value::as_str) {
            Some("USER_INPUT") => StepKind::Input,
            Some("PLANNER_RESPONSE") => StepKind::Model,
            Some("GENERIC") => StepKind::ToolOutput,
            // SYSTEM_MESSAGE (the agent's instructions) and unknown kinds are not shown.
            _ => continue,
        };
        let model = (kind == StepKind::Model)
            .then(|| name(step.get("model")))
            .flatten();
        if model.is_some() {
            transcript.model = model.clone();
        }
        let tools: Vec<String> = step
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|call| name(call.get("name")))
            .take(MAX_TOOLS)
            .collect();
        let text = kept_text(step.get("content"), scrub);
        if kind == StepKind::Model
            && let Some(text) = &text
        {
            last_model_text = Some(text.clone());
            if tools.is_empty() {
                final_without_tools = Some(text.clone());
            }
        }
        transcript.steps.push(TranscriptStep {
            kind,
            at,
            model,
            text,
            tools,
            error,
        });
    }
    if transcript.steps.len() > MAX_STEPS {
        let extra = transcript.steps.len() - MAX_STEPS;
        transcript.steps.drain(..extra);
        transcript.truncated = true;
    }
    transcript.final_response = final_without_tools.or(last_model_text);
    transcript.duration_ms = first_ms
        .zip(last_ms)
        .and_then(|(f, l)| u64::try_from(l - f).ok());
    transcript
}

impl SubagentTranscript {
    /// The contract's reply-only activity (C5-40): the newest steps that fit in
    /// [MAX_ACTIVITY_BYTES] serialized, oldest first; `truncated` when any step or byte was left out.
    pub fn activity(&self) -> goat2_contracts::SubagentActivity {
        use goat2_contracts::{SubagentStep, SubagentStepKind};
        // {"steps":[],"truncated":false} plus one comma per step.
        let mut total = 32;
        let mut steps = Vec::new();
        let mut truncated = self.truncated;
        for step in self.steps.iter().rev() {
            let kept = SubagentStep {
                kind: match step.kind {
                    StepKind::Input => SubagentStepKind::Input,
                    StepKind::Model => SubagentStepKind::Model,
                    StepKind::ToolOutput => SubagentStepKind::ToolOutput,
                },
                at: step
                    .at
                    .as_ref()
                    .and_then(|at| serde_json::from_value(Value::String(at.clone())).ok()),
                model: step.model.clone(),
                text: step.text.clone(),
                tools: (!step.tools.is_empty()).then(|| step.tools.clone()),
                error: step.error.then_some(true),
            };
            let Ok(bytes) = serde_json::to_vec(&kept) else {
                truncated = true;
                continue;
            };
            if total + bytes.len() + 1 > MAX_ACTIVITY_BYTES {
                truncated = true;
                break;
            }
            total += bytes.len() + 1;
            steps.push(kept);
        }
        if steps.len() < self.steps.len() {
            truncated = true;
        }
        steps.reverse();
        goat2_contracts::SubagentActivity { steps, truncated }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CHILD: &str = "1bd56ad6-8454-440f-8cd8-e7a90e0bc654";

    fn lines(steps: &[Value]) -> Vec<u8> {
        steps
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes()
    }

    /// The step shapes agy 1.5.20 writes (contents replaced).
    fn run() -> Vec<Value> {
        vec![
            json!({"step_index":0, "source":"SYSTEM", "type":"SYSTEM_MESSAGE", "status":"DONE", "created_at":"2026-12-01T03:00:00Z", "content":"SYSTEM_CANARY instructions"}),
            json!({"step_index":1, "source":"USER_EXPLICIT", "type":"USER_INPUT", "status":"DONE", "created_at":"2026-12-01T03:00:01Z", "content":"Find the failing test"}),
            json!({"step_index":2, "source":"MODEL", "type":"PLANNER_RESPONSE", "status":"DONE", "created_at":"2026-12-01T03:00:05Z",
                   "model":"gemini-4-neon-high", "input_tokens":100, "cache_read_tokens":0, "output_tokens":20, "thinking":"THINKING_CANARY",
                   "content":"Running the tests.", "tool_calls":[{"name":"run_command", "args":{"CommandLine":"ARGS_CANARY cargo test"}}]}),
            json!({"step_index":3, "source":"MODEL", "type":"GENERIC", "status":"DONE", "created_at":"2026-12-01T03:01:05Z", "content":"test a ... FAILED with token sk-ant-api03-SECRETSECRETSECRETSECRETSECRETSECRET"}),
            json!({"step_index":4, "source":"MODEL", "type":"PLANNER_RESPONSE", "status":"DONE", "created_at":"2026-12-01T03:02:00Z",
                   "model":"gemini-4-neon-high", "content":"The failing test is a.", "tool_calls":[]}),
        ]
    }

    #[test]
    fn a_run_yields_steps_model_duration_and_final_answer() {
        let transcript = parse_transcript(&lines(&run()));
        assert_eq!(transcript.model.as_deref(), Some("gemini-4-neon-high"));
        // First to last step, the instructions' step included.
        assert_eq!(transcript.duration_ms, Some(120_000));
        assert_eq!(
            transcript.final_response.as_deref(),
            Some("The failing test is a.")
        );
        let kinds: Vec<_> = transcript.steps.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            [
                StepKind::Input,
                StepKind::Model,
                StepKind::ToolOutput,
                StepKind::Model
            ]
        );
        assert_eq!(transcript.steps[1].tools, ["run_command"]);
        let activity = transcript.activity();
        assert!(!activity.truncated);
        let wire = serde_json::to_value(&activity).unwrap();
        assert_eq!(wire["steps"][1]["kind"], "model");
        assert_eq!(wire["steps"][1]["tools"], json!(["run_command"]));
        assert_eq!(wire["steps"][1]["model"], "gemini-4-neon-high");
        assert_eq!(wire["steps"][2]["kind"], "tool_output");
        assert!(wire["steps"][0].get("error").is_none());
        assert!(!transcript.truncated);
        let shown = format!("{transcript:?}");
        for hidden in [
            "SYSTEM_CANARY",
            "THINKING_CANARY",
            "ARGS_CANARY",
            "SECRETSECRET",
        ] {
            assert!(
                !shown.contains(hidden),
                "{hidden} reached the reader's output"
            );
        }
    }

    #[test]
    fn bounds_hold_for_long_texts_many_steps_and_bad_lines() {
        let mut steps = vec![
            json!("not an object"),
            json!({"type":"GENERIC", "content":"x".repeat(10_000)}),
        ];
        for n in 0..(MAX_STEPS + 5) {
            steps.push(json!({"type":"PLANNER_RESPONSE", "content":format!("step {n}"), "tool_calls":(0..40).map(|i| json!({"name":format!("tool{i}")})).collect::<Vec<_>>()}));
        }
        let mut bytes = lines(&steps);
        bytes.extend_from_slice(b"\n{broken");
        let transcript = parse_transcript(&bytes);
        assert_eq!(transcript.steps.len(), MAX_STEPS);
        assert!(transcript.truncated);
        assert_eq!(
            transcript.steps.last().unwrap().text.as_deref(),
            Some(&*format!("step {}", MAX_STEPS + 4))
        );
        assert!(transcript.steps.iter().all(|s| s.tools.len() <= MAX_TOOLS));
        let long = parse_transcript(&lines(&[
            json!({"type":"GENERIC", "content":"x".repeat(10_000)}),
        ]));
        let text = long.steps[0].text.as_deref().unwrap();
        assert_eq!(text.encode_utf16().count(), MAX_TEXT_CHARS);
        assert!(text.ends_with(CUT_MARKER));
        // Astral characters count two UTF-16 units each.
        let wide = parse_transcript(&lines(&[
            json!({"type":"GENERIC", "content":"😀".repeat(5000)}),
        ]));
        assert!(
            wide.steps[0]
                .text
                .as_deref()
                .unwrap()
                .encode_utf16()
                .count()
                <= MAX_TEXT_CHARS
        );
        // Long texts in every step: the newest steps that fit in the total are kept.
        let heavy: Vec<Value> = (0..MAX_STEPS)
            .map(|n| json!({"type":"GENERIC", "content":format!("{n} {}", "z".repeat(8000))}))
            .collect();
        let heavy = parse_transcript(&lines(&heavy)).activity();
        assert!(heavy.truncated);
        assert!(heavy.steps.len() < MAX_STEPS && !heavy.steps.is_empty());
        assert!(
            heavy
                .steps
                .last()
                .and_then(|s| s.text.as_deref())
                .unwrap()
                .starts_with(&format!("{} ", MAX_STEPS - 1))
        );
        // The contract's own serializer accepts it (it refuses anything over the bound).
        let bytes = serde_json::to_vec(&heavy).expect("within the contract bound");
        assert!(bytes.len() <= MAX_ACTIVITY_BYTES);
        let round: goat2_contracts::SubagentActivity = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(round, heavy);
        // A model that only called tools: its last text is the answer.
        let only_tools = parse_transcript(&lines(&[
            json!({"type":"PLANNER_RESPONSE", "content":"working", "tool_calls":[{"name":"x"}]}),
        ]));
        assert_eq!(only_tools.final_response.as_deref(), Some("working"));
        assert_eq!(parse_transcript(b""), SubagentTranscript::default());
    }

    #[cfg(unix)]
    #[test]
    fn only_a_uuid_inside_the_profile_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let logs = profile.join(format!(
            "antigravity-acp/brain/{CHILD}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("transcript.jsonl"), lines(&run())).unwrap();
        let path = transcript_path(&profile, &CHILD.to_ascii_uppercase()).expect("found");
        assert_eq!(read_transcript(&path).unwrap().steps.len(), 4);
        for bad in ["../x", "not-a-uuid", "", &format!("{CHILD}/../{CHILD}")] {
            assert_eq!(transcript_path(&profile, bad), None, "{bad}");
        }
        assert_eq!(transcript_path(Path::new(""), CHILD), None);
        // A transcript linked from outside the profile is not read.
        let other = "2bd56ad6-8454-440f-8cd8-e7a90e0bc654";
        let outside = dir.path().join("outside.jsonl");
        std::fs::write(&outside, lines(&run())).unwrap();
        let link_dir = profile.join(format!(
            "antigravity-acp/brain/{other}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&link_dir).unwrap();
        std::os::unix::fs::symlink(&outside, link_dir.join("transcript.jsonl")).unwrap();
        assert_eq!(transcript_path(&profile, other), None);
    }

    #[test]
    fn a_large_file_keeps_its_newest_part() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let filler = json!({"type":"GENERIC", "content":"y".repeat(1024)}).to_string();
        let mut body = String::new();
        while (body.len() as u64) < MAX_READ_BYTES + 4096 {
            body.push_str(&filler);
            body.push('\n');
        }
        body.push_str(&json!({"type":"PLANNER_RESPONSE", "content":"last answer"}).to_string());
        std::fs::write(&path, body).unwrap();
        let transcript = read_transcript(&path).unwrap();
        assert!(transcript.truncated);
        assert_eq!(transcript.final_response.as_deref(), Some("last answer"));
        assert!(transcript.steps.len() <= MAX_STEPS);
    }

    #[test]
    fn the_sessions_own_token_and_home_never_reach_the_activity() {
        // Review P1 (cc-03): GOAT's MCP token is 64 bare hex characters, which the shared ruleset
        // does not catch; the session's own redaction must, before any text is cut.
        let token = "a1".repeat(32);
        let home = "/Users/someone/.goat2-dev/providers/antigravity/abc";
        let redaction = crate::tool_redaction::ToolRedaction::new(&token, Some(Path::new(home)));
        let scrub = |text: &str| redaction.replace_all(text);
        // A token that straddles the 4096-unit cut, starting 20 units before it.
        let straddle = format!(
            "{}{token}",
            "x".repeat(MAX_TEXT_CHARS - 20 - CUT_MARKER.encode_utf16().count())
        );
        let steps = lines(&[
            json!({"type":"GENERIC", "content":token.clone()}),
            json!({"type":"GENERIC", "content":format!("x-goat-token: {token}")}),
            json!({"type":"GENERIC", "content":format!("config at {home}/antigravity-acp/mcp.json")}),
            json!({"type":"GENERIC", "content":straddle}),
            json!({"type":"PLANNER_RESPONSE", "model":format!("m-{token}"), "content":format!("{}{token}", "y".repeat(MAX_TEXT_CHARS - 30)),
                   "tool_calls":[{"name":format!("t{token}")}, {"name":"run_command"}]}),
        ]);
        // Fail-before: the shared ruleset alone leaves the token in.
        let plain = serde_json::to_string(&parse_transcript(&steps).activity()).unwrap();
        assert!(plain.contains(&token));
        assert!(plain.contains(&token[..20]));
        let transcript = parse_transcript_with(&steps, &scrub);
        let activity = serde_json::to_string(&transcript.activity()).unwrap();
        let answer = transcript.final_response.clone().unwrap();
        // No piece of the token survives, not even the prefix a cut would leave.
        for leaked in [&token[..12], home] {
            assert!(!activity.contains(leaked), "{activity}");
            assert!(!answer.contains(leaked), "{answer}");
        }
        assert_eq!(transcript.model, None);
        assert_eq!(transcript.steps[4].tools, ["run_command"]);
        assert!(activity.contains(crate::tool_redaction::REDACTED_CREDENTIAL));
        assert!(transcript.steps.iter().all(|s| {
            s.text
                .as_deref()
                .is_none_or(|t| t.encode_utf16().count() <= MAX_TEXT_CHARS)
        }));
    }
}
