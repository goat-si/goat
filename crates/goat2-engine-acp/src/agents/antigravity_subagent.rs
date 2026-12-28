//! Antigravity's native subagents as child work.
//!
//! v1 at 916b5ccc1b2: `AntigravityAdapterV2.ts:113-141` (`extractAntigravitySubagentUpdate`),
//! `AntigravityProtocol.ts:694-736` (subagent titles, classification, output),
//! `AntigravitySwarmProtocol.ts:1-120, 238-255` (`swarm` tool identity, added worker's model and
//! conversation), `AntigravityChildWork.ts:44-83` (launch text) and `AntigravitySwarmWork.ts:10-64`
//! (`swarm` `add` launches). Transcripts and children still at work read the runtime's profile
//! database in v1 and are not carried.

use std::sync::LazyLock;

use goat2_contracts::TurnItemStatus;
use regex::Regex;
use serde_json::Value;

use super::antigravity_protocol::bound_text;
use super::antigravity_workflow;
use crate::{
    flavor::{SubagentBatch, SubagentUpdate},
    items::ToolState,
};

/// v1 `ANTIGRAVITY_SUBAGENT_BATCH_TITLE` (AntigravityChildWork.ts:47-48).
pub const ANTIGRAVITY_SUBAGENT_BATCH_TITLE: &str = "Antigravity subagent batch";
const TOOL_TEXT_LIMIT: usize = 8_000;
/// v1 `MAX_SWARM_ADD_LAUNCHES` (AntigravitySwarmWork.ts:25-26).
const MAX_SWARM_ADD_LAUNCHES: i64 = 64;

/// v1 `ANTIGRAVITY_SUBAGENT_TITLES` (AntigravityProtocol.ts:694-701), plus completed/bare
/// invoke_subagent forms emitted by newer `agy_acp_server` builds.
const SUBAGENT_TITLES: [&str; 9] = [
    "Running start_subagent",
    "Run start_subagent?",
    "Run start_subagent",
    "Ran start_subagent",
    "start_subagent",
    "Running invoke_subagent",
    "Run invoke_subagent?",
    // agy 1.5 auto-approved calls.
    "Run invoke_subagent",
    "Ran invoke_subagent",
];

const SUBAGENT_TOOL_NAMES: [&str; 2] = ["invoke_subagent", "start_subagent"];

/// agy 1.5 `send_message` (`struct { Recipient string; Message string }` in the 1.5.28 binary):
/// how a native subagent reports to its caller before it goes idle.
const SEND_MESSAGE_TITLES: [&str; 5] = [
    "send_message",
    "Run send_message",
    "Running send_message",
    "Ran send_message",
    "Run send_message?",
];

const SWARM_TOOLS: [&str; 4] = ["swarm", "post_message", "read_board", "swarm_wait"];

/// v1 `LEGACY_SWARM_TITLE_TO_TOOL` (AntigravitySwarmProtocol.ts:14-27).
fn legacy_swarm_tool(title: &str) -> Option<&'static str> {
    SWARM_TOOLS.into_iter().find(|tool| {
        title == format!("Running {tool}")
            || title == format!("Run {tool}?")
            || title == format!("Run {tool}")
    })
}

struct SwarmCall {
    tool: &'static str,
    action: Option<String>,
    mcp: bool,
}

impl SwarmCall {
    fn is_native_add(&self) -> bool {
        self.tool == "swarm"
            && !self.mcp
            && self
                .action
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case("add"))
    }
}

/// v1 `identifyAntigravitySwarmToolCall` (AntigravitySwarmProtocol.ts:41-120).
fn identify_swarm_tool_call(tool: &ToolState) -> Option<SwarmCall> {
    let meta = tool.meta.as_ref();
    let mcp = meta
        .and_then(|m| m.get("is_mcp_tool_call"))
        .and_then(Value::as_bool)
        == Some(true);
    let swarm_meta = meta.and_then(|m| m.pointer("/antigravity/swarm"));
    let meta_tool = swarm_meta
        .and_then(|s| s.get("tool"))
        .and_then(Value::as_str)
        .and_then(|t| SWARM_TOOLS.into_iter().find(|known| *known == t));
    let name = meta_tool.or_else(|| {
        tool.title
            .as_deref()
            .and_then(|t| legacy_swarm_tool(t.trim()))
    })?;
    let kind = tool.kind.as_deref();
    let allowed = match name {
        "swarm" | "post_message" => kind.is_none_or(|k| k == "other"),
        "read_board" => kind.is_none_or(|k| k == "other" || k == "read"),
        _ => kind.is_none_or(|k| k == "other" || k == "think"),
    };
    if !allowed {
        return None;
    }
    let text = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let action = text(swarm_meta.and_then(|s| s.get("action")))
        .or_else(|| text(tool.raw_input.as_ref().and_then(|i| i.get("action"))));
    Some(SwarmCall {
        tool: name,
        action,
        mcp,
    })
}

