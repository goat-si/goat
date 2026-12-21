//! Host-free attachment upload command helpers (`create_attachment_upload_url`,
//! `delete_attachment_upload`, and send-time upload resolution), moved out of `goat2-host-core`.

use std::sync::Arc;

use goat2_contracts::{AttachmentUploadRequest, ChatAttachment, ThreadId};

use crate::api::{CommandError, CommandValue, Reason, command_error};
use crate::assets::uploads::{
    AttachmentUploads, CreateError, DiscardError, ResolveError, Resolved,
};
use crate::store::ThreadStore;

/// Refusal from a host-free attachment-upload command helper, carrying whether the refusal is
/// passing (not cached by command dedupe).
#[derive(Debug, Clone)]
pub struct UploadCommandError {
    pub error: CommandError,
    pub passing: bool,
}

impl UploadCommandError {
    fn cached(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            error: command_error(reason, message),
            passing: false,
        }
    }

    fn passing(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            error: command_error(reason, message),
            passing: true,
        }
    }
}

/// `create_attachment_upload_url` (C5-36). The thread's upload record (the draft area's, without a
/// thread) keeps the answer, so the same key replays it after a restart or once the command cache
/// let it go, also after the URL expired; other arguments under it are a conflict.
pub async fn create_attachment_upload(
    store: &dyn ThreadStore,
    uploads: Arc<AttachmentUploads>,
    client_request_id: String,
    thread_id: Option<ThreadId>,
    attachment: AttachmentUploadRequest,
) -> Result<CommandValue, UploadCommandError> {
    // Without a thread: a new-thread draft, bound by the first input that names it.
    if let Some(thread_id) = &thread_id
        && store.card(thread_id).is_none()
    {
        return Err(UploadCommandError::cached(
            Reason::ThreadNotFound,
            "thread not found",
        ));
    }
    let made = tokio::task::spawn_blocking(move || {
        uploads.create(thread_id.as_ref(), &client_request_id, attachment)
    })
    .await
    .map_err(|_| {
        UploadCommandError::cached(Reason::Internal, "the upload could not be prepared")
    })?;
    match made {
        Ok(url) => Ok(CommandValue {
            attachment_upload: Some(Box::new(url)),
            ..Default::default()
        }),
        Err(CreateError::ThreadNotFound) => Err(UploadCommandError::cached(
            Reason::ThreadNotFound,
            "thread not found",
        )),
        Err(CreateError::Conflict) => Err(UploadCommandError::cached(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        )),
        // Nothing was kept: a resend runs again.
        Err(CreateError::Storage) => Err(UploadCommandError::passing(
            Reason::Internal,
            "the upload could not be prepared",
        )),
    }
}

/// `delete_attachment_upload` (`attachments.delete`, #6592): removes an unowned, unsent, unbound
/// draft upload idempotently.
pub async fn delete_attachment_upload(
    uploads: Arc<AttachmentUploads>,
    attachment_id: String,
) -> Result<CommandValue, UploadCommandError> {
    match tokio::task::spawn_blocking(move || uploads.discard_draft_upload(&attachment_id))
        .await
        .map_err(|_| {
            UploadCommandError::cached(Reason::Internal, "the upload could not be removed")
        })? {
        Ok(()) | Err(DiscardError::Discarded) => Ok(CommandValue::default()),
        Err(
            DiscardError::NotFound
            | DiscardError::Swept
            | DiscardError::Sent
            | DiscardError::NotOwner,
        ) => Err(UploadCommandError::cached(
            Reason::AttachmentNotFound,
            "attachment not found",
        )),
        Err(DiscardError::Storage) => Err(UploadCommandError::passing(
            Reason::Internal,
            "the upload could not be removed",
        )),
    }
}

/// An input's attachments resolved from the host's upload records (C5-36, assets/uploads.rs):
/// `invalid_request` for the per-input limits, an attachment other than its upload or a draft
/// another thread bound; `not_found` / `attachment_not_uploaded` for an id with no finished
/// upload there. With `mark`, each is recorded as sent and each draft bound to the thread.
/// Synchronous, as this arm's other store reads are: one small record read and, with `mark`,
/// one synced write.
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands/send.rs
pub fn resolve_attachments(
    store: &dyn ThreadStore,
    uploads: &AttachmentUploads,
    thread_id: Option<&ThreadId>,
    sent: Vec<ChatAttachment>,
    mark: bool,
    key: Option<&str>,
) -> Result<Resolved, UploadCommandError> {
    if sent.is_empty() {
        return Ok(Default::default());
    }
    if let Some(thread_id) = thread_id
        && store.card(thread_id).is_none()
    {
        return Err(UploadCommandError::cached(
            Reason::ThreadNotFound,
            "thread not found",
        ));
    }
    uploads
        .resolve_for_send(thread_id, &sent, mark, key)
        .map_err(|e| match e {
            ResolveError::NotUploaded => {
                UploadCommandError::cached(Reason::AttachmentNotUploaded, e.to_string())
            }
            ResolveError::Storage => UploadCommandError::passing(Reason::Internal, e.to_string()),
            ResolveError::TooMany
            | ResolveError::ImagesTooLarge
            | ResolveError::Duplicate
            | ResolveError::Mismatch
            | ResolveError::OtherThread => {
                UploadCommandError::cached(Reason::InvalidRequest, e.to_string())
            }
        })
}
