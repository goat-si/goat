//! Cursor's subagents over `cursor-agent acp` (recorded from the installed cursor-agent 2026.09.18).
//!
//! - The parent's task tool call: `tool_call` with `title: "Task: <description>"`, `kind: "other"` and
//!   `rawInput: {_toolName: "task", prompt, description, subagentType}`; when it ends, `rawOutput` is
//!   `{durationMs, isBackground}` or `{error}` (`src/acp/tool-call-presentation.ts`).
//! - With `clientCapabilities._meta.subagents` in `initialize` (`src/acp/types.ts`), cursor-agent also
//!   streams the child: on the parent session `subagent_spawned {subagentSessionId, name, task,
//!   _meta.cursor.toolCallId}` and `subagent_state_update {subagentSessionId, state, _meta}` with
//!   `state` `completed`, `failed`, `cancelled` or `disconnected`; the child's own updates arrive with
//!   `sessionId = subagentSessionId` (the subagent publisher in cursor-agent's ACP bundle).
//!
//! [extract] reads the task call as a subagent; [session_event] binds the child session to it
//! (`_meta.cursor.toolCallId` is the task call's id) and reports the child's state.
//!
//! Seen on 2026.12.23: `_meta.cursor.model` names the child's model, a later run of one agent is streamed as
//! session `<agent>.<run>`, and each finished task call is followed by a `cursor/task` request with its
//! model and agent id. The child's transcript is written to
//! `<data>/projects/<workspace>/agent-transcripts/<parent>/subagents/<agent>.jsonl`, one JSON object per
//! message (`{role, message: {content: [{type: "text", text} | {type: "tool_use", name, input}]}}`) and
//! `{type: "turn_ended", status, error?}` at the end of a run. It holds no times and no tool output.
use crate::args::{CursorDirs, project_slug};
use crate::disposable::{Launched, is_session_id};
use goat2_contracts::TurnItemStatus;
use goat2_contracts::limits::TOOL_OUTPUT_TRUNCATED_MARKER;
use goat2_engine_acp::SubagentSessionEvent;
use goat2_engine_acp::SubagentUpdate;
use goat2_engine_acp::agents::antigravity_transcript::{
    MAX_NAME_CHARS, MAX_READ_BYTES, MAX_STEPS, MAX_TEXT_CHARS, MAX_TOOLS, Scrub, StepKind,
    SubagentTranscript, TranscriptStep,
};
use goat2_engine_acp::items::ToolState;
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

/// Most subagents of one process whose session and model are remembered.
const MAX_CHILDREN: usize = 1024;

/// One subagent run, by the task call that started it.
#[derive(Debug, Clone, Default)]
struct Child {
    call: String,
    session: String,
    parent: String,
    model: Option<String>,
}

/// The subagent runs cursor-agent announced, newest last.
#[derive(Debug, Default)]
pub struct Children(Mutex<VecDeque<Child>>);

impl Children {
    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Child>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remember a `subagent_spawned` frame.
    pub fn observe(&self, params: &Value) {
        let Some(update) = params.get("update") else {
            return;
        };
        if text(update, "sessionUpdate") != Some("subagent_spawned") {
            return;
        }
        let Some(cursor) = update.get("_meta").and_then(|meta| meta.get("cursor")) else {
            return;
        };
        let (Some(call), Some(session), Some(parent)) = (
            text(cursor, "toolCallId"),
            text(update, "subagentSessionId"),
            text(params, "sessionId"),
        ) else {
            return;
        };
        let mut children = self.lock();
        children.retain(|child| child.call != call);
        if children.len() >= MAX_CHILDREN {
            children.pop_front();
        }
        children.push_back(Child {
            call: call.to_owned(),
            session: session.to_owned(),
            parent: parent.to_owned(),
            model: text(cursor, "model").map(str::to_owned),
        });
    }

    fn of_call(&self, call: &str) -> Option<Child> {
        self.lock().iter().find(|child| child.call == call).cloned()
    }

    fn parent_of(&self, session: &str) -> Option<String> {
        self.lock()
            .iter()
            .rev()
            .find(|child| child.session == session)
            .map(|child| child.parent.clone())
    }

