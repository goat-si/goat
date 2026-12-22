//! Redacted, branch-isolated thread history renderer for PR text generation (moved out of
//! `goat2-host-core/src/git_text.rs`).

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{
    DeliveryOutcome, InputId, InputSource, LogEvent, ModelSelection, ThreadCard, ThreadId,
};
use goat2_engine_api::TextGenerationRequest;
use goat2_host_engines::providers::Providers;
use goat2_host_forge::git_actions::GitActionError;
use goat2_host_kit::settings::SettingsStore;
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_host_store::ThreadStore;
use goat2_host_worktree::git_text_history::{self, Message};
use goat2_host_worktree::text_generation_route::resolve_text_generation_route;
use serde_json::Value;

use super::branch::active_branch_lines_at;
use super::fork::source::read_source_lines;
use super::handoff::redact_handoff_text;
use super::instructions_framing::{MessageSender, with_message_sender_note};

/// The readiness behind `HostStatus.gitTextGeneration` and `EngineGitTextGenerator::available`.
pub fn providers_ready(providers: &Providers, settings: &SettingsStore) -> bool {
    providers.with_current(|list| list.is_some())
        && text_generation_route(providers, settings).is_some()
}

/// The background model this host runs now for git/PR text generation.
pub fn text_generation_route(
    providers: &Providers,
    settings: &SettingsStore,
) -> Option<ModelSelection> {
    let saved = settings.get().text_generation_model_selection;
    let can_start = |id: &str| providers.factory_for_start(id).is_ok();
    let listed: Option<Vec<String>> = providers.with_current(|list| {
        let ids = list?.iter().map(|entry| entry.instance_id.to_string());
        Some(ids.collect())
    });
    let Some(mut startable) = listed else {
        return can_start(saved.instance_id.as_str()).then_some(saved);
    };
    // Asked with the list released (see [Providers::with_current]). An instance listed since then
    // counts as not startable until the next call.
    startable.retain(|id| can_start(id));
    providers.with_current(|list| {
        resolve_text_generation_route(&saved, list?, |id| startable.iter().any(|s| s == id))
    })
}

/// Executes a schema-validated background text-generation request for git/PR actions.
pub async fn generate_git_text(
    providers: &Providers,
    settings: &SettingsStore,
    cwd: &Path,
    prompt: &str,
    output_schema: Value,
    reasoning_effort: impl FnOnce(Option<&[goat2_contracts::ProviderOptionSelection]>) -> Option<String>,
    is_valid: impl FnOnce(&Value, &Value) -> bool,
) -> Result<Value, GitActionError> {
    let failure = || GitActionError::Unavailable("Text generation failed.".into());
    let selection = text_generation_route(providers, settings).ok_or_else(failure)?;
    let (factory, target, _) = providers
        .factory_for_start(selection.instance_id.as_str())
        .map_err(|_| failure())?;
    let timeout = Duration::from_secs(180);
    let request = TextGenerationRequest {
        thread_id: None,
        model: selection.model,
        reasoning_effort: reasoning_effort(selection.options.as_deref()),
        prompt: prompt.to_owned(),
        output_schema: output_schema.clone(),
        cwd: cwd.to_owned(),
        timeout,
    };
    let answer = tokio::time::timeout(timeout, factory.generate_text(&target, request))
        .await
        .map_err(|_| failure())?
        .map_err(|_| failure())?;
    if !is_valid(&output_schema, &answer) {
        return Err(failure());
    }
    Ok(answer)
}

/// The bounded, redacted active-branch thread history for PR text (must run on a blocking thread).
pub fn thread_context_from_store(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    card: &ThreadCard,
    values: &ApprovalValues,
) -> Option<String> {
    let redact = |text: &str| redact_handoff_text(values, text);
    let title = redact(&card.title.to_string());
    let end = card.applied_seq + 1;

    let mut delivered: HashMap<InputId, (u64, String)> = HashMap::new();
    let mut edits: HashMap<InputId, String> = HashMap::new();
    let mut found = Vec::new();
    let mut text_bytes = 0usize;

    let mut process_line = |line: goat2_contracts::LogLine| -> Option<bool> {
        match line.event {
            LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
                delivered
                    .entry(d.input_id)
                    .or_insert((line.seq, d.run_id.to_string()));
            }
            LogEvent::InputChanged(change) if delivered.contains_key(&change.input_id) => {
                if let Some(text) = change.text {
                    edits.entry(change.input_id).or_insert(text);
                }
            }
            LogEvent::InputAccepted(input) if !matches!(input.from, InputSource::System) => {
                if let Some((seq, run)) = delivered.remove(&input.input_id) {
                    let text = edits.remove(&input.input_id).unwrap_or(input.text);
                    let sender = MessageSender {
                        raw_text: &text,
                        created_by: input.created_by.as_ref(),
                        creation_source: input.creation_source.as_ref(),
                        sender_thread_id: input.sender_thread_id.as_ref(),
                        ..Default::default()
                    };
                    let text = redact(&with_message_sender_note(&sender, &text));
                    text_bytes = text_bytes.saturating_add(text.len());
                    found.push((
                        seq,
                        Message {
                            role: "user",
                            kind: "user_message",
                            thread: thread.to_string(),
                            run: Some(run),
                            id: input.input_id.to_string(),
                            provider_thread: None,
                            status: "completed".into(),
                            text,
                        },
                    ));
                }
            }
            LogEvent::ItemCompleted(done) => {
                let uses_blob = matches!(
                    &done.item.body,
                    goat2_contracts::TurnItemBody::AssistantMessage { .. }
                        | goat2_contracts::TurnItemBody::ProposedPlan { .. }
                        | goat2_contracts::TurnItemBody::CommandExecution { .. }
                );
                let blob = if uses_blob {
                    match &done.blob {
                        Some(blob) => {
                            Some(String::from_utf8(store.read_blob(thread, blob).ok()?).ok()?)
                        }
                        None => None,
                    }
                } else {
                    None
                };
                if let Some(mut message) =
                    git_text_history::from_item(&done.item, blob.as_deref(), &redact)
                {
                    message.text = redact(&message.text);
                    text_bytes = text_bytes.saturating_add(message.text.len());
                    found.push((line.seq, message));
                }
            }
            _ => {}
        }
        Some(text_bytes <= 16 * 1024 * 1024)
    };

    if store.fold(thread).and_then(|f| f.branch_state).is_some() {
        let all = read_source_lines(store, thread).ok()?;
        for line in active_branch_lines_at(&all, None, Some(card.applied_seq))
            .into_iter()
            .rev()
        {
            if !process_line(line)? {
                break;
            }
        }
    } else {
        let mut before = end;
        'pages: for _ in 0..400 {
            let (lines, more) = store.read_page(thread, before, 512).ok()?;
            let Some(first) = lines.first() else {
                break;
            };
            before = first.seq;
            for line in lines.into_iter().rev() {
                if !process_line(line)? {
                    break 'pages;
                }
            }
            if !more {
                break;
            }
        }
    }

    found.sort_by_key(|(seq, _)| *seq);
    let messages: Vec<_> = found.into_iter().map(|(_, message)| message).collect();
    let prefix = format!("Thread: {title}\n\n");
    let history =
        git_text_history::select_with_budget(&messages, 16_000usize.saturating_sub(prefix.len()))?;
    Some(redact(&format!("{prefix}{history}")))
}
