//! Pure turn-item lookup, blob hydration, engine body merge, and transport detail bounds.
//!
//! Extracted from `goat2-host-core::core::commands::turn_item` so `host-core` keeps only live
//! actor/session orchestration.

use goat2_contracts::{
    CommandError, ItemId, LogEvent, RunId, SubagentActivity, SubagentOrigin, ThreadCard, ThreadId,
    ThreadLiveWork, TurnItem, TurnItemBody, TurnItemStatus, WorkflowAgentState,
};
use goat2_engine_api::{EngineSession, SubagentDetail};
use goat2_host_store::{ThreadStore, bound_item, scrub_unified_patch_with};
use serde_json::Value;

use crate::api::{Reason, command_error};

fn store_error(err: goat2_host_store::StoreError) -> CommandError {
    match err {
        goat2_host_store::StoreError::ThreadMissing(id) => {
            command_error(Reason::ThreadNotFound, format!("thread {id} not found"))
        }
        other => command_error(Reason::Internal, other.to_string()),
    }
}

// v1 WireProjection.ts:38-60,315-346: detail output is limited to 256 KiB.
pub const DETAIL_MAX: usize = 256 * 1024;
pub const DETAIL_MARKER: &str = "\n… output truncated for transport";

/// The most an item read back whole takes in an answer (its line was cut, #7241): well under the
/// largest frame a host sends.
const WHOLE_ITEM_MAX: usize = 2 * 1024 * 1024;

pub fn bound_detail(text: &mut String) {
    bound_text(text, DETAIL_MAX);
}