/// v1 `classifyAntigravitySubagentToolCall` (AntigravityProtocol.ts:703-720): true for a native
/// subagent or `swarm` worker launch (MCP calls with the same names are not).
pub fn is_subagent_tool_call(tool: &ToolState) -> bool {
    if tool.kind.as_deref().is_some_and(|k| k != "other") {
        return false;
    }
    if let Some(swarm) = identify_swarm_tool_call(tool) {
        return swarm.is_native_add();
    }
    let title_matches = tool
        .title
        .as_deref()
        .map(str::trim)
        .is_some_and(|t| SUBAGENT_TITLES.contains(&t) || SUBAGENT_TOOL_NAMES.contains(&t));
    let name_matches = tool
        .name
        .as_deref()
        .map(str::trim)
        .is_some_and(|n| SUBAGENT_TOOL_NAMES.contains(&n));
    if !title_matches && !name_matches {
        return false;
    }
    tool.meta
        .as_ref()
        .and_then(|m| m.get("is_mcp_tool_call"))
        .and_then(Value::as_bool)
        != Some(true)
}

/// Before the dispatch acknowledgement a single apparent swarm worker can still expand
/// into a batch. Do not let disk discovery or a partial acknowledgement claim worker 1.
pub(super) fn provisional_swarm_add(tool: &ToolState) -> bool {
    !matches!(tool.status.as_deref(), Some("completed" | "failed"))
        && identify_swarm_tool_call(tool).is_some_and(|call| call.is_native_add())
        && tool
            .raw_input
            .as_ref()
            .and_then(swarm_add_launches)
            .is_none_or(|workers| workers.len() == 1)
}

/// v1 `AntigravityChildLaunch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildLaunch {
    pub role: String,
    pub prompt: String,
}

/// v1 `swarmAddLaunches` (AntigravitySwarmWork.ts:28-64).
fn swarm_add_launches(input: &Value) -> Option<Vec<ChildLaunch>> {
    let text = |key: &str| -> Result<Option<String>, ()> {
        match input.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(()),
        }
    };
    let action = input.get("action")?.as_str()?;
    let (Ok(name), Ok(role), Ok(brief)) = (text("name"), text("role"), text("brief")) else {
        return None;
    };
    let tasks: Vec<String> = match input.get("tasks") {
        None => Vec::new(),
        Some(Value::Array(list)) => list
            .iter()
            .map(|t| t.as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
        Some(_) => return None,
    };
    let n = match input.get("n") {
        None => 0,
        Some(Value::Number(n)) => n
            .as_f64()
            .filter(|f| f.is_finite())
            .map_or(0, |f| f.trunc() as i64),
        Some(_) => return None,
    };
    if !action.trim().eq_ignore_ascii_case("add") {
        return None;
    }
    let base = name.as_deref().map(str::trim).unwrap_or_default();
    let base = base.strip_prefix('@').unwrap_or(base);
    let brief = brief.as_deref().map(str::trim).unwrap_or_default();
    let count = (tasks.len() as i64).max(n).clamp(1, MAX_SWARM_ADD_LAUNCHES) as usize;
    let suffix = match role.as_deref() {
        Some(r) if !r.trim().is_empty() && r != "worker" => format!(" ({})", r.trim()),
        _ => String::new(),
    };
    let join = |task: &str, single: bool| {
        if !brief.is_empty() && !task.is_empty() {
            format!("{brief}\n\n{task}")
        } else if single {
            if brief.is_empty() {
                task.to_owned()
            } else {
                brief.to_owned()
            }
        } else if task.is_empty() {
            brief.to_owned()
        } else {
            task.to_owned()
        }
    };
    if count == 1 {
        let task = tasks.first().map(|t| t.trim()).unwrap_or_default();
        return Some(vec![ChildLaunch {
            role: if base.is_empty() {
                format!("Swarm worker{suffix}")
            } else {
                format!("@{base}{suffix}")
            },
            prompt: join(task, true),
        }]);
    }
    Some(
        (0..count)
            .map(|index| {
                let task = tasks.get(index).map(|t| t.trim()).unwrap_or_default();
                ChildLaunch {
                    role: if base.is_empty() {
                        format!("Swarm worker {}{suffix}", index + 1)
                    } else {
                        format!("@{base}-{}{suffix}", index + 1)
                    },
                    prompt: join(task, false),
                }
            })
            .collect(),
    )
}

