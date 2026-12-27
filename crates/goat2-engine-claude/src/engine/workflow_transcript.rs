//! Reads what a workflow's agents did: each agent's own transcript in the run's `transcriptDir`, and
//! the member list Claude leaves in the finished run's output file.
//!
//! Both paths come from the CLI, but agents write inside that folder, so a transcript is opened
//! only as a regular file that really lies in it (no `..`, no link out of it). Every text goes
//! through the caller's redaction before it is cut to size, so a cut never leaves half a secret.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::Value;

use super::contained_file::open_in;
use super::subagent_trace::{
    SubagentTrace, SubagentTraceStep, cut_subagent_step_text, sanitize_subagent_name,
};
use crate::{items, util};

/// The first bytes hold the prompt, the last ones the newest work.
const HEAD_BYTES: u64 = 128 * 1024;
const TAIL_BYTES: u64 = 2 * 1024 * 1024;
const MAX_OUTPUT_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_AGENT_ID: usize = 128;

const COMPUTED_TASK_MARKER: &str = "The computed task text follows:";
const HARNESS_OPENINGS: [&str; 2] = [
    "You are a subagent spawned by a workflow orchestration script.",
    "NOTE: You are running inside a workflow script.",
];

/// What the transcript of `agent_id` can be called. Claude Code has written both names.
fn transcript_names(agent_id: &str) -> Option<[String; 2]> {
    let safe = !agent_id.is_empty()
        && agent_id.len() <= MAX_AGENT_ID
        && agent_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    safe.then(|| {
        [
            format!("workflow-agent-{agent_id}.jsonl"),
            format!("agent-{agent_id}.jsonl"),
        ]
    })
}

/// The transcript of `agent_id` in `transcript_dir` (a [super::contained_file::resolved_folder]), or None
/// when there is none that lies there.
fn open_transcript(transcript_dir: &str, agent_id: &str) -> Option<(std::fs::File, u64)> {
    let dir = Path::new(transcript_dir);
    let names = transcript_names(agent_id).filter(|_| dir.is_absolute())?;
    names.iter().find_map(|name| open_in(dir, name).ok())
}

/// Where that transcript is, to show. Only an existing one has a path, and nothing is read here.
pub(super) fn transcript_path(transcript_dir: &str, agent_id: &str) -> Option<String> {
    let dir = Path::new(transcript_dir);
    let names = transcript_names(agent_id).filter(|_| dir.is_absolute())?;
    let path = names
        .iter()
        .map(|name| dir.join(name))
        .find(|path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))?;
    path.to_str().map(str::to_owned)
}

