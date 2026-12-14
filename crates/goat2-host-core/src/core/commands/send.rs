//! Sending input: attachment uploads and resolution, draft bindings and sends with attachments.

use super::*;

/// [create_attachment_upload] built in its own frame and boxed: built inline, its temporaries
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
    Box::pin(create_attachment_upload(
        host,
        client_request_id,
        thread_id,
        attachment,
    ))
}

/// create_attachment_upload_url (C5-36). The thread's upload record (the draft area's, without a
/// thread) keeps the answer, so the same key replays it after a restart or once the command cache
/// let it go, also after the URL expired; other arguments under it are a conflict.
pub(super) async fn create_attachment_upload(
    host: &Host,
    client_request_id: String,
    thread_id: Option<ThreadId>,
    attachment: goat2_contracts::AttachmentUploadRequest,
) -> Result<CommandValue, Refused> {
    use crate::assets::uploads::CreateError;
    // Without a thread: a new-thread draft, bound by the first input that names it.
    if let Some(thread_id) = &thread_id
        && host.inner.store.card(thread_id).is_none()
    {
        return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
    }
    let uploads = host.inner.files.uploads().clone();
    let made = tokio::task::spawn_blocking(move || {
        uploads.create(thread_id.as_ref(), &client_request_id, attachment)
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "the upload could not be prepared"))?;
    match made {
        Ok(url) => Ok(CommandValue {
            attachment_upload: Some(url),
            ..Default::default()
        }),
        Err(CreateError::ThreadNotFound) => {
            Err(command_error(Reason::ThreadNotFound, "thread not found").into())
        }
        Err(CreateError::Conflict) => Err(command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        )
        .into()),
        // Nothing was kept: a resend runs again.
        Err(CreateError::Storage) => Err(Refused::passing(
            Reason::Internal,
            "the upload could not be prepared",
        )),
    }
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
    match resolve_attachments(
        host,
        Some(thread_id),
        std::mem::take(attachments),
        true,
        Some(key),
    ) {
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
) -> Option<Box<Refused>> {
    resolve_attachments(host, None, attachments.to_vec(), false, None)
        .err()
        .map(Box::new)
}

/// An input's attachments resolved from the host's upload records (C5-36, assets/uploads.rs):
/// `invalid_request` for the per-input limits, an attachment other than its upload or a draft
/// another thread bound; `not_found` / `attachment_not_uploaded` for an id with no finished
/// upload there. With `mark`, each is recorded as sent and each draft bound to the thread.
/// Synchronous, as this arm's other store reads are: one small record read and, with `mark`,
/// one synced write. An await here grew [execute]'s debug future past a merge test's 2 MiB stack.
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) fn resolve_attachments(
    host: &Host,
    thread_id: Option<&ThreadId>,
    sent: Vec<ChatAttachment>,
    mark: bool,
    key: Option<&str>,
) -> Result<crate::assets::uploads::Resolved, Refused> {
    use crate::assets::uploads::ResolveError;
    if sent.is_empty() {
        return Ok(Default::default());
    }
    if let Some(thread_id) = thread_id
        && host.inner.store.card(thread_id).is_none()
    {
        return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
    }
    let resolved = host
        .inner
        .files
        .uploads()
        .resolve_for_send(thread_id, &sent, mark, key);
    resolved.map_err(|e| match e {
        ResolveError::NotUploaded => {
            command_error(Reason::AttachmentNotUploaded, e.to_string()).into()
        }
        ResolveError::Storage => Refused::passing(Reason::Internal, e.to_string()),
        ResolveError::TooMany
        | ResolveError::ImagesTooLarge
        | ResolveError::Duplicate
        | ResolveError::Mismatch
        | ResolveError::OtherThread => command_error(Reason::InvalidRequest, e.to_string()).into(),
    })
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
    let InputAck { input_id, run_id } = ask(host, thread_id, |tx| match (ui, trace) {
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
    ui: Option<crate::core::actor::UiSend>,
) -> Executed {
    // Validate structured composer context records before persisting, binding, or enqueueing.
    if let Err(msg) = goat2_contracts::validate_composer_context_records(&context_records) {
        return Err(command_error(Reason::InvalidRequest, msg).into());
    }
    // Before anything is marked sent: refuse writes onto an archived bot's session thread.
    if crate::bot::registry::bot_of_thread(host, &thread_id)
        .is_some_and(|b| b.archived_at.is_some())
    {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before sending messages",
        )
        .into());
    }
    // Before anything is marked sent: refuse sends to a ready/legacy worktree thread whose folder
    // is missing or unreadable on disk instead of accepting a turn that fails mid-flight with
    // "cwd unavailable". Preparing and Failed workspaces keep their setup/retry paths.
    if let Some(card) = host.inner.store.card(&thread_id)
        && card.workspace.as_ref().is_some_and(|w| {
            matches!(
                w.preparation,
                None | Some(goat2_contracts::WorktreePreparation::Ready)
            )
        })
        && let Err(err) = crate::worktree::wiring::resolve_thread_cwd(&card).await
    {
        match err {
            crate::worktree::wiring::WorktreeCwdError::WorktreePreparing => {}
            crate::worktree::wiring::WorktreeCwdError::NotResponding(err) => {
                return Err(Refused::passing_error(
                    goat2_host_ports::ws::remote_panel::validate::fs_gate_error(err),
                ));
            }
            crate::worktree::wiring::WorktreeCwdError::WorktreeMissing { .. }
            | crate::worktree::wiring::WorktreeCwdError::WorktreeUnreadable { .. } => {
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
    // send_input's own size check, before anything is marked sent.
    if text.len() > BLOB_THRESHOLD_BYTES {
        return Err(command_error(Reason::PayloadTooLarge, "message is larger than 64 KB").into());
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
    let key = (!bound.0.is_empty()).then(|| client_request_id.clone());
    let mark_key = (!marked.0.is_empty()).then(|| client_request_id.clone());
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
            client_request_id,
            model_override,
        },
        ui,
    )
    .await;
    // Drafts this input bound are settled with it (C5-36 review r1 P1 on f4a969b03e).
    if let Some(key) = key {
        settle_binding(host, &thread_id, &bound, &key, reply.is_ok());
    }
    // Own uploads this call marked sent are pending again when the input was refused before its
    // line was written: only a passing refusal proves that ([Refused::passing]; the caller check,
    // the terminal UI hold). Any other refusal (unknown outcome, a failed or fenced write) keeps
    // them marked, as does a mark another input shares (AttachmentUploads::undo_sent).
    if let (Some(key), Err(refused)) = (mark_key, &reply)
        && refused.passing
    {
        host.inner
            .files
            .uploads()
            .undo_sent(&thread_id, &marked.0, &key, marked.1);
    }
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
        && refusal.passing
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
    )
    .await
}
