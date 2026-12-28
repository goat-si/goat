//! 65% context fork pre-compaction evaluation and 9-section structured checkpoint summary builder.
//!
//! All extracted text and the final rendered markdown pass through full host redaction
//! (`ApprovalValues` + stored provider secrets + credential/private-path ruleset) and stay bounded
//! to the handoff prompt / summary budgets without exposing internal `blobs/...` paths.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use goat2_contracts::text::{clamp_bytes, clamp_chars};
use goat2_contracts::{
    AssistantMessagePhase, DeliveryOutcome, InputId, InputSource, LogEvent, LogLine,
    PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD, PlanStepStatus, RunOutcome,
    StructuredCheckpointSummary, ThreadId, ThreadTokenUsageSnapshot, TurnItemBody, TurnItemStatus,
};
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_host_secrets::redact::redact_text_with_sorted;
use goat2_host_store::ThreadStore;

use super::stale_reasoning::without_reasoning;

const MAX_SCAN_PAGES: usize = 16;
const SCAN_PAGE_SIZE: usize = 128;
const MAX_BLOB_READ_BYTES: usize = 32_768;
const MAX_ITEMS_PER_SECTION: usize = 16;
const MAX_ENTRY_CHARS: usize = 360;
const TRUNCATED_SUFFIX: &str = "\n[checkpoint summary truncated]";

/// Context window pressure snapshot evaluated against the 65% pre-compaction threshold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextPressure {
    pub used_tokens: u64,
    pub max_tokens: u64,
    pub usage_ratio: f64,
    pub threshold_ratio: f64,
    pub should_pre_compact: bool,
}

/// Evaluate context usage against `PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD` (65%).
pub fn evaluate_context_pressure(
    usage: &ThreadTokenUsageSnapshot,
    fallback_max_tokens: Option<u64>,
) -> Option<ContextPressure> {
    let used_tokens = usage
        .last_used_tokens
        .or(usage.last_input_tokens)
        .unwrap_or(usage.used_tokens);
    let max_tokens = usage
        .max_tokens
        .or(usage.auto_compact_threshold)
        .or(fallback_max_tokens)
        .filter(|&v| v > 0)?;
    let usage_ratio = (used_tokens as f64 / max_tokens as f64).clamp(0.0, 1.0);
    Some(ContextPressure {
        used_tokens,
        max_tokens,
        usage_ratio,
        threshold_ratio: PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD,
        should_pre_compact: usage_ratio >= PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD,
    })
}

/// True when `usage` is at or above the 65% pre-compaction context fork threshold.
pub fn is_pre_compaction_recommended(
    usage: Option<&ThreadTokenUsageSnapshot>,
    fallback_max_tokens: Option<u64>,
) -> bool {
    usage
        .and_then(|u| evaluate_context_pressure(u, fallback_max_tokens))
        .is_some_and(|p| p.should_pre_compact)
}

/// Validate a pre-compaction fork request against archived state and the 65% threshold.
/// Returns `Ok(ContextPressure)` when allowed, or `Err((message, passing_refusal))`.
pub fn validate_pre_compact_fork(
    source: &goat2_contracts::ThreadCard,
    force: bool,
) -> Result<ContextPressure, (&'static str, bool)> {
    if source.archived_at.is_some() {
        return Err((
            "unarchive the thread before creating a pre-compaction context fork",
            false,
        ));
    }
    let pressure = source
        .context_usage
        .as_deref()
        .and_then(|u| evaluate_context_pressure(u, None));
    if !force && !pressure.is_some_and(|p| p.should_pre_compact) {
        return Err((
            "context usage is below the 65% pre-compaction threshold; pass force=true to fork anyway",
            true,
        ));
    }
    Ok(pressure.unwrap_or(ContextPressure {
        used_tokens: 0,
        max_tokens: 0,
        usage_ratio: 0.0,
        threshold_ratio: PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD,
        should_pre_compact: false,
    }))
}

