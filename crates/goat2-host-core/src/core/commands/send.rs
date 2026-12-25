//! Sending input: attachment uploads and resolution, draft bindings and sends with attachments.

use super::*;
use goat2_host_ports::core::attachment_uploads as upload_cmds;

impl From<upload_cmds::UploadCommandError> for Refused {
    fn from(err: upload_cmds::UploadCommandError) -> Self {
        if err.passing {
            Self::passing_error(err.error)
        } else {
            Self::from(err.error)
        }
    }
}

/// `create_attachment_upload_url` built in its own frame and boxed: built inline, its temporaries
/// would sit in [execute]'s poll frame, which debug builds keep for every arm at once (a merge
/// test overflowed its 2 MiB stack).
#[inline(never)]
pub(super) fn create_attachment_upload_boxed(
    host: &Host,
    client_request_id: String,
    thread_id: Option<ThreadId>,
    attachment: goat2_contracts::AttachmentUploadRequest,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<CommandValue, Refused>> + Send + '_>>
{
    Box::pin(async move {
        upload_cmds::create_attachment_upload(
            host.inner.store.as_ref(),
            host.inner.files.uploads().clone(),
            client_request_id,
            thread_id,
            attachment,
        )
        .await
        .map_err(Into::into)
    })
}

/// `delete_attachment_upload` (`attachments.delete`, #6592), boxed to keep `execute` stack bounded.
#[inline(never)]
pub(super) fn delete_attachment_upload_boxed(
    host: &Host,
    attachment_id: String,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<CommandValue, Refused>> + Send + '_>>
{
    let uploads = host.inner.files.uploads().clone();
    Box::pin(async move {
        upload_cmds::delete_attachment_upload(uploads, attachment_id)
            .await
            .map_err(Into::into)
    })
}

/// [resolve_attachments] for send_input, marking them sent, in its own frame (\`#[inline(never)]\`,
/// a boxed refusal): [execute]'s debug poll frame keeps every arm's temporaries, and a merge test
/// runs it on a 2 MiB stack.
#[inline(never)]
pub(super) fn resolve_attachments_in_place(
    host: &Host,
    thread_id: &ThreadId,
    attachments: &mut Vec<ChatAttachment>,
    bound: &mut (Vec<String>, u64),
    marked: &mut (Vec<String>, u64),
    key: &str,
) -> Option<Box<Refused>> {
    match upload_cmds::resolve_attachments(
        host.inner.store.as_ref(),
        host.inner.files.uploads(),
        Some(thread_id),
        std::mem::take(attachments),
        true,
        Some(key),
    )
    .map_err(Refused::from)
    {
        Ok(resolved) => {
            *attachments = resolved.attachments;
            *bound = (resolved.bound, resolved.attempt);
            *marked = (resolved.marked, resolved.marked_at);
            if !marked.0.is_empty() {
                host.inner.files.uploads().run_after_mark_for_tests();
            }
            // Tests: an input refused (passing) right after its drafts were bound.
            if !bound.0.is_empty() && host.inner.files.uploads().take_refusal_for_tests() {
                settle_binding(host, thread_id, bound, key, false);
                bound.0.clear();
                return Some(Box::new(Refused::passing(
                    Reason::NotAvailable,
                    "refused for a test",
                )));
            }
            None
        }
        Err(refused) => Some(Box::new(refused)),
    }
}

/// After the input that bound drafts answered (C5-36): accepted, its line is in the log, so the
/// bindings are final at once; refused, a task settles them off the command lock from whether
/// the input's line was written ([input_written]): not written, they are undone and the drafts
/// free; written (a refusal after the append), final.
#[inline(never)]
pub(super) fn settle_binding(
    host: &Host,
    thread_id: &ThreadId,
    bound: &(Vec<String>, u64),
    client_request_id: &str,
    accepted: bool,
) {
    let (bound, attempt) = (&bound.0, bound.1);
    if bound.is_empty() {
        return;
    }
    if accepted {
        host.inner.files.uploads().settle_binding(
            thread_id,
            bound,
            client_request_id,
            attempt,
            true,
        );
        return;
    }
    let owned = host.clone();
    let thread_id = thread_id.clone();
    let bound = bound.to_vec();
    let key = client_request_id.to_string();
    let task = tokio::spawn(async move {
        let _ = tokio::task::spawn_blocking(move || {
            let written = input_written(&owned, &thread_id, &key);
            owned
                .inner
                .files
                .uploads()
                .settle_binding(&thread_id, &bound, &key, attempt, written);
        })
        .await;
    });
    host.track(&task);
}

/// Whether the input with this clientRequestId is in the thread's log: the command cache first
/// (an answered input), the log only on a miss. Never call it under the command lock.
pub(crate) fn input_written(host: &Host, thread_id: &ThreadId, key: &str) -> bool {
    let cached = host.inner.dedupe.lock().expect("dedupe").get(key);
    if let Some(entry) = cached
        && let Ok(value) = &entry.reply
        && value.thread_id.as_ref() == Some(thread_id)
        && value.input_id.is_some()
    {
        return true;
    }
    match host.inner.store.read_after(thread_id, 0) {
        Ok(lines) => lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id == key)),
        // Unreadable: kept bound (never bound twice; the thread can still send it).
        Err(error) => {
            tracing::warn!(target: "goat2_host_core::core::commands", thread = %thread_id, %error, "draft binding settled without reading the thread log");
            true
        }
    }
}