/// v1 `antigravitySubagentLaunches` (AntigravityChildWork.ts:50-69): agy 1.5 launches one child per
/// call with a flat input; earlier releases send a `Subagents` batch; `swarm` `add` workers.
pub fn subagent_launches(input: &Value) -> Option<Vec<ChildLaunch>> {
    let launch = |entry: &Value| {
        Some(ChildLaunch {
            role: entry.get("Role")?.as_str()?.to_owned(),
            prompt: entry.get("Prompt")?.as_str()?.to_owned(),
        })
    };
    if let Some(Value::Array(batch)) = input.get("Subagents")
        && !batch.is_empty()
        && let Some(launches) = batch.iter().map(launch).collect::<Option<Vec<_>>>()
    {
        return Some(launches);
    }
    launch(input)
        .map(|single| vec![single])
        .or_else(|| swarm_add_launches(input))
}

/// v1 `describeAntigravitySubagentLaunches` (AntigravityChildWork.ts:71-83): (title, prompt).
pub fn describe_launches(launches: &[ChildLaunch]) -> (String, String) {
    match launches {
        [only] => (only.role.clone(), only.prompt.clone()),
        _ => (
            launches
                .iter()
                .map(|l| l.role.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            launches
                .iter()
                .map(|l| format!("{}\n{}", l.role, l.prompt))
                .collect::<Vec<_>>()
                .join("\n\n"),
        ),
    }
}

static CONVERSATION_ID_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""(?:conversationId|conversation_id)"\s*:\s*"([^"\s]+)""#)
        .expect("conversation id pattern")
});

static BRAIN_URI_UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"/brain/([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})(?:/|"|\s|$)"#)
        .expect("brain uri uuid pattern")
});

pub(super) fn trimmed_nonempty(value: Option<&Value>) -> Option<String> {
    value?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn output_field(tool: &ToolState, key: &str) -> Option<String> {
    trimmed_nonempty(tool.raw_output.as_ref()?.get(key))
}

fn conversation_id_from_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
        && !parsed.is_string()
        && let Some(id) = conversation_id_from_value(&parsed)
    {
        return Some(id);
    }
    // `agy_acp_server 1.5.20` wraps the JSON object in text, e.g.:
    // `Created the following subagent:\n{\n  "conversationId": "<uuid>", ...}`.
    for (start, _) in trimmed.match_indices('{').take(16) {
        if let Some(Ok(parsed)) = serde_json::Deserializer::from_str(&trimmed[start..])
            .into_iter::<Value>()
            .next()
            && !parsed.is_string()
            && let Some(id) = conversation_id_from_value(&parsed)
        {
            return Some(id);
        }
    }
    // Fallback when output truncation cut off the closing brace of the JSON payload, or only the
    // brain transcript URI (`logAbsoluteUri`) is present.
    CONVERSATION_ID_FIELD
        .captures(trimmed)
        .or_else(|| BRAIN_URI_UUID.captures(trimmed))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn conversation_id_from_value(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => trimmed_nonempty(map.get("conversation_id"))
            .or_else(|| trimmed_nonempty(map.get("conversationId")))
            .or_else(|| {
                ["logAbsoluteUri", "log_absolute_uri"]
                    .into_iter()
                    .find_map(|key| {
                        trimmed_nonempty(map.get(key))
                            .and_then(|uri| conversation_id_from_text(&uri))
                    })
            })
            .or_else(|| {
                [
                    "content", "text", "output", "result", "response", "message", "data",
                ]
                .into_iter()
                .find_map(|key| map.get(key).and_then(conversation_id_from_value))
            }),
        Value::Array(items) => items.iter().find_map(conversation_id_from_value),
        Value::String(text) => conversation_id_from_text(text),
        _ => None,
    }
}

