//! Disk-based discovery of Antigravity native subagent descriptors and child transcript
//! background-task tracking.
//!
//! When an Antigravity ACP server completes `invoke_subagent` without echoing `conversationId` in
//! `rawOutput` or `content` (and without forwarding child tool updates in `yolo` / `FullAccess`
//! mode), the runtime still records each spawned child under
//! `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/<child>.json` and places
//! the launching `invoke_subagent` / `swarm` tool call id in the child's inbox under
//! `<profile>/antigravity-acp/brain/<child>/.system_generated/messages/*.json` (v1
//! `AntigravityChildWork.ts:606-665`).
//!
//! This module resolves unbound subagents cleanly and symlink-safely without binding stale or
//! ambiguous descriptors, and detects when a child's `DONE` planner response is only a pause
//! waiting for one of its own background `run_command` tasks.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use super::{
    MAX_DESCRIPTOR_BYTES, MAX_SUBAGENT_DESCRIPTORS, is_uuid, names_an_error, open_record_no_follow,
    transcript_path,
};
use crate::flavor::UnboundSubagent;

/// Maximum message files inspected inside one child's `.system_generated/messages/` inbox.
const MAX_INBOX_FILES: usize = 128;
/// Maximum bytes read from a single inbox message JSON file.
const MAX_INBOX_MESSAGE_BYTES: u64 = 512 * 1024;
/// Maximum bytes read from the head of a child's `transcript.jsonl` when checking exact prompts.
const PROMPT_PEEK_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone)]
struct DescriptorEntry {
    child_id: String,
    role: String,
    spawn_step: u64,
    modified_ns: u128,
}

#[derive(Debug, Clone)]
enum InboxScan {
    /// Inbox directory was readable; contains all parent launch `toolCall.id` values found.
    Readable(Vec<String>),
    /// Inbox could not be trusted (unreadable/oversized/too many files): uniqueness unproven.
    Unreadable,
}

fn subagents_dir(profile: &Path, parent: &str) -> Option<std::path::PathBuf> {
    if profile.as_os_str().is_empty() || !is_uuid(parent) {
        return None;
    }
    let folder = profile
        .join("antigravity-acp")
        .join("brain")
        .join(parent.to_ascii_lowercase())
        .join(".system_generated")
        .join("subagents");
    let (Ok(resolved_dir), Ok(root)) = (folder.canonicalize(), profile.canonicalize()) else {
        return None;
    };
    (resolved_dir.starts_with(&root) && resolved_dir.is_dir()).then_some(resolved_dir)
}

fn descriptor_stem_uuid(path: &Path) -> Option<String> {
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return None;
    }
    let stem = path.file_stem().and_then(|s| s.to_str())?.trim();
    is_uuid(stem).then(|| stem.to_ascii_lowercase())
}

/// All `<uuid>.json` child ids currently present in
/// `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/`.
///
/// Matches by filename stem (without requiring the JSON body to have flushed yet) so a pre-turn
/// descriptor caught mid-write can never be skipped at turn start and later re-appear as "new".
pub fn list_subagent_sessions(profile: &Path, parent: &str) -> HashSet<String> {
    let Some(resolved_dir) = subagents_dir(profile, parent) else {
        return HashSet::new();
    };
    let Ok(entries) = std::fs::read_dir(&resolved_dir) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .take(MAX_SUBAGENT_DESCRIPTORS)
        .filter_map(|entry| descriptor_stem_uuid(&entry.path()))
        .collect()
}

