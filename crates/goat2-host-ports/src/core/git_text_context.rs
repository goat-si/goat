//! Redacted, branch-isolated thread history renderer for PR text generation (moved out of
//! `goat2-host-core/src/git_text.rs`).

use std::cell::RefCell;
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
/// Every status feed asks on every wake, so it prepares no provider's home folder. A retired choice counts as
/// ready: the request then reaches [generate_git_text], which tells the person to choose another.
pub fn providers_ready(providers: &Providers, settings: &SettingsStore) -> bool {
    providers.with_current(|list| list.is_some())
        && (retired_choice(providers, settings).is_some()
            || route_among(providers, settings, |id| providers.startable(id).is_ok()).is_some())
}

/// The retired provider the person chose for background text. Nothing else takes its place, because that would
/// send their text to a provider they did not choose.
fn retired_choice(providers: &Providers, settings: &SettingsStore) -> Option<&'static str> {
    let saved = settings.get().text_generation_model_selection;
    providers.retired_name(saved.instance_id.as_str())
}

/// The background model this host runs now for git/PR text generation.
pub fn text_generation_route(
    providers: &Providers,
    settings: &SettingsStore,
) -> Option<ModelSelection> {
    route_among(providers, settings, |id| {
        providers.factory_for_start(id).is_ok()
    })
}

fn route_among(
    providers: &Providers,
    settings: &SettingsStore,
    starts: impl Fn(&str) -> bool,
) -> Option<ModelSelection> {
    if retired_choice(providers, settings).is_some() {
        return None;
    }
    let saved = settings.get().text_generation_model_selection;
    // Asking whether an instance can start prepares its home folder, so only those the route depends
    // on are asked. The resolver names them: every candidate for the default model, otherwise one
    // after the other until one gives a route. They are asked with the list released (see
    // [Providers::with_current]), and then the resolver runs again.
    let ask_all = saved == goat2_contracts::default_text_generation_model_selection();
    let mut asked: HashMap<String, bool> = HashMap::new();
    loop {
        let unknown = RefCell::new(Vec::new());
        let can_start = |id: &str| {
            asked.get(id).copied().unwrap_or_else(|| {
                unknown.borrow_mut().push(id.to_owned());
                false
            })
        };
        let route = providers.with_current(|list| match list {
            Some(list) => resolve_text_generation_route(&saved, list, can_start),
            None => can_start(saved.instance_id.as_str()).then(|| saved.clone()),
        });
        let unknown = unknown.into_inner();
        if unknown.is_empty() {
            return route;
        }
        let next = if ask_all { unknown.len() } else { 1 };
        for id in unknown.into_iter().take(next) {
            asked.entry(id).or_insert_with_key(|id| starts(id));
        }
    }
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
    if let Some(name) = retired_choice(providers, settings) {
        return Err(GitActionError::Precondition(format!(
            "GOAT no longer supports {name}. Choose another text generation model in Settings."
        )));
    }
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
