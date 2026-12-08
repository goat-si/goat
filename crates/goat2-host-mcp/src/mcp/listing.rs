//! The tools listed to engines and the core signatures; moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

pub(super) fn listed_tools(entries: &[Value]) -> Vec<Tool> {
    entries
        .iter()
        .filter(|e| e["listing"] == "core")
        .map(|e| {
            let mut tool = Tool::new(
                e["name"].as_str().unwrap_or("").to_owned(),
                if e["path"] == "surface.call" {
                    format!(
                        "{}\nCommon paths: {}",
                        e["description"].as_str().unwrap_or(""),
                        core_signatures(entries).join(" ")
                    )
                } else {
                    e["description"].as_str().unwrap_or("").to_owned()
                },
                e["inputSchema"].as_object().cloned().unwrap_or_default(),
            );
            tool.meta = Some(rmcp::model::MetaObject(
                json!({"anthropic/alwaysLoad": true})
                    .as_object()
                    .unwrap()
                    .clone(),
            ));
            tool
        })
        .collect()
}
/// Paths whose signatures goat_call's description lists as "Common paths" on every session:
/// the orchestration core plus the paths the resident rules name. Paths used in one narrow flow
/// (review_findings.record, ssh.thread_launch, computer_use.request) are named by that flow's
/// brief or skill and found with goat_describe.
pub(super) const CORE_SIGNATURE_PATHS: &[&str] = &[
    "thread.read",
    "thread.send",
    "thread.status",
    "thread.list",
    "thread.search",
    "thread.wait",
    "thread.launch",
    "thread.interrupt",
    "thread.report_result",
    "task.create",
    "task.read",
    "task.cancel",
    "origin.report",
    "pull_request.link",
    "pull_request.list",
    "host.status",
    "provider.list",
    "schedule.create",
    "decision.request",
    "handoff.create",
];

pub(super) fn core_signatures(entries: &[Value]) -> Vec<String> {
    let selected: Vec<&Value> = CORE_SIGNATURE_PATHS
        .iter()
        .filter_map(|path| entries.iter().find(|e| e["path"] == *path))
        .collect();
    let full: Vec<String> = selected.iter().map(|e| signature(e)).collect();
    let full_len = "\nCommon paths: ".encode_utf16().count()
        + full.iter().map(|s| s.encode_utf16().count()).sum::<usize>()
        + full.len().saturating_sub(1);
    if full_len <= 1500 {
        return full;
    }
    selected
        .into_iter()
        .map(|e| compact_signature(e, 3))
        .collect()
}
