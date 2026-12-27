//! Attachments that cross to another machine of the mesh (a person's send to a thread there).
//!
//! The composer uploads a remote thread's files to this host as drafts (the thread is not here);
//! [AttachmentUploads::forward_sources] reads them back for the transfer. On the owning machine
//! the bytes arrive through the same [AttachmentUploads::put] as an HTTP upload, under an upload
//! of the owner's thread, and [AttachmentUploads::stored_upload] tells a resend that they are
//! already there.

use std::path::PathBuf;

use goat2_contracts::attachment_upload::{AttachmentUploadRequest, AttachmentUploadUrl};
use goat2_contracts::{ChatAttachment, ThreadId};

use super::{AttachmentUploads, BLOB_DIR, CreateError, ResolveError, draft_id, valid_blob_file};

/// What a thread holds under one sender's keys ([AttachmentUploads::keyed_uploads]).
#[derive(Debug, Clone, Default)]
pub struct KeyedUploads {
    /// A finished upload with the offered bytes: its id and attachment.
    pub stored: Option<(String, ChatAttachment)>,
    /// The key of an unfinished upload whose URL is still good past the asked time.
    pub open_key: Option<String>,
    /// Keys under the prefix so far (the next free number when keys are numbered from 0).
    pub taken: usize,
    /// A finished upload under the prefix holds other bytes than the asked digest.
    pub stored_other: bool,
}

/// One upload's bytes as a cross-thread or cross-machine send reads them.
#[derive(Debug, Clone)]
pub struct ForwardSource {
    /// The upload as this host recorded it (this host's id).
    pub attachment: ChatAttachment,
    /// What the upload was made for (name, type, MIME type, size).
    pub request: AttachmentUploadRequest,
    /// SHA-256 of the bytes, lower-case hex.
    pub sha256: String,
    /// The upload's blob file.
    pub path: PathBuf,
}

impl AttachmentUploads {
    /// A person's `send_input` for a thread on another machine: each attachment must be a free
    /// draft upload of this host, finished, with its bytes, checked as `start_thread` checks
    /// drafts (per-input limits, duplicate ids, fields as the PUT answered them). Nothing is marked
    /// or bound: the draft stays this host's until its sweep, so a resend after an uncertain outcome
    /// reads the same bytes again.
    pub fn forward_sources(
        &self,
        sent: &[ChatAttachment],
    ) -> Result<Vec<ForwardSource>, ResolveError> {
        let resolved = self.resolve_for_send(None, sent, false, None)?;
        let draft = draft_id();
        let lock = self.thread_lock(&draft);
        let _guard = lock.lock().map_err(|_| ResolveError::Storage)?;
        let dir = self.thread_dir(&draft).ok_or(ResolveError::NotUploaded)?;
        let record = Self::read_record(&dir).map_err(|_| ResolveError::Storage)?;
        resolved
            .attachments
            .into_iter()
            .map(|attachment| {
                let upload = record
                    .uploads
                    .get(&attachment.id)
                    .ok_or(ResolveError::NotUploaded)?;
                // Bound or binding since the check above: another thread's now.
                if upload.bound_to.is_some() || upload.binding.is_some() {
                    return Err(ResolveError::OtherThread);
                }
                let sha256 = upload.sha256.clone().ok_or(ResolveError::NotUploaded)?;
                let name = attachment
                    .blob
                    .as_ref()
                    .and_then(|b| b.path.strip_prefix("blobs/"))
                    .filter(|n| valid_blob_file(n))
                    .ok_or(ResolveError::NotUploaded)?;
                Ok(ForwardSource {
                    path: dir.join(BLOB_DIR).join(name),
                    request: upload.request.clone(),
                    sha256,
                    attachment,
                })
            })
            .collect()
    }

    /// A caller's own uploads read for a send to another local thread. Every attachment must be a
    /// finished, unsent upload this caller prepared, with metadata matching its record. A keyed
    /// replay may read uploads marked by that same request key. Only this thread's record lock is
    /// held; the returned paths are admitted and copied into the target afterwards.
    pub fn cross_thread_sources(
        &self,
        thread_id: &ThreadId,
        caller: &ThreadId,
        sent: &[ChatAttachment],
        request_key: &str,
    ) -> Result<Vec<ForwardSource>, ResolveError> {
        let resolved = self.resolve_for_send(Some(thread_id), sent, false, None)?;
        let lock = self.thread_lock(thread_id);
        let _guard = lock.lock().map_err(|_| ResolveError::Storage)?;
        let dir = self
            .thread_dir(thread_id)
            .ok_or(ResolveError::NotUploaded)?;
        let record = Self::read_record(&dir).map_err(|_| ResolveError::Storage)?;
        resolved
            .attachments
            .into_iter()
            .map(|attachment| {
                let upload = record
                    .uploads
                    .get(&attachment.id)
                    .ok_or(ResolveError::NotUploaded)?;
                let replay = upload.sent_at.is_some()
                    && upload.sent_by_request.as_deref() == Some(request_key);
                if upload.made_by.as_ref() != Some(caller)
                    || (upload.sent_at.is_some() && !replay)
                    || upload.attachment(&attachment.id).as_ref() != Some(&attachment)
                {
                    return Err(ResolveError::NotUploaded);
                }
                let sha256 = upload.sha256.clone().ok_or(ResolveError::NotUploaded)?;
                let name = attachment
                    .blob
                    .as_ref()
                    .and_then(|b| b.path.strip_prefix("blobs/"))
                    .filter(|n| valid_blob_file(n))
                    .ok_or(ResolveError::NotUploaded)?;
                Ok(ForwardSource {
                    path: dir.join(BLOB_DIR).join(name),
                    request: upload.request.clone(),
                    sha256,
                    attachment,
                })
            })
            .collect()
    }

