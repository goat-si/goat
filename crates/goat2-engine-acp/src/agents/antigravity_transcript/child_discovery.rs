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

use std::collections::{HashMap, HashSet};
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
    Readable(Vec<InboxLaunch>),
    /// Launch evidence names a different parent or child. Never use role fallback here.
    Foreign,
    /// Inbox could not be trusted (unreadable/oversized/too many files): uniqueness unproven.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InboxLaunch {
    id: String,
    swarm: bool,
    prompt: Option<String>,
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
        .take(MAX_SUBAGENT_DESCRIPTORS * 16)
        .filter_map(|entry| descriptor_stem_uuid(&entry.path()))
        .collect()
}

/// Read descriptor files under `subagents/`. Returns `(entries, had_unreadable)` so callers know
/// if an incomplete, oversized, or unreadable sibling descriptor exists (preventing unsafe
/// uniqueness guesses, matching v1 `AntigravityChildWork.ts:604-609`).
fn read_descriptors(
    profile: &Path,
    parent: &str,
    excluded: &HashSet<String>,
) -> (Vec<DescriptorEntry>, bool) {
    let Some(resolved_dir) = subagents_dir(profile, parent) else {
        return (Vec::new(), false);
    };
    let Ok(entries) = std::fs::read_dir(&resolved_dir) else {
        return (Vec::new(), true);
    };
    let mut out = Vec::new();
    let mut had_unreadable = false;
    let mut entry_count = 0usize;
    for entry in entries {
        entry_count += 1;
        if entry_count > MAX_SUBAGENT_DESCRIPTORS {
            return (Vec::new(), true);
        }
        let Ok(entry) = entry else {
            had_unreadable = true;
            continue;
        };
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
        // Filename-to-conversationId check (v1 AntigravityChildWork.ts:628-634): require a
        // matching string `conversationId` / `conversation_id`; reject missing, non-string, or
        // mismatched values as unreadable.
        let valid_conv_id = map
            .get("conversationId")
            .or_else(|| map.get("conversation_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|conv_id| conv_id.eq_ignore_ascii_case(&stem_id));
        if !valid_conv_id {
            had_unreadable = true;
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

/// The parent roster is authoritative about a worker still being on duty. A
/// PLANNER_RESPONSE can finish a single step of that work (GOAT 1
/// AntigravityChildWork.ts:859-891 and AntigravitySwarmWork.ts:154-170).
pub(crate) enum SwarmState {
    Killed,
    Working,
    Parked,
}

fn read_object(path: &Path) -> Option<Value> {
    let mut bytes = Vec::new();
    open_record_no_follow(path)?
        .take(MAX_INBOX_MESSAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_INBOX_MESSAGE_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn swarm_state(profile: &Path, parent: &str, child: &str) -> Option<SwarmState> {
    if profile.as_os_str().is_empty() || !is_uuid(parent) || !is_uuid(child) {
        return None;
    }
    let root = profile.canonicalize().ok()?;
    let generated = root
        .join("antigravity-acp/brain")
        .join(parent.to_ascii_lowercase())
        .join(".system_generated");
    let roster = generated.join("swarm").canonicalize().ok()?;
    if !roster.starts_with(&root) {
        return None;
    }
    let path = roster.join("members.json");
    if matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return None;
    }
    // A partial roster write is not an idle signal.
    let Some(record) = read_object(&path) else {
        return Some(SwarmState::Working);
    };
    let members = record.get("members")?.as_object()?;
    let member = members.values().find(|m| {
        m["role"] != "coordinator"
            && m["conversation_id"]
                .as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(child))
    })?;
    if member["desired_state"] == "KILLED" || member["phase"] == "KILLED" {
        return Some(SwarmState::Killed);
    }
    if matches!(member["wake_mode"].as_str(), Some("mentions" | "anything"))
        || reported_to_parent(&root, &generated, parent, child)
    {
        return Some(SwarmState::Parked);
    }
    Some(SwarmState::Working)
}

fn reported_to_parent(root: &Path, generated: &Path, parent: &str, child: &str) -> bool {
    let Ok(dir) = generated.join("messages").canonicalize() else {
        return false;
    };
    if !dir.starts_with(root) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.take(MAX_INBOX_FILES).flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") || entry.file_name() == "read.json" {
            continue;
        }
        let Some(msg) = read_object(&path) else {
            continue;
        };
        if msg.get("recipient").is_some_and(|id| {
            !id.as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(parent))
        }) {
            continue;
        }
        let sender = match msg["sender"].as_str() {
            Some("system") => msg
                .get("sourceMetadata")
                .or_else(|| msg.get("source_metadata"))
                .and_then(|meta| {
                    meta.get("conversationId")
                        .or_else(|| meta.get("conversation_id"))
                })
                .and_then(Value::as_str),
            other => other,
        };
        if sender.is_some_and(|id| id.eq_ignore_ascii_case(child)) {
            return true;
        }
    }
    false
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
    for entry in entries {
        let Ok(entry) = entry else {
            return InboxScan::Unreadable;
        };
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
        let Some(tool) = msg
            .get("sourceMetadata")
            .or_else(|| msg.get("source_metadata"))
            .and_then(|sm| sm.get("tool"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        let conv_matches = match tool
            .get("conversationId")
            .or_else(|| tool.get("conversation_id"))
        {
            None | Some(Value::Null) => true,
            Some(Value::String(c)) => c.trim().eq_ignore_ascii_case(parent),
            Some(_) => false,
        };
        let Some(call) = tool
            .get("toolCall")
            .or_else(|| tool.get("tool_call"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        let swarm = match call.get("name").and_then(Value::as_str).map(str::trim) {
            Some("swarm") => true,
            Some("invoke_subagent" | "start_subagent") => false,
            _ => continue,
        };
        if !sender_matches
            || !conv_matches
            || msg
                .get("recipient")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.trim().eq_ignore_ascii_case(child))
        {
            return InboxScan::Foreign;
        }
        if let Some(id) = call
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            let launch = InboxLaunch {
                id: id.to_owned(),
                swarm,
                // The initial task can live only in this parent-authored launch.
                prompt: msg
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|p| !p.is_empty() && p.len() <= PROMPT_PEEK_BYTES as usize)
                    .map(str::to_owned),
            };
            if !launch_ids.contains(&launch) {
                launch_ids.push(launch);
            }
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

/// v1 AntigravitySwarmWork.ts:66-70. Compare a whole worker label so worker 1 cannot
/// take worker 10's transcript. The optional role suffix belongs to the launch title only.
fn batch_role_matches(request: &UnboundSubagent, descriptor: &str) -> bool {
    if request.role.eq_ignore_ascii_case(descriptor) && !descriptor.is_empty() {
        return true;
    }
    let Some(name) = descriptor
        .strip_prefix("Swarm Worker (")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return false;
    };
    let label = request
        .role
        .split_once(" (")
        .map_or(request.role.as_str(), |(name, _)| name);
    label
        .strip_prefix('@')
        .is_some_and(|worker| worker.eq_ignore_ascii_case(name.trim().trim_start_matches('@')))
}

/// The number is synthetic for unnamed swarm workers. The optional role suffix is real.
fn unnamed_worker(request: &UnboundSubagent) -> Option<(usize, &str)> {
    if !request.batch.as_ref()?.swarm {
        return None;
    }
    let label = request.role.strip_prefix("Swarm worker ")?;
    let (number, role) = label.split_once(' ').unwrap_or((label, ""));
    Some((number.parse().ok()?, role))
}

/// Match unbound running subagents against unclaimed descriptors on disk, ignoring every child id
/// in `excluded`.
///
/// Matching priority (fail-closed on ambiguity or incomplete scans):
/// - If any unexcluded sibling descriptor or inbox cannot be read cleanly (or directory exceeds
///   [MAX_SUBAGENT_DESCRIPTORS]), return empty so partial/oversized state never guesses.
/// 1. Exact child inbox launch id, plus worker identity for a shared launch id, with
///    bidirectional uniqueness or a complete set of interchangeable unnamed swarm workers
///    (v1 `AntigravityChildWork.ts:657-710`).
/// 2. Role/prompt fallback (only for candidates whose inbox declares no launch id):
///    - If only one remaining unbound request and one unclaimed fallback candidate carry that
///      role, bind only if the candidate's transcript prompt (when present) does not contradict
///      the request's prompt.
///    - Otherwise require strict bidirectional uniqueness on exact role + exact full prompt
///      (order-independent: duplicate identical requests never bind a lone flushed child).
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
    if had_unreadable_desc || candidates.is_empty() {
        return Vec::new();
    }

    // Cache inbox scans once per pass (O(candidates), never O(unbound * candidates)).
    let mut inbox_cache: HashMap<String, InboxScan> = HashMap::with_capacity(candidates.len());
    for entry in &candidates {
        let scan = scan_child_inbox_launch_ids(profile, parent, &entry.child_id);
        if matches!(scan, InboxScan::Unreadable) {
            return Vec::new();
        }
        // Two filename spellings of the same UUID cannot count as two siblings.
        if inbox_cache.insert(entry.child_id.clone(), scan).is_some() {
            return Vec::new();
        }
    }

    let mut prompt_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut claimed: HashSet<String> = HashSet::new();
    let mut resolved = Vec::new();

    // Pass 1: exact launch `toolCall.id` match via child inbox (bidirectional uniqueness).
    let mut match_groups = HashMap::<Vec<usize>, Vec<usize>>::new();
    let mut candidate_degree = vec![0; candidates.len()];
    let mut inbox_evidence = HashSet::new();
    for (req_idx, req) in unbound.iter().enumerate() {
        let mut matches = Vec::new();
        let mut conflicting = false;
        let unnamed = unnamed_worker(req).is_some();
        let call_id = req
            .batch
            .as_ref()
            .map_or(&req.native_task_id, |b| &b.tool_call_id);
        for (cand_idx, entry) in candidates.iter().enumerate() {
            let Some(InboxScan::Readable(launches)) = inbox_cache.get(&entry.child_id) else {
                continue;
            };
            let Some(launch) = launches.iter().find(|launch| &launch.id == call_id) else {
                continue;
            };
            inbox_evidence.insert(req_idx);
            if launches.len() != 1 {
                conflicting = true;
                continue;
            }
            if let Some(batch) = &req.batch {
                if launch.swarm != batch.swarm {
                    continue;
                }
                // An unnamed swarm can get runtime-generated labels. Legacy Subagents can
                // reuse a role. In either case only an exact prompt may distinguish siblings.
                let role_matches = batch_role_matches(req, &entry.role);
                if !role_matches && !unnamed {
                    continue;
                }
                if !role_matches || !batch.swarm {
                    let prompt = prompt_cache
                        .entry(entry.child_id.clone())
                        .or_insert_with(|| {
                            read_initial_prompt(profile, &entry.child_id)
                                .or_else(|| launch.prompt.clone())
                        });
                    if !prompt
                        .as_deref()
                        .map_or(role_matches, |p| exact_prompt_equals(p, &req.prompt))
                    {
                        continue;
                    }
                }
            }
            matches.push(cand_idx);
            candidate_degree[cand_idx] += 1;
        }
        if !matches.is_empty() && !conflicting {
            match_groups.entry(matches).or_default().push(req_idx);
        }
    }
    // Group requests with exactly the same candidates. A group can only claim all of its
    // children together, and no other request may have an edge into it.
    let mut groups: Vec<_> = match_groups.into_iter().collect();
    groups.sort_unstable_by_key(|(_, requests)| requests[0]);
    for (mut children, mut requests) in groups {
        if requests.len() != children.len()
            || children
                .iter()
                .any(|&c| candidate_degree[c] != requests.len())
        {
            continue;
        }
        if requests.len() > 1 {
            let first = &unbound[requests[0]];
            let Some((_, role)) = unnamed_worker(first) else {
                continue;
            };
            // Only the synthetic ordinal may differ. A truncated tail or a role match alone
            // cannot establish interchangeability, even with the right number of inboxes.
            let mut numbers = HashSet::new();
            if requests.iter().any(|&r| {
                let req = &unbound[r];
                req.batch != first.batch
                    || req.prompt != first.prompt
                    || !unnamed_worker(req)
                        .is_some_and(|(n, suffix)| suffix == role && numbers.insert(n))
            }) || children.iter().any(|&c| {
                prompt_cache
                    .get(&candidates[c].child_id)
                    .and_then(Option::as_deref)
                    != Some(first.prompt.trim())
            }) {
                continue;
            }
            requests.sort_by_key(|&r| unnamed_worker(&unbound[r]).map(|(n, _)| n));
            children.sort_by_key(|&c| (candidates[c].spawn_step, &candidates[c].child_id));
        }
        for (r, c) in requests.into_iter().zip(children) {
            let child_id = candidates[c].child_id.clone();
            claimed.insert(child_id.clone());
            resolved.push((unbound[r].native_task_id.clone(), child_id));
        }
    }

    // Pass 2: fail-closed role/exact-prompt fallback for runtimes/fixtures without inbox files.
    // Exclude any request that had inbox launch evidence (resolved OR conflicting) so an ambiguous
    // inbox match never falls through to role matching against a third descriptor.
    let remaining_unbound: Vec<&UnboundSubagent> = unbound
        .iter()
        .enumerate()
        .filter(|(idx, req)| {
            !inbox_evidence.contains(idx) && !req.batch.as_ref().is_some_and(|b| b.swarm)
        })
        .map(|(_, req)| req)
        .collect();
    if remaining_unbound.is_empty() {
        return resolved;
    }
    // Only candidates that declared NO inbox launch toolCall.id are eligible for fallback.
    let fallback_candidates: Vec<&DescriptorEntry> = candidates
        .iter()
        .filter(|entry| {
            !claimed.contains(&entry.child_id)
                && matches!(
                    inbox_cache.get(&entry.child_id),
                    Some(InboxScan::Readable(ids)) if ids.is_empty()
                )
        })
        .collect();
    if fallback_candidates.is_empty() {
        return resolved;
    }

    let mut role_req_counts: HashMap<String, usize> = HashMap::new();
    for req in &remaining_unbound {
        let r = req.role.trim().to_ascii_lowercase();
        if !r.is_empty() {
            *role_req_counts.entry(r).or_insert(0) += 1;
        }
    }
    let mut role_cand_counts: HashMap<String, usize> = HashMap::new();
    for entry in &fallback_candidates {
        let r = entry.role.trim().to_ascii_lowercase();
        if !r.is_empty() {
            *role_cand_counts.entry(r).or_insert(0) += 1;
        }
    }

    let mut prompt_pairs: Vec<(usize, usize)> = Vec::new();
    let mut matched_reqs: HashSet<usize> = HashSet::new();
    for (req_idx, req) in remaining_unbound.iter().enumerate() {
        let target_role = req.role.trim();
        if target_role.is_empty() {
            continue;
        }
        let role_key = target_role.to_ascii_lowercase();
        let req_count = role_req_counts.get(&role_key).copied().unwrap_or(0);
        let cand_count = role_cand_counts.get(&role_key).copied().unwrap_or(0);
        let target_prompt = req.prompt.trim();

        if req_count == 1 && cand_count == 1 {
            if let Some(entry) = fallback_candidates
                .iter()
                .find(|entry| entry.role.eq_ignore_ascii_case(target_role))
            {
                let recorded = prompt_cache
                    .entry(entry.child_id.clone())
                    .or_insert_with(|| read_initial_prompt(profile, &entry.child_id));
                // Reject contradictory prompt evidence even when only one same-role candidate
                // currently exists on disk.
                let contradicts = !target_prompt.is_empty()
                    && recorded
                        .as_deref()
                        .is_some_and(|p| !exact_prompt_equals(p, target_prompt));
                if !contradicts {
                    claimed.insert(entry.child_id.clone());
                    matched_reqs.insert(req_idx);
                    resolved.push((req.native_task_id.clone(), entry.child_id.clone()));
                }
            }
            continue;
        }

        if target_prompt.is_empty() {
            continue;
        }
        for (cand_idx, entry) in fallback_candidates.iter().enumerate() {
            if claimed.contains(&entry.child_id) || !entry.role.eq_ignore_ascii_case(target_role) {
                continue;
            }
            let recorded = prompt_cache
                .entry(entry.child_id.clone())
                .or_insert_with(|| read_initial_prompt(profile, &entry.child_id));
            if recorded
                .as_deref()
                .is_some_and(|p| exact_prompt_equals(p, target_prompt))
            {
                prompt_pairs.push((req_idx, cand_idx));
            }
        }
    }

    // Bind exact-prompt matches only when unique in BOTH directions (never order-dependent).
    let mut prompt_req_deg: HashMap<usize, usize> = HashMap::new();
    let mut prompt_cand_deg: HashMap<usize, usize> = HashMap::new();
    for &(r, c) in &prompt_pairs {
        *prompt_req_deg.entry(r).or_insert(0) += 1;
        *prompt_cand_deg.entry(c).or_insert(0) += 1;
    }
    for (r, c) in prompt_pairs {
        if !matched_reqs.contains(&r)
            && prompt_req_deg.get(&r) == Some(&1)
            && prompt_cand_deg.get(&c) == Some(&1)
        {
            let child_id = fallback_candidates[c].child_id.clone();
            if claimed.insert(child_id.clone()) {
                resolved.push((remaining_unbound[r].native_task_id.clone(), child_id));
            }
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
    /// Any other tool call.
    Other,
}

#[derive(Debug, Default)]
struct PendingBatch {
    expected: usize,
    succeeded: usize,
    failed: bool,
    actions: Vec<PendingToolAction>,
}

fn apply_confirmed_action(action: &PendingToolAction, open: &mut HashSet<String>) {
    match action {
        PendingToolAction::ReportToParent => open.clear(),
        PendingToolAction::KillTask(task_id) => {
            open.remove(task_id);
        }
        PendingToolAction::Other => {}
    }
}

fn tool_call_identity(map: &serde_json::Map<String, Value>) -> Option<String> {
    map.get("tool_call_id")
        .or_else(|| map.get("toolCallId"))
        .or_else(|| map.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// True when the child transcript contains an active background `run_command` task that has not
/// yet finished, been confirmed killed via `manage_task`, or been superseded by a confirmed
/// `send_message` report to `parent_session`.
///
/// Antigravity subagents pause with a `PLANNER_RESPONSE` (`status: "DONE"`, `tool_calls: []`)
/// while waiting for their own background command to emit a `<SYSTEM_MESSAGE> Task id "..."
/// finished` notification; treating that pause as idle would prematurely complete a working child.
///
/// Confirmation correlates `GENERIC` steps by tool-call identity when present, and otherwise
/// confirms a batch's report/kill actions only when every tool call in that `PLANNER_RESPONSE`
/// batch completes `DONE` without errors (avoiding positional FIFO misattribution).
pub(super) fn has_open_background_task(bytes: &[u8], parent_session: &str) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let mut open: HashSet<String> = HashSet::new();
    let mut id_actions: HashMap<String, PendingToolAction> = HashMap::new();
    let mut batch: Option<PendingBatch> = None;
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
                if status == Some("RUNNING") {
                    if let Some(id) = background_task_id_from_generic(content) {
                        open.insert(id.to_owned());
                    }
                    if let Some(gid) = tool_call_identity(&step) {
                        if id_actions.remove(&gid).is_some() {
                            batch = None;
                        }
                    } else if let Some(b) = batch.as_mut() {
                        b.failed = true;
                    }
                    continue;
                }
                if let Some(gid) = tool_call_identity(&step) {
                    // Explicit tool-call IDs never enter anonymous batch confirmation: an
                    // unrelated or stale `GENERIC/DONE` carrying a different ID must not satisfy
                    // a pending caller report.
                    if let Some(action) = id_actions.remove(&gid) {
                        batch = None;
                        if status == Some("DONE") && !has_error {
                            apply_confirmed_action(&action, &mut open);
                        }
                    }
                    continue;
                }
                if let Some(b) = batch.as_mut() {
                    if status == Some("DONE") && !has_error {
                        b.succeeded += 1;
                        if !b.failed && b.succeeded == b.expected {
                            for action in &b.actions {
                                apply_confirmed_action(action, &mut open);
                            }
                            batch = None;
                        }
                    } else {
                        b.failed = true;
                    }
                }
            }
            Some("SYSTEM_MESSAGE") => {
                for id in ended_task_ids_from_system_message(content) {
                    open.remove(id);
                }
            }
            Some("PLANNER_RESPONSE") => {
                id_actions.clear();
                batch = None;
                if let Some(calls) = step.get("tool_calls").and_then(Value::as_array)
                    && !calls.is_empty()
                {
                    let mut actions = Vec::new();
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
                        if let Some(call_map) = call.as_object()
                            && let Some(call_id) = tool_call_identity(call_map)
                        {
                            id_actions.insert(call_id, action.clone());
                        }
                        if !matches!(action, PendingToolAction::Other) {
                            actions.push(action);
                        }
                    }
                    if !actions.is_empty() {
                        batch = Some(PendingBatch {
                            expected: calls.len(),
                            succeeded: 0,
                            failed: false,
                            actions,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    !open.is_empty()
}
