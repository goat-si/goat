//! The sending host's half of [super]: [forward] carries a person's draft uploads to the thread's
//! machine and [forward_agent_files] an agent's admitted files to the owner of its operation, one
//! chunk in flight, over the open peer stream.

use std::time::Duration;

use base64::Engine as _;
use goat2_contracts::attachment_upload::AttachmentUploadRequest;
use goat2_contracts::{ChatAttachment, CommandError, MachineRef, ThreadId};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

use super::{AttachmentSender, hex};
use crate::api::ErrorCode;
use crate::assets::uploads::ResolveError;
use crate::mcp::remote_dispatch::{
    PeerRpcBody, REMOTE_ATTACHMENT_CHUNK_BYTES, UiAttachmentMeta, UiAttachmentOffered,
    UiAttachmentStored,
};

/// Times the sender starts one attachment again after the owner lost the transfer or was busy.
const SEND_ATTEMPTS: u32 = 5;

pub(super) fn command_error(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> CommandError {
    CommandError {
        code,
        reason: reason.into(),
        message: message.into(),
        retryable,
        details: None,
    }
}

fn draft_refusal(error: ResolveError) -> CommandError {
    match error {
        ResolveError::NotUploaded => command_error(
            ErrorCode::NotFound,
            "attachment_not_uploaded",
            error.to_string(),
            false,
        ),
        ResolveError::Storage => {
            command_error(ErrorCode::Internal, "internal", error.to_string(), true)
        }
        ResolveError::TooMany
        | ResolveError::ImagesTooLarge
        | ResolveError::Duplicate
        | ResolveError::Mismatch
        | ResolveError::OtherThread => command_error(
            ErrorCode::InvalidRequest,
            "invalid_request",
            error.to_string(),
            false,
        ),
    }
}

/// The person's attachments (this host's draft uploads) carried to `machine` for its thread
/// `thread_id` on the open peer stream `client`; answers the owner's attachments in the same
/// order, for the `send_input` that follows on the same stream.
pub async fn forward<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    machine: &MachineRef,
    thread_id: &ThreadId,
    attachments: Vec<ChatAttachment>,
) -> Result<Vec<ChatAttachment>, CommandError> {
    forward_into(host, client, machine, Some(thread_id), None, attachments).await
}

/// The person's draft attachments carried to `machine`'s draft area for a new remote thread start
/// (`UiStartThread`), scoped by `client_request_id` so retries reuse the same remote draft ids
/// while distinct starts allocate fresh unbound drafts.
pub async fn forward_start<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    machine: &MachineRef,
    client_request_id: &str,
    attachments: Vec<ChatAttachment>,
) -> Result<Vec<ChatAttachment>, CommandError> {
    forward_into(
        host,
        client,
        machine,
        None,
        Some(client_request_id),
        attachments,
    )
    .await
}

async fn forward_into<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    machine: &MachineRef,
    thread_id: Option<&ThreadId>,
    start_key: Option<&str>,
    attachments: Vec<ChatAttachment>,
) -> Result<Vec<ChatAttachment>, CommandError> {
    let uploads = host.attachment_uploads().clone();
    let sources = tokio::task::spawn_blocking(move || uploads.forward_sources(&attachments))
        .await
        .map_err(|_| {
            command_error(
                ErrorCode::Internal,
                "internal",
                "the attachments could not be read",
                true,
            )
        })?
        .map_err(draft_refusal)?;
    let name = if machine.name.trim().is_empty() {
        machine.node_id.clone()
    } else {
        machine.name.clone()
    };
    let mut out = Vec::with_capacity(sources.len());
    for source in sources {
        let mut attempt = 0;
        let stored = loop {
            match send_one(host, client, &name, thread_id, start_key, &source).await {
                Ok(stored) => break stored,
                Err(Retry::Again(error)) if attempt + 1 < SEND_ATTEMPTS => {
                    attempt += 1;
                    tracing::info!(reason = %error.reason, attempt, "attachment transfer starts again");
                    tokio::time::sleep(Duration::from_millis(250 << attempt)).await;
                }
                Err(Retry::Again(error) | Retry::Stop(error)) => return Err(error),
            }
        };
        out.push(stored);
    }
    Ok(out)
}

enum Retry {
    Again(CommandError),
    Stop(CommandError),
}

