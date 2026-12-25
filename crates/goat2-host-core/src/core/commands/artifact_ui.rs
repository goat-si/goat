//! The artifact commands of the UI (Command::Artifact*): they bypass command receipts and use the
//! artifact store ledger for writes. The artifact MCP tools share the store helpers below.

// Refusals are the MCP answer type (SurfaceResult), returned unboxed as across the MCP handlers.
#![allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type

use std::io::Read as _;

use goat2_contracts::{
    ARTIFACT_MAX_TEXT_BYTES, ArtifactErrorCode, ArtifactKind, ArtifactOrigin, ThreadId,
};
use goat2_host_store::artifacts::{
    ArtifactEdit, ArtifactLabels, ArtifactStore, ArtifactStoreError, CreateArtifact,
    DeleteArtifact, ListArtifacts, RequestKey, UpdateArtifact, WriteOutcome,
};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::api::{ErrorCode, SurfaceResult};
use crate::core::Host;

use goat2_host_ports::artifact_host::{save_refusal, share_error};
use goat2_host_ports::mcp::artifacts::*;

/// A store error as an MCP refusal: the store's stable code is the reason, its value-free detail the
/// message.
pub fn store_refusal(e: ArtifactStoreError) -> SurfaceResult {
    use ArtifactErrorCode as C;
    let (code, retryable) = match &e.code {
        C::InvalidRequest | C::PatchNotFound | C::PatchAmbiguous | C::TooLarge => {
            (ErrorCode::InvalidRequest, false)
        }
        C::NotFound => (ErrorCode::NotFound, false),
        C::VersionConflict | C::IdempotencyConflict => (ErrorCode::Conflict, false),
        C::ArtifactLimitExceeded
        | C::QuotaExceeded
        | C::PinnedVersionLimitExceeded
        | C::DiskSpaceLow => (ErrorCode::ResourceExhausted, false),
        C::Busy => (ErrorCode::Unavailable, true),
        C::Locked => (ErrorCode::Unavailable, false),
        _ => (ErrorCode::Internal, false),
    };
    refusal(code, e.code.as_str(), e.detail, retryable)
}

/// Runs a blocking store call off the async runtime.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, SurfaceResult> + Send + 'static,
) -> Result<T, SurfaceResult> {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| {
        Err(refusal(
            ErrorCode::Internal,
            "internal",
            "the artifact store call did not finish",
            true,
        ))
    })
}

/// The project a new artifact belongs to: the one the call names, else the project of the thread that
/// makes it (owner 2026-12-08: an agent's artifact.create without projectId saved none, so the artifact
/// never showed under its project's "Artifacts (N)" row). A thread with no project leaves it unset.
/// The flag says the project came from the thread, so the request ledger keeps hashing the call's own
/// arguments (`CreateArtifact::project_from_thread`).
pub fn project_or_thread_project(
    host: &Host,
    explicit: Option<String>,
    thread_id: &ThreadId,
) -> (Option<String>, bool) {
    if explicit.is_some() {
        return (explicit, false);
    }
    let from_thread = host
        .store()
        .card(thread_id)
        .and_then(|card| card.project_id.map(|p| p.as_str().to_owned()));
    let derived = from_thread.is_some();
    (from_thread, derived)
}

/// How an artifact made in `thread_id` is filed: under its bot when the thread is a bot's
/// conversation, with the purpose the agent named.
pub fn thread_labels(
    host: &Host,
    thread_id: Option<&ThreadId>,
    purpose: Option<goat2_contracts::ArtifactPurpose>,
) -> ArtifactLabels {
    let card = thread_id.and_then(|thread| host.store().card(thread));
    ArtifactLabels {
        purpose,
        bot_id: card.and_then(|card| card.bot_id.map(|bot| bot.as_str().to_owned())),
    }
}

/// Runs one store write on a blocking thread and, when it committed (not a replay), publishes it
/// to `subscribe_artifacts` clients in the same task under the host's artifact write order: the
/// caller going away cannot drop the publication, and subscribers see changes in commit order.
pub async fn committed<T: Send + 'static>(
    host: &Host,
    write: impl FnOnce() -> Result<T, ArtifactStoreError> + Send + 'static,
    announce: fn(&T) -> Option<(goat2_contracts::ArtifactRecord, bool)>,
) -> Result<T, SurfaceResult> {
    let host = host.clone();
    blocking(move || {
        host.inner.files.with_artifact_write_order(|| {
            let out = write().map_err(store_refusal)?;
            if let Some((artifact, deleted)) = announce(&out) {
                host.publish_artifact_update(artifact, deleted);
            }
            Ok(out)
        })
    })
    .await
}

