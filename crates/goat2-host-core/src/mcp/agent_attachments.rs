//! An agent's `attachments` (lane AT, docs/design/agent-attachments.md): local file paths admitted
//! against the calling thread's boundary ([goat2_host_assets::assets::agent_files]) and uploaded into
//! the thread that receives them, so the input carries real [ChatAttachment]s with blobs in that
//! thread's `blobs/`.
// Refusals are the MCP answer type (SurfaceResult), returned unboxed as across the MCP handlers.
#![allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type
#![allow(clippy::large_enum_variant)] // reason: DeliverError carries that SurfaceResult once per call

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use goat2_contracts::{ChatAttachment, ThreadId};
use tokio::io::AsyncReadExt;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::assets::agent_files::{
    AGENT_ATTACHMENTS_MAX, AdmitError, AdmittedFile, BoundaryPolicy, RootCandidate, RootKind,
    Roots, admit, display_name,
};
use crate::assets::uploads::{CreateError, UPLOAD_ROUTE_PREFIX, UploadError};
use crate::core::Host;

/// An upload URL this close to its expiry is not started again (a 50 MB file needs the time).
const URL_MARGIN_MS: u64 = 5 * 60_000;
/// Upload keys one file tries past an expired unused one.
const KEYS_PER_FILE: u32 = 8;

fn refusal(
    code: ErrorCode,
    reason: &str,
    message: impl Into<String>,
    retryable: bool,
) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, retryable)
}

fn home(host: &Host) -> Option<PathBuf> {
    host.inner.opts.skills_home_dir.clone().or_else(|| {
        std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    })
}

/// The calling thread's roots: its workspace (resolved cwd), its thread folder (with `blobs/` and
/// `artifacts/`, without the host's own state in it) and its `GOAT_SCRATCH` folder.
pub(crate) async fn thread_root_candidates(host: &Host, thread: &ThreadId) -> Vec<RootCandidate> {
    let mut out = Vec::new();
    let Some(card) = host.inner.store.card(thread) else {
        return out;
    };
    let data_dir = host.inner.opts.data_dir.clone();
    let threads = data_dir.join("threads");
    let cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .ok();
    if let Some(cwd) = cwd.as_deref().filter(|c| !c.trim().is_empty()) {
        out.push(RootCandidate {
            path: PathBuf::from(cwd),
            kind: RootKind::Workspace,
        });
    }
    // The refusal tells agents to copy a file into the thread folder: a file there (or in its
    // `blobs/` and `artifacts/`) is admitted; the store's log, card, checkpoints and temp files are
    // not (agent_files::is_host_owned_entry). It must resolve to this thread's own folder by name,
    // never a sibling thread's.
    let own = threads.join(thread.as_str());
    out.push(RootCandidate {
        path: own,
        kind: RootKind::ThreadFolder { threads },
    });
    let home = home(host);
    if let Some(scratch) = crate::core::actor::resolve_thread_scratch_dir(
        card.workspace.as_ref(),
        cwd.as_deref().unwrap_or(""),
        home.as_deref(),
        &data_dir,
    ) {
        let parent = crate::worktree::directory::cache_scratch_root(
            home.as_deref(),
            &data_dir.join("worktrees"),
        );
        out.push(RootCandidate {
            path: scratch,
            kind: RootKind::Owned { parent },
        });
    }
    out
}