async fn call<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    name: &str,
    body: PeerRpcBody,
) -> Result<serde_json::Value, Retry> {
    let deadline = tokio::time::Instant::now() + host.attachment_timeout();
    let response = H::round_trip(client, body, deadline).await.map_err(|_| {
        // The stream is gone, or the owner stopped answering: nothing was sent.
        Retry::Stop(command_error(
            ErrorCode::Unavailable,
            "peer_unreachable",
            format!(
                "{name} stopped answering while it received the attachments. The message was not sent; try again."
            ),
            true,
        ))
    })?;
    if response.ok {
        return Ok(response.value.unwrap_or_default());
    }
    let Some(error) = response.error else {
        return Err(invalid_answer(name));
    };
    let again = matches!(
        error.reason.as_str(),
        "transfer_lost" | "busy" | "transfer_corrupted"
    );
    let error = command_error(
        error.code,
        &error.reason,
        format!(
            "{name} did not take the attachments: {}. The message was not sent.",
            error.message
        ),
        error.retryable,
    );
    Err(if again {
        Retry::Again(error)
    } else {
        Retry::Stop(error)
    })
}

fn invalid_answer(name: &str) -> Retry {
    Retry::Stop(command_error(
        ErrorCode::Internal,
        "remote_error",
        format!(
            "{name} answered the attachment transfer in a way this machine does not understand"
        ),
        false,
    ))
}

fn offer_meta(request: &AttachmentUploadRequest) -> UiAttachmentMeta {
    match request {
        AttachmentUploadRequest::Image {
            name,
            mime_type,
            size_bytes,
        } => UiAttachmentMeta {
            kind: "image".into(),
            name: name.clone(),
            mime_type: serde_json::to_value(mime_type)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            size_bytes: *size_bytes,
        },
        AttachmentUploadRequest::File {
            name,
            mime_type,
            size_bytes,
        } => UiAttachmentMeta {
            kind: "file".into(),
            name: name.clone(),
            mime_type: mime_type.clone(),
            size_bytes: *size_bytes,
        },
    }
}

async fn send_one<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    name: &str,
    thread_id: Option<&ThreadId>,
    start_key: Option<&str>,
    source: &crate::assets::uploads::ForwardSource,
) -> Result<ChatAttachment, Retry> {
    let meta = offer_meta(&source.request);
    let size = meta.size_bytes;
    let source_id = match start_key {
        Some(key) => format!(
            "s-{}",
            &hex(&Sha256::digest(
                format!("{key}\n{}", source.attachment.id).as_bytes()
            ))[..38]
        ),
        None => source.attachment.id.clone(),
    };
    let offered = call(
        host,
        client,
        name,
        PeerRpcBody::UiAttachmentOffer {
            thread_id: thread_id.cloned(),
            source_id,
            attachment: meta,
            sha256: source.sha256.clone(),
        },
    )
    .await?;
    let offered: UiAttachmentOffered =
        serde_json::from_value(offered).map_err(|_| invalid_answer(name))?;
    if let Some(stored) = offered.stored {
        return Ok(stored);
    }
    let file = tokio::fs::File::open(&source.path)
        .await
        .map_err(|_| unreadable())?;
    let attachment_id = offered.attachment_id;
    stream_chunks(host, client, name, size, file, |offset, data, last| {
        PeerRpcBody::UiAttachmentChunk {
            thread_id: thread_id.cloned(),
            attachment_id: attachment_id.clone(),
            offset,
            data,
            last,
        }
    })
    .await
}

fn unreadable() -> Retry {
    Retry::Stop(command_error(
        ErrorCode::Internal,
        "internal",
        "an attachment could not be read on this machine",
        true,
    ))
}