/// Whole lines of the file: all of it, or its start and end. True when a part was left out.
fn read_lines(mut file: std::fs::File, len: u64) -> std::io::Result<(Vec<String>, bool)> {
    let mut read = |from: u64, limit: u64| -> std::io::Result<String> {
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.by_ref().take(limit).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let owned = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
    if len <= HEAD_BYTES + TAIL_BYTES {
        return Ok((owned(&read(0, HEAD_BYTES + TAIL_BYTES)?), false));
    }
    let head = read(0, HEAD_BYTES)?;
    let tail = read(len - TAIL_BYTES, TAIL_BYTES)?;
    // The cut goes through a line on both sides.
    let mut lines = owned(head.rsplit_once('\n').map_or("", |(whole, _)| whole));
    lines.extend(owned(tail.split_once('\n').map_or("", |(_, whole)| whole)));
    Ok((lines, true))
}

/// A workflow agent's prompt as the script wrote it: without the frame Claude Code puts around it
/// and without the two spaces it indents every line of a computed task with.
pub(super) fn strip_harness(text: &str) -> String {
    if let Some(at) = text.find(COMPUTED_TASK_MARKER)
        && text[..at].contains("workflow script")
    {
        // The frame ends at the first line that is not indented: what follows is harness again.
        let framed = text[at + COMPUTED_TASK_MARKER.len()..].trim_start_matches(['\r', '\n']);
        let task = framed
            .lines()
            .take_while(|line| line.trim().is_empty() || line.starts_with("  "))
            .map(|line| line.strip_prefix("  ").unwrap_or(line.trim_start()))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned();
        // Another frame than the one known here: the text is kept as it is.
        return if task.is_empty() {
            framed.trim().to_owned()
        } else {
            task
        };
    }
    let mut rest = text;
    while HARNESS_OPENINGS
        .iter()
        .any(|opening| rest.trim_start().starts_with(opening))
    {
        let paragraph = rest.trim_start();
        rest = paragraph.split_once("\n\n").map_or("", |(_, after)| after);
    }
    if rest.len() == text.len() {
        return text.trim().to_owned();
    }
    let indented = |line: &str| line.trim().is_empty() || line.starts_with("  ");
    if rest.lines().all(indented) {
        let lines: Vec<&str> = rest
            .lines()
            .map(|line| line.strip_prefix("  ").unwrap_or(line.trim_start()))
            .collect();
        return lines.join("\n").trim().to_owned();
    }
    rest.trim().to_owned()
}

fn at_ms(entry: &Value, before: i64) -> i64 {
    entry
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(util::parse_rfc3339_ms)
        .unwrap_or(before)
}

/// What one assistant message says: its text, else the answer it gave through `StructuredOutput`.
fn answer_text(blocks: &[Value]) -> Option<String> {
    let kind = |block: &Value| block.get("type").and_then(Value::as_str).map(str::to_owned);
    let texts: Vec<&str> = blocks
        .iter()
        .filter(|block| kind(block).as_deref() == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect();
    if !texts.is_empty() {
        return Some(texts.join("\n"));
    }
    let payload = blocks.iter().rev().find(|block| {
        kind(block).as_deref() == Some("tool_use")
            && block.get("name").and_then(Value::as_str) == Some("StructuredOutput")
    })?;
    serde_json::to_string_pretty(payload.get("input")?).ok()
}

/// One agent's transcript as a trace, each text redacted by `scrub`.
pub(super) fn read_agent_transcript(
    transcript_dir: &str,
    agent_id: &str,
    scrub: &dyn Fn(&str) -> String,
) -> Option<SubagentTrace> {
    use goat2_contracts::SubagentStepKind as Kind;
    let (file, len) = open_transcript(transcript_dir, agent_id)?;
    let (lines, cut) = read_lines(file, len).ok()?;
    let mut trace: Option<SubagentTrace> = None;
    let mut prompted = false;
    for line in lines {
        let Ok(entry) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if entry.get("isMeta").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let role = entry.get("type").and_then(Value::as_str);
        if !matches!(role, Some("user" | "assistant")) {
            continue;
        }
        let Some(message) = entry.get("message") else {
            continue;
        };
        let at = at_ms(&entry, trace.as_ref().map_or(0, |t| t.last_ms));
        let trace = trace.get_or_insert_with(|| SubagentTrace::new(at, None, None));
        let mut push = |kind: Kind, text: Option<String>, tools: Vec<String>, error: bool| {
            let text = text.map(|text| cut_subagent_step_text(&scrub(&text)));
            trace.truncated |= text.as_ref().is_some_and(|(_, cut)| *cut);
            trace.push_step(SubagentTraceStep {
                kind,
                at_ms: at,
                model: message
                    .get("model")
                    .and_then(Value::as_str)
                    .and_then(|model| sanitize_subagent_name(&scrub(model), 200)),
                text: text.map(|(text, _)| text),
                tools,
                error,
            });
        };
        let content = message.get("content");
        let blocks = content
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if role == Some("assistant") {
            let answer = answer_text(blocks);
            let tools: Vec<String> = blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"))
                .filter_map(|block| block.get("name").and_then(Value::as_str))
                .filter_map(|tool| sanitize_subagent_name(&scrub(tool), 200))
                .collect();
            if answer.is_none() && tools.is_empty() {
                continue;
            }
            push(Kind::Model, answer.clone(), tools, false);
            if let Some(answer) = answer {
                trace.result = Some(scrub(&answer));
            }
            if let Some(model) = trace.steps.last().and_then(|step| step.model.clone()) {
                trace.model = Some(model);
            }
            continue;
        }
        for block in blocks {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let text = block
                .get("content")
                .map(items::tool_result_text)
                .unwrap_or_default();
            let error = block.get("is_error").and_then(Value::as_bool) == Some(true);
            if !text.trim().is_empty() || error {
                let text = Some(text.trim().to_owned()).filter(|text| !text.is_empty());
                push(Kind::ToolOutput, text, Vec::new(), error);
            }
        }
        let said = content.map(items::tool_result_text).unwrap_or_default();
        let said = if prompted {
            said.trim().to_owned()
        } else {
            strip_harness(&said)
        };
        if !said.is_empty()
            && !blocks
                .iter()
                .any(|block| block.get("tool_use_id").is_some())
        {
            prompted = true;
            push(Kind::Input, Some(said), Vec::new(), false);
        }
    }
    trace.map(|mut trace| {
        trace.truncated |= cut;
        trace
    })
}

/// The members a finished run's output file (a [super::contained_file::run_output_file]) lists
/// (`workflowProgress`).
pub(super) fn read_output_members(output_file: &str) -> Option<Vec<Value>> {
    let path = Path::new(output_file);
    if !path.is_absolute() {
        return None;
    }
    let (file, len) = open_in(path.parent()?, path.file_name()?.to_str()?).ok()?;
    if len > MAX_OUTPUT_FILE_BYTES {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_OUTPUT_FILE_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    let mut output: Value = serde_json::from_str(&text).ok()?;
    match output.get_mut("workflowProgress").map(Value::take) {
        Some(Value::Array(members)) => Some(members),
        _ => None,
    }
}