    /// [extract] with what the child's own frames said. A background run that was never announced
    /// comes from a CLI without the child stream: its end is never reported, so the call's
    /// completion is the last thing known of it, and a turn must not wait for more.
    pub fn extract(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        let mut update = extract(tool)?;
        match self.of_call(&tool.tool_call_id) {
            Some(child) => update.model = child.model.or(update.model),
            None if tool.status.as_deref() == Some("completed")
                && update.status == TurnItemStatus::Running =>
            {
                update.status = TurnItemStatus::Completed;
            }
            None => {}
        }
        Some(update)
    }

    /// The transcript of child session `session` below Cursor's folders `dirs`.
    pub(crate) fn transcript(
        &self,
        dirs: &CursorDirs,
        launched: &Launched,
        session: &str,
        scrub: Scrub<'_>,
    ) -> Option<SubagentTranscript> {
        let agent = agent_id(session)?;
        let parent = self.parent_of(session)?;
        let parent = agent_id(&parent)?;
        let file = format!("{agent}.jsonl");
        // The project is the repository around the session's folder, or the folder itself.
        let workspaces = [launched.resolved.as_deref(), Some(launched.cwd.as_path())];
        let mut slugs: Vec<String> = Vec::new();
        for folder in workspaces.into_iter().flatten().flat_map(Path::ancestors) {
            if let Some(slug) = project_slug(folder)
                && !slugs.contains(&slug)
            {
                slugs.push(slug);
            }
        }
        [&dirs.data, &dirs.config].into_iter().find_map(|root| {
            slugs.iter().find_map(|slug| {
                let below = [
                    "projects",
                    slug.as_str(),
                    "agent-transcripts",
                    parent,
                    "subagents",
                    file.as_str(),
                ];
                let (bytes, cut) = read_below(root, &below)?;
                let mut transcript = parse_transcript(&bytes, scrub);
                transcript.truncated |= cut;
                Some(transcript)
            })
        })
    }
}

/// The agent of a session id: the id itself, or what stands before the run number of a later run.
fn agent_id(session: &str) -> Option<&str> {
    let agent = match session.split_once('.') {
        Some((agent, run)) if !run.is_empty() && run.bytes().all(|b| b.is_ascii_digit()) => agent,
        Some(_) => return None,
        None => session,
    };
    is_session_id(agent).then_some(agent)
}

/// The file at `root`/`names`, each folder opened inside the one before it, so that no name on the way
/// can lead elsewhere, also when it is swapped meanwhile. A link anywhere below `root` gives None.
#[cfg(unix)]
fn open_below(root: &Path, names: &[&str]) -> Option<fs::File> {
    use goat2_engine_api::tool_media::anchored;
    let (name, folders) = names.split_last()?;
    let mut dir = anchored::open_root(&root.canonicalize().ok()?).ok()?;
    for folder in folders {
        dir = anchored::open_dir_at(&dir, folder).ok()?;
    }
    anchored::open_file_at(&dir, name).ok()
}

/// Windows has no `openat`: each name is checked, then what was opened is compared with it.
#[cfg(not(unix))]
fn open_below(root: &Path, names: &[&str]) -> Option<fs::File> {
    let root = root.canonicalize().ok()?;
    let mut path = root.clone();
    let mut before = None;
    for (at, name) in names.iter().enumerate() {
        path.push(name);
        let meta = fs::symlink_metadata(&path).ok()?;
        let last = at + 1 == names.len();
        if goat2_engine_api::private_fs::is_link_or_reparse_point(&meta)
            || !(if last { meta.is_file() } else { meta.is_dir() })
        {
            return None;
        }
        before = Some(meta);
    }
    let file = fs::File::open(&path).ok()?;
    let same = crate::disposable::same_file(&before?, &file.metadata().ok()?);
    (same && path.canonicalize().ok()?.starts_with(&root)).then_some(file)
}

/// The newest [MAX_READ_BYTES] of the regular file at `root`/`names`, and whether older bytes were left
/// out.
fn read_below(root: &Path, names: &[&str]) -> Option<(Vec<u8>, bool)> {
    let mut file = open_below(root, names)?;
    let opened = file.metadata().ok()?;
    if !opened.is_file() {
        return None;
    }
    let cut = opened.len() > MAX_READ_BYTES;
    if cut {
        file.seek(SeekFrom::Start(opened.len() - MAX_READ_BYTES))
            .ok()?;
    }
    let mut bytes = Vec::new();
    file.take(MAX_READ_BYTES).read_to_end(&mut bytes).ok()?;
    if cut {
        // The first line is partial.
        let start = bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |p| p + 1);
        bytes.drain(..start);
    }
    Some((bytes, cut))
}