pub fn announce_write(out: &WriteOutcome) -> Option<(goat2_contracts::ArtifactRecord, bool)> {
    (!out.replayed).then(|| (out.artifact.clone(), false))
}

/// `artifact_share`. A change runs in the artifact write order: no delete falls inside it.
async fn share(
    host: &Host,
    artifact: goat2_contracts::ArtifactId,
    action: goat2_contracts::ArtifactShareAction,
) -> crate::api::CommandReply {
    use crate::api::{Reason, command_error};
    let host = host.clone();
    let shared = tokio::task::spawn_blocking(move || {
        let files = &host.inner.files;
        let shares = files.artifact_shares()?.clone();
        let changes = action.changes();
        let run = || shares.run(&artifact, action, |task| host.track(&task));
        Some(match changes {
            true => files.with_artifact_write_order(run),
            false => run(),
        })
    });
    match shared.await {
        Ok(Some(value)) => Ok(crate::api::CommandValue {
            artifact_shares: Some(Box::new(value.map_err(share_error)?)),
            ..Default::default()
        }),
        Ok(None) => Err(command_error(
            Reason::NotAvailable,
            "Links are not available on this machine",
        )),
        Err(_) => Err(command_error(Reason::Internal, "the link was not changed")),
    }
}

/// UI artifact commands bypass command receipts and use the store ledger for writes.
pub async fn ui_command(host: &Host, frame: crate::api::Command) -> crate::api::CommandReply {
    use crate::api::{Command, CommandError, CommandValue};
    fn convert(result: SurfaceResult) -> CommandError {
        match result {
            SurfaceResult::Error { error } => CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            },
            _ => crate::api::command_error(
                crate::api::Reason::Internal,
                "unexpected artifact response",
            ),
        }
    }
    if let Command::ArtifactShare {
        artifact_id,
        action,
        ..
    } = frame
    {
        return share(host, artifact_id, action).await;
    }
    let machine = match &frame {
        Command::ArtifactList { machine, .. }
        | Command::ArtifactGet { machine, .. }
        | Command::ArtifactQuery { machine, .. }
        | Command::ArtifactFacets { machine, .. }
        | Command::ArtifactPreviews { machine, .. }
        | Command::ArtifactSetArchived { machine, .. }
        | Command::ArtifactSetPurpose { machine, .. }
        | Command::ArtifactMarkOpened { machine, .. }
        | Command::ArtifactReadText { machine, .. }
        | Command::ArtifactCreate { machine, .. }
        | Command::ArtifactPromote { machine, .. }
        | Command::ArtifactSetPinned { machine, .. }
        | Command::ArtifactDelete { machine, .. }
        | Command::ArtifactRename { machine, .. }
        | Command::ArtifactUpdate { machine, .. }
        | Command::ArtifactSetStarred { machine, .. }
        | Command::ArtifactSaveToWorkspace { machine, .. }
        | Command::ArtifactRestore { machine, .. } => machine,
        _ => {
            return Err(crate::api::command_error(
                crate::api::Reason::Internal,
                "not an artifact command",
            ));
        }
    };
    if machine.as_ref().is_some_and(|m| {
        crate::api::WsHost::this_machine(host).is_none_or(|local| local.node_id != m.node_id)
    }) {
        return Err(CommandError {
            code: ErrorCode::Unavailable,
            reason: "remote_unsupported".into(),
            message: "Remote artifact commands are not supported yet".into(),
            retryable: false,
            details: None,
        });
    }
    let store = host.artifact_store().cloned().ok_or_else(|| CommandError {
        code: ErrorCode::Unavailable,
        reason: "artifacts_disabled".into(),
        message: "Artifacts are not turned on on this host".into(),
        retryable: false,
        details: None,
    })?;
    let key = |id| RequestKey {
        host_id: store.host_id().to_owned(),
        caller_scope: "ui".into(),
        client_request_id: id,
    };
    let value = match frame {
        Command::ArtifactList {
            project_id,
            thread_id,
            kind,
            limit,
            cursor,
            ..
        } => {
            let query = ListArtifacts {
                project_id,
                thread_id,
                kind,
                limit,
                cursor,
            };
            let page = blocking(move || store.list(&query).map_err(store_refusal));
            CommandValue {
                artifact_list: Some(Box::new(page.await.map_err(convert)?.into())),
                ..Default::default()
            }
        }
        read @ (Command::ArtifactQuery { .. }
        | Command::ArtifactFacets { .. }
        | Command::ArtifactPreviews { .. }) => {
            let answer = blocking(move || store.library_read(read).map_err(store_refusal));
            answer.await.map_err(convert)?
        }
        change @ (Command::ArtifactSetArchived { .. }
        | Command::ArtifactSetPurpose { .. }
        | Command::ArtifactMarkOpened { .. }) => {
            let write = move || store.library_write(change);
            let detail = committed(host, write, |out| Some((out.artifact.clone(), false)));
            CommandValue {
                artifact_detail: Some(Box::new(detail.await.map_err(convert)?)),
                ..Default::default()
            }
        }
        Command::ArtifactGet { artifact_id, .. } => {
            let detail = blocking(move || store.detail(&artifact_id).map_err(store_refusal));
            CommandValue {
                artifact_detail: Some(Box::new(detail.await.map_err(convert)?)),
                ..Default::default()
            }
        }
        Command::ArtifactReadText {
            artifact_id,
            version,
            ..
        } => {
            let content =
                blocking(move || store.read(&artifact_id, version).map_err(store_refusal));
            CommandValue {
                artifact_text: Some(Box::new(content.await.map_err(convert)?.into())),
                ..Default::default()
            }
        }
        Command::ArtifactCreate {
            client_request_id,
            title,
            kind,
            text,
            project_id,
            thread_id,
            ..
        } => {
            let (project_id, project_from_thread) = match &thread_id {
                Some(thread) => project_or_thread_project(host, project_id, thread),
                None => (project_id, false),
            };
            let labels = thread_labels(host, thread_id.as_ref(), None);
            let request = CreateArtifact {
                request: Some(key(client_request_id)),
                title,
                kind,
                text,
                project_id,
                project_from_thread,
                thread_id,
                origin: ArtifactOrigin::Local,
                capabilities: Default::default(),
                labels,
            };
            let out = committed(host, move || store.create(request), announce_write)
                .await
                .map_err(convert)?;
            CommandValue {
                artifact_write: Some(Box::new(out.into())),
                ..Default::default()
            }
        }
        Command::ArtifactSetPinned {
            artifact_id,
            version,
            pinned,
            ..
        } => {
            let pin = move || store.set_pinned_detail(&artifact_id, version, pinned);
            let detail = committed(host, pin, |out| Some((out.artifact.clone(), false)));
            let detail = detail.await.map_err(convert)?;
            CommandValue {
                artifact_detail: Some(Box::new(detail)),
                ..Default::default()
            }
        }
        Command::ArtifactRestore {
            client_request_id,
            artifact_id,
            version,
            expected_version,
            ..
        } => {
            let request = UpdateArtifact {
                request: Some(key(client_request_id)),
                artifact_id,
                expected_version,
                edit: ArtifactEdit::Restore { version },
            };
            let out = committed(host, move || store.update(request), announce_write)
                .await
                .map_err(convert)?;
            CommandValue {
                artifact_write: Some(Box::new(out.into())),
                ..Default::default()
            }
        }
        Command::ArtifactDelete {
            client_request_id,
            artifact_id,
            expected_version,
            ..
        } => {
            let request = DeleteArtifact {
                request: Some(key(client_request_id)),
                artifact_id,
                expected_version: Some(expected_version),
            };
            let out = committed(host, move || store.delete(&request), announce_delete)
                .await
                .map_err(convert)?;
            CommandValue {
                artifact_deleted: Some(Box::new(goat2_contracts::ArtifactDeletedValue {
                    artifact: out.artifact,
                    replayed: out.replayed,
                })),
                ..Default::default()
            }
        }
        Command::ArtifactRename {
            artifact_id, title, ..
        } => {
            let detail = committed(
                host,
                move || store.rename(&artifact_id, &title),
                |out| Some((out.artifact.clone(), false)),
            )
            .await
            .map_err(convert)?;
            CommandValue {
                artifact_detail: Some(Box::new(detail)),
                ..Default::default()
            }
        }
        Command::ArtifactSetStarred {
            artifact_id,
            starred,
            ..
        } => {
            let detail = committed(
                host,
                move || store.set_starred(&artifact_id, starred),
                |out| Some((out.artifact.clone(), false)),
            )
            .await
            .map_err(convert)?;
            CommandValue {
                artifact_detail: Some(Box::new(detail)),
                ..Default::default()
            }
        }
        Command::ArtifactUpdate {
            client_request_id,
            artifact_id,
            expected_version,
            text,
            ..
        } => {
            let request = UpdateArtifact {
                request: Some(key(client_request_id)),
                artifact_id,
                expected_version,
                edit: ArtifactEdit::Replace { text },
            };
            let out = committed(host, move || store.update(request), announce_write)
                .await
                .map_err(convert)?;
            CommandValue {
                artifact_write: Some(Box::new(out.into())),
                ..Default::default()
            }
        }
        Command::ArtifactSaveToWorkspace {
            artifact_id,
            version,
            thread_id,
            path,
            overwrite,
            ..
        } => {
            let candidates =
                crate::mcp::agent_attachments::thread_root_candidates(host, &thread_id).await;
            let owned = host.clone();
            let saved = blocking(move || {
                let content = store.read(&artifact_id, version).map_err(store_refusal)?;
                let roots = crate::mcp::agent_attachments::hold_roots(&owned, &candidates);
                let overwritten = roots
                    .save_workspace_text(&path, &content.text, overwrite)
                    .map_err(save_refusal)?;
                Ok(goat2_contracts::ArtifactSavedValue {
                    artifact_id,
                    version: content.version.version,
                    path: path.replace('\\', "/"),
                    bytes: content.text.len() as u64,
                    overwritten,
                })
            })
            .await
            .map_err(convert)?;
            CommandValue {
                artifact_saved: Some(Box::new(saved)),
                ..Default::default()
            }
        }
        Command::ArtifactPromote {
            client_request_id,
            thread_id,
            path,
            title,
            kind,
            ..
        } => {
            let request = ArtifactPromoteArgs {
                client_request_id: client_request_id.clone(),
                path,
                title,
                kind,
                project_id: None,
            };
            let result = promote_with_key(
                host,
                &store,
                &thread_id,
                key(client_request_id),
                request,
                true,
            )
            .await
            .map_err(convert)?;
            let SurfaceResult::Ok { value, .. } = result else {
                return Err(convert(result));
            };
            let written = serde_json::from_value(value).map_err(|_| {
                crate::api::command_error(
                    crate::api::Reason::Internal,
                    "invalid artifact write response",
                )
            })?;
            CommandValue {
                artifact_write: Some(written),
                ..Default::default()
            }
        }
        _ => unreachable!(),
    };
    Ok(value)
}

