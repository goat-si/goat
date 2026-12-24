//! The tools listed to engines and the core signatures; moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// The `_meta` keys MCP clients read as "load this tool's schema up front" instead of deferring it
/// behind their tool search: one key per client family, each `true`. A client ignores keys it does
/// not know, so every eager tool carries all of them.
pub(super) const ALWAYS_LOAD_META_KEYS: [&str; 2] =
    ["anthropic/alwaysLoad", "antigravity/alwaysLoad"];

/// The `_meta` of an eager tool: every [ALWAYS_LOAD_META_KEYS] key set to `true`.
pub(super) fn always_load_meta() -> rmcp::model::MetaObject {
    rmcp::model::MetaObject(
        ALWAYS_LOAD_META_KEYS
            .iter()
            .map(|key| ((*key).to_owned(), serde_json::Value::Bool(true)))
            .collect(),
    )
}

/// The tools `tools/list` shows for `listing` (GOAT 1 apps/server/src/mcp/toolListing.ts:59-88 at
/// 98ff572b9c2), before the gated `screen` and `code_mode` tiers the caller appends. `Core` lists
/// the entries whose registry listing is `core`; `Full` adds every untiered entry `available`
/// accepts, in registry order. GOAT 2's registry has no `goat_eval` entry, so `CoreEval` lists what
/// `Core` does. Only core entries carry the always-load marker; every tool stays callable by name.
pub(super) fn listed_tools(
    entries: &[Value],
    listing: goat2_contracts::AgentToolListing,
    available: impl Fn(&Value) -> bool,
) -> Vec<Tool> {
    let full = listing == goat2_contracts::AgentToolListing::Full;
    entries
        .iter()
        .filter(|e| match e.get("listing") {
            Some(tier) => tier == "core",
            None => full && available(e),
        })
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
            if e["listing"] == "core" {
                tool.meta = Some(always_load_meta());
            }
            tool
        })
        .collect()
}
/// Paths whose signatures goat_call's description lists as "Common paths" on every session:
/// the orchestration core plus the paths the resident rules name (media.* in the `- Images` rule). Paths used in one narrow flow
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
    "media.generate_image",
    "media.edit_image",
];

/// The optional arguments a common path shows when its first three are not the ones a first call
/// needs. Every other argument is behind "..." and in goat_describe.
pub(super) const PINNED_OPTIONALS: &[(&str, &[&str])] = &[
    (
        "thread.launch",
        &[
            "host",
            "projectId",
            "modelSelection",
            "runtimeMode",
            "workspaceStrategy",
            "message",
        ],
    ),
    ("host.status", &["host", "placement", "compact"]),
    ("provider.list", &["search", "host", "allHosts", "compact"]),
    (
        "media.generate_image",
        &["provider", "transparentBackground", "outputPath"],
    ),
    (
        "media.edit_image",
        &["provider", "transparentBackground", "outputPath"],
    ),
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
        .map(|e| {
            let pinned = PINNED_OPTIONALS
                .iter()
                .find(|(path, _)| e["path"] == *path)
                .map(|(_, keys)| *keys);
            compact_signature(e, 3, pinned)
        })
        .collect()
}
