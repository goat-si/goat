//! Disk-based discovery of Antigravity native subagent descriptors and child transcript
//! background-task tracking.
//!
//! When an Antigravity ACP server completes `invoke_subagent` without echoing `conversationId` in
//! `rawOutput` or `content` (and without forwarding child tool updates in `yolo` / `FullAccess`
//! mode), the runtime still records each spawned child under
//! `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/<child>.json`. This
//! module resolves unbound subagents cleanly and symlink-safely without binding stale descriptors
//! from earlier turns, and detects when a child's `DONE` planner response is only a pause waiting
//! for one of its own background `run_command` tasks.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use super::{
    MAX_DESCRIPTOR_BYTES, MAX_SUBAGENT_DESCRIPTORS, is_uuid, open_record_no_follow, transcript_path,
};
use crate::flavor::UnboundSubagent;

/// Maximum bytes read from the head of a child's `transcript.jsonl` to disambiguate duplicate
/// roles by comparing the initial task prompt.
const PROMPT_PEEK_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone)]
struct DescriptorEntry {
    child_id: String,
    role: String,
    alive: bool,
    spawn_step: u64,
    modified_ns: u128,
}

fn read_descriptors(profile: &Path, parent: &str) -> Vec<DescriptorEntry> {
    if profile.as_os_str().is_empty() || !is_uuid(parent) {
        return Vec::new();
    }
    let folder = profile
        .join("antigravity-acp")
        .join("brain")
        .join(parent.to_ascii_lowercase())
        .join(".system_generated")
        .join("subagents");
    let (Ok(resolved_dir), Ok(root)) = (folder.canonicalize(), profile.canonicalize()) else {
        return Vec::new();
    };
    if !resolved_dir.starts_with(&root) || !resolved_dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&resolved_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten().take(MAX_SUBAGENT_DESCRIPTORS) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(file) = open_record_no_follow(&path) else {
            continue;
        };
        let modified_ns = file
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let mut bytes = Vec::new();
        if file
            .take(MAX_DESCRIPTOR_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > MAX_DESCRIPTOR_BYTES
        {
            continue;
        }
        let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let Some(conv_id) = map
            .get("conversationId")
            .or_else(|| map.get("conversation_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| is_uuid(id))
        else {
            continue;
        };
        let role = map
            .get("subagentDescriptor")
            .or_else(|| map.get("subagent_descriptor"))
            .and_then(|d| d.get("role"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let alive = map
            .get("state")
            .and_then(Value::as_str)
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("SUBAGENT_STATE_ALIVE"));
        let spawn_step = map
            .get("spawnStepIndex")
            .or_else(|| map.get("spawn_step_index"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        out.push(DescriptorEntry {
            child_id: conv_id.to_ascii_lowercase(),
            role,
            alive,
            spawn_step,
            modified_ns,
        });
    }
    out.sort_by(|a, b| {
        (a.spawn_step, a.modified_ns, a.child_id.as_str()).cmp(&(
            b.spawn_step,
            b.modified_ns,
            b.child_id.as_str(),
        ))
    });
    out
}

/// All valid child UUIDs currently present under
/// `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/*.json`.
pub fn list_subagent_sessions(profile: &Path, parent: &str) -> HashSet<String> {
    read_descriptors(profile, parent)
        .into_iter()
        .map(|entry| entry.child_id)
        .collect()
}

fn first_prompt_matches(profile: &Path, child: &str, target_prompt: &str) -> bool {
    let needle = target_prompt
        .trim()
        .strip_prefix("[Earlier output truncated]")
        .map_or(target_prompt.trim(), str::trim);
    if needle.is_empty() {
        return false;
    }
    let Some(path) = transcript_path(profile, child) else {
        return false;
    };
    let Some(file) = open_record_no_follow(&path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(PROMPT_PEEK_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let Ok(Value::Object(step)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let step_type = step.get("type").and_then(Value::as_str);
        if matches!(step_type, Some("USER_INPUT" | "SYSTEM_MESSAGE"))
            && let Some(content) = step.get("content").and_then(Value::as_str)
        {
            if step_type == Some("USER_INPUT") {
                return content.trim() == needle || content.contains(needle);
            }
            if content.contains(needle) {
                return true;
            }
        }
    }
    false
}

/// Match unbound running subagents (in launch order) against unclaimed descriptors on disk,
/// ignoring every child id in `excluded`.
pub fn resolve_subagent_children(
    profile: &Path,
    parent: &str,
    unbound: &[UnboundSubagent],
    excluded: &HashSet<String>,
) -> Vec<(String, String)> {
    if unbound.is_empty() {
        return Vec::new();
    }
    let candidates: Vec<DescriptorEntry> = read_descriptors(profile, parent)
        .into_iter()
        .filter(|entry| {
            !entry.role.is_empty()
                && !excluded
                    .iter()
                    .any(|ex| ex.eq_ignore_ascii_case(&entry.child_id))
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut claimed: HashSet<String> = HashSet::new();
    let mut resolved = Vec::new();
    for req in unbound {
        let target_role = req.role.trim();
        if target_role.is_empty() {
            continue;
        }
        let matching: Vec<&DescriptorEntry> = candidates
            .iter()
            .filter(|entry| {
                !claimed.contains(&entry.child_id) && entry.role.eq_ignore_ascii_case(target_role)
            })
            .collect();
        let chosen = match matching.as_slice() {
            [] => None,
            [only] => Some(*only),
            many => {
                let target_prompt = req.prompt.trim();
                let by_prompt = (!target_prompt.is_empty()).then(|| {
                    many.iter()
                        .copied()
                        .find(|entry| first_prompt_matches(profile, &entry.child_id, target_prompt))
                });
                by_prompt
                    .flatten()
                    .or_else(|| many.iter().copied().find(|entry| entry.alive))
                    .or_else(|| many.first().copied())
            }
        };
        if let Some(entry) = chosen {
            claimed.insert(entry.child_id.clone());
            resolved.push((req.native_task_id.clone(), entry.child_id.clone()));
        }
    }
    resolved
}

fn strip_optional_json_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed)
}

fn background_task_id_from_generic(content: &str) -> Option<&str> {
    let marker = "background task with task id:";
    let at = content.find(marker)?;
    let rest = content[at + marker.len()..].trim_start();
    let token = rest.split_whitespace().next()?;
    let cleaned = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';'));
    (!cleaned.is_empty()).then_some(cleaned)
}

fn ended_task_ids_from_system_message(content: &str) -> Vec<&str> {
    let mut ended = Vec::new();
    let needle = "Task id \"";
    let mut rest = content;
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos + needle.len()..];
        let Some(end_quote) = after.find('"') else {
            break;
        };
        let task_id = &after[..end_quote];
        let tail = after[end_quote + 1..].trim_start();
        if !task_id.is_empty()
            && (tail.starts_with("finished")
                || tail.starts_with("was canceled")
                || tail.starts_with("failed"))
        {
            ended.push(task_id);
        }
        rest = &after[end_quote + 1..];
    }
    ended
}

/// True when the child transcript tail contains an active background `run_command` task started
/// after any prior `send_message` report that has not yet finished, failed, or been killed.
///
/// Antigravity subagents pause with a `PLANNER_RESPONSE` (`status: "DONE"`, `tool_calls: []`)
/// while waiting for their own background command to emit a `<SYSTEM_MESSAGE> Task id "..."
/// finished` notification; treating that pause as idle would prematurely complete a working child.
pub(super) fn has_open_background_task(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let mut open: HashSet<String> = HashSet::new();
    for line in text.lines() {
        let Ok(Value::Object(step)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let step_type = step.get("type").and_then(Value::as_str);
        let status = step.get("status").and_then(Value::as_str);
        let content = step
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match step_type {
            Some("GENERIC") if status == Some("RUNNING") => {
                if let Some(id) = background_task_id_from_generic(content) {
                    open.insert(id.to_owned());
                }
            }
            Some("SYSTEM_MESSAGE") => {
                for id in ended_task_ids_from_system_message(content) {
                    open.remove(id);
                }
            }
            Some("PLANNER_RESPONSE") => {
                if let Some(calls) = step.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let name = call.get("name").and_then(Value::as_str);
                        if name == Some("send_message") {
                            // Once the child reports back to its caller, earlier unawaited
                            // background tasks no longer hold it in a waiting pause.
                            open.clear();
                        } else if name == Some("manage_task")
                            && let Some(args) = call.get("args").and_then(Value::as_object)
                            && let Some(action) = args.get("Action").and_then(Value::as_str)
                            && strip_optional_json_quotes(action).eq_ignore_ascii_case("kill")
                            && let Some(task_id) = args.get("TaskId").and_then(Value::as_str)
                        {
                            open.remove(strip_optional_json_quotes(task_id));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    !open.is_empty()
}