    /// The finished upload `attachment_id` of `thread_id` (as `send_input` takes it) and the
    /// SHA-256 of its bytes; None while it has no bytes, or once it was swept or discarded.
    pub fn stored_upload(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
    ) -> Option<(ChatAttachment, String)> {
        let lock = self.thread_lock(thread_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = self.thread_dir(thread_id)?;
        let record = Self::read_record(&dir).ok()?;
        let upload = record.uploads.get(attachment_id)?;
        Some((upload.attachment(attachment_id)?, upload.sha256.clone()?))
    }

    /// The name a finished upload of `thread_id` was sent under, by its blob's file name.
    pub fn name_of_blob(&self, thread_id: &ThreadId, blob: &str) -> Option<String> {
        let lock = self.thread_lock(thread_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let record = Self::read_record(&self.thread_dir(thread_id)?).ok()?;
        record
            .uploads
            .iter()
            .filter(|(_, upload)| upload.sha256.is_some())
            .find(|(id, upload)| Self::blob_name(id, upload) == blob)
            .and_then(|(id, upload)| Some(upload.attachment(id)?.name))
    }

    /// The uploads of `thread_id` whose key starts with `prefix` (and, when `peer_owner` is set,
    /// staged by that Pen-authenticated peer): a finished one holding bytes of digest `sha256`,
    /// else one still unfinished whose URL is good after `open_after` (Unix ms), and how many keys
    /// there are.
    pub fn keyed_uploads(
        &self,
        thread_id: &ThreadId,
        peer_owner: Option<&str>,
        prefix: &str,
        sha256: &str,
        open_after: u64,
    ) -> KeyedUploads {
        let lock = self.thread_lock(thread_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = KeyedUploads::default();
        let Some(record) = self
            .thread_dir(thread_id)
            .and_then(|dir| Self::read_record(&dir).ok())
        else {
            return out;
        };
        for (id, upload) in &record.uploads {
            if !upload.client_request_id.starts_with(prefix) {
                continue;
            }
            out.taken += 1;
            if peer_owner.is_some() && upload.peer_owner.as_deref() != peer_owner {
                continue;
            }
            if upload.sha256.as_deref() == Some(sha256)
                && let Some(attachment) = upload.attachment(id)
            {
                out.stored.get_or_insert((id.clone(), attachment));
            } else if upload.sha256.is_some() && upload.discarded_at.is_none() {
                out.stored_other = true;
            } else if upload.blob.is_none()
                && upload.swept_at.is_none()
                && upload.discarded_at.is_none()
                && upload.expires_at > open_after
            {
                out.open_key.get_or_insert(upload.client_request_id.clone());
            }
        }
        out
    }

    /// Upload staged by Pen-authenticated `peer_node_id` over `/mesh/rpc` (`peer_owner` is never set by HTTP/WS clients).
    pub fn create_for_peer(
        &self,
        thread_id: Option<&ThreadId>,
        peer_node_id: &str,
        client_request_id: &str,
        request: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, CreateError> {
        self.create_inner(
            thread_id,
            None,
            Some(peer_node_id),
            client_request_id,
            request,
        )
    }

    /// Pen-authenticated peer that staged `attachment_id` in `thread_id`, or `None` for local/WS uploads.
    pub fn upload_peer_owner(&self, thread_id: &ThreadId, attachment_id: &str) -> Option<String> {
        let lock = self.thread_lock(thread_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = self.thread_dir(thread_id)?;
        let record = Self::read_record(&dir).ok()?;
        record.uploads.get(attachment_id)?.peer_owner.clone()
    }

    /// The key (clientRequestId) the upload `attachment_id` of `thread_id` was made under (the
    /// draft area's id for a draft): the receiver of an agent's files checks a granted upload by it.
    pub fn upload_key(&self, thread_id: &ThreadId, attachment_id: &str) -> Option<String> {
        let lock = self.thread_lock(thread_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = self.thread_dir(thread_id)?;
        let record = Self::read_record(&dir).ok()?;
        record
            .uploads
            .get(attachment_id)
            .map(|u| u.client_request_id.clone())
    }

    /// Now on this service's clock, in Unix milliseconds (upload URLs expire on it).
    pub fn now_ms(&self) -> u64 {
        self.now()
    }
}
