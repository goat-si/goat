//! PRD Part 2 command handlers: `create_side_chat` and `pre_compact_fork`.

use goat2_contracts::{
    ContextHandoffId, InputMode, PreCompactForkResult, ThreadSideChatCreateResult,
};
use goat2_host_ports::core::pre_compaction::{
    build_and_render_checkpoint_summary, build_pre_compact_fork_records, validate_pre_compact_fork,
};
use goat2_host_ports::core::side_chat::{normalize_side_chat_prompt, prepare_side_chat_creation};

use super::*;

pub(super) fn queue_command_value(host: &Host, thread_id: &ThreadId) -> CommandValue {
    CommandValue {
        thread_id: Some(thread_id.clone()),
        queue_state: host.queue_snapshot(thread_id).map(Box::new),
        ..CommandValue::default()
    }
}

pub(super) async fn execute_create_side_chat(
    host: &Host,
    parent_thread_id: ThreadId,
    title: Option<String>,
    prompt: Option<String>,
    model_selection: Option<ModelSelection>,
    context_records: Vec<goat2_contracts::ComposerContextRecord>,
    client_request_id: String,
) -> Executed {
    let parent = host
        .inner
        .store
        .card(&parent_thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "main thread not found"))?;
    let all_cards = host.inner.store.cards();
    let ceiling = crate::bot::capabilities::effective_thread_capabilities(host, &parent.id);
    let (title, mut record) = prepare_side_chat_creation(
        &parent,
        &all_cards,
        title,
        model_selection,
        ceiling,
        client_request_id.clone(),
    )
    .map_err(|msg| command_error(Reason::NotAllowed, msg))?;
    record.google_workspace_connectors =
        Some(crate::core::fork::inherited_or_refuse(host, [&parent.id])?);
    let created = host
        .create(&ThreadId::new(new_id("thr")), record)
        .map_err(store_error)?;
    let (input_id, run_id) =
        if let Some(text) = normalize_side_chat_prompt(prompt, !context_records.is_empty()) {
            let sent = send_with_attachments(
                host,
                created.card.id.clone(),
                text,
                InputMode::Followup,
                Vec::new(),
                context_records,
                format!("{client_request_id}:initial"),
                None,
                None,
                None,
                None,
            )
            .await?;
            (sent.input_id, sent.run_id)
        } else {
            (None, None)
        };
    Ok(CommandValue {
        thread_id: Some(created.card.id.clone()),
        input_id: input_id.clone(),
        run_id,
        side_chat: Some(Box::new(ThreadSideChatCreateResult {
            thread_id: created.card.id,
            parent_thread_id,
            title,
            input_id,
        })),
        ..CommandValue::default()
    })
}

pub(super) async fn execute_pre_compact_fork(
    host: &Host,
    thread_id: ThreadId,
    title: Option<String>,
    force: bool,
    client_request_id: String,
) -> Executed {
    let source = host
        .inner
        .store
        .card(&thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    let pressure = validate_pre_compact_fork(&source, force).map_err(|(msg, passing)| {
        if passing {
            Refused::passing(Reason::NotAllowed, msg)
        } else {
            command_error(Reason::NotAllowed, msg).into()
        }
    })?;
    let (approval_values, provider_secrets, store, source_id) = (
        host.inner.secrets.approval_values().clone(),
        host.inner.providers.redaction_values(),
        host.inner.store.clone(),
        source.id.clone(),
    );
    let (checkpoint_summary, rendered_markdown) = tokio::task::spawn_blocking(move || {
        build_and_render_checkpoint_summary(
            store.as_ref(),
            &source_id,
            &approval_values,
            &provider_secrets,
        )
    })
    .await
    .map_err(|err| {
        command_error(
            Reason::Internal,
            format!("checkpoint summary failed: {err}"),
        )
    })?
    .map_err(|err| command_error(Reason::Internal, err))?;

    let ceiling = crate::bot::capabilities::effective_thread_capabilities(host, &source.id);
    let (mut created_record, switch_event) = build_pre_compact_fork_records(
        &source,
        title.as_deref(),
        ceiling,
        client_request_id,
        ContextHandoffId::new(new_id("ch")),
    );
    created_record.google_workspace_connectors =
        Some(crate::core::fork::inherited_or_refuse(host, [&source.id])?);
    let created = host
        .create(&ThreadId::new(new_id("thr")), created_record)
        .map_err(store_error)?;
    host.append(&created.card.id, vec![switch_event])
        .map_err(store_error)?;
    Ok(CommandValue {
        thread_id: Some(created.card.id.clone()),
        pre_compact_fork: Some(Box::new(PreCompactForkResult {
            thread_id: created.card.id,
            source_thread_id: source.id,
            used_tokens: pressure.used_tokens,
            max_tokens: pressure.max_tokens,
            usage_ratio: pressure.usage_ratio,
            threshold_ratio: pressure.threshold_ratio,
            checkpoint_summary,
            rendered_markdown,
        })),
        ..CommandValue::default()
    })
}