/// `text` redacted, scrubbed of the session's own secrets and then cut to [MAX_TEXT_CHARS] UTF-16 units,
/// in this order, so that no secret is cut in half and kept.
fn kept_text(raw: &str, scrub: Scrub<'_>) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let text = scrub(&goat2_secret_redaction::redact_text(raw));
    if text.encode_utf16().count() <= MAX_TEXT_CHARS {
        return Some(text);
    }
    let budget = MAX_TEXT_CHARS - TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
    let mut used = 0;
    let mut kept: String = text
        .chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= budget
        })
        .collect();
    kept.push_str(TOOL_OUTPUT_TRUNCATED_MARKER);
    Some(kept)
}

/// A tool's name when it is a plain one-line name without a secret in it.
fn tool_name(part: &Value, scrub: Scrub<'_>) -> Option<String> {
    let name = text(part, "name")?;
    (name.encode_utf16().count() <= MAX_NAME_CHARS
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        && goat2_secret_redaction::redact_text(name) == name
        && scrub(name) == name)
        .then(|| name.to_owned())
}

/// Read transcript lines. Tool input is never kept, only tool names; a line that is not a message is
/// skipped.
fn parse_transcript(bytes: &[u8], scrub: Scrub<'_>) -> SubagentTranscript {
    let mut transcript = SubagentTranscript::default();
    let (mut answer, mut last_text) = (None, None);
    for line in String::from_utf8_lossy(bytes).lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let mut step = TranscriptStep {
            kind: StepKind::Model,
            at: None,
            model: None,
            text: None,
            tools: Vec::new(),
            error: false,
        };
        if text(&message, "type") == Some("turn_ended") {
            let Some(error) = text(&message, "error") else {
                continue;
            };
            step.text = kept_text(error, scrub);
            step.error = true;
            transcript.steps.push(step);
            continue;
        }
        step.kind = match text(&message, "role") {
            Some("user") => StepKind::Input,
            Some("assistant") => StepKind::Model,
            _ => continue,
        };
        let content = message
            .pointer("/message/content")
            .and_then(Value::as_array);
        let mut texts = Vec::new();
        for part in content.into_iter().flatten() {
            match text(part, "type") {
                Some("text") => texts.extend(text(part, "text")),
                Some("tool_use") if step.tools.len() < MAX_TOOLS => {
                    step.tools.extend(tool_name(part, scrub));
                }
                _ => {}
            }
        }
        step.text = kept_text(&texts.join("\n\n"), scrub);
        if step.text.is_none() && step.tools.is_empty() {
            continue;
        }
        if step.kind == StepKind::Model && step.text.is_some() {
            last_text.clone_from(&step.text);
            if step.tools.is_empty() {
                answer.clone_from(&step.text);
            }
        }
        transcript.steps.push(step);
    }
    if transcript.steps.len() > MAX_STEPS {
        transcript.steps.drain(..transcript.steps.len() - MAX_STEPS);
        transcript.truncated = true;
    }
    transcript.final_response = answer.or(last_text);
    transcript
}