/// Holds the roots under this host's policy (blocking: resolves and opens folders).
pub(crate) fn hold_roots(host: &Host, candidates: &[RootCandidate]) -> Roots {
    let home = home(host);
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let mut data_dirs: Vec<PathBuf> = Vec::new();
    let mut worktrees: Vec<PathBuf> = Vec::new();
    let mut add = |dir: PathBuf| {
        if let Some(d) = real(&dir) {
            worktrees.push(d.join("worktrees"));
            data_dirs.push(d);
        }
    };
    add(host.inner.opts.data_dir.clone());
    if let Some(home) = &home {
        for name in [".goat", ".goat2", ".goat2-dev"] {
            add(home.join(name));
        }
    }
    let home_real = home.as_deref().and_then(real);
    // The temp roots themselves are too broad; a project folder inside one is a workspace.
    let temp_roots: Vec<PathBuf> = ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"]
        .into_iter()
        .map(PathBuf::from)
        .chain(std::iter::once(std::env::temp_dir()))
        .flat_map(|p| [real(&p), Some(p)])
        .flatten()
        .collect();
    let is_raw_tmp = |p: &Path| temp_roots.iter().any(|root| root == p);
    let policy = BoundaryPolicy {
        home: home_real.as_deref(),
        data_dirs: &data_dirs,
        managed_worktrees: &worktrees,
        is_raw_tmp: &is_raw_tmp,
    };
    Roots::hold(candidates, &policy)
}

/// The refusal for a path that cannot be sent.
pub(crate) fn admit_refusal(raw: &str, error: AdmitError) -> SurfaceResult {
    let code = match error {
        AdmitError::Invalid
        | AdmitError::NotAFile
        | AdmitError::Empty
        | AdmitError::TooLarge { .. } => ErrorCode::InvalidRequest,
        AdmitError::NotFound => ErrorCode::NotFound,
        AdmitError::Outside | AdmitError::Symlink | AdmitError::Secret | AdmitError::HostFile => {
            ErrorCode::PermissionDenied
        }
        AdmitError::Unreadable => ErrorCode::FailedPrecondition,
    };
    refusal(
        code,
        error.reason(),
        error.message(&display_name(raw)),
        false,
    )
}

/// The caller's `attachments` admitted against its own thread's boundary, in order (none when
/// absent or empty). Every path is checked before anything moves.
pub(crate) async fn admit_for_caller(
    host: &Host,
    caller: &Caller,
    paths: Option<&[String]>,
) -> Result<Vec<AdmittedFile>, SurfaceResult> {
    let Some(paths) = paths.filter(|p| !p.is_empty()) else {
        return Ok(Vec::new());
    };
    if goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_some() {
        return Err(refusal(
            ErrorCode::PermissionDenied,
            "attachments_need_thread",
            "attachments are files of a GOAT thread's own workspace; this MCP client has none",
            false,
        ));
    }
    if paths.len() > AGENT_ATTACHMENTS_MAX {
        return Err(refusal(
            ErrorCode::InvalidRequest,
            "invalid_params",
            format!("attach at most {AGENT_ATTACHMENTS_MAX} files at once"),
            false,
        ));
    }
    let candidates = thread_root_candidates(host, &caller.thread_id).await;
    let owned = host.clone();
    let paths = paths.to_vec();
    tokio::task::spawn_blocking(move || {
        let roots = hold_roots(&owned, &candidates);
        paths
            .iter()
            .map(|raw| admit(raw, &roots, None).map_err(|e| admit_refusal(raw, e)))
            .collect::<Result<Vec<_>, _>>()
    })
    .await
    .unwrap_or_else(|_| {
        Err(refusal(
            ErrorCode::Internal,
            "internal",
            "the attachments could not be checked",
            true,
        ))
    })
}

/// One path admitted inside `thread`'s boundary with an explicit size cap (artifacts, lane AT PR 4):
/// the same roots and walk as [admit_for_caller].
pub(crate) async fn admit_in_thread(
    host: &Host,
    thread: &ThreadId,
    raw: &str,
    max_bytes: u64,
) -> Result<AdmittedFile, SurfaceResult> {
    let candidates = thread_root_candidates(host, thread).await;
    let owned = host.clone();
    let raw = raw.to_owned();
    tokio::task::spawn_blocking(move || {
        let roots = hold_roots(&owned, &candidates);
        admit(&raw, &roots, Some(max_bytes)).map_err(|e| admit_refusal(&raw, e))
    })
    .await
    .unwrap_or_else(|_| {
        Err(refusal(
            ErrorCode::Internal,
            "internal",
            "the file could not be checked",
            true,
        ))
    })
}