/// Build and render a redacted 9-section structured checkpoint summary for `source_id`.
pub fn build_and_render_checkpoint_summary(
    store: &dyn ThreadStore,
    source_id: &ThreadId,
    approval_values: &ApprovalValues,
    provider_secrets: &[String],
) -> Result<(StructuredCheckpointSummary, String), String> {
    let summary = build_structured_checkpoint_summary(
        store,
        source_id,
        None,
        approval_values,
        provider_secrets,
    )?;
    let markdown = render_structured_checkpoint_markdown(
        &summary,
        approval_values,
        provider_secrets,
        super::handoff::HANDOFF_PROMPT_MAX_BYTES,
    );
    Ok((summary, markdown))
}

fn sorted_secret_slices(secrets: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = secrets
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    out.sort_unstable_by_key(|s| Reverse(s.len()));
    out
}

fn scrub(text: &str, approval_values: &ApprovalValues, sorted_secrets: &[&str]) -> String {
    let redacted = redact_text_with_sorted(text, Some(approval_values), sorted_secrets);
    // Strip any internal blob path fragment defensively (POSIX and Windows separators).
    let collapsed = redacted
        .replace("blobs/", "[redacted-blob]/")
        .replace("blobs\\", "[redacted-blob]/");
    collapsed.trim().to_owned()
}

fn push_unique(target: &mut Vec<String>, seen: &mut HashSet<String>, value: String) {
    let trimmed = value.trim();
    if trimmed.is_empty() || target.len() >= MAX_ITEMS_PER_SECTION {
        return;
    }
    let clamped = clamp_chars(trimmed, MAX_ENTRY_CHARS);
    if seen.insert(clamped.clone()) {
        target.push(clamped);
    }
}

fn read_recent_lines(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    through_seq: u64,
) -> Result<Vec<LogLine>, String> {
    let mut before = through_seq.saturating_add(1);
    let mut pages = Vec::new();
    for _ in 0..MAX_SCAN_PAGES {
        if before <= 1 {
            break;
        }
        let (lines, more) = store
            .read_page(thread_id, before, SCAN_PAGE_SIZE)
            .map_err(|err| format!("failed to read thread history: {err}"))?;
        let Some(first) = lines.first() else {
            break;
        };
        before = first.seq;
        pages.push(lines);
        if !more {
            break;
        }
    }
    pages.reverse();
    Ok(pages.into_iter().flatten().collect())
}

fn read_item_text(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    blob: Option<&goat2_contracts::BlobRef>,
    fallback: &str,
) -> String {
    if let Some(blob) = blob
        && blob.size_bytes <= MAX_BLOB_READ_BYTES as u64
        && let Ok(bytes) = store.read_blob_bounded(thread_id, blob, MAX_BLOB_READ_BYTES)
        && let Ok(text) = String::from_utf8(bytes)
    {
        return text;
    }
    fallback.to_owned()
}

/// Keep only structured evidence of successful reads on the active branch.
/// Tool output, shell text and skill bodies never enter the manifest.
fn read_skills(
    lines: &[LogLine],
    approval_values: &ApprovalValues,
    sorted_secrets: &[&str],
) -> Option<String> {
    let mut entries = Vec::new();
    let mut remaining = 1024usize;
    let mut remember = |raw: &str, is_path: bool| {
        if entries.len() >= MAX_ITEMS_PER_SECTION
            || raw.is_empty()
            || raw.len() > MAX_ENTRY_CHARS
            || raw.chars().any(char::is_control)
            || (is_path && raw.rsplit(['/', '\\']).next() != Some("SKILL.md"))
        {
            return;
        }
        let entry = scrub(raw, approval_values, sorted_secrets)
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let cost = entry.len() + 3;
        if !entry.is_empty() && cost <= remaining && !entries.contains(&entry) {
            remaining -= cost;
            entries.push(entry);
        }
    };
    for line in lines.iter().rev() {
        let LogEvent::ItemCompleted(done) = &line.event else {
            continue;
        };
        if done.item.status != TurnItemStatus::Completed {
            continue;
        }
        match &done.item.body {
            TurnItemBody::CommandExecution {
                command_actions: Some(actions),
                exit_code: None | Some(0),
                output_indicates_failure: None | Some(false),
                ..
            } => {
                for action in actions {
                    if let goat2_contracts::CommandAction::Read { path } = action {
                        remember(path, true);
                    }
                }
            }
            TurnItemBody::DynamicTool {
                tool_name: Some(name),
                input,
                ..
            } => {
                let (keys, is_path): (&[&str], _) = match name.as_str() {
                    "Read" | "read_file" | "workspace.read" | "goat_workspace_read" => {
                        (&["path", "file_path", "filePath"], true)
                    }
                    "Skill" => (&["skill"], false),
                    _ => continue,
                };
                if let Some(value) = keys.iter().find_map(|key| input.get(*key)?.as_str()) {
                    remember(value, is_path);
                }
            }
            _ => {}
        }
    }
    (!entries.is_empty())
        .then(|| format!("<read_skills>\n- {}\n</read_skills>", entries.join("\n- ")))
}

