//! Read Antigravity worker state and the parent's reports from the managed profile.

use super::child_discovery::{MAX_INBOX_FILES, MAX_INBOX_MESSAGE_BYTES};
use super::{is_uuid, open_record_no_follow};
use serde_json::Value;
use std::io::Read;
use std::path::Path;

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