/// Tentative draft bindings left by a crash or a refused input (none in flight in this process),
/// at least `older_than_ms` old, settled from the thread logs (startup: any age; the sweep: an
/// hour). Off the command lock.
pub(crate) async fn settle_tentative_bindings(host: &Host, older_than_ms: Option<u64>) {
    let uploads = host.inner.files.uploads().clone();
    let pending = tokio::task::spawn_blocking(move || uploads.tentative_bindings(older_than_ms))
        .await
        .unwrap_or_default();
    for (thread_id, key, attempt, ids) in pending {
        let host = host.clone();
        let _ = tokio::task::spawn_blocking(move || {
            // A thread that is gone has no line: the binding is undone.
            let written = host.inner.store.card(&thread_id).is_some()
                && input_written(&host, &thread_id, &key);
            host.inner
                .files
                .uploads()
                .settle_binding(&thread_id, &ids, &key, attempt, written);
        })
        .await;
    }
}

/// start_thread's attachments checked before its thread exists: each must be a draft upload no
/// thread bound yet (C5-36). Its own frame, as [resolve_attachments_in_place].
#[inline(never)]
pub(super) fn check_draft_attachments(
    host: &Host,
    attachments: &[ChatAttachment],
) -> Result<Vec<ChatAttachment>, Box<Refused>> {
    upload_cmds::resolve_attachments(
        host.inner.store.as_ref(),
        host.inner.files.uploads(),
        None,
        attachments.to_vec(),
        false,
        None,
    )
    .map(|resolved| resolved.attachments)
    .map_err(|err| Box::new(Refused::from(err)))
}

pub(super) async fn send_input(
    host: &Host,
    thread_id: &ThreadId,
    input: NewInput,
    ui: Option<crate::core::actor::UiSend>,
) -> Executed {
    if input.text.len() > BLOB_THRESHOLD_BYTES {
        return Err(command_error(Reason::PayloadTooLarge, "message is larger than 64 KB").into());
    }
    let trace = crate::send_trace::current();
    let InputAck {
        input_id, run_id, ..
    } = ask(host, thread_id, |tx| match (ui, trace) {
        (Some(ui), trace) => Msg::UiInput(input, tx, ui, trace),
        (None, Some(trace)) => Msg::TracedInput(input, tx, trace),
        (None, None) => Msg::Input(input, tx),
    })
    .await?;
    Ok(CommandValue {
        thread_id: Some(thread_id.clone()),
        input_id: Some(input_id),
        run_id,
        ..Default::default()
    })
}

/// send_input's attachments and input, shared by a person's send_input and MCP
/// `thread.send_attachments`. C5-36: every attachment is a finished upload of this thread, sent as
/// the host recorded it, and is recorded as sent before the input line is written, so the upload
/// sweep never removes a blob a log line names. With `caller_run` (an agent run sending to its own
/// thread) the input is the system's, and the thread's actor admits it only while that run is
pub(super) fn finish_upload_binding(
    host: &Host,
    thread_id: &ThreadId,
    bound: &(Vec<String>, u64),
    marked: &(Vec<String>, u64),
    client_request_id: &str,
    ok: bool,
    passing_err: bool,
) {
    if !bound.0.is_empty() {
        settle_binding(host, thread_id, bound, client_request_id, ok);
    }
    if !marked.0.is_empty() && !ok && passing_err {
        host.inner
            .files
            .uploads()
            .undo_sent(thread_id, &marked.0, client_request_id, marked.1);
    }
}

