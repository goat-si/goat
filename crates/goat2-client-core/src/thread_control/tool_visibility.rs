//! Which activity rows a thread shows under Settings > Threads > Tool calls. The rule of
//! workEntryHiddenByToolCallVisibility (packages/client-runtime/src/work-log/presentation.ts) and
//! zenKeepsActivity (apps/mobile/src/lib/threadActivity.toolCallVisibility.ts).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::resend_fold_types::json_str_trimmed;
use super::tool_failure::item_indicates_failure;
use super::{
    MAX_FOLD_EVENTS_PER_BATCH, MAX_THREAD_CONTROL_FOLD_JSON_BYTES, ThreadControlError,
    check_json_size,
};

/// The person's choice. A value a newer client saved reads as Show all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolCallVisibility {
    #[default]
    ShowAll,
    /// Hides finished calls that worked.
    HideSuccessful,
    HideAll,
    /// Shows answers, and only the activity that explains them.
    Zen,
}

impl ToolCallVisibility {
    pub fn from_setting(raw: &str) -> Self {
        match raw.trim() {
            "hideSuccessful" => Self::HideSuccessful,
            "hideAll" => Self::HideAll,
            "zen" => Self::Zen,
            _ => Self::ShowAll,
        }
    }

    pub fn setting(self) -> &'static str {
        match self {
            Self::ShowAll => "showAll",
            Self::HideSuccessful => "hideSuccessful",
            Self::HideAll => "hideAll",
            Self::Zen => "zen",
        }
    }
}

/// What decided a [ToolVisibilityDecision].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolVisibilityReason {
    /// Show all is on.
    ShowAll,
    /// The setting does not cover this kind of row.
    NotAToolCall,
    /// An approval or a question waits for the person. An app that docks open requests above the
    /// composer can leave this row out of the feed.
    OpenRequest,
    AnsweredQuestion,
    /// Hide successful keeps this call because it failed.
    FailedCall,
    /// Hide successful keeps this call because it has not finished, or was stopped.
    UnfinishedCall,
    SuccessfulCall,
    /// Hide all is on.
    AnyCall,
    /// Zen keeps the row because it explains the turn.
    ZenKept,
    ZenHidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolVisibilityDecision {
    pub visible: bool,
    pub reason: ToolVisibilityReason,
    /// The row reads as a failure, also when the provider reported the call as completed.
    pub indicates_failure: bool,
}

/// The facts of one activity row, for an app that already parsed its item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolVisibilityItem {
    /// Turn item type such as command_execution.
    pub item_type: String,
    /// Turn item status such as completed.
    pub status: String,
    pub indicates_failure: bool,
    /// A question the person answered.
    pub has_answer: bool,
    /// Severity of a system_notice.
    pub severity: Option<String>,
    /// A computer use cell that is running, which shows live.
    pub is_running_screen_cell: bool,
}

fn is_open(status: &str) -> bool {
    matches!(status, "pending" | "running" | "waiting")
}

fn decide(
    item: &ToolVisibilityItem,
    visibility: ToolCallVisibility,
) -> (bool, ToolVisibilityReason) {
    use ToolVisibilityReason as Reason;
    let kind = item.item_type.as_str();
    let status = item.status.as_str();
    if visibility == ToolCallVisibility::ShowAll {
        return (true, Reason::ShowAll);
    }
    let is_request = matches!(kind, "approval_request" | "user_input_request");
    if is_request && is_open(status) {
        return (true, Reason::OpenRequest);
    }
    if kind == "user_input_request" && item.has_answer {
        return (true, Reason::AnsweredQuestion);
    }
    if matches!(kind, "user_message" | "assistant_message") {
        return (true, Reason::NotAToolCall);
    }
    if visibility == ToolCallVisibility::Zen {
        let kept = match kind {
            "compaction" | "handoff" | "notification" | "fork" | "thread_created"
            | "human_handoff" | "proposed_plan" | "secret_request" => true,
            "system_notice" => item.severity.as_deref() != Some("info"),
            "error" | "workspace_preparation" => status != "completed",
            "dynamic_tool" | "screen_cell" => item.is_running_screen_cell,
            _ => false,
        };
        return (
            kept,
            if kept {
                Reason::ZenKept
            } else {
                Reason::ZenHidden
            },
        );
    }
    let is_call = matches!(
        kind,
        "command_execution"
            | "file_change"
            | "file_search"
            | "web_search"
            | "dynamic_tool"
            | "screen_cell"
    );
    if !is_call {
        (true, Reason::NotAToolCall)
    } else if visibility == ToolCallVisibility::HideAll {
        (false, Reason::AnyCall)
    } else if item.indicates_failure {
        (true, Reason::FailedCall)
    } else if status != "completed" {
        (true, Reason::UnfinishedCall)
    } else {
        (false, Reason::SuccessfulCall)
    }
}