/// The bytes of `file` (from its start, exactly `size`), one chunk in flight, each built by
/// `chunk(offset, base64, last)`; the answer to the last one is the owner's stored attachment.
async fn stream_chunks<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    name: &str,
    size: u64,
    mut file: tokio::fs::File,
    chunk: impl Fn(u64, String, bool) -> PeerRpcBody,
) -> Result<ChatAttachment, Retry> {
    let mut offset = 0u64;
    let mut buf = vec![0u8; REMOTE_ATTACHMENT_CHUNK_BYTES];
    loop {
        let mut filled = 0;
        while filled < buf.len() {
            let n = file
                .read(&mut buf[filled..])
                .await
                .map_err(|_| unreadable())?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        let end = offset + filled as u64;
        // The file is the recorded size: shorter or longer means it changed under us.
        if end > size || (filled < buf.len() && end != size) {
            return Err(unreadable());
        }
        let last = end == size;
        let answer = call(
            host,
            client,
            name,
            chunk(
                offset,
                base64::engine::general_purpose::STANDARD.encode(&buf[..filled]),
                last,
            ),
        )
        .await?;
        let answer: UiAttachmentStored =
            serde_json::from_value(answer).map_err(|_| invalid_answer(name))?;
        offset = end;
        if last {
            return answer.stored.ok_or_else(|| invalid_answer(name));
        }
    }
}

/// An agent's admitted files carried to the owner of `op` on the open, stamped peer stream
/// `client` (lane AT, docs/design/agent-attachments.md): the owner authorizes the caller for
/// `op` and answers a grant (or that the operation already happened: `Ok(None)`, nothing moves and
/// the operation is sent as is), then each file is offered under the grant and streamed from its
/// admitted handle. The answer is the grant and the owner's attachments, in order, for the
/// operation that follows on the same stream. Any failure refuses the call before the operation.
#[allow(clippy::too_many_arguments)] // reason: one remote operation's identity plus its files
pub async fn forward_agent_files<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    name: &str,
    caller_thread_id: &ThreadId,
    caller_runtime_mode: goat2_contracts::RuntimeMode,
    op: goat2_host_peer::rpc::AgentAttachmentOp,
    key: &str,
    files: Vec<crate::assets::agent_files::AdmittedFile>,
) -> Result<Option<(String, Vec<ChatAttachment>)>, CommandError> {
    use goat2_host_peer::rpc::{AgentAttachmentManifestEntry, AgentAttachmentPrepared};
    let manifest: Vec<AgentAttachmentManifestEntry> = files
        .iter()
        .map(|f| AgentAttachmentManifestEntry {
            name: f.name.clone(),
            size_bytes: f.size_bytes,
            sha256: f.sha256.clone(),
        })
        .collect();
    let prepared = call(
        host,
        client,
        name,
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id: caller_thread_id.clone(),
            caller_runtime_mode,
            operation: op,
            key: key.to_owned(),
            manifest,
        },
    )
    .await
    .map_err(|e| match e {
        Retry::Again(e) | Retry::Stop(e) => e,
    })?;
    let prepared: AgentAttachmentPrepared =
        serde_json::from_value(prepared).map_err(|_| match invalid_answer(name) {
            Retry::Again(e) | Retry::Stop(e) => e,
        })?;
    if prepared.done {
        return Ok(None);
    }
    // A probe without files (a keyed retry whose files cannot be read now): not done.
    if files.is_empty() {
        return Ok(Some((String::new(), Vec::new())));
    }
    let Some(grant) = prepared.grant else {
        return Err(match invalid_answer(name) {
            Retry::Again(e) | Retry::Stop(e) => e,
        });
    };
    let mut out = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let mut attempt = 0;
        let stored = loop {
            match send_admitted(host, client, name, &grant, index as u32, file).await {
                Ok(stored) => break stored,
                Err(Retry::Again(error)) if attempt + 1 < SEND_ATTEMPTS => {
                    attempt += 1;
                    tracing::info!(reason = %error.reason, attempt, "attachment transfer starts again");
                    tokio::time::sleep(Duration::from_millis(250 << attempt)).await;
                }
                Err(Retry::Again(error) | Retry::Stop(error)) => return Err(error),
            }
        };
        out.push(stored);
    }
    Ok(Some((grant, out)))
}

async fn send_admitted<H: AttachmentSender>(
    host: &H,
    client: &mut H::Client,
    name: &str,
    grant: &str,
    index: u32,
    file: &crate::assets::agent_files::AdmittedFile,
) -> Result<ChatAttachment, Retry> {
    let offered = call(
        host,
        client,
        name,
        PeerRpcBody::AgentAttachmentOffer {
            grant: grant.to_owned(),
            index,
            source_id: format!("f{index}"),
            attachment: UiAttachmentMeta {
                kind: match file.kind {
                    goat2_contracts::ChatAttachmentTypeKnown::Image => "image".into(),
                    _ => "file".into(),
                },
                name: file.name.clone(),
                mime_type: file.mime_type.clone(),
                size_bytes: file.size_bytes,
            },
            sha256: file.sha256.clone(),
        },
    )
    .await?;
    let offered: UiAttachmentOffered =
        serde_json::from_value(offered).map_err(|_| invalid_answer(name))?;
    if let Some(stored) = offered.stored {
        return Ok(stored);
    }
    // Every attempt reads the admitted handle from its start (the bytes admission hashed).
    let mut handle = file.file.try_clone().map_err(|_| unreadable())?;
    std::io::Seek::seek(&mut handle, std::io::SeekFrom::Start(0)).map_err(|_| unreadable())?;
    let attachment_id = offered.attachment_id;
    let grant = grant.to_owned();
    stream_chunks(
        host,
        client,
        name,
        file.size_bytes,
        tokio::fs::File::from_std(handle),
        |offset, data, last| PeerRpcBody::AgentAttachmentChunk {
            grant: grant.clone(),
            attachment_id: attachment_id.clone(),
            offset,
            data,
            last,
        },
    )
    .await
}