/// Build a deterministic, redacted 9-section structured checkpoint summary for `thread_id`.
///
/// If `thread_id` is a pre-compaction fork with no prior delivered conversation of its own
/// (including during its first turn, after `RunStarted` has already incremented `fold.counters.runs`),
/// reads its immediate `forked_from` source thread up to the fork boundary sequence.
pub fn build_structured_checkpoint_summary(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    current_run_id: Option<&goat2_contracts::RunId>,
    approval_values: &ApprovalValues,
    provider_secrets: &[String],
) -> Result<StructuredCheckpointSummary, String> {
    let sorted = sorted_secret_slices(provider_secrets);
    let card = store
        .card(thread_id)
        .ok_or_else(|| format!("thread {thread_id} not found"))?;
    let fold = store.fold(thread_id).unwrap_or_default();

    let use_fork_parent = card.has_delivered_conversation != Some(true)
        && (fold.counters.runs == 0 || current_run_id.is_some());
    let (source_id, through_seq, source_card, source_fold) = if use_fork_parent
        && let Some(link) = &card.forked_from
        && let Some(parent_card) = store.card(&link.thread_id)
    {
        let parent_fold = store.fold(&link.thread_id).unwrap_or_default();
        (
            link.thread_id.clone(),
            link.seq.min(parent_card.applied_seq),
            parent_card,
            parent_fold,
        )
    } else {
        (thread_id.clone(), card.applied_seq, card, fold)
    };

    let raw_lines = read_recent_lines(store, &source_id, through_seq)?;
    let active_lines = super::branch::active_branch_lines_at(&raw_lines, None, Some(through_seq));
    let lines = &active_lines[..];

    let mut edits: HashMap<InputId, String> = HashMap::new();
    let mut cancelled_inputs: HashSet<InputId> = HashSet::new();
    type Accepted<'a> = (InputId, String, Option<&'a goat2_contracts::QuotedMessage>);
    let mut accepted_users: Vec<Accepted<'_>> = Vec::new();
    let mut delivered_inputs: HashSet<InputId> = HashSet::new();

    let mut concepts = Vec::new();
    let mut concepts_seen = HashSet::new();
    let mut files = Vec::new();
    let mut files_seen = HashSet::new();
    let mut errors = Vec::new();
    let mut errors_seen = HashSet::new();
    let mut solving = Vec::new();
    let mut solving_seen = HashSet::new();
    let mut user_messages = Vec::new();
    let mut user_seen = HashSet::new();
    let mut pending_tasks = Vec::new();
    let mut pending_seen = HashSet::new();
    let mut latest_todos: Vec<(PlanStepStatus, String)> = Vec::new();
    let mut latest_work = String::new();

    if let Some(ws) = &source_card.workspace
        && let Some(branch) = &ws.branch
    {
        push_unique(
            &mut concepts,
            &mut concepts_seen,
            scrub(&format!("Git branch: {branch}"), approval_values, &sorted),
        );
    }
    push_unique(
        &mut concepts,
        &mut concepts_seen,
        scrub(
            &format!(
                "Provider model: {}/{}",
                source_card.engine.provider_instance_id.as_str(),
                source_card.engine.model_selection.model
            ),
            approval_values,
            &sorted,
        ),
    );

    for line in lines {
        match &line.event {
            LogEvent::InputAccepted(input) if input.from == InputSource::User => {
                let quote = input.quoted_message.as_deref();
                accepted_users.push((input.input_id.clone(), input.text.clone(), quote));
            }
            LogEvent::InputChanged(change) => {
                if change.cancelled == Some(true) {
                    cancelled_inputs.insert(change.input_id.clone());
                } else if let Some(text) = &change.text {
                    edits.insert(change.input_id.clone(), text.clone());
                }
            }
            LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
                delivered_inputs.insert(d.input_id.clone());
            }
            LogEvent::ItemCompleted(completed) => match &completed.item.body {
                TurnItemBody::UserMessage { text, .. } => {
                    let body = read_item_text(store, &source_id, completed.blob.as_ref(), text);
                    push_unique(
                        &mut user_messages,
                        &mut user_seen,
                        scrub(&body, approval_values, &sorted),
                    );
                }
                TurnItemBody::AssistantMessage {
                    text,
                    phase,
                    streaming: false,
                    ..
                } => {
                    let body = read_item_text(store, &source_id, completed.blob.as_ref(), text);
                    let cleaned = scrub(&without_reasoning(&body), approval_values, &sorted);
                    if !cleaned.is_empty() {
                        if matches!(phase, Some(AssistantMessagePhase::FinalAnswer) | None) {
                            latest_work = clamp_chars(&cleaned, MAX_ENTRY_CHARS);
                        }
                        push_unique(&mut solving, &mut solving_seen, cleaned);
                    }
                }
                TurnItemBody::ProposedPlan {
                    markdown,
                    streaming: false,
                    ..
                } => {
                    let body = read_item_text(store, &source_id, completed.blob.as_ref(), markdown);
                    let cleaned = scrub(&without_reasoning(&body), approval_values, &sorted);
                    if !cleaned.is_empty() {
                        push_unique(
                            &mut concepts,
                            &mut concepts_seen,
                            format!("Plan: {}", clamp_chars(&cleaned, 200)),
                        );
                    }
                }
                TurnItemBody::TodoList { steps, .. } => {
                    latest_todos = steps
                        .iter()
                        .map(|s| (s.status.clone(), scrub(&s.text, approval_values, &sorted)))
                        .collect();
                }
                TurnItemBody::FileChange {
                    file_name, changes, ..
                } => {
                    if !file_name.trim().is_empty() {
                        push_unique(
                            &mut files,
                            &mut files_seen,
                            scrub(file_name, approval_values, &sorted),
                        );
                    }
                    if let Some(details) = changes {
                        for detail in details {
                            if !detail.path.trim().is_empty() {
                                push_unique(
                                    &mut files,
                                    &mut files_seen,
                                    scrub(&detail.path, approval_values, &sorted),
                                );
                            }
                        }
                    }
                }
                TurnItemBody::FileSearch {
                    pattern: Some(pattern),
                    ..
                } => {
                    push_unique(
                        &mut concepts,
                        &mut concepts_seen,
                        scrub(&format!("Search: {pattern}"), approval_values, &sorted),
                    );
                }
                TurnItemBody::CommandExecution {
                    input, exit_code, ..
                } if completed.item.status == TurnItemStatus::Failed
                    || exit_code.is_some_and(|code| code != 0) =>
                {
                    let cmd = if input.trim().is_empty() {
                        "command"
                    } else {
                        input.as_str()
                    };
                    let code_note = exit_code
                        .map(|c| format!(" (exit {c})"))
                        .unwrap_or_default();
                    push_unique(
                        &mut errors,
                        &mut errors_seen,
                        scrub(
                            &format!("Command failed: {cmd}{code_note}"),
                            approval_values,
                            &sorted,
                        ),
                    );
                }
                TurnItemBody::Error { failure, .. } => {
                    push_unique(
                        &mut errors,
                        &mut errors_seen,
                        scrub(&failure.message, approval_values, &sorted),
                    );
                }
                _ => {}
            },
            LogEvent::RunFinished(finished) if finished.outcome == RunOutcome::Failed => {
                if let Some(reason) = &finished.reason {
                    push_unique(
                        &mut errors,
                        &mut errors_seen,
                        scrub(&format!("Run failed: {reason}"), approval_values, &sorted),
                    );
                }
            }
            _ => {}
        }
    }

    // Backfill user messages from delivered `input.accepted` (+ edits) when provider does not emit
    // `TurnItemBody::UserMessage`.
    for (id, original, quote) in accepted_users {
        if cancelled_inputs.contains(&id) {
            continue;
        }
        if delivered_inputs.is_empty() || delivered_inputs.contains(&id) {
            let text = edits.get(&id).unwrap_or(&original);
            let text = goat2_contracts::transcript_text(quote, text);
            push_unique(
                &mut user_messages,
                &mut user_seen,
                scrub(&text, approval_values, &sorted),
            );
        }
    }

    for (status, text) in &latest_todos {
        if *status != PlanStepStatus::Completed {
            push_unique(&mut pending_tasks, &mut pending_seen, text.clone());
        }
    }
    for queued in super::queue_revision::pending_queued_inputs(&source_fold) {
        if queued.source == InputSource::User {
            push_unique(
                &mut pending_tasks,
                &mut pending_seen,
                scrub(
                    &format!(
                        "Queued follow-up: {}",
                        goat2_contracts::transcript_text(
                            queued.quoted_message.as_deref(),
                            &queued.text
                        )
                    ),
                    approval_values,
                    &sorted,
                ),
            );
        }
    }
    if let Some(goal) = &source_card.goal {
        push_unique(
            &mut concepts,
            &mut concepts_seen,
            scrub(
                &format!("Goal ({}): {}", goal.status.as_str(), goal.objective),
                approval_values,
                &sorted,
            ),
        );
    }

    let primary_request_and_intent = user_messages
        .first()
        .cloned()
        .or_else(|| {
            source_card
                .goal
                .as_ref()
                .map(|g| scrub(&g.objective, approval_values, &sorted))
        })
        .unwrap_or_else(|| scrub(&source_card.title, approval_values, &sorted));

    let current_work = if !latest_work.is_empty() {
        latest_work
    } else if let Some((_, running_step)) = latest_todos
        .iter()
        .find(|(status, _)| *status == PlanStepStatus::Running)
    {
        running_step.clone()
    } else {
        scrub(
            &format!("Thread '{}' at sequence {}", source_card.title, through_seq),
            approval_values,
            &sorted,
        )
    };

    let optional_next_step = pending_tasks.first().cloned().or_else(|| {
        source_card
            .goal
            .as_ref()
            .filter(|g| g.status != goat2_contracts::ProviderGoalStatus::Complete)
            .map(|g| {
                scrub(
                    &format!("Continue goal: {}", g.objective),
                    approval_values,
                    &sorted,
                )
            })
    });

    // Keep the reminder early so the handoff's byte limit trims older detail first.
    if let Some(manifest) = read_skills(lines, approval_values, &sorted) {
        concepts.insert(0, manifest);
        concepts.truncate(MAX_ITEMS_PER_SECTION);
    }

    Ok(StructuredCheckpointSummary {
        primary_request_and_intent,
        key_technical_concepts: concepts,
        files_and_code_sections: files,
        errors_and_fixes: errors,
        problem_solving: solving,
        all_user_messages: user_messages,
        pending_tasks,
        current_work,
        optional_next_step,
    })
}