fn announce_delete(
    out: &goat2_host_store::artifacts::DeleteOutcome,
) -> Option<(goat2_contracts::ArtifactRecord, bool)> {
    (!out.replayed).then(|| (out.artifact.clone(), true))
}

pub async fn promote_with_key(
    host: &Host,
    store: &ArtifactStore,
    thread_id: &ThreadId,
    key: RequestKey,
    a: ArtifactPromoteArgs,
    ui: bool,
) -> Result<SurfaceResult, SurfaceResult> {
    use crate::mcp::agent_attachments::{admit_refusal, hold_roots, thread_root_candidates};
    // The key and the call's own arguments are checked before the file is touched: a retry after
    // a lost answer replays it even when the file changed or is gone since, and the same key with
    // another path is a conflict (review r2).
    let args_sha256 = if ui {
        hex(&Sha256::digest(
            format!("{}:{}", thread_id.as_str(), promote_args_sha256(&a)).as_bytes(),
        ))
    } else {
        promote_args_sha256(&a)
    };
    {
        let (store, key, args_sha256) = (store.clone(), key.clone(), args_sha256.clone());
        if let Some(outcome) = blocking(move || {
            store
                .promote_replay(&key, &args_sha256)
                .map_err(store_refusal)
        })
        .await?
        {
            return Ok(written(outcome));
        }
    }
    let candidates = thread_root_candidates(host, thread_id).await;
    let owned = host.clone();
    let raw = a.path.clone();
    // Lane AT's boundary, unchanged: the roots are held once, the file is admitted under the 1 MiB
    // text cap and every byte comes from the admitted handle, so what is stored is what was checked.
    let read = blocking(move || {
        let roots = hold_roots(&owned, &candidates);
        let mut admitted =
            crate::assets::agent_files::admit(&raw, &roots, Some(ARTIFACT_MAX_TEXT_BYTES))
                .map_err(|e| admit_refusal(&raw, e))?;
        let mut bytes = Vec::with_capacity(admitted.size_bytes as usize);
        (&mut admitted.file)
            .take(ARTIFACT_MAX_TEXT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        if bytes.len() as u64 != admitted.size_bytes
            || hex(&Sha256::digest(&bytes)) != admitted.sha256
        {
            return Err(unreadable());
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| invalid("the file is not UTF-8 text; only text files become artifacts"))?;
        Ok((admitted.name, text))
    })
    .await;
    let (name, text) = match read {
        Ok(read) => read,
        Err(refused) => {
            // A duplicate of this request may have committed while this one read the file, and
            // the file changed or went away since: its answer wins over this refusal (review 2b P2).
            let (store, key, args_sha256) = (store.clone(), key.clone(), args_sha256.clone());
            return match blocking(move || {
                store
                    .promote_replay(&key, &args_sha256)
                    .map_err(store_refusal)
            })
            .await
            {
                Ok(Some(outcome)) => Ok(written(outcome)),
                // The key was taken by a promote with other arguments meanwhile: say so.
                Err(SurfaceResult::Error { error }) if error.reason == "idempotency_conflict" => {
                    Err(SurfaceResult::Error { error })
                }
                _ => Err(refused),
            };
        }
    };
    let title = a
        .title
        .unwrap_or_else(|| name.chars().filter(|c| !c.is_control()).take(200).collect());
    let (project_id, project_from_thread) =
        project_or_thread_project(host, a.project_id, thread_id);
    let req = CreateArtifact {
        request: Some(key),
        title,
        kind: a.kind.unwrap_or_else(|| kind_for_file(&name)),
        project_id,
        project_from_thread,
        thread_id: Some(thread_id.clone()),
        origin: ArtifactOrigin::Imported,
        capabilities: Default::default(),
        labels: thread_labels(host, Some(thread_id), None),
        text,
    };
    let store = store.clone();
    committed(
        host,
        move || store.create_promoted(req, &args_sha256),
        announce_write,
    )
    .await
    .map(written)
}

/// SHA-256 over the promote call's own arguments (the ledger payload of `opKind` `promote`).
pub fn promote_args_sha256(a: &ArtifactPromoteArgs) -> String {
    let canonical = json!([
        a.path,
        a.title,
        a.kind.as_ref().map(ArtifactKind::as_str),
        a.project_id,
    ]);
    hex(&Sha256::digest(canonical.to_string().as_bytes()))
}

pub fn unreadable() -> SurfaceResult {
    refusal(
        ErrorCode::FailedPrecondition,
        "attachment_unreadable",
        "the file could not be read (or changed while it was read)",
        false,
    )
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn refusal(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, retryable)
}

pub fn invalid(message: impl Into<String>) -> SurfaceResult {
    refusal(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

pub fn written(outcome: WriteOutcome) -> SurfaceResult {
    SurfaceResult::ok(json!({
        "artifact": outcome.artifact,
        "version": outcome.version,
        "replayed": outcome.replayed,
    }))
}

/// The kind a promoted file gets when the caller names none.
pub fn kind_for_file(name: &str) -> ArtifactKind {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => ArtifactKind::Html,
        "md" | "markdown" => ArtifactKind::Markdown,
        "svg" => ArtifactKind::Svg,
        "mmd" | "mermaid" => ArtifactKind::Mermaid,
        _ => ArtifactKind::Code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_extension() {
        assert_eq!(kind_for_file("a.HTML"), ArtifactKind::Html);
        assert_eq!(kind_for_file("notes.md"), ArtifactKind::Markdown);
        assert_eq!(kind_for_file("d.mmd"), ArtifactKind::Mermaid);
        assert_eq!(kind_for_file("x.svg"), ArtifactKind::Svg);
        assert_eq!(kind_for_file("main.rs"), ArtifactKind::Code);
        assert_eq!(kind_for_file("Makefile"), ArtifactKind::Code);
    }
}