/// Extract child session id from both snake_case `conversation_id` (`swarm`) and camelCase
/// `conversationId` (`agy_acp_server 1.5.20` `invoke_subagent` `rawOutput` object/string or
/// `content` text blocks). Hyphenated UUIDs are normalized to ASCII lowercase so `by_child` /
/// `pending_child` lookups match regardless of hex casing.
pub(super) fn child_session_id(tool: &ToolState) -> Option<String> {
    tool.raw_output
        .as_ref()
        .and_then(conversation_id_from_value)
        .or_else(|| tool.content.as_ref().and_then(conversation_id_from_value))
        .map(|id| {
            if is_hyphenated_uuid(&id) {
                id.to_ascii_lowercase()
            } else {
                id
            }
        })
}

fn is_hyphenated_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, &byte) in bytes.iter().enumerate() {
        let is_dash = matches!(index, 8 | 13 | 18 | 23);
        if is_dash {
            if byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// `agy_acp_server 1.5.20` emits child subagent `tool_call` / `tool_call_update` notifications on
/// the root `sessionId` with `toolCallId` formatted as `<childUuid>:<callId>`. Returns the
/// normalized lowercase UUID when matched.
pub fn subagent_tool_session(update: &Value) -> Option<String> {
    if !matches!(
        update.get("sessionUpdate").and_then(Value::as_str),
        Some("tool_call" | "tool_call_update")
    ) {
        return None;
    }
    let tool_call_id = update.get("toolCallId").and_then(Value::as_str)?;
    let (prefix, rest) = tool_call_id.split_once(':')?;
    (!rest.is_empty() && is_hyphenated_uuid(prefix)).then(|| prefix.to_ascii_lowercase())
}

/// v1 `antigravitySwarmAddModel` (AntigravitySwarmProtocol.ts:245-255), plus explicit non-inherit
/// `Model` passed to `invoke_subagent`.
pub(super) fn subagent_model(tool: &ToolState) -> Option<String> {
    output_field(tool, "model").or_else(|| {
        let input = tool.raw_input.as_ref()?;
        trimmed_nonempty(input.get("model")).or_else(|| {
            trimmed_nonempty(input.get("Model")).filter(|m| !m.eq_ignore_ascii_case("inherit"))
        })
    })
}

/// v1 `antigravitySubagentOutput` (AntigravityProtocol.ts:733-736).
pub(super) fn subagent_output(tool: &ToolState) -> Option<String> {
    match &tool.raw_output {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            Some(bound_text(s.trim(), TOOL_TEXT_LIMIT))
        }
        _ => None,
    }
}

/// A child's finished `send_message` to `caller` (the root session; agy's subagent instructions
/// say "Always use the caller's id as the Recipient"): its whole message (the tracker redacts it,
/// then cuts it). A message to
/// anyone else (a peer, a named swarm member) or an MCP tool with the same name is not a report.
pub fn subagent_report(tool: &ToolState, caller: &str) -> Option<String> {
    let caller = caller.trim();
    if tool.status.as_deref() != Some("completed")
        || caller.is_empty()
        || !message_recipients(tool)
            .iter()
            .any(|id| id.eq_ignore_ascii_case(caller))
    {
        return None;
    }
    let input = tool.raw_input.as_ref()?;
    // Whole: the tracker redacts it before it cuts it (a secret across a cut keeps its prefix).
    trimmed_nonempty(input.get("Message")).or_else(|| trimmed_nonempty(input.get("message")))
}

/// The recipients a `send_message` call names, at any status (an MCP tool of the same name is
/// not agy's): a child it names is woken by the message.
pub fn message_recipients(tool: &ToolState) -> Vec<String> {
    let mcp = tool
        .meta
        .as_ref()
        .and_then(|m| m.get("is_mcp_tool_call"))
        .and_then(Value::as_bool)
        == Some(true);
    let named = |value: Option<&str>| {
        value
            .map(str::trim)
            .is_some_and(|v| SEND_MESSAGE_TITLES.contains(&v))
    };
    let Some(input) = tool.raw_input.as_ref() else {
        return Vec::new();
    };
    if mcp || (!named(tool.title.as_deref()) && !named(tool.name.as_deref())) {
        return Vec::new();
    }
    [
        "Recipient",
        "recipient",
        "Recipients",
        "recipients",
        "recipient_id",
    ]
    .into_iter()
    .filter_map(|key| input.get(key))
    .flat_map(|value| match value {
        Value::String(id) => vec![id.as_str()],
        Value::Array(ids) => ids.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    })
    .map(str::trim)
    .filter(|id| !id.is_empty())
    .map(str::to_owned)
    .collect()
}

/// What GOAT does with a native subagent: its permissions name its session ([Shared::on_permission]), its
/// item carries that session, each change of it is reported, and it can be stopped alone.
pub(super) fn declare_capabilities(caps: &mut goat2_contracts::ProviderCapabilities) {
    caps.approvals.approvals_can_originate_from_subagents = true;
    caps.subagents.supports_subagents = true;
    caps.subagents.exposes_subagent_thread_ids = true;
    caps.subagents.emits_subagent_lifecycle = true;
    caps.subagents.can_close_subagents = true;
}

/// v1 `extractAntigravitySubagentUpdate` (AntigravityAdapterV2.ts:113-141): native subagent tools
/// report no child session ids except `swarm` adds, so children stay read-only.
pub fn subagent_update(tool: &ToolState) -> Option<SubagentUpdate> {
    if antigravity_workflow::is_workflow_call(tool) {
        return Some(antigravity_workflow::workflow_update(tool));
    }
    if !is_subagent_tool_call(tool) {
        return None;
    }
    let status = match tool.status.as_deref() {
        Some("failed") => TurnItemStatus::Failed,
        Some("pending") => TurnItemStatus::Pending,
        _ => TurnItemStatus::Running,
    };
    let launch = tool
        .raw_input
        .as_ref()
        .and_then(subagent_launches)
        .map(|launches| describe_launches(&launches));
    let output = subagent_output(tool);
    Some(SubagentUpdate {
        native_task_id: tool.tool_call_id.clone(),
        child_session_id: child_session_id(tool),
        prompt: launch
            .as_ref()
            .map(|(_, prompt)| prompt.clone())
            .or_else(|| output.clone())
            .or_else(|| tool.title.clone())
            .unwrap_or_else(|| ANTIGRAVITY_SUBAGENT_BATCH_TITLE.to_owned()),
        title: Some(
            launch
                .map(|(title, _)| title)
                .unwrap_or_else(|| ANTIGRAVITY_SUBAGENT_BATCH_TITLE.to_owned()),
        ),
        model: subagent_model(tool),
        status: status.clone(),
        result: if status == TurnItemStatus::Failed {
            output
        } else {
            None
        },
    })
}

/// A single conversation id in the acknowledgement cannot identify a worker in a batch.
/// Keep the first task id stable if the input arrived after the initial tool notification.
pub(super) fn subagent_batch(
    tool: &ToolState,
    update: &SubagentUpdate,
) -> Option<(SubagentBatch, Vec<SubagentUpdate>)> {
    let input = tool.raw_input.as_ref()?;
    let launches = subagent_launches(input)?;
    if launches.len() < 2 {
        return None;
    }
    let batch = SubagentBatch {
        tool_call_id: tool.tool_call_id.clone(),
        swarm: input.get("Subagents").is_none(),
    };
    let workers = launches
        .into_iter()
        .enumerate()
        .map(|(index, launch)| SubagentUpdate {
            native_task_id: if index == 0 {
                tool.tool_call_id.clone()
            } else {
                format!("{}:worker:{}", tool.tool_call_id, index + 1)
            },
            child_session_id: None,
            title: Some(launch.role),
            prompt: launch.prompt,
            model: update.model.clone(),
            status: update.status.clone(),
            result: update.result.clone(),
        })
        .collect();
    Some((batch, workers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(title: &str, input: Value) -> ToolState {
        ToolState {
            tool_call_id: "t1".into(),
            title: Some(title.into()),
            status: Some("in_progress".into()),
            raw_input: Some(input),
            ..Default::default()
        }
    }

    #[test]
    fn invoke_subagent_and_batches() {
        let single = subagent_update(&tool(
            "Run invoke_subagent",
            json!({"Role": "reviewer", "Prompt": "Check it"}),
        ))
        .unwrap();
        assert_eq!(
            (single.title.as_deref(), single.prompt.as_str()),
            (Some("reviewer"), "Check it")
        );
        let batch = subagent_update(&tool(
            "Running start_subagent",
            json!({"Subagents": [{"Role": "a", "Prompt": "x"}, {"Role": "b", "Prompt": "y"}]}),
        ))
        .unwrap();
        assert_eq!(batch.title.as_deref(), Some("a, b"));
        assert_eq!(batch.prompt, "a\nx\n\nb\ny");
        let mut mcp = tool("Run invoke_subagent", json!({}));
        mcp.meta = Some(json!({"is_mcp_tool_call": true}));
        assert!(subagent_update(&mcp).is_none());
        let mut executed = tool("Run invoke_subagent", json!({}));
        executed.kind = Some("execute".into());
        assert!(subagent_update(&executed).is_none());
    }

    #[test]
    fn swarm_add_workers() {
        let mut add = tool(
            "Run swarm",
            json!({"action": "add", "name": "@fix", "role": "tester", "brief": "Brief", "tasks": ["one", "two"], "model": "m"}),
        );
        assert!(!provisional_swarm_add(&add));
        add.raw_output = Some(json!({"conversation_id": "c1"}));
        let update = subagent_update(&add).unwrap();
        assert_eq!(
            update.title.as_deref(),
            Some("@fix-1 (tester), @fix-2 (tester)")
        );
        assert_eq!(
            update.prompt,
            "@fix-1 (tester)\nBrief\n\none\n\n@fix-2 (tester)\nBrief\n\ntwo"
        );
        assert_eq!(update.child_session_id.as_deref(), Some("c1"));
        assert_eq!(update.model.as_deref(), Some("m"));
        let (batch, workers) = subagent_batch(&add, &update).unwrap();
        assert!(batch.swarm);
        assert_eq!(workers.len(), 2);
        assert_ne!(workers[0].native_task_id, workers[1].native_task_id);
        assert_eq!(workers[0].prompt, "Brief\n\none");
        assert_eq!(workers[1].prompt, "Brief\n\ntwo");
        assert!(workers.iter().all(|w| w.child_session_id.is_none()));
        assert!(subagent_update(&tool("Run swarm", json!({"action": "list"}))).is_none());
        let single = swarm_add_launches(&json!({"action": "add", "brief": "Only brief"})).unwrap();
        assert_eq!(
            single,
            [ChildLaunch {
                role: "Swarm worker".into(),
                prompt: "Only brief".into()
            }]
        );
        assert_eq!(
            swarm_add_launches(&json!({"action": "add", "n": 1e9}))
                .unwrap()
                .len(),
            64
        );
    }

    #[test]
    fn swarm_single_dispatch_is_provisional_until_acknowledged() {
        let mut add = tool("Run swarm", json!({"action":"add","brief":"audit"}));
        assert!(provisional_swarm_add(&add));
        add.status = Some("completed".into());
        add.raw_output = Some(json!({"conversation_id":"child"}));
        assert!(!provisional_swarm_add(&add));
        let update = subagent_update(&add).unwrap();
        assert_eq!(update.child_session_id.as_deref(), Some("child"));
        assert!(subagent_batch(&add, &update).is_none());
        add.status = Some("failed".into());
        assert!(!provisional_swarm_add(&add));
        assert_eq!(
            subagent_update(&add).unwrap().status,
            TurnItemStatus::Failed
        );
    }

    #[test]
    fn failed_subagent_carries_its_output() {
        let mut failed = tool("Run invoke_subagent?", json!({"Role": "r", "Prompt": "p"}));
        failed.status = Some("failed".into());
        failed.raw_output = Some(json!(" child crashed "));
        let update = subagent_update(&failed).unwrap();
        assert_eq!(update.status, TurnItemStatus::Failed);
        assert_eq!(update.result.as_deref(), Some("child crashed"));
    }

    #[test]
    fn extracts_camel_case_conversation_id_across_output_shapes() {
        let uuid = "f35081eb-9caf-4a72-97e3-0b8a33c7f023";

        // 1. Direct camelCase JSON object in rawOutput.
        let mut direct = tool("Run invoke_subagent", json!({"Role": "r", "Prompt": "p"}));
        direct.status = Some("completed".into());
        direct.raw_output = Some(json!({"conversationId": uuid}));
        assert_eq!(
            subagent_update(&direct)
                .unwrap()
                .child_session_id
                .as_deref(),
            Some(uuid)
        );

        // 2. Prefixed text with embedded JSON in rawOutput string (agy_acp_server 1.5.20 shape).
        let mut prefixed = tool("Run invoke_subagent", json!({"Role": "r", "Prompt": "p"}));
        prefixed.status = Some("completed".into());
        prefixed.raw_output = Some(json!(format!(
            "Created the following subagent:\n{{\n  \"conversationId\": \"{uuid}\",\n  \"role\": \"r\"\n}}"
        )));
        assert_eq!(
            subagent_update(&prefixed)
                .unwrap()
                .child_session_id
                .as_deref(),
            Some(uuid)
        );

        // 3. ACP content text block with embedded JSON.
        let mut in_content = tool("Run invoke_subagent", json!({"Role": "r", "Prompt": "p"}));
        in_content.status = Some("completed".into());
        in_content.content = Some(json!([{
            "type": "content",
            "content": {
                "type": "text",
                "text": format!("Created the following subagent:\n{{\"conversationId\": \"{uuid}\"}}")
            }
        }]));
        assert_eq!(
            subagent_update(&in_content)
                .unwrap()
                .child_session_id
                .as_deref(),
            Some(uuid)
        );

        // 4. Truncated JSON fallback (closing brace cut off).
        let mut truncated = tool("Run invoke_subagent", json!({"Role": "r", "Prompt": "p"}));
        truncated.status = Some("completed".into());
        truncated.raw_output = Some(json!(format!(
            "Created:\n{{\"conversationId\": \"{uuid}\", \"extra\": \"cut"
        )));
        assert_eq!(
            subagent_update(&truncated)
                .unwrap()
                .child_session_id
                .as_deref(),
            Some(uuid)
        );
    }

    #[test]
    fn subagent_tool_session_extracts_valid_uuid_prefix_only() {
        let uuid = "bccf2ef6-9caf-4a72-97e3-0b8a33c7f023";
        assert_eq!(
            subagent_tool_session(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": format!("{uuid}:call_4300933386409000854")
            }))
            .as_deref(),
            Some(uuid)
        );
        assert_eq!(
            subagent_tool_session(&json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "BCCF2EF6-9CAF-4A72-97E3-0B8A33C7F023:call_1"
            }))
            .as_deref(),
            Some(uuid)
        );
        assert_eq!(
            subagent_tool_session(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_4300933386409000854"
            })),
            None
        );
        assert_eq!(
            subagent_tool_session(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": format!("{uuid}:")
            })),
            None
        );
        assert_eq!(
            subagent_tool_session(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "not-a-valid-uuid:call_1"
            })),
            None
        );
        assert_eq!(
            subagent_tool_session(&json!({
                "sessionUpdate": "agent_message_chunk",
                "toolCallId": format!("{uuid}:call_1")
            })),
            None
        );
    }

    #[test]
    fn mixed_case_uuids_normalize_to_lowercase() {
        let upper = "F35081EB-9CAF-4A72-97E3-0B8A33C7F023";
        let lower = "f35081eb-9caf-4a72-97e3-0b8a33c7f023";
        let mut dispatched = tool("Run invoke_subagent", json!({"Role": "r", "Prompt": "p"}));
        dispatched.status = Some("completed".into());
        dispatched.raw_output = Some(json!({"conversationId": upper}));
        assert_eq!(
            subagent_update(&dispatched)
                .unwrap()
                .child_session_id
                .as_deref(),
            Some(lower)
        );
        assert_eq!(
            subagent_tool_session(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": format!("{upper}:call_1")
            }))
            .as_deref(),
            Some(lower)
        );
    }

    #[test]
    fn recognizes_completed_titles_tool_names_nested_outputs_and_explicit_model() {
        let uuid = "4dc78259-dc54-4515-bb13-8f7e65c7bc8d";

        let mut completed_title = tool(
            "Ran invoke_subagent",
            json!({"Role": "Auditor", "Prompt": "Check", "Model": "pro"}),
        );
        completed_title.status = Some("completed".into());
        completed_title.raw_output = Some(json!({
            "result": {
                "logAbsoluteUri": format!("file:///tmp/brain/{uuid}/.system_generated/logs/transcript.jsonl")
            }
        }));
        let parsed = subagent_update(&completed_title).expect("recognized completed title");
        assert_eq!(parsed.child_session_id.as_deref(), Some(uuid));
        assert_eq!(parsed.model.as_deref(), Some("pro"));

        let mut by_name = tool(
            "A-Gate Plan Auditor",
            json!({"Role": "Auditor", "Prompt": "Check", "Model": "inherit"}),
        );
        by_name.name = Some("invoke_subagent".into());
        by_name.raw_output =
            Some(json!({"message": format!("Created:\n{{\"conversationId\": \"{uuid}\"}}")}));
        let parsed_name = subagent_update(&by_name).expect("recognized by tool name");
        assert_eq!(parsed_name.child_session_id.as_deref(), Some(uuid));
        assert_eq!(parsed_name.model, None);
    }
    #[test]
    fn a_finished_send_message_to_the_caller_is_the_report() {
        const CALLER: &str = "7c1d5a3e-2b4f-4c6d-8e9f-0a1b2c3d4e5f";
        let send = |title: &str, status: &str, input: Value| ToolState {
            tool_call_id: "child:call_send".into(),
            title: Some(title.into()),
            status: Some(status.into()),
            raw_input: Some(input),
            ..Default::default()
        };
        let report =
            json!({"Recipient": CALLER.to_ascii_uppercase(), "Message": "  Audit complete.  "});
        assert_eq!(
            subagent_report(
                &send("Run send_message", "completed", report.clone()),
                CALLER
            )
            .as_deref(),
            Some("Audit complete.")
        );
        // A recipient list naming the caller counts; the tool may be named instead of titled.
        let mut named = send(
            "Tool",
            "completed",
            json!({"Recipients": ["peer", CALLER], "Message": "done"}),
        );
        named.name = Some("send_message".into());
        assert_eq!(subagent_report(&named, CALLER).as_deref(), Some("done"));
        // Still sending, sent to a peer, no recipient, an MCP tool of the same name, another tool.
        assert_eq!(
            subagent_report(
                &send("Run send_message", "in_progress", report.clone()),
                CALLER
            ),
            None
        );
        assert_eq!(
            subagent_report(
                &send(
                    "Run send_message",
                    "completed",
                    json!({"Recipient": "@reviewer", "Message": "hi"})
                ),
                CALLER
            ),
            None
        );
        assert_eq!(
            subagent_report(
                &send("Run send_message", "completed", json!({"Message": "hi"})),
                CALLER
            ),
            None
        );
        let mut mcp = send("Run send_message", "completed", report.clone());
        mcp.meta = Some(json!({"is_mcp_tool_call": true}));
        assert_eq!(subagent_report(&mcp, CALLER), None);
        assert_eq!(
            subagent_report(&send("Run post_message", "completed", report), CALLER),
            None
        );
        // A long report is kept whole.
        let long = subagent_report(
            &send(
                "Run send_message",
                "completed",
                json!({"Recipient": CALLER, "Message": format!("HEAD {}", "x".repeat(20_000))}),
            ),
            CALLER,
        )
        .unwrap();
        // Whole: the tracker redacts the report before it cuts it.
        assert!(long.starts_with("HEAD "));
        assert_eq!(long.len(), 5 + 20_000);
    }
    #[test]
    fn send_message_names_its_recipients_at_any_status() {
        let mut tool = tool(
            "Run send_message",
            json!({"Recipient": " child-a ", "Message": "go"}),
        );
        assert_eq!(message_recipients(&tool), vec!["child-a".to_owned()]);
        tool.raw_input = Some(json!({"Recipients": ["child-a", "", "child-b"], "Message": "go"}));
        assert_eq!(
            message_recipients(&tool),
            vec!["child-a".to_owned(), "child-b".to_owned()]
        );
        tool.meta = Some(json!({"is_mcp_tool_call": true}));
        assert!(message_recipients(&tool).is_empty());
        assert!(message_recipients(&tool_named("Run invoke_subagent")).is_empty());
    }

    fn tool_named(title: &str) -> ToolState {
        tool(title, json!({"Recipient": "child-a", "Message": "go"}))
    }
}