/// A title for a task without a description: its subagent type, as words. `cursor/task` writes a
/// custom type as `{custom: "<name>"}`.
fn type_title(input: &Value) -> Option<String> {
    let kind = input.get("subagentType")?;
    let name = kind
        .as_str()
        .or_else(|| kind.get("custom").and_then(Value::as_str))?
        .trim();
    if name.is_empty() || name == "unspecified" {
        return None;
    }
    let words = name.replace(['_', '-'], " ");
    let mut chars = words.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Cursor's task tool call as a subagent, or None for any other tool.
pub fn extract(tool: &ToolState) -> Option<SubagentUpdate> {
    let input = tool.raw_input.as_ref()?;
    if text(input, "_toolName") != Some("task") {
        return None;
    }
    let prompt = text(input, "prompt")?.to_owned();
    let output = tool.raw_output.as_ref();
    let error = output.and_then(|o| text(o, "error")).map(str::to_owned);
    let background = output.and_then(|o| o.get("isBackground")) == Some(&Value::Bool(true));
    let status = match tool.status.as_deref() {
        Some("failed") => TurnItemStatus::Failed,
        Some("completed") if error.is_some() => TurnItemStatus::Failed,
        Some("completed") if !background => TurnItemStatus::Completed,
        _ => TurnItemStatus::Running,
    };
    Some(SubagentUpdate {
        native_task_id: tool.tool_call_id.clone(),
        child_session_id: None,
        prompt,
        title: text(input, "description")
            .map(str::to_owned)
            .or_else(|| type_title(input)),
        model: text(input, "model").map(str::to_owned),
        status,
        result: error,
    })
}

/// cursor-agent's `subagent_spawned` / `subagent_state_update` (`params` is the whole
/// `session/update` params object).
pub fn session_event(params: &Value) -> Option<SubagentSessionEvent> {
    let update = params.get("update")?;
    let parent = text(params, "sessionId").map(str::to_owned);
    let child = text(update, "subagentSessionId")?.to_owned();
    match text(update, "sessionUpdate")? {
        "subagent_spawned" => Some(SubagentSessionEvent::Delegation {
            child_session_id: child,
            parent_session_id: parent,
            delegation_id: text(update.get("_meta")?.get("cursor")?, "toolCallId")?.to_owned(),
            prompt: text(update, "task").unwrap_or_default().to_owned(),
        }),
        "subagent_state_update" => {
            let (status, result) = match text(update, "state")? {
                "completed" => (TurnItemStatus::Completed, None),
                "failed" => (TurnItemStatus::Failed, None),
                "cancelled" => (TurnItemStatus::Cancelled, None),
                "disconnected" => (
                    TurnItemStatus::Interrupted,
                    Some("Cursor lost the subagent before it finished.".to_owned()),
                ),
                _ => return None,
            };
            Some(SubagentSessionEvent::State {
                child_session_id: child,
                parent_session_id: parent,
                status,
                result,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(status: &str, output: Option<Value>) -> ToolState {
        let mut tool = ToolState {
            tool_call_id: "task-1".into(),
            ..ToolState::default()
        };
        tool.merge(
            &json!({"toolCallId":"task-1", "title":"Task: Explore the repo", "kind":"other",
            "status":status, "rawInput":{"_toolName":"task", "prompt":"Find the entry point",
            "description":"Explore the repo", "subagentType":"explore"}}),
        );
        if let Some(output) = output {
            tool.merge(&json!({"toolCallId":"task-1", "rawOutput":output}));
        }
        tool
    }

    #[test]
    fn the_task_tool_call_is_a_subagent() {
        let running = extract(&task("in_progress", None)).unwrap();
        assert_eq!(running.native_task_id, "task-1");
        assert_eq!(running.prompt, "Find the entry point");
        assert_eq!(running.title.as_deref(), Some("Explore the repo"));
        assert_eq!(running.status, TurnItemStatus::Running);
        let done = extract(&task("completed", Some(json!({"durationMs":12})))).unwrap();
        assert_eq!(done.status, TurnItemStatus::Completed);
        let background = extract(&task("completed", Some(json!({"isBackground":true})))).unwrap();
        assert_eq!(background.status, TurnItemStatus::Running);
        let failed = extract(&task("completed", Some(json!({"error":"boom"})))).unwrap();
        assert_eq!(
            (failed.status, failed.result.as_deref()),
            (TurnItemStatus::Failed, Some("boom"))
        );
        let mut other = ToolState::default();
        other.merge(&json!({"toolCallId":"x", "title":"Task: x", "rawInput":{"command":"ls"}}));
        assert!(extract(&other).is_none());
    }

    #[test]
    fn a_task_without_a_description_is_named_after_its_type() {
        let named = |kind: Value, description: &str| {
            let mut tool = ToolState::default();
            tool.merge(
                &json!({"toolCallId":"t","rawInput":{"_toolName":"task","prompt":"p",
                "description":description,"subagentType":kind,"model":"composer-2"}}),
            );
            let update = extract(&tool).unwrap();
            assert_eq!(update.model.as_deref(), Some("composer-2"));
            update.title
        };
        assert_eq!(
            named(json!("computer_use"), "").as_deref(),
            Some("Computer use")
        );
        assert_eq!(
            named(json!({"custom":"code-reviewer"}), "").as_deref(),
            Some("Code reviewer")
        );
        assert_eq!(named(json!("explore"), "Look").as_deref(), Some("Look"));
        assert_eq!(named(json!("unspecified"), ""), None);
    }

    #[test]
    fn a_background_run_waits_only_for_an_announced_child() {
        let children = Children::default();
        let tool = task("completed", Some(json!({"isBackground":true})));
        assert_eq!(
            children.extract(&tool).unwrap().status,
            TurnItemStatus::Completed
        );
        children.observe(
            &json!({"sessionId":"root","update":{"sessionUpdate":"subagent_spawned",
            "subagentSessionId":"agent-1","_meta":{"cursor":{"toolCallId":"task-1","model":"m"}}}}),
        );
        let update = children.extract(&tool).unwrap();
        assert_eq!(update.status, TurnItemStatus::Running);
        assert_eq!(update.model.as_deref(), Some("m"));
    }

    #[test]
    fn transcripts_are_bounded_and_keep_no_tool_input() {
        let same = |text: &str| text.to_owned();
        let line =
            |role: &str, part: Value| json!({"role":role,"message":{"content":[part]}}).to_string();
        let long = "x".repeat(MAX_TEXT_CHARS + 5);
        let mut lines = vec![line("user", json!({"type":"text","text":"old"})); MAX_STEPS];
        lines.push(line("assistant", json!({"type":"text","text":long})));
        lines.push(line(
            "assistant",
            json!({"type":"tool_use","name":"Shell","input":{"command":"INPUT"}}),
        ));
        lines.push(json!({"type":"turn_ended","status":"error","error":"it broke"}).to_string());
        let transcript = parse_transcript(lines.join("\n").as_bytes(), &same);
        assert!(transcript.truncated);
        assert_eq!(transcript.steps.len(), MAX_STEPS);
        let answer = transcript.final_response.as_deref().unwrap();
        assert_eq!(answer.encode_utf16().count(), MAX_TEXT_CHARS);
        assert!(!format!("{transcript:?}").contains("INPUT"));
        let last = transcript.steps.last().unwrap();
        assert_eq!((last.text.as_deref(), last.error), (Some("it broke"), true));
    }

    #[test]
    fn only_a_uuid_with_a_run_number_names_an_agent() {
        const ID: &str = "0b9a7a3e-52f7-4c55-8a53-0d6a5a1c2f77";
        assert_eq!(agent_id(ID), Some(ID));
        assert_eq!(agent_id(&format!("{ID}.12")), Some(ID));
        for id in [
            "agent-1".to_owned(),
            format!("{ID}."),
            format!("{ID}./../x"),
            format!("{ID}.1.2"),
        ] {
            assert_eq!(agent_id(&id), None, "{id}");
        }
    }

    #[test]
    fn spawned_and_state_frames_bind_and_finish_the_child() {
        let spawned = json!({"sessionId":"root", "update":{"sessionUpdate":"subagent_spawned",
            "subagentSessionId":"agent-1", "name":"explore", "task":"Find the entry point",
            "capabilities":{}, "_meta":{"cursor":{"toolCallId":"task-1", "agentId":"agent-1"}}}});
        assert_eq!(
            session_event(&spawned),
            Some(SubagentSessionEvent::Delegation {
                child_session_id: "agent-1".into(),
                parent_session_id: Some("root".into()),
                delegation_id: "task-1".into(),
                prompt: "Find the entry point".into(),
            })
        );
        for (state, status) in [
            ("completed", TurnItemStatus::Completed),
            ("failed", TurnItemStatus::Failed),
            ("cancelled", TurnItemStatus::Cancelled),
            ("disconnected", TurnItemStatus::Interrupted),
        ] {
            let frame = json!({"sessionId":"root", "update":{"sessionUpdate":"subagent_state_update",
                "subagentSessionId":"agent-1", "state":state, "_meta":{"cursor":{"toolCallId":"task-1"}}}});
            let Some(SubagentSessionEvent::State {
                child_session_id,
                status: got,
                ..
            }) = session_event(&frame)
            else {
                panic!("{state}")
            };
            assert_eq!(
                (child_session_id.as_str(), got),
                ("agent-1", status),
                "{state}"
            );
        }
        assert!(
            session_event(
                &json!({"update":{"sessionUpdate":"subagent_spawned", "subagentSessionId":"a"}})
            )
            .is_none()
        );
        assert!(
            session_event(&json!({"update":{"sessionUpdate":"agent_message_chunk"}})).is_none()
        );
    }
}
