//! ACP session updates as GOAT turn items.
//!
//! v1: `packages/provider-acp/src/server/runtimeModel.ts` (tool call state, merge, kind to item type
//! `canonicalItemTypeFromAcpToolKind` :800-818, command extraction), `toolProjection.ts`
//! (exit codes, paths, web search), `assistantSegments.ts` (an assistant segment closes when a tool
//! starts), `unfinishedStop.ts`. GOAT 2 stores finished items only, so a tool is written once it
//! completes or fails, or when the turn ends with it open.
//!
//! Running tool rows (P3-R): v1 `emitTool` (adapter.ts:2474-2843 @916b5ccc1b2) sends a
//! `turn_item.updated` (:2819, :2841) for a tool call first seen pending, in progress or without
//! a status, with status pending or running (`toolStatus`, subagentToolProjection.ts:74-89; the
//! GOAT 2 contract shows both as running), at the ordinal `resolveItemOrdinal`
//! (adapter.ts:1115-1122) fixes at first sight. GOAT 2 sends that row once, live only, as
//! [EngineEvent::ItemStarted](goat2_engine_api::EngineEvent::ItemStarted) with the item id and
//! ordinal the finished tool keeps, so its
//! [EngineEvent::ItemCompleted](goat2_engine_api::EngineEvent::ItemCompleted) supersedes it in
//! place. v1 resends the running row when its
//! status, title or visible output changes (toolPersistence.ts:7-25); GOAT 2 does not (output
//! streams separately, and the host keeps the one started item until the completion replaces it).

use serde_json::{Map, Value, json};

use crate::policy::{ChangedPaths, changed_paths_of_tool_call, merge_changed_paths};

pub(crate) use goat2_engine_api::{now_ms, parse_rfc3339_ms, rfc3339_ms};

mod body;
mod diff;
mod echo_guard;
mod plain_call;
mod projector;
mod reply_parts;
mod segments;
#[cfg(test)]
mod tests;
mod tool_text;

pub use body::{inline_result_images, started_tool_body, tool_body, workspace_read_image};
pub use diff::FILE_CHANGE_PATCH_MAX_BYTES;
pub(crate) use diff::build_unified_hunks;
pub(crate) use plain_call::is_plain_driver;
pub(crate) use projector::image_row;
pub use projector::{TurnProjector, content_text, unfinished_stop_message, user_message_text};
pub(crate) use reply_parts::{ReplyPart, reply_parts};
pub(crate) use tool_text::text_from_unknown;
pub use tool_text::{
    TOOL_OUTPUT_READ_MAX_BYTES, command_exit_code, final_output_text, tool_command,
    tool_output_text, tool_path, value_text_within,
};

/// v1 `ToolLifecycleItemType` from `canonicalItemTypeFromAcpToolKind` (runtimeModel.ts:800-818).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolItemType {
    DynamicTool,
    CommandExecution,
    FileChange,
    WebSearch,
}

pub fn item_type_for_kind(kind: Option<&str>) -> ToolItemType {
    match kind {
        Some("execute") => ToolItemType::CommandExecution,
        Some("edit" | "delete" | "move") => ToolItemType::FileChange,
        Some("search" | "fetch") => ToolItemType::WebSearch,
        _ => ToolItemType::DynamicTool,
    }
}

/// Merged state of one tool call (v1 `AcpToolCallState` + `mergeToolCallState`).
#[derive(Debug, Clone, Default)]
pub struct ToolState {
    pub tool_call_id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub raw_input: Option<Value>,
    pub raw_output: Option<Value>,
    pub content: Option<Value>,
    pub locations: Option<Value>,
    pub meta: Option<Value>,
    pub name: Option<String>,
    /// Once identified, later partial updates cannot change a screen call into another kind.
    pub is_screen: bool,
    /// Once identified, later partial updates cannot lose Universal Code Mode (`goat_run`) identity.
    pub is_code_run: bool,
    /// A GOAT dispatcher (`goat_call`) whose target did not resolve
    /// ([goat2_contracts::is_unresolved_goat_call]). Latched like [Self::is_screen] and handled
    /// as fail closed as a screen call (redacted, never an ordinary approval), but named honestly.
    pub is_unresolved_goat_call: bool,
    /// Nothing in this call says that it is GOAT's ([plain_call]).
    pub is_plain: bool,
    /// Validated single-line cell `title` from `rawInput` (before bounding/redaction).
    pub cell_title: Option<String>,
    pub started_ms: i64,
    /// v1 `AcpToolCallState.changedPaths` (runtimeModel.ts:56-61): every path any update of this
    /// call named, or unknown; None when none did. It only grows (`locations` is what the latest
    /// update says).
    pub changed_paths: Option<ChangedPaths>,
    /// The driver put output into `content` itself (a background completion or hydration, v1
    /// setToolOutputText, toolOutputText.ts:113-131 @916b5ccc1b2), so that text is the final
    /// output even when `rawOutput` holds the start acknowledgement.
    pub output_put: bool,
}