/// The quote of a person's send: its limits checked, the chat it was typed in named when the message
/// went to another bot's chat, and none for a slash command (the engine gets no quote with one, so
/// the message must not show one).
pub(super) fn admit_quote(
    quote: Option<Box<goat2_contracts::QuotedMessage>>,
    text: &str,
    typed_in: &ThreadId,
    goes_to: &ThreadId,
) -> Result<Option<Box<goat2_contracts::QuotedMessage>>, String> {
    let Some(mut quote) = quote.filter(|_| !goat2_contracts::is_slash_command(text)) else {
        return Ok(None);
    };
    quote.validate()?;
    if typed_in != goes_to && quote.source_thread_id.is_none() {
        quote.source_thread_id = Some(typed_in.clone());
    }
    Ok(Some(quote))
}

/// Shared pre-admission checks for user sends and edit-and-rewind turns before any upload binding
/// or irreversible side effect: context records, archived bot, worktree cwd, and raw text cap.
pub(super) async fn prevalidate_user_send(
    host: &Host,
    thread_id: &ThreadId,
    text: &str,
    has_attachments: bool,
    context_records: &[goat2_contracts::ComposerContextRecord],
) -> Result<(), Refused> {
    use goat2_host_kit::media_turn::validate_turn_content;
    validate_turn_content(text, has_attachments, !context_records.is_empty())
        .map_err(|msg| command_error(Reason::InvalidRequest, msg))?;
    if let Err(msg) = goat2_contracts::validate_composer_context_records(context_records) {
        return Err(command_error(Reason::InvalidRequest, msg).into());
    }
    if crate::bot::registry::bot_of_thread(host, thread_id).is_some_and(|b| b.archived_at.is_some())
    {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before sending messages",
        )
        .into());
    }
    if let Some(card) = host.inner.store.card(thread_id)
        && card.workspace.as_ref().is_some_and(|w| {
            matches!(
                w.preparation,
                None | Some(goat2_contracts::WorktreePreparation::Ready)
            )
        })
        && let Err(err) = crate::worktree::wiring::resolve_thread_cwd(&card).await
    {
        use crate::worktree::wiring::WorktreeCwdError as E;
        match err {
            E::WorktreePreparing => {}
            E::NotResponding(e) => {
                return Err(Refused::passing_error(
                    goat2_host_ports::ws::remote_panel::validate::fs_gate_error(e),
                ));
            }
            E::WorktreeMissing { .. } | E::WorktreeUnreadable { .. } => {
                return Err(Refused::passing_error(CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                    reason: "worktree_missing".to_owned(),
                    message: err.to_string(),
                    retryable: false,
                    details: None,
                }));
            }
        }
    }
    if text.len() > BLOB_THRESHOLD_BYTES {
        return Err(command_error(Reason::PayloadTooLarge, "message is larger than 64 KB").into());
    }
    Ok(())
}

/// still its running run: the MCP caller cannot hold its run fence across this send, because that
/// actor takes the fence to end the run (MB-FENCE).
#[allow(clippy::too_many_arguments)] // reason: long argument list kept as is, moved unchanged from core/commands.rs
pub(super) async fn send_with_attachments(
    host: &Host,
    thread_id: ThreadId,
    text: String,
    mode: goat2_contracts::InputMode,
    attachments: Vec<ChatAttachment>,
    context_records: Vec<goat2_contracts::ComposerContextRecord>,
    client_request_id: String,
    caller_run: Option<CallerRun>,
    model_override: Option<Box<goat2_contracts::ReplyModelOverride>>,
    quoted_message: Option<Box<goat2_contracts::QuotedMessage>>,
    ui: Option<crate::core::actor::UiSend>,
) -> Executed {
    prevalidate_user_send(
        host,
        &thread_id,
        &text,
        !attachments.is_empty(),
        &context_records,
    )
    .await?;
    // Before anything is marked sent: a run that already ended, was stopped, fenced or belongs to
    // an earlier engine process writes nothing (the actor's check below is the one that holds;
    // this one keeps such a run from marking uploads sent at all). The same published-runtime
    // test as the actor's check for a caller on another thread (CallerRun::published_live).
    if let Some(caller) = &caller_run
        && !caller.published_live(host.runtime_of(&caller.thread_id).as_ref())
    {
        return Err(Refused::passing(
            Reason::NoActiveRun,
            "the calling run is no longer active, so nothing was written",
        ));
    }
    let mut attachments = attachments;
    let mut bound = (Vec::new(), 0);
    let mut marked = (Vec::new(), 0);
    if let Some(refused) = resolve_attachments_in_place(
        host,
        &thread_id,
        &mut attachments,
        &mut bound,
        &mut marked,
        &client_request_id,
    ) {
        return Err(*refused);
    }
    let (from, created_by, sender_thread_id, creation_source) = match &caller_run {
        Some(cr) => (
            InputSource::System,
            Some(goat2_contracts::Actor::Agent),
            Some(cr.thread_id.clone()),
            Some(goat2_contracts::CreationSource::Mcp),
        ),
        None => (InputSource::User, None, None, None),
    };
    let reply = send_input(
        host,
        &thread_id,
        NewInput {
            caller_run,
            from,
            created_by,
            sender_thread_id,
            creation_source,
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text,
            attachments,
            context_records,
            mode: Some(mode),
            client_request_id: client_request_id.clone(),
            model_override,
            quoted_message,
        },
        ui,
    )
    .await;
    finish_upload_binding(
        host,
        &thread_id,
        &bound,
        &marked,
        &client_request_id,
        reply.is_ok(),
        reply.as_ref().err().is_some_and(|r| r.nothing_written()),
    );
    reply
}

