use goat2_contracts::{ChatAttachment, LogEvent, ThreadId};

use crate::api::{CommandValue, Reason, command_error};
use crate::core::Host;
use crate::store::StoreError;

use super::dedupe::Refused;

pub(super) fn store_error(e: StoreError) -> crate::api::CommandError {
    match e {
        StoreError::ThreadMissing(id) => {
            command_error(Reason::ThreadNotFound, format!("thread {id} not found"))
        }
        other => command_error(Reason::Internal, other.to_string()),
    }
}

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
async fn create_attachment_upload(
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
    let uploads = host.inner.uploads.clone();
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
                host.inner.uploads.run_after_mark_for_tests();
            }
            // Tests: an input refused (passing) right after its drafts were bound.
            if !bound.0.is_empty() && host.inner.uploads.take_refusal_for_tests() {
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
        host.inner
            .uploads
            .settle_binding(thread_id, bound, client_request_id, attempt, true);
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
                .uploads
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
            tracing::warn!(thread = %thread_id, %error, "draft binding settled without reading the thread log");
            true
        }
    }
}

/// Tentative draft bindings left by a crash or a refused input (none in flight in this process),
/// at least `older_than_ms` old, settled from the thread logs (startup: any age; the sweep: an
/// hour). Off the command lock.
pub(crate) async fn settle_tentative_bindings(host: &Host, older_than_ms: Option<u64>) {
    let uploads = host.inner.uploads.clone();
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
                .uploads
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
#[allow(clippy::result_large_err)]
fn resolve_attachments(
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
        .uploads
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