impl ToolState {
    /// Merge one `tool_call` / `tool_call_update` payload. ACP v2 clears a field set to null.
    pub fn merge(&mut self, update: &Value) {
        fn set_str(slot: &mut Option<String>, update: &Value, key: &str) {
            match update.get(key) {
                Some(Value::Null) => *slot = None,
                Some(Value::String(s)) if !s.trim().is_empty() => *slot = Some(s.trim().to_owned()),
                _ => {}
            }
        }
        fn set_value(slot: &mut Option<Value>, update: &Value, key: &str) {
            match update.get(key) {
                Some(Value::Null) => *slot = None,
                Some(value) => *slot = Some(value.clone()),
                None => {}
            }
        }
        set_str(&mut self.title, update, "title");
        set_str(&mut self.kind, update, "kind");
        set_str(&mut self.status, update, "status");
        set_str(&mut self.name, update, "name");
        set_value(&mut self.raw_input, update, "rawInput");
        set_value(&mut self.raw_output, update, "rawOutput");
        set_value(&mut self.content, update, "content");
        set_value(&mut self.locations, update, "locations");
        match update.get("_meta") {
            Some(Value::Null) => self.meta = None,
            Some(Value::Object(incoming)) => {
                let preserved_auto_review = self
                    .meta
                    .as_ref()
                    .and_then(|existing| existing.pointer("/antigravity/autoReview"))
                    .cloned();
                let mut merged = incoming.clone();
                let incoming_sets_auto_review = incoming
                    .get("antigravity")
                    .and_then(Value::as_object)
                    .is_some_and(|agy| agy.contains_key("autoReview"))
                    || incoming.get("antigravity").is_some_and(Value::is_null);
                if let Some(auto_review) = preserved_auto_review
                    && !incoming_sets_auto_review
                {
                    let agy = merged
                        .entry("antigravity".to_owned())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Some(agy_map) = agy.as_object_mut() {
                        agy_map.insert("autoReview".into(), auto_review);
                    }
                }
                self.meta = Some(Value::Object(merged));
            }
            Some(value) => self.meta = Some(value.clone()),
            None => {}
        }
        let is_non_mcp_kind = crate::approval_identity::is_non_mcp_tool_kind(self.kind.as_deref());
        let has_goat_server = self
            .raw_input
            .as_ref()
            .and_then(Value::as_object)
            .is_some_and(|o| {
                o.get("server").and_then(Value::as_str) == Some("goat")
                    || o.get("ServerName").and_then(Value::as_str) == Some("goat")
            });
        let has_pure_shell_input = self
            .raw_input
            .as_ref()
            .is_some_and(goat2_contracts::is_pure_shell_command_input);
        let input_for_classify = self.raw_input.as_ref().unwrap_or(&Value::Null);
        let name_is_code_run = self.name.as_deref().is_some_and(|n| {
            (!is_non_mcp_kind
                || has_goat_server
                || crate::approval_identity::is_qualified_goat_tool_name(n))
                && goat2_contracts::is_code_run_tool_call(Some(n), input_for_classify)
        });
        let title_is_code_run = !has_pure_shell_input
            && self.title.as_deref().is_some_and(|t| {
                (!is_non_mcp_kind
                    || has_goat_server
                    || crate::approval_identity::is_qualified_goat_tool_name(t))
                    && goat2_contracts::is_code_run_tool_call(Some(t), input_for_classify)
            });
        let proxy_input_is_code_run = self
            .raw_input
            .as_ref()
            .is_some_and(|input| goat2_contracts::is_code_run_tool_call(None, input));
        self.is_code_run |= name_is_code_run || title_is_code_run || proxy_input_is_code_run;
        // Without input, only a direct canonical screen tool token is conclusive (and bare
        // unqualified titles on non-MCP kinds wait for rawInput so two-step shell updates never
        // latch `is_screen`). With input, structured `name` and MCP proxy fields always classify
        // fail-closed, while genuine pure native shell commands do not inherit screen identity
        // from display `title` text.
        if let Some(input) = self.raw_input.as_ref() {
            let mut screen_candidates: Vec<Option<&str>> = vec![self.name.as_deref(), None];
            if !name_is_code_run
                && let Some(title) = self.title.as_deref()
                && !crate::approval_identity::suppress_title_screen_fallback(
                    self.kind.as_deref(),
                    title,
                    Some(input),
                )
            {
                screen_candidates.push(Some(title));
            }
            for name in screen_candidates {
                if goat2_contracts::is_unresolved_goat_call(name, input) {
                    self.is_unresolved_goat_call = true;
                } else if goat2_contracts::is_screen_tool_call(name, input) {
                    self.is_screen = true;
                }
            }
            if (self.is_screen || self.is_code_run) && self.cell_title.is_none() {
                self.cell_title = goat2_contracts::extract_safe_cell_title(input);
            }
        } else {
            let direct_screen = self
                .name
                .as_deref()
                .is_some_and(goat2_contracts::is_direct_screen_tool_name)
                || (!name_is_code_run
                    && self.title.as_deref().is_some_and(|t| {
                        !crate::approval_identity::suppress_title_screen_fallback(
                            self.kind.as_deref(),
                            t,
                            None,
                        ) && goat2_contracts::is_direct_screen_tool_name(t)
                    }));
            self.is_screen |= direct_screen;
        }
        // Also classify normalized `acp-mcp-call` fallback calls (e.g. `acp-mcp-call screen.run`,
        // `acp-mcp-call code.run`, or nested `surface.call`) so `TurnProjector`, `tool_body`, and
        // `subagents.rs` handle cell calls accurately even without a permission prompt.
        if let Some(call) = crate::mcp_tool::fallback_mcp_call(self) {
            let fallback_code_run =
                goat2_contracts::is_code_run_tool_call(Some(&call.tool_name()), &call.arguments);
            let fallback_unresolved =
                goat2_contracts::is_unresolved_goat_call(Some(&call.tool_name()), &call.arguments);
            let fallback_screen = !fallback_unresolved
                && goat2_contracts::is_screen_tool_call(Some(&call.tool_name()), &call.arguments);
            self.is_code_run |= fallback_code_run;
            self.is_screen |= fallback_screen;
            self.is_unresolved_goat_call |= fallback_unresolved;
            if (fallback_code_run || fallback_screen) && self.cell_title.is_none() {
                self.cell_title = goat2_contracts::extract_safe_cell_title(&call.arguments);
            }
        }
        // v1 runtimeModel.ts:932,982 (final review finding 2): auto-accept reads all of them.
        self.changed_paths = merge_changed_paths(
            self.changed_paths.take(),
            changed_paths_of_tool_call(update),
        );
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self.status.as_deref(), Some("completed" | "failed"))
    }

    pub fn is_mcp_tool_call(&self) -> bool {
        self.meta
            .as_ref()
            .and_then(|m| m.get("is_mcp_tool_call"))
            .and_then(Value::as_bool)
            == Some(true)
    }

    /// The JSON a permission policy reads (v1 request `toolCall`).
    pub fn as_policy_value(&self) -> Value {
        let mut map = Map::new();
        if let Some(kind) = &self.kind {
            map.insert("kind".into(), json!(kind));
        }
        if let Some(v) = &self.raw_input {
            map.insert("rawInput".into(), v.clone());
        }
        if let Some(v) = &self.content {
            map.insert("content".into(), v.clone());
        }
        if let Some(v) = &self.locations {
            map.insert("locations".into(), v.clone());
        }
        Value::Object(map)
    }
}
