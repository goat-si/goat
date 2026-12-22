//! Tool schemas and `memory_edit` patch parsing for the sandboxed Agentic Dreaming MCP server.

use rmcp::model::Tool;
use serde_json::{Map, Value, json};

use super::super::{MemoryMoveToHistory, MemoryPatchRequest, MemoryTextEdit};

pub(super) fn build_dream_mcp_tool_definitions() -> Vec<Tool> {
    let list_schema = json!({
        "type": "object",
        "properties": {
            "prefix": {
                "type": "string",
                "description": "Optional directory prefix filter (e.g. 'entities/' or 'playbooks/')."
            }
        },
        "additionalProperties": false
    });
    let read_schema = json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Relative markdown path inside the memory root (e.g. 'USER.md', 'MEMORY.md', 'entities/goat.md')."
            }
        },
        "required": ["path"],
        "additionalProperties": false
    });
    let search_schema = json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "Keyword or phrase to search across existing memory pages."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": 12,
                "description": "Maximum number of matching pages to return (default 8)."
            }
        },
        "required": ["query"],
        "additionalProperties": false
    });
    let edit_schema = json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Relative target memory page path (USER.md, MEMORY.md, or <category>/<slug>.md or <category>/<slug>/part-<n>.md)."
            },
            "content": {
                "type": "string",
                "description": "Full updated markdown content. Ideal for brand-new pages, heavy compaction/diet of bloated pages (collapsing verbose bullets into dense evergreen facts), condensing oversized L1 (USER.md / MEMORY.md), or emptying a redundant part-<n>.md page so it retires. Mutually exclusive with append_current, edits, move_to_history, and remove_lines."
            },
            "append_current": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Bullet lines to append into ## Current (or before ## History in L1 files), automatically skipping already-present bullets."
            },
            "edits": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "old_text": { "type": "string", "description": "Exact unique substring to replace (can span multiple verbose bullets to collapse them into 1-2 crisp bullets)." },
                        "new_text": { "type": "string", "description": "Replacement text (may be shorter/compressed or empty to delete)." }
                    },
                    "required": ["old_text", "new_text"],
                    "additionalProperties": false
                },
                "description": "Sequential exact unique search-and-replace patches for updating or compressing existing blocks."
            },
            "remove_lines": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Exact unique non-pinned active lines/bullets outside ## History to delete directly (completed one-off tasks, transient status logs, redundant duplicates). Refuses pinned lines (<!-- dream:pin --> / [pinned]) and ambiguous duplicates."
            },
            "move_to_history": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "old_text": { "type": "string", "description": "Exact unique active bullet/line outside ## History representing a genuinely significant superseded decision or preference." },
                        "history_entry": { "type": "string", "description": "Optional dated bullet to append into ## History (defaults to old_text)." },
                        "replacement": { "type": "string", "description": "Optional replacement bullet to keep in ## Current instead of deleting old_text." }
                    },
                    "required": ["old_text"],
                    "additionalProperties": false
                },
                "description": "Atomically move a genuinely important superseded ## Current fact into ## History (use remove_lines instead for ephemeral noise or completed one-off tasks). Active pages keep the newest 10 ## History entries and automatically offload older ones to .archive/."
            },
            "summary": {
                "type": "string",
                "description": "Optional one-line summary of what changed (added, compressed, pruned)."
            }
        },
        "required": ["path"],
        "additionalProperties": false
    });

    let to_obj =
        |val: Value| -> Map<String, Value> { val.as_object().cloned().unwrap_or_default() };

    vec![
        Tool::new(
            "memory_list",
            "List existing markdown pages in the user's memory tree with byte sizes.",
            to_obj(list_schema),
        ),
        Tool::new(
            "memory_read",
            "Read the current content (including staged edits from this run) of a memory page.",
            to_obj(read_schema),
        ),
        Tool::new(
            "memory_search",
            "Search existing memory pages for matching lines and return paths with snippets.",
            to_obj(search_schema),
        ),
        Tool::new(
            "memory_edit",
            "Stage a validated update to a memory page. Supports direct fearless pruning (`remove_lines`), targeted compression (`edits`), selective supersession (`move_to_history`), additive bullets (`append_current`), or full `content` rewrite for heavy diet/compaction of bloated pages and L1 files. Every run pins pre-images in .history/ for 1-click revert and automatically archives ## History overflow (>10 entries) to .archive/. Strictly enforces secrets/PII refusal, forget tombstones, L1 char budgets, and <!-- dream:pin --> / pinned preservation.",
            to_obj(edit_schema),
        ),
    ]
}

pub(super) fn parse_memory_patch_args(
    args: &Map<String, Value>,
) -> Result<MemoryPatchRequest, String> {
    let append_current: Vec<String> = match args.get("append_current") {
        None => Vec::new(),
        Some(v) => {
            serde_json::from_value(v.clone()).map_err(|e| format!("invalid append_current: {e}"))?
        }
    };
    let edits: Vec<MemoryTextEdit> = match args.get("edits") {
        None => Vec::new(),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("invalid edits: {e}"))?,
    };
    let move_to_history: Vec<MemoryMoveToHistory> = match args.get("move_to_history") {
        None => Vec::new(),
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|e| format!("invalid move_to_history: {e}"))?,
    };
    let remove_lines: Vec<String> = match args.get("remove_lines") {
        None => Vec::new(),
        Some(v) => {
            serde_json::from_value(v.clone()).map_err(|e| format!("invalid remove_lines: {e}"))?
        }
    };
    Ok(MemoryPatchRequest {
        append_current,
        edits,
        move_to_history,
        remove_lines,
    })
}