fn push_list_section(out: &mut String, heading: &str, items: &[String]) {
    let _ = writeln!(out, "## {heading}");
    if items.is_empty() {
        out.push_str("- None recorded.\n\n");
    } else {
        for item in items {
            let _ = writeln!(out, "- {item}");
        }
        out.push('\n');
    }
}

/// Render all 9 structured checkpoint summary sections into bounded, redacted markdown.
pub fn render_structured_checkpoint_markdown(
    summary: &StructuredCheckpointSummary,
    approval_values: &ApprovalValues,
    provider_secrets: &[String],
    max_bytes: usize,
) -> String {
    let mut out = String::from("# Structured Checkpoint Summary\n\n");
    let _ = writeln!(
        out,
        "## 1. Primary Request and Intent\n{}\n",
        if summary.primary_request_and_intent.trim().is_empty() {
            "None recorded."
        } else {
            summary.primary_request_and_intent.trim()
        }
    );
    push_list_section(
        &mut out,
        "2. Key Technical Concepts",
        &summary.key_technical_concepts,
    );
    push_list_section(
        &mut out,
        "3. Files and Code Sections",
        &summary.files_and_code_sections,
    );
    push_list_section(&mut out, "4. Errors and Fixes", &summary.errors_and_fixes);
    push_list_section(&mut out, "5. Problem Solving", &summary.problem_solving);
    push_list_section(&mut out, "6. All User Messages", &summary.all_user_messages);
    push_list_section(&mut out, "7. Pending Tasks", &summary.pending_tasks);
    let _ = writeln!(
        out,
        "## 8. Current Work\n{}\n",
        if summary.current_work.trim().is_empty() {
            "None recorded."
        } else {
            summary.current_work.trim()
        }
    );
    let _ = writeln!(
        out,
        "## 9. Optional Next Step\n{}",
        summary
            .optional_next_step
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("None.")
    );

    let sorted = sorted_secret_slices(provider_secrets);
    let redacted = scrub(&out, approval_values, &sorted);
    if redacted.len() <= max_bytes {
        return redacted;
    }
    let keep = max_bytes.saturating_sub(TRUNCATED_SUFFIX.len());
    format!("{}{TRUNCATED_SUFFIX}", clamp_bytes(&redacted, keep))
}