/// Why an agent's send with attachments (lane AT, docs/design/agent-attachments.md) did not go out.
pub enum AgentSendError {
    /// The attachments did not resolve to this host's uploads of the thread: nothing was marked.
    Resolve(CommandError),
    /// The thread refused the input.
    Refused(Refusal),
}

/// An agent's input with attachments it uploaded into `thread_id`: resolved and marked for the
/// input `key` (its clientRequestId) exactly as [send_with_attachments] does for a person, then
/// `send` with the host's records of them. A passing refusal unmarks them; drafts the input bound
/// are settled with its outcome, through the log when it was refused.
pub async fn send_with_agent_attachments<F, Fut>(
    host: &Host,
    thread_id: &ThreadId,
    attachments: Vec<ChatAttachment>,
    key: &str,
    send: F,
) -> Result<InputAck, AgentSendError>
where
    F: FnOnce(Vec<ChatAttachment>) -> Fut,
    Fut: std::future::Future<Output = Result<InputAck, Refusal>>,
{
    let mut attachments = attachments;
    let mut bound = (Vec::new(), 0);
    let mut marked = (Vec::new(), 0);
    if let Some(refused) = resolve_attachments_in_place(
        host,
        thread_id,
        &mut attachments,
        &mut bound,
        &mut marked,
        key,
    ) {
        return Err(AgentSendError::Resolve(refused.error));
    }
    let reply = send(attachments).await;
    settle_binding(host, thread_id, &bound, key, reply.is_ok());
    if let Err(refusal) = &reply
        && refusal.nothing_written()
        && !marked.0.is_empty()
    {
        host.inner
            .files
            .uploads()
            .undo_sent(thread_id, &marked.0, key, marked.1);
    }
    reply.map_err(AgentSendError::Refused)
}

/// A send_input frame from an agent run to its own thread ([send_with_attachments]). Its own frame,
/// boxed by the caller, as the execute parts are.
#[inline(never)]
pub(super) async fn execute_send_for(
    host: &Host,
    frame: Command,
    caller_run: CallerRun,
) -> Executed {
    let Command::SendInput {
        client_request_id,
        thread_id,
        text,
        mode,
        attachments,
        workspace_strategy,
        context_records,
        model_override,
        quoted_message,
        ..
    } = frame
    else {
        unreachable!("only send_input reaches here")
    };
    if model_override.is_some() {
        return Err(command_error(
            Reason::NotAvailable,
            "an agent run cannot override the model of a reply",
        )
        .into());
    }
    if quoted_message.is_some() {
        return Err(command_error(
            Reason::NotAvailable,
            "an agent run cannot quote a message yet",
        )
        .into());
    }
    if workspace_strategy.is_some() || thread_id != caller_run.thread_id {
        return Err(command_error(
            Reason::NotAvailable,
            "an agent sends attachments only to its own thread",
        )
        .into());
    }
    send_with_attachments(
        host,
        thread_id,
        text,
        mode,
        attachments.unwrap_or_default(),
        context_records.unwrap_or_default(),
        client_request_id,
        Some(caller_run),
        None,
        None,
        None,
    )
    .await
}