fn in_flight() -> &'static Mutex<HashSet<String>> {
    static KEYS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    KEYS.get_or_init(Default::default)
}

/// One call with attachments per key at a time on this host (design "Order and retry contract").
pub(crate) struct KeyGuard(String);

impl Drop for KeyGuard {
    fn drop(&mut self) {
        in_flight()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

/// Takes the in-flight guard for `key` (scoped to this host's data folder), or answers `busy`.
pub(crate) fn guard(host: &Host, key: &str) -> Result<KeyGuard, SurfaceResult> {
    let full = format!("{}|{key}", host.inner.opts.data_dir.display());
    if !in_flight()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(full.clone())
    {
        return Err(refusal(
            ErrorCode::ResourceExhausted,
            "busy",
            "a call with this clientRequestId is still sending its attachments; try again in a moment",
            true,
        ));
    }
    Ok(KeyGuard(full))
}

fn upload_error(error: UploadError) -> SurfaceResult {
    match error {
        UploadError::Busy => refusal(
            ErrorCode::ResourceExhausted,
            "busy",
            "too many uploads are running on this machine; try again in a moment",
            true,
        ),
        UploadError::Conflict => conflict(),
        UploadError::NotFound | UploadError::WrongSize | UploadError::TooLarge => refusal(
            ErrorCode::FailedPrecondition,
            "attachment_unreadable",
            "an attachment changed while it was sent; nothing was sent",
            true,
        ),
        UploadError::Storage => refusal(
            ErrorCode::Internal,
            "internal",
            "an attachment could not be stored",
            true,
        ),
    }
}

fn conflict() -> SurfaceResult {
    refusal(
        ErrorCode::Conflict,
        "idempotency_conflict",
        "this clientRequestId already sent other files; use a new clientRequestId",
        false,
    )
}

/// The admitted files uploaded into `target` (`None`: the draft area, bound by the first input of
/// a thread made afterwards) under keys `<scope>.<index>.<n>`: a key's upload that already holds
/// the same bytes is reused, one holding other bytes is `idempotency_conflict`.
pub(crate) async fn upload_into(
    host: &Host,
    target: Option<&ThreadId>,
    files: Vec<AdmittedFile>,
    scope: &str,
) -> Result<Vec<ChatAttachment>, SurfaceResult> {
    let mut out = Vec::with_capacity(files.len());
    for (index, file) in files.into_iter().enumerate() {
        out.push(upload_one(host, target, file, &format!("{scope}.{index}")).await?);
    }
    Ok(out)
}

async fn upload_one(
    host: &Host,
    target: Option<&ThreadId>,
    file: AdmittedFile,
    base: &str,
) -> Result<ChatAttachment, SurfaceResult> {
    let uploads = host.inner.files.uploads().clone();
    let request = file.upload_request();
    let target: Option<ThreadId> = target.cloned();
    // Where the upload's record lives: the thread, or the draft area.
    let record_of = target
        .clone()
        .unwrap_or_else(crate::assets::uploads::draft_thread_id);
    for n in 0..KEYS_PER_FILE {
        let key = format!("{base}.{n}");
        let made = {
            let uploads = uploads.clone();
            let target = target.clone();
            let record_of = record_of.clone();
            let request = request.clone();
            tokio::task::spawn_blocking(move || {
                let url = uploads.create(target.as_ref(), &key, request)?;
                let stored = uploads.stored_upload(&record_of, &url.attachment_id);
                Ok::<_, CreateError>((url, stored, uploads.now_ms()))
            })
            .await
        };
        let (url, stored, now) = match made {
            Ok(Ok(made)) => made,
            Ok(Err(CreateError::ThreadNotFound)) => {
                return Err(refusal(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "thread not found",
                    false,
                ));
            }
            // The key was used for another file (name, type or size): a changed retry.
            Ok(Err(CreateError::Conflict)) => return Err(conflict()),
            Ok(Err(CreateError::Storage)) | Err(_) => {
                return Err(refusal(
                    ErrorCode::Internal,
                    "internal",
                    "an attachment could not be prepared",
                    true,
                ));
            }
        };
        match stored {
            Some((attachment, digest)) if digest == file.sha256 => return Ok(attachment),
            Some(_) => return Err(conflict()),
            None if url.expires_at <= now.saturating_add(URL_MARGIN_MS) => continue,
            None => {}
        }
        let Some(token) = url
            .relative_url
            .strip_prefix(UPLOAD_ROUTE_PREFIX)
            .and_then(|t| t.strip_prefix('/'))
        else {
            return Err(refusal(
                ErrorCode::Internal,
                "internal",
                "an attachment could not be prepared",
                true,
            ));
        };
        let size = file.size_bytes;
        let reader = tokio::fs::File::from_std(file.file);
        let body = futures_util::stream::unfold(reader, |mut reader| async move {
            let mut buf = vec![0u8; 256 * 1024];
            match reader.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some((
                        Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)),
                        reader,
                    ))
                }
                Err(e) => Some((Err(e), reader)),
            }
        });
        let stored = uploads
            .clone()
            .put(
                token.to_owned(),
                Some(size),
                axum::body::Body::from_stream(body),
            )
            .await
            .map_err(upload_error)?;
        // The bytes the store kept are the bytes admitted (a file changed while read is refused).
        let id = stored.id.clone();
        let record_of = record_of.clone();
        let digest = tokio::task::spawn_blocking(move || uploads.stored_upload(&record_of, &id))
            .await
            .ok()
            .flatten()
            .map(|(_, digest)| digest);
        if digest.as_deref() != Some(file.sha256.as_str()) {
            return Err(upload_error(UploadError::WrongSize));
        }
        return Ok(stored);
    }
    Err(refusal(
        ErrorCode::Unavailable,
        "not_available",
        "an attachment could not be prepared; try again later",
        true,
    ))
}