/// Build the `ThreadCreated` + `ProviderSwitched(CheckpointSummary)` pair for a fresh
/// pre-compaction context fork (`engine_ref: None`, same provider/model/workspace/project).
pub fn build_pre_compact_fork_records(
    source: &goat2_contracts::ThreadCard,
    title: Option<&str>,
    capability_ceiling: goat2_contracts::bot::BotSessionCapabilities,
    client_request_id: String,
    handoff_id: goat2_contracts::ContextHandoffId,
) -> (goat2_contracts::ThreadCreated, goat2_contracts::LogEvent) {
    let title = match title.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => clamp_chars(custom, goat2_contracts::limits::CARD_TITLE_MAX_CHARS),
        None => clamp_chars(
            &format!("{} (checkpoint)", source.title),
            goat2_contracts::limits::CARD_TITLE_MAX_CHARS,
        ),
    };
    let created = goat2_contracts::ThreadCreated {
        capability_ceiling: Some(capability_ceiling),
        kind: goat2_contracts::ThreadKind::User,
        title,
        project_id: source.project_id.clone(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        forked_from: Some(goat2_contracts::ForkedFrom {
            thread_id: source.id.clone(),
            epoch: Some(source.epoch.clone()),
            seq: source.applied_seq,
            run_id: None,
        }),
        engine_ref: None,
        workspace: source.workspace.clone(),
        client_request_id: Some(client_request_id),
        request_hash: None,
        engine: goat2_contracts::EngineConfig {
            model_selection: source.engine.model_selection.without_persistence(),
            ..source.engine.clone()
        },
        follow_up_mode: source.follow_up_mode.clone(),
        google_workspace_connectors: None,
    };
    let switch = LogEvent::ProviderSwitched(Box::new(goat2_contracts::ProviderSwitched {
        context_handoff_id: handoff_id,
        provider_instance_id: source.engine.provider_instance_id.clone(),
        model_selection: created.engine.model_selection.clone(),
        from_provider_instance_id: source.engine.provider_instance_id.clone(),
        from_model_selection: created.engine.model_selection.clone(),
        strategy: goat2_contracts::HandoffStrategy::CheckpointSummary,
    }));
    (created, switch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(used: u64, max: u64) -> ThreadTokenUsageSnapshot {
        serde_json::from_value(serde_json::json!({
            "usedTokens": used,
            "maxTokens": max,
            "lastUsedTokens": used,
        }))
        .expect("valid usage snapshot")
    }

    #[test]
    fn context_pressure_triggers_at_exactly_65_percent() {
        let below = evaluate_context_pressure(&usage(64_999, 100_000), None).unwrap();
        assert!(!below.should_pre_compact);
        assert_eq!(below.threshold_ratio, 0.65);

        let at = evaluate_context_pressure(&usage(65_000, 100_000), None).unwrap();
        assert!(at.should_pre_compact);
        assert!(is_pre_compaction_recommended(
            Some(&usage(65_000, 100_000)),
            None
        ));
    }

    #[test]
    fn renders_all_nine_sections_and_scrubs_provider_secrets() {
        let summary = StructuredCheckpointSummary {
            primary_request_and_intent: "Ship queued turns with secret-provider-token-999".into(),
            key_technical_concepts: vec!["CAS queueRevision".into()],
            files_and_code_sections: vec!["crates/goat2-contracts/src/queue.rs".into()],
            errors_and_fixes: vec!["Fixed mismatch".into()],
            problem_solving: vec!["Extracted pure logic".into()],
            all_user_messages: vec!["Wire RPCs".into()],
            pending_tasks: vec!["Run tests".into()],
            current_work: "Verifying".into(),
            optional_next_step: Some("Open PR".into()),
        };
        let approval = ApprovalValues::default();
        let secrets = vec!["secret-provider-token-999".to_owned()];
        let rendered = render_structured_checkpoint_markdown(&summary, &approval, &secrets, 16_000);
        for heading in [
            "## 1. Primary Request and Intent",
            "## 2. Key Technical Concepts",
            "## 3. Files and Code Sections",
            "## 4. Errors and Fixes",
            "## 5. Problem Solving",
            "## 6. All User Messages",
            "## 7. Pending Tasks",
            "## 8. Current Work",
            "## 9. Optional Next Step",
        ] {
            assert!(rendered.contains(heading), "missing {heading}");
        }
        assert!(!rendered.contains("secret-provider-token-999"));
    }

    #[test]
    fn checkpoint_remembers_only_successful_skill_reads() {
        use goat2_host_store::LaneAStore;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let store = LaneAStore::open(dir.path()).unwrap().0;
        let id = ThreadId::new("t");
        let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        store.create(&id, serde_json::from_value(json!({
            "kind":"user", "title":"checkpoint", "engine":card.engine, "followUpMode":"steer"
        })).unwrap()).unwrap();
        let read = |ordinal: usize, path: &str, code: i32| {
            serde_json::from_value(json!({
                "type":"item.completed", "runId":"r", "engineLocator":null,
                "item": {
                    "id":format!("item-{ordinal}"), "threadId":"t", "runId":"r",
                    "ordinal":ordinal, "status":"completed", "updatedAt":"2026-12-27T00:00:00Z",
                    "type":"command_execution", "input":"read", "exitCode":code,
                    "commandActions":[{"type":"read","path":path}]
                }
            }))
            .unwrap()
        };
        store
            .append(
                &id,
                vec![
                    read(1, "skills/a b/SKILL.md", 0),
                    read(2, "skills/a b/SKILL.md", 0),
                    read(3, "skills/failed/SKILL.md", 1),
                    read(4, "src/other.md", 0),
                    read(6, "skills/secret-provider-token-999/SKILL.md", 0),
                    serde_json::from_value(json!({
                        "type":"item.completed", "runId":"r",
                        "item": {
                            "id":"skill", "threadId":"t", "runId":"r",
                            "ordinal":7, "status":"completed", "updatedAt":"2026-12-27T00:00:00Z",
                            "type":"dynamic_tool", "toolName":"Skill",
                            "input":{"skill":"review&verify", "args":"private input"}
                        }
                    }))
                    .unwrap(),
                    read(5, r"skills\second\SKILL.md", 0),
                ],
            )
            .unwrap();
        let (_, text) = build_and_render_checkpoint_summary(
            &store,
            &id,
            &ApprovalValues::default(),
            &["secret-provider-token-999".into()],
        )
        .unwrap();
        let manifest = text
            .split_once("<read_skills>")
            .unwrap()
            .1
            .split_once("</read_skills>")
            .unwrap()
            .0;
        assert_eq!(manifest.matches("a b").count(), 1);
        assert!(manifest.contains("second"));
        assert!(manifest.contains("review&amp;verify"));
        assert!(
            !manifest.contains("secret-provider-token-999") && !manifest.contains("private input")
        );
        assert!(!manifest.contains("failed") && !manifest.contains("other.md"));
    }
}
