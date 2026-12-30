use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    BlobRef, DeliveryOutcome, InputId, InputSource, ItemCompleted, LogEvent, LogLine, RunId,
    RunOutcome, ThreadId, TurnItemBody, TurnItemStatus,
};
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_host_store::ThreadStore;

use super::super::instructions_framing::with_earlier_external_note;
use super::super::stale_reasoning::without_reasoning;
use super::redact_handoff_text;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoricalRole {
    User,
    Assistant,
}

impl HistoricalRole {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct HistoricalEntry {
    pub(super) role: HistoricalRole,
    pub(super) kind: &'static str,
    pub(super) item_id: String,
    pub(super) run_id: String,
    pub(super) status: String,
    pub(super) run_status: Option<String>,
    pub(super) text: String,
    /// When `true`, the backing blob alone exceeded `HANDOFF_PROMPT_MAX_BYTES` so we never loaded
    /// its bytes into memory; `select_and_render` omits it whole and lists its ID.
    pub(super) oversized: bool,
}

pub(super) fn extract_entries(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    lines: &[LogLine],
    current_run_id: &RunId,
    current_inputs: &HashSet<&InputId>,
    values: &ApprovalValues,
    prompt_budget: usize,
) -> Result<(u32, Vec<HistoricalEntry>), String> {
    type Accepted<'a> = (
        InputSource,
        String,
        Option<&'a goat2_contracts::QuotedMessage>,
    );
    let mut accepted_inputs: HashMap<InputId, Accepted<'_>> = HashMap::new();
    let mut prior_runs: u32 = 0;
    let mut run_outcomes: HashMap<RunId, String> = HashMap::new();

    for line in lines {
        match &line.event {
            LogEvent::InputAccepted(input) => {
                accepted_inputs.insert(
                    input.input_id.clone(),
                    (
                        input.from.clone(),
                        input.text.clone(),
                        input.quoted_message.as_deref(),
                    ),
                );
            }
            LogEvent::InputChanged(change) => {
                if let Some(text) = &change.text
                    && let Some(entry) = accepted_inputs.get_mut(&change.input_id)
                {
                    entry.1 = text.clone();
                }
            }
            LogEvent::RunStarted(started) if &started.run_id != current_run_id => {
                prior_runs = prior_runs.saturating_add(1);
            }
            LogEvent::RunFinished(finished) if &finished.run_id != current_run_id => {
                run_outcomes.insert(
                    finished.run_id.clone(),
                    outcome_label(&finished.outcome).to_owned(),
                );
            }
            _ => {}
        }
    }

    let mut entries = Vec::new();
    let mut delivered_user_texts: HashSet<(RunId, String)> = HashSet::new();

    for line in lines {
        match &line.event {
            LogEvent::InputDelivered(delivered)
                if delivered.outcome == DeliveryOutcome::Accepted
                    && &delivered.run_id != current_run_id
                    && !current_inputs.contains(&delivered.input_id) =>
            {
                if let Some((source, raw_text, quote)) = accepted_inputs.get(&delivered.input_id) {
                    let said = goat2_contracts::transcript_text(*quote, raw_text);
                    let text = format_user_input(source, &said);
                    delivered_user_texts.insert((delivered.run_id.clone(), raw_text.clone()));
                    let redacted = redact_handoff_text(values, &text);
                    entries.push(HistoricalEntry {
                        role: HistoricalRole::User,
                        kind: "user_message",
                        item_id: delivered.input_id.to_string(),
                        run_id: delivered.run_id.to_string(),
                        status: "completed".to_owned(),
                        run_status: run_outcomes.get(&delivered.run_id).cloned(),
                        text: redacted,
                        oversized: false,
                    });
                }
            }
            LogEvent::ItemCompleted(completed) if &completed.run_id != current_run_id => {
                if let Some(entry) = extract_item_entry(
                    store,
                    thread_id,
                    completed,
                    &run_outcomes,
                    &delivered_user_texts,
                    values,
                    prompt_budget,
                )? {
                    entries.push(entry);
                }
            }
            _ => {}
        }
    }

    Ok((prior_runs, entries))
}

pub(super) fn format_user_input(source: &InputSource, text: &str) -> String {
    match source {
        InputSource::User | InputSource::System => text.to_owned(),
        InputSource::Child { thread_id } => {
            format!("[Child thread {} report]\n{text}", thread_id.as_str())
        }
        InputSource::Slack { .. }
        | InputSource::Discord { .. }
        | InputSource::Telegram { .. }
        | InputSource::Sidecar { .. } => with_earlier_external_note(source, text),
    }
}

fn outcome_label(outcome: &RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Completed => "completed",
        RunOutcome::Failed => "failed",
        RunOutcome::Interrupted => "interrupted",
        RunOutcome::KnownUnknown => "unknown",
        RunOutcome::Unknown(_) => "unknown",
    }
}

fn item_status_label(status: &TurnItemStatus) -> &'static str {
    match status {
        TurnItemStatus::Idle => "idle",
        TurnItemStatus::Pending => "pending",
        TurnItemStatus::Running => "running",
        TurnItemStatus::Waiting => "waiting",
        TurnItemStatus::Completed => "completed",
        TurnItemStatus::Failed => "failed",
        TurnItemStatus::Cancelled => "cancelled",
        TurnItemStatus::Interrupted => "interrupted",
        TurnItemStatus::Unknown(_) => "unknown",
    }
}