/// Whether a row shows. Assistant replies in Zen are chosen by the feed, not by this rule.
pub fn tool_visibility(
    item: &ToolVisibilityItem,
    visibility: ToolCallVisibility,
) -> ToolVisibilityDecision {
    let (visible, reason) = decide(item, visibility);
    ToolVisibilityDecision {
        visible,
        reason,
        indicates_failure: item.indicates_failure,
    }
}

fn is_running_screen_cell(item: &Map<String, Value>, kind: &str, status: &str) -> bool {
    if kind == "screen_cell" {
        return is_open(status);
    }
    let name = json_str_trimmed(item, "toolName")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let runs_screen = ["screen_run", "screen.run"].iter().any(|tool| {
        name.strip_suffix(tool).is_some_and(|prefix| {
            prefix.is_empty()
                || prefix
                    .trim_start_matches("mcp")
                    .trim_start_matches(['_', '-'])
                    .starts_with("goat")
        })
    });
    let names_action = item
        .get("input")
        .and_then(|input| input.get("action"))
        .is_some_and(Value::is_string);
    kind == "dynamic_tool"
        && is_open(status)
        && runs_screen
        && (names_action || name == "screen_run")
}

fn read_item(item: &Map<String, Value>) -> ToolVisibilityItem {
    let lower = |key: &str| {
        json_str_trimmed(item, key)
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let (item_type, status) = (lower("type"), lower("status"));
    ToolVisibilityItem {
        indicates_failure: item_indicates_failure(item, &item_type, &status),
        has_answer: item
            .get("questionAnswer")
            .is_some_and(|answer| !answer.is_null()),
        severity: json_str_trimmed(item, "severity"),
        is_running_screen_cell: is_running_screen_cell(item, &item_type, &status),
        item_type,
        status,
    }
}

fn parse<T: serde::de::DeserializeOwned>(raw: &str, field: &str) -> Result<T, ThreadControlError> {
    check_json_size(raw, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
    serde_json::from_str(raw).map_err(|err| ThreadControlError::InvalidJson {
        field: field.to_owned(),
        reason: err.to_string(),
    })
}

/// [tool_visibility] for a turn item as the host sent it. A question counts as answered when the
/// item carries questionAnswer.
pub fn tool_visibility_json(
    item_json: &str,
    visibility: ToolCallVisibility,
) -> Result<ToolVisibilityDecision, ThreadControlError> {
    let item: Map<String, Value> = parse(item_json, "item_json")?;
    Ok(tool_visibility(&read_item(&item), visibility))
}

/// [tool_visibility_json] for a JSON array of items, one decision per entry in the same order. An
/// entry that is not an object shows, so nothing disappears unexplained.
pub fn tool_visibilities_json(
    items_json: &str,
    visibility: ToolCallVisibility,
) -> Result<Vec<ToolVisibilityDecision>, ThreadControlError> {
    let items: Vec<Value> = parse(items_json, "items_json")?;
    if items.len() > MAX_FOLD_EVENTS_PER_BATCH {
        return Err(ThreadControlError::LimitExceeded {
            field: "items_json".to_owned(),
            max_items: MAX_FOLD_EVENTS_PER_BATCH,
        });
    }
    Ok(items
        .iter()
        .map(|item| match item.as_object() {
            Some(item) => tool_visibility(&read_item(item), visibility),
            None => ToolVisibilityDecision {
                visible: true,
                reason: ToolVisibilityReason::NotAToolCall,
                indicates_failure: false,
            },
        })
        .collect())
}