/// Read descriptor files under `subagents/`. Returns `(entries, had_unreadable)` so callers know
/// if an incomplete/unreadable sibling descriptor exists (preventing unsafe uniqueness guesses).
fn read_descriptors(
    profile: &Path,
    parent: &str,
    excluded: &HashSet<String>,
) -> (Vec<DescriptorEntry>, bool) {
    let Some(resolved_dir) = subagents_dir(profile, parent) else {
        return (Vec::new(), false);
    };
    let Ok(entries) = std::fs::read_dir(&resolved_dir) else {
        return (Vec::new(), false);
    };
    let mut out = Vec::new();
    let mut had_unreadable = false;
    for entry in entries.flatten().take(MAX_SUBAGENT_DESCRIPTORS) {
        let path = entry.path();
        let Some(stem_id) = descriptor_stem_uuid(&path) else {
            continue;
        };
        if excluded.iter().any(|ex| ex.eq_ignore_ascii_case(&stem_id)) {
            continue;
        }
        let Some(file) = open_record_no_follow(&path) else {
            had_unreadable = true;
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
            had_unreadable = true;
            continue;
        }
        let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) else {
            had_unreadable = true;
            continue;
        };
        // Filename-to-conversationId check (v1 AntigravityChildWork.ts:628-634).
        if let Some(conv_id) = map
            .get("conversationId")
            .or_else(|| map.get("conversation_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            && !conv_id.eq_ignore_ascii_case(&stem_id)
        {
            continue;
        }
        let role = map
            .get("subagentDescriptor")
            .or_else(|| map.get("subagent_descriptor"))
            .and_then(|d| d.get("role"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let spawn_step = map
            .get("spawnStepIndex")
            .or_else(|| map.get("spawn_step_index"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        out.push(DescriptorEntry {
            child_id: stem_id,
            role,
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
    (out, had_unreadable)
}

/// Read `<profile>/antigravity-acp/brain/<child>/.system_generated/messages/*.json` (excluding
/// `read.json`) and extract launch toolCall ids whose sender and source conversation match
/// `parent` and whose tool name is `invoke_subagent`, `start_subagent`, or `swarm` (v1
/// `AntigravityChildWork.ts:569-618`).
fn scan_child_inbox_launch_ids(profile: &Path, parent: &str, child: &str) -> InboxScan {
    if profile.as_os_str().is_empty() || !is_uuid(parent) || !is_uuid(child) {
        return InboxScan::Readable(Vec::new());
    }
    let dir = profile
        .join("antigravity-acp")
        .join("brain")
        .join(child.to_ascii_lowercase())
        .join(".system_generated")
        .join("messages");
    let Ok(root) = profile.canonicalize() else {
        return InboxScan::Unreadable;
    };
    let resolved_dir = match dir.canonicalize() {
        Ok(resolved) if resolved.starts_with(&root) && resolved.is_dir() => resolved,
        Ok(_) => return InboxScan::Unreadable,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return InboxScan::Readable(Vec::new());
        }
        Err(_) => return InboxScan::Unreadable,
    };
    let Ok(entries) = std::fs::read_dir(&resolved_dir) else {
        return InboxScan::Unreadable;
    };
    let mut launch_ids = Vec::new();
    let mut count = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".json") || name == "read.json" {
            continue;
        }
        count += 1;
        if count > MAX_INBOX_FILES {
            return InboxScan::Unreadable;
        }
        let Some(file) = open_record_no_follow(&path) else {
            return InboxScan::Unreadable;
        };
        let mut bytes = Vec::new();
        if file
            .take(MAX_INBOX_MESSAGE_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > MAX_INBOX_MESSAGE_BYTES
        {
            return InboxScan::Unreadable;
        }
        let Ok(Value::Object(msg)) = serde_json::from_slice::<Value>(&bytes) else {
            return InboxScan::Unreadable;
        };
        let sender_matches = msg
            .get("sender")
            .and_then(Value::as_str)
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(parent));
        if !sender_matches {
            continue;
        }
        let Some(tool) = msg
            .get("sourceMetadata")
            .or_else(|| msg.get("source_metadata"))
            .and_then(|sm| sm.get("tool"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        let conv_matches = tool
            .get("conversationId")
            .or_else(|| tool.get("conversation_id"))
            .and_then(Value::as_str)
            .is_none_or(|c| c.trim().eq_ignore_ascii_case(parent));
        if !conv_matches {
            continue;
        }
        let Some(call) = tool
            .get("toolCall")
            .or_else(|| tool.get("tool_call"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        let is_launch = call
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| matches!(n.trim(), "invoke_subagent" | "start_subagent" | "swarm"));
        if !is_launch {
            continue;
        }
        if let Some(id) = call
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            launch_ids.push(id.to_owned());
        }
    }
    InboxScan::Readable(launch_ids)
}

/// Extract the exact initial task prompt from the head of a child's `transcript.jsonl`, supporting
/// both `USER_INPUT` and Antigravity's `<SYSTEM_MESSAGE> ... content=<prompt>\n</SYSTEM_MESSAGE>`
/// wrapper.
fn read_initial_prompt(profile: &Path, child: &str) -> Option<String> {
    let path = transcript_path(profile, child)?;
    let file = open_record_no_follow(&path)?;
    let mut bytes = Vec::new();
    file.take(PROMPT_PEEK_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let Ok(Value::Object(step)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let step_type = step.get("type").and_then(Value::as_str);
        let Some(content) = step.get("content").and_then(Value::as_str) else {
            continue;
        };
        match step_type {
            Some("USER_INPUT") => {
                let trimmed = content.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
            Some("SYSTEM_MESSAGE") => {
                if let Some(extracted) = extract_system_message_prompt(content) {
                    return Some(extracted.to_owned());
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_system_message_prompt(content: &str) -> Option<&str> {
    let start = content.find("content=")?;
    let rest = &content[start + "content=".len()..];
    let body = rest
        .split_once("</SYSTEM_MESSAGE>")
        .map_or(rest, |(head, _)| head)
        .trim();
    (!body.is_empty()).then_some(body)
}

fn exact_prompt_equals(recorded: &str, requested: &str) -> bool {
    let recorded = recorded.trim();
    let requested = requested.trim();
    if recorded.is_empty() || requested.is_empty() {
        return false;
    }
    if recorded == requested {
        return true;
    }
    // `antigravity_protocol::bound_text` prefixes long prompts with `[Earlier output truncated]\n\n`
    // and keeps the exact tail.
    if let Some(tail) = requested.strip_prefix("[Earlier output truncated]") {
        let tail = tail.trim();
        return !tail.is_empty() && recorded.ends_with(tail);
    }
    false
}

/// Match unbound running subagents against unclaimed descriptors on disk, ignoring every child id
/// in `excluded`.
///
/// Matching priority (fail-closed on ambiguity):
/// 1. Exact child inbox launch `sourceMetadata.tool.toolCall.id == native_task_id` (requires
///    all sibling inboxes to be readable and a unique match, matching v1 `AntigravityChildWork.ts`).
/// 2. Role fallback (only when inbox launch metadata is absent on the matched candidates):
///    - If only one unbound request carries that role AND only one unclaimed candidate carries
///      that role AND no sibling descriptor was unreadable, bind it.
///    - If multiple unbound requests or multiple candidates share that role, bind ONLY when an
///      exact full-prompt match uniquely pairs the request and candidate (never loose substring
///      or ALIVE/order guesses).
pub fn resolve_subagent_children(
    profile: &Path,
    parent: &str,
    unbound: &[UnboundSubagent],
    excluded: &HashSet<String>,
) -> Vec<(String, String)> {
    if unbound.is_empty() {
        return Vec::new();
    }
    let (candidates, had_unreadable_desc) = read_descriptors(profile, parent, excluded);
    if candidates.is_empty() {
        return Vec::new();
    }

    // Cache inbox scans once per pass (O(candidates), never O(unbound * candidates)).
    let mut inbox_cache: HashMap<String, InboxScan> = HashMap::with_capacity(candidates.len());
    let mut any_unreadable_inbox = false;
    for entry in &candidates {
        let scan = scan_child_inbox_launch_ids(profile, parent, &entry.child_id);
        if matches!(scan, InboxScan::Unreadable) {
            any_unreadable_inbox = true;
        }
        inbox_cache.insert(entry.child_id.clone(), scan);
    }

    let mut prompt_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut claimed: HashSet<String> = HashSet::new();
    let mut resolved = Vec::new();

    // Pass 1: exact launch `toolCall.id` match via child inbox.
    if !any_unreadable_inbox {
        for req in unbound {
            let matches: Vec<&DescriptorEntry> = candidates
                .iter()
                .filter(|entry| {
                    !claimed.contains(&entry.child_id)
                        && matches!(
                            inbox_cache.get(&entry.child_id),
                            Some(InboxScan::Readable(ids)) if ids.iter().any(|id| id == &req.native_task_id)
                        )
                })
                .collect();
            if matches.len() == 1 {
                let child_id = matches[0].child_id.clone();
                claimed.insert(child_id.clone());
                resolved.push((req.native_task_id.clone(), child_id));
            }
        }
    }

    // Pass 2: fail-closed role/exact-prompt fallback for runtimes/fixtures without inbox files.
    let remaining_unbound: Vec<&UnboundSubagent> = unbound
        .iter()
        .filter(|req| !resolved.iter().any(|(id, _)| id == &req.native_task_id))
        .collect();
    if remaining_unbound.is_empty() {
        return resolved;
    }

    let mut role_counts: HashMap<String, usize> = HashMap::new();
    for req in &remaining_unbound {
        let r = req.role.trim().to_ascii_lowercase();
        if !r.is_empty() {
            *role_counts.entry(r).or_insert(0) += 1;
        }
    }

    for req in remaining_unbound {
        let target_role = req.role.trim();
        if target_role.is_empty() {
            continue;
        }
        let same_role_reqs = role_counts
            .get(&target_role.to_ascii_lowercase())
            .copied()
            .unwrap_or(0);
        // Only consider candidates that do NOT already declare a different launch toolCall.id in
        // their inbox.
        let matching: Vec<&DescriptorEntry> = candidates
            .iter()
            .filter(|entry| {
                if claimed.contains(&entry.child_id)
                    || !entry.role.eq_ignore_ascii_case(target_role)
                {
                    return false;
                }
                match inbox_cache.get(&entry.child_id) {
                    Some(InboxScan::Readable(ids)) => ids.is_empty(),
                    Some(InboxScan::Unreadable) | None => false,
                }
            })
            .collect();
        if matching.is_empty() {
            continue;
        }
        if same_role_reqs == 1 && matching.len() == 1 && !had_unreadable_desc {
            let child_id = matching[0].child_id.clone();
            claimed.insert(child_id.clone());
            resolved.push((req.native_task_id.clone(), child_id));
            continue;
        }
        // Duplicate role on either side (or an unreadable sibling descriptor): require an exact
        // unique full-prompt match; never fall back to ALIVE or creation order.
        let target_prompt = req.prompt.trim();
        if target_prompt.is_empty() {
            continue;
        }
        let prompt_matches: Vec<&DescriptorEntry> = matching
            .into_iter()
            .filter(|entry| {
                let recorded = prompt_cache
                    .entry(entry.child_id.clone())
                    .or_insert_with(|| read_initial_prompt(profile, &entry.child_id));
                recorded
                    .as_deref()
                    .is_some_and(|p| exact_prompt_equals(p, target_prompt))
            })
            .collect();
        if prompt_matches.len() == 1 {
            let child_id = prompt_matches[0].child_id.clone();
            claimed.insert(child_id.clone());
            resolved.push((req.native_task_id.clone(), child_id));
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

fn recipient_matches_parent(args: &serde_json::Map<String, Value>, parent_session: &str) -> bool {
    let parent = parent_session.trim();
    if parent.is_empty() {
        return false;
    }
    [
        "Recipient",
        "recipient",
        "Recipients",
        "recipients",
        "recipient_id",
    ]
    .into_iter()
    .filter_map(|key| args.get(key))
    .any(|val| match val {
        Value::String(raw) => {
            let cleaned = strip_optional_json_quotes(raw);
            if cleaned.eq_ignore_ascii_case(parent) {
                return true;
            }
            // Stringified JSON array in transcript args (e.g. `["<parent>"]`).
            serde_json::from_str::<Vec<String>>(raw)
                .ok()
                .is_some_and(|ids| ids.iter().any(|id| id.trim().eq_ignore_ascii_case(parent)))
        }
        Value::Array(items) => items.iter().any(|item| {
            item.as_str()
                .is_some_and(|s| strip_optional_json_quotes(s).eq_ignore_ascii_case(parent))
        }),
        _ => false,
    })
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

#[derive(Debug, Clone)]
enum PendingToolAction {
    /// `send_message` targeting `parent_session`; clears open tasks only on confirmed `DONE`.
    ReportToParent,
    /// `manage_task` `kill` for `task_id`; removes `task_id` only on confirmed `DONE`.
    KillTask(String),
    /// Any other tool call; consumes its corresponding `GENERIC` slot in FIFO order.
    Other,
}

/// True when the child transcript contains an active background `run_command` task that has not
/// yet finished, been confirmed killed via `manage_task`, or been superseded by a confirmed
/// `send_message` report to `parent_session`.
///
/// Antigravity subagents pause with a `PLANNER_RESPONSE` (`status: "DONE"`, `tool_calls: []`)
/// while waiting for their own background command to emit a `<SYSTEM_MESSAGE> Task id "..."
/// finished` notification; treating that pause as idle would prematurely complete a working child.
pub(super) fn has_open_background_task(bytes: &[u8], parent_session: &str) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let mut open: HashSet<String> = HashSet::new();
    let mut pending_tools: VecDeque<PendingToolAction> = VecDeque::new();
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
        let has_error = status == Some("ERROR")
            || status == Some("CANCELED")
            || step.get("error").is_some_and(names_an_error);
        match step_type {
            Some("GENERIC") => {
                let action = pending_tools.pop_front();
                if status == Some("RUNNING") {
                    if let Some(id) = background_task_id_from_generic(content) {
                        open.insert(id.to_owned());
                    }
                } else if status == Some("DONE") && !has_error {
                    match action {
                        Some(PendingToolAction::ReportToParent) => {
                            open.clear();
                        }
                        Some(PendingToolAction::KillTask(task_id)) => {
                            open.remove(&task_id);
                        }
                        Some(PendingToolAction::Other) | None => {}
                    }
                }
            }
            Some("SYSTEM_MESSAGE") => {
                for id in ended_task_ids_from_system_message(content) {
                    open.remove(id);
                }
            }
            Some("PLANNER_RESPONSE") => {
                // Any leftover pending actions from a previous planner turn no longer correspond
                // to subsequent GENERIC steps.
                pending_tools.clear();
                if let Some(calls) = step.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let name = call.get("name").and_then(Value::as_str);
                        let args = call.get("args").and_then(Value::as_object);
                        let action = if name == Some("send_message")
                            && args.is_some_and(|a| recipient_matches_parent(a, parent_session))
                        {
                            PendingToolAction::ReportToParent
                        } else if name == Some("manage_task")
                            && let Some(args) = args
                            && let Some(act) = args
                                .get("Action")
                                .or_else(|| args.get("action"))
                                .and_then(Value::as_str)
                            && strip_optional_json_quotes(act).eq_ignore_ascii_case("kill")
                            && let Some(task_id) = args
                                .get("TaskId")
                                .or_else(|| args.get("taskId"))
                                .or_else(|| args.get("task_id"))
                                .and_then(Value::as_str)
                        {
                            let cleaned = strip_optional_json_quotes(task_id);
                            if cleaned.is_empty() {
                                PendingToolAction::Other
                            } else {
                                PendingToolAction::KillTask(cleaned.to_owned())
                            }
                        } else {
                            PendingToolAction::Other
                        };
                        pending_tools.push_back(action);
                    }
                }
            }
            _ => {}
        }
    }
    !open.is_empty()
}