fn extract_item_entry(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    completed: &ItemCompleted,
    run_outcomes: &HashMap<RunId, String>,
    delivered_user_texts: &HashSet<(RunId, String)>,
    values: &ApprovalValues,
    prompt_budget: usize,
) -> Result<Option<HistoricalEntry>, String> {
    let run_status = run_outcomes.get(&completed.run_id).cloned();
    let status = item_status_label(&completed.item.status).to_owned();
    let item_id = completed.item.id.to_string();
    let run_id = completed.run_id.to_string();

    match &completed.item.body {
        TurnItemBody::UserMessage { text, .. } => {
            if delivered_user_texts.contains(&(completed.run_id.clone(), text.clone())) {
                return Ok(None);
            }
            let (resolved, oversized) = resolve_blob_or_inline(
                store,
                thread_id,
                completed.blob.as_ref(),
                text,
                prompt_budget,
            )?;
            Ok(Some(HistoricalEntry {
                role: HistoricalRole::User,
                kind: "user_message",
                item_id,
                run_id,
                status,
                run_status,
                text: redact_handoff_text(values, &resolved),
                oversized,
            }))
        }
        TurnItemBody::AssistantMessage {
            text,
            streaming: false,
            ..
        } => {
            let (resolved, oversized) = resolve_blob_or_inline(
                store,
                thread_id,
                completed.blob.as_ref(),
                text,
                prompt_budget,
            )?;
            let said = without_reasoning(&resolved);
            if said.is_empty() && !resolved.is_empty() {
                return Ok(None);
            }
            Ok(Some(HistoricalEntry {
                role: HistoricalRole::Assistant,
                kind: "assistant_message",
                item_id,
                run_id,
                status,
                run_status,
                text: redact_handoff_text(values, &said),
                oversized,
            }))
        }
        TurnItemBody::CommandExecution {
            input,
            output,
            exit_code,
            ..
        } => {
            let inline_out = output.as_deref().unwrap_or("");
            let (resolved_out, oversized) = resolve_blob_or_inline(
                store,
                thread_id,
                completed.blob.as_ref(),
                inline_out,
                prompt_budget,
            )?;
            let code = exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "unknown".to_owned());
            let formatted = format!("Command: {input}\nExit code: {code}\n{resolved_out}");
            Ok(Some(HistoricalEntry {
                role: HistoricalRole::Assistant,
                kind: "command_execution",
                item_id,
                run_id,
                status,
                run_status,
                text: redact_handoff_text(values, &formatted),
                oversized,
            }))
        }
        TurnItemBody::FileChange {
            file_name, changes, ..
        } => {
            let summary = match changes {
                Some(list) if !list.is_empty() => list
                    .iter()
                    .map(|c| c.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => file_name.clone(),
            };
            Ok(Some(HistoricalEntry {
                role: HistoricalRole::Assistant,
                kind: "file_change",
                item_id,
                run_id,
                status,
                run_status,
                text: redact_handoff_text(values, &format!("File change: {summary}")),
                oversized: false,
            }))
        }
        TurnItemBody::ProposedPlan {
            markdown,
            streaming: false,
            ..
        } => {
            let (resolved, oversized) = resolve_blob_or_inline(
                store,
                thread_id,
                completed.blob.as_ref(),
                markdown,
                prompt_budget,
            )?;
            Ok(Some(HistoricalEntry {
                role: HistoricalRole::Assistant,
                kind: "proposed_plan",
                item_id,
                run_id,
                status,
                run_status,
                text: redact_handoff_text(values, &without_reasoning(&resolved)),
                oversized,
            }))
        }
        TurnItemBody::Error { failure, .. } => Ok(Some(HistoricalEntry {
            role: HistoricalRole::Assistant,
            kind: "error",
            item_id,
            run_id,
            status,
            run_status,
            text: redact_handoff_text(values, &failure.message),
            oversized: false,
        })),
        _ => Ok(None),
    }
}

/// Read an item's blob if it fits inside `prompt_budget`; if the blob alone exceeds `prompt_budget`
/// mark `oversized = true` so we never allocate a huge blob only to omit it whole.
fn resolve_blob_or_inline(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    blob: Option<&BlobRef>,
    inline: &str,
    prompt_budget: usize,
) -> Result<(String, bool), String> {
    let Some(blob) = blob else {
        return Ok((inline.to_owned(), false));
    };
    if blob.size_bytes > prompt_budget as u64 {
        return Ok((String::new(), true));
    }
    let bytes = store
        .read_blob_bounded(thread_id, blob, prompt_budget)
        .map_err(|err| format!("cannot read handoff history blob: {err}"))?;
    if bytes.len() as u64 != blob.size_bytes {
        return Err("handoff history blob has incorrect size".to_owned());
    }
    let text =
        String::from_utf8(bytes).map_err(|_| "handoff history blob is not UTF-8".to_owned())?;
    Ok((text, false))
}