/// Cut text to at most `max` bytes, the marker included, on a character boundary (v1 truncateDetail).
pub fn bound_text(text: &mut String, max: usize) {
    if text.len() > max {
        let mut end = max.saturating_sub(DETAIL_MARKER.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(DETAIL_MARKER);
    }
}

/// A JSON value within `max` bytes: a string is cut as text, anything larger is cut as its JSON.
/// Returns the bytes it now takes.
pub fn bound_value(value: &mut Value, max: usize) -> usize {
    if let Some(text) = value.as_str() {
        let mut text = text.to_owned();
        bound_text(&mut text, max);
        let len = text.len();
        *value = Value::String(text);
        return len;
    }
    let mut text = serde_json::to_string(value).unwrap_or_default();
    if text.len() > max {
        bound_text(&mut text, max);
        let len = text.len();
        *value = Value::String(text);
        return len;
    }
    text.len()
}

/// A stored item, and where its engine can read it again.
pub type CompletedItem = (TurnItem, Option<goat2_contracts::EngineItemLocator>);

/// [read_completed_item_with_blob], where None says that no run of the thread has such an item. An item
/// of another run than `run_id` stays an error.
pub fn find_completed_item(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    head: u64,
    item_id: &ItemId,
    run_id: Option<&RunId>,
) -> Result<Option<CompletedItem>, Box<CommandError>> {
    let read = |run| read_completed_item_with_blob(store, thread_id, head, item_id, run);
    let missing = |error: &CommandError| error.reason == Reason::RequestNotFound.as_str();
    match read(run_id) {
        Ok(found) => Ok(Some(found)),
        Err(error) if !missing(&error) => Err(error),
        Err(_) if run_id.is_none() => Ok(None),
        Err(error) => match read(None) {
            Err(any) if missing(&any) => Ok(None),
            _ => Err(error),
        },
    }
}

/// An agent of a native workflow: it has no item of its own, but the engine session that runs it knows it
/// by its id. The item is made of what the session answers and, while the workflow is shown live, of what
/// that names. None when the session knows no such agent, or when `run` is not the run the live workflow
/// belongs to.
pub async fn read_native_agent(
    session: Option<&dyn EngineSession>,
    card: Option<ThreadCard>,
    id: &ItemId,
    run: Option<&RunId>,
    live: Option<&ThreadLiveWork>,
) -> Option<(TurnItem, SubagentActivity)> {
    let (session, card) = (session?, card?);
    let workflows = || live.into_iter().flat_map(|work| &work.items);
    let listed = workflows().find_map(|work| {
        let agents = &work.workflow.as_ref()?.agents;
        let agent = agents
            .iter()
            .find(|agent| agent.agent_id.as_deref() == Some(id.as_str()))?;
        Some((work, agent))
    });
    if let (Some(run), Some(of)) = (run, listed.and_then(|(work, _)| work.run_id.as_ref()))
        && run != of
    {
        return None;
    }
    let detail = session.read_subagent_detail(id.as_str()).await.ok()??;
    let status = match listed.map(|(_, agent)| &agent.state) {
        Some(WorkflowAgentState::Queued) => TurnItemStatus::Pending,
        Some(WorkflowAgentState::Running) => TurnItemStatus::Running,
        Some(WorkflowAgentState::Failed) => TurnItemStatus::Failed,
        Some(WorkflowAgentState::Stopped) => TurnItemStatus::Cancelled,
        // The list shows only some agents of a large workflow: one without an answer may still run.
        None if detail.result.is_none() && workflows().any(|work| work.workflow.is_some()) => {
            TurnItemStatus::Running
        }
        _ => TurnItemStatus::Completed,
    };
    let mut item = TurnItem {
        id: id.clone(),
        thread_id: card.id,
        run_id: listed.and_then(|(work, _)| work.run_id.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: listed.and_then(|(work, _)| work.item_id.clone()),
        ordinal: 0,
        status,
        title: listed.map(|(_, agent)| agent.label.clone()),
        started_at: None,
        completed_at: None,
        updated_at: goat2_host_kit::util::now_rfc3339(),
        body: TurnItemBody::Subagent {
            subagent_id: id.to_string(),
            origin: SubagentOrigin::ProviderNative,
            driver: card
                .engine_ref
                .map_or_else(String::new, |r| r.driver.driver_kind().to_owned()),
            provider_instance_id: card.engine.provider_instance_id.to_string(),
            child_thread_id: None,
            child_session_id: None,
            model: listed.and_then(|(_, agent)| agent.model.clone()),
            duration_ms: None,
            prompt: String::new(),
            progress: None,
            result: None,
            workflow: None,
        },
    };
    let activity = apply_subagent_detail(&mut item, detail);
    bound_item_detail(&mut item);
    goat2_host_kit::genui_sanitize::sanitize_turn_item(&mut item);
    Some((item, activity))
}

/// Scans `thread_id`'s log backwards from `head` for the newest matching `ItemCompleted` and
/// restores any persisted blob body.
pub fn read_completed_item_with_blob(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    head: u64,
    item_id: &ItemId,
    run_id: Option<&RunId>,
) -> Result<CompletedItem, Box<CommandError>> {
    let mut before = head.saturating_add(1);
    let completed = loop {
        let (lines, more, first) = store
            .read_page_cursor(thread_id, before, 200)
            .map_err(|e| Box::new(store_error(e)))?;
        if let Some(item) = lines.into_iter().rev().find_map(|line| match line.event {
            LogEvent::ItemCompleted(item)
                if item.item.id == *item_id && run_id.is_none_or(|run| item.run_id == *run) =>
            {
                Some(*item)
            }
            _ => None,
        }) {
            break item;
        }
        if !more {
            return Err(Box::new(command_error(
                Reason::RequestNotFound,
                "item not found",
            )));
        }
        before = first.filter(|seq| *seq < before).ok_or_else(|| {
            Box::new(command_error(
                Reason::Internal,
                "thread history page did not advance",
            ))
        })?;
    };
    let mut item = completed.item;
    // A line that was cut points at the whole item; the text or output is then put in as below.
    if let Some(full) = &completed.full_item {
        let bytes = store
            .read_blob(thread_id, full)
            .map_err(|e| Box::new(store_error(e)))?;
        item = serde_json::from_slice(&bytes).map_err(|_| {
            Box::new(command_error(
                Reason::Internal,
                "the whole item is not JSON",
            ))
        })?;
        bound_item(&mut item, WHOLE_ITEM_MAX);
    }
    if let Some(blob) = &completed.blob {
        let mut text = String::from_utf8(
            store
                .read_blob(thread_id, blob)
                .map_err(|e| Box::new(store_error(e)))?,
        )
        .map_err(|_| Box::new(command_error(Reason::Internal, "item blob is not UTF-8")))?;
        if !matches!(item.body, TurnItemBody::DynamicTool { .. }) {
            bound_detail(&mut text);
        }
        match &mut item.body {
            TurnItemBody::CommandExecution {
                output,
                output_omitted,
                ..
            } => {
                *output = Some(text);
                *output_omitted = None;
            }
            TurnItemBody::DynamicTool {
                output,
                output_omitted,
                ..
            } => {
                let value = serde_json::from_str(&text).map_err(|_| {
                    Box::new(command_error(
                        Reason::Internal,
                        "the kept tool output is not JSON",
                    ))
                })?;
                *output = Some(value);
                *output_omitted = None;
            }
            TurnItemBody::UserMessage { text: field, .. }
            | TurnItemBody::AssistantMessage { text: field, .. }
            | TurnItemBody::Reasoning { text: field, .. } => *field = text,
            TurnItemBody::ProposedPlan { markdown, .. } => *markdown = text,
            TurnItemBody::FileChange {
                diff_str,
                patch,
                patch_omitted,
                ..
            } => {
                if *patch_omitted == Some(true) {
                    *patch = Some(text);
                    *patch_omitted = None;
                } else {
                    *diff_str = Some(text);
                }
            }
            TurnItemBody::Subagent { result, .. } => *result = Some(text),
            TurnItemBody::SystemNotice { message, .. } => *message = text,
            TurnItemBody::Compaction { summary, .. } => *summary = Some(text),
            _ => {
                return Err(Box::new(command_error(
                    Reason::Internal,
                    "item has an unexpected blob",
                )));
            }
        }
    }
    Ok((item, completed.engine_locator))
}

pub fn is_item_omitted(item: &TurnItem) -> bool {
    match &item.body {
        TurnItemBody::CommandExecution { output_omitted, .. }
        | TurnItemBody::DynamicTool { output_omitted, .. } => *output_omitted == Some(true),
        TurnItemBody::FileChange { patch_omitted, .. } => *patch_omitted == Some(true),
        _ => false,
    }
}

/// Merges a re-read engine body into a stored `TurnItem`, scrubbing secrets and verifying the
/// omitted body was actually returned.
pub fn merge_engine_item_body(
    item: &mut TurnItem,
    read_body: TurnItemBody,
    scrub_approval: impl Fn(&str) -> String,
    has_approval_values: bool,
) -> Result<(), Box<CommandError>> {
    match (&mut item.body, read_body) {
        (
            TurnItemBody::CommandExecution {
                output,
                output_omitted,
                ..
            },
            TurnItemBody::CommandExecution { output: full, .. },
        ) => {
            *output = full;
            *output_omitted = None;
            if let Some(output) = output {
                crate::secrets::redact_in_place(output);
            }
        }
        (
            TurnItemBody::DynamicTool {
                input,
                output,
                output_omitted,
                ..
            },
            TurnItemBody::DynamicTool {
                input: full_input,
                output: full,
                ..
            },
        ) => {
            if !full_input.is_null() {
                *input = full_input;
            }
            *output = full;
            *output_omitted = None;
        }
        (
            TurnItemBody::FileChange {
                patch,
                patch_omitted,
                ..
            },
            TurnItemBody::FileChange { patch: full, .. },
        ) => {
            *patch = full.map(|raw| {
                let scrubbed = if has_approval_values {
                    scrub_unified_patch_with(&raw, &scrub_approval)
                } else {
                    raw
                };
                scrub_unified_patch_with(&scrubbed, crate::secrets::redact::redact_text)
            });
            *patch_omitted = None;
        }
        _ => {
            return Err(Box::new(command_error(
                Reason::Internal,
                "the engine returned a different item type",
            )));
        }
    }
    let missing = match &item.body {
        TurnItemBody::CommandExecution { output, .. } => output.is_none(),
        TurnItemBody::DynamicTool { output, .. } => output.is_none(),
        TurnItemBody::FileChange { patch, .. } => patch.is_none(),
        _ => false,
    };
    if missing {
        return Err(Box::new(command_error(
            Reason::NotAvailable,
            "the engine did not return the omitted tool output",
        )));
    }
    Ok(())
}

/// Applies the 256 KiB transport bound to `item`'s detail fields.
pub fn bound_item_detail(item: &mut TurnItem) {
    match &mut item.body {
        TurnItemBody::CommandExecution {
            output: Some(output),
            ..
        } => bound_detail(output),
        TurnItemBody::DynamicTool { input, output, .. } => {
            let used = output
                .as_mut()
                .map_or(0, |output| bound_value(output, DETAIL_MAX));
            if !input.is_null() {
                bound_value(
                    input,
                    DETAIL_MAX
                        .saturating_sub(used)
                        .max(DETAIL_MARKER.len() + 64),
                );
            }
        }
        TurnItemBody::FileChange { patch, .. }
            if patch.as_ref().is_some_and(|p| p.len() > DETAIL_MAX) =>
        {
            *patch = None;
        }
        TurnItemBody::Subagent {
            result: Some(result),
            ..
        } => bound_detail(result),
        _ => {}
    }
}

/// Merges optional native subagent transcript detail into a `Subagent` item body.
pub fn apply_subagent_detail(item: &mut TurnItem, detail: SubagentDetail) -> SubagentActivity {
    if let TurnItemBody::Subagent {
        result,
        model,
        duration_ms,
        ..
    } = &mut item.body
    {
        if result.is_none() {
            *result = detail.result.map(|mut text| {
                bound_detail(&mut text);
                text
            });
        }
        if model.is_none() {
            *model = detail.model.filter(|m| {
                !m.trim().is_empty()
                    && m.encode_utf16().count() <= 200
                    && !m
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            });
        }
        if duration_ms.is_none() {
            *duration_ms = detail.duration_ms;
        }
    }
    detail.activity
}