/// How the input reaches its thread (each path keeps its own admission).
pub(crate) enum Delivery {
    Input,
    InputWithCeiling(goat2_contracts::RuntimeMode),
    /// A report waking its origin (`Msg::Wake`, lane AT PR 3).
    Wake,
}

/// Why an input with attachments was not delivered.
pub(crate) enum DeliverError {
    /// The thread refused the input (the caller maps it as it maps a refusal without files).
    Refused(crate::core::actor::Refusal),
    /// The attachments did not resolve: nothing was marked or sent.
    Surface(SurfaceResult),
}

/// `input` delivered to `thread` with `attachments` (uploads of that thread from [upload_into]):
/// resolved and marked under the input's clientRequestId, released again on a passing refusal
/// (`commands::send_with_agent_attachments`). Without attachments it is the plain delivery.
pub(crate) async fn deliver(
    host: &Host,
    thread: &ThreadId,
    input: crate::core::actor::NewInput,
    attachments: Vec<ChatAttachment>,
    how: Delivery,
) -> Result<crate::core::actor::InputAck, DeliverError> {
    use crate::core::actor::Msg;
    use crate::core::commands::{AgentSendError, ask, send_with_agent_attachments};
    let key = input.client_request_id.clone();
    let send = |attachments: Vec<ChatAttachment>| {
        let mut input = input;
        input.attachments = attachments;
        async move {
            match how {
                Delivery::Input => ask(host, thread, |tx| Msg::Input(input, tx)).await,
                Delivery::InputWithCeiling(ceiling) => {
                    ask(host, thread, |tx| Msg::InputWithCeiling(input, ceiling, tx)).await
                }
                Delivery::Wake => ask(host, thread, |tx| Msg::Wake(input, tx)).await,
            }
        }
    };
    if attachments.is_empty() {
        return send(Vec::new()).await.map_err(DeliverError::Refused);
    }
    send_with_agent_attachments(host, thread, attachments, &key, send)
        .await
        .map_err(|error| match error {
            AgentSendError::Refused(refusal) => DeliverError::Refused(refusal),
            AgentSendError::Resolve(error) => DeliverError::Surface(
                crate::api::SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into(),
            ),
        })
}
