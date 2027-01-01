//! An agent's `attachments` (lane AT, docs/design/agent-attachments.md): local file paths admitted
//! against the calling thread's boundary ([goat2_host_assets::assets::agent_files]) and uploaded into
//! the thread that receives them, so the input carries real [ChatAttachment]s with blobs in that
//! thread's `blobs/`.
// Refusals are the MCP answer type (SurfaceResult), returned unboxed as across the MCP handlers.
#![allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' refusal type

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::{ChatAttachment, ThreadId};
use goat2_host_kit::fenced_files::FencedCaller;
use tokio::io::AsyncReadExt;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::assets::agent_files::{
    AGENT_ATTACHMENTS_MAX, AdmitError, AdmittedFile, BoundaryPolicy, RootCandidate, RootKind,
    Roots, admit, display_name,
};
use crate::assets::uploads::{AttachmentUploads, CreateError, UPLOAD_ROUTE_PREFIX, UploadError};

/// Host-owned roots and storage for an attachment operation.
pub trait AttachmentHost: crate::api::WsHost + Clone {
    fn attachment_data_dir(&self) -> &Path;
    fn attachment_home(&self) -> Option<PathBuf>;
    fn attachment_uploads(&self) -> &Arc<AttachmentUploads>;
    /// The runtime mode the caller's run started in. A mode the person picks later is for the next run.
    fn run_runtime_mode(&self, caller: &Caller) -> Option<goat2_contracts::RuntimeMode>;
    fn thread_scratch_dir(
        workspace: Option<&goat2_contracts::ThreadWorkspace>,
        cwd: &str,
        home: Option<&Path>,
        data_dir: &Path,
    ) -> Option<PathBuf>;
}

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

fn home(host: &impl AttachmentHost) -> Option<PathBuf> {
    host.attachment_home()
        .or_else(goat2_engine_api::home::home_dir)
}

/// The calling thread's roots: its workspace (resolved cwd), its thread folder (with `blobs/` and
/// `artifacts/`, without the host's own state in it) and its `GOAT_SCRATCH` folder.
pub async fn thread_root_candidates<H: AttachmentHost>(
    host: &H,
    thread: &ThreadId,
) -> Vec<RootCandidate> {
    let mut out = Vec::new();
    let Some(card) = host.store().card(thread) else {
        return out;
    };
    let data_dir = host.attachment_data_dir().to_owned();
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
    if let Some(scratch) = H::thread_scratch_dir(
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
pub fn hold_roots(host: &impl AttachmentHost, candidates: &[RootCandidate]) -> Roots {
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
    add(host.attachment_data_dir().to_owned());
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
    let policy = BoundaryPolicy {
        home: home_real.as_deref(),
        data_dirs: &data_dirs,
        managed_worktrees: &worktrees,
        temp_roots: &temp_roots,
    };
    Roots::hold(candidates, &policy)
}

/// [hold_roots] for a sender that may run behind the Vault fence.
fn hold_roots_for(
    host: &impl AttachmentHost,
    candidates: &[RootCandidate],
    fenced: Option<&FencedCaller>,
) -> Result<Roots, AdmitError> {
    let roots = hold_roots(host, candidates);
    Ok(match fenced {
        None => roots,
        Some(caller) => roots.behind_fence(&caller.files().map_err(AdmitError::Fence)?),
    })
}

/// The refusal for a path that cannot be sent.
pub fn admit_refusal(raw: &str, error: AdmitError) -> SurfaceResult {
    let code = match error {
        AdmitError::Invalid
        | AdmitError::NotAFile
        | AdmitError::Empty
        | AdmitError::TooLarge { .. } => ErrorCode::InvalidRequest,
        AdmitError::NotFound => ErrorCode::NotFound,
        AdmitError::Outside
        | AdmitError::Symlink
        | AdmitError::Secret
        | AdmitError::HostFile
        | AdmitError::TurnId
        | AdmitError::Fence(_) => ErrorCode::PermissionDenied,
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
pub async fn admit_for_caller(
    host: &impl AttachmentHost,
    caller: &Caller,
    paths: Option<&[String]>,
) -> Result<Vec<AdmittedFile>, SurfaceResult> {
    admit_paths(host, caller, paths, false).await
}

/// Whether the caller's reply may also carry a document in the person's home folder ([RootKind::Home]).
/// A full-access run could copy the file into its own folder anyway, and the reply goes to the person
/// whose folder it is. Both the run and its thread now must have full access: a run that started with
/// less gains nothing when the person raises the thread, and one that started with it loses it when
/// they lower the thread.
pub fn reply_reaches_home(host: &impl AttachmentHost, caller: &Caller) -> bool {
    let full = goat2_contracts::RuntimeMode::FullAccess;
    host.run_runtime_mode(caller).as_ref() == Some(&full)
        && host
            .store()
            .card(&caller.thread_id)
            .is_some_and(|card| card.engine.runtime_mode == full)
}

/// Files for the caller's own reply. Reading them takes a while, so whoever joins one that is
/// from_home to the reply asks [reply_reaches_home] again right before.
pub async fn admit_for_reply(
    host: &impl AttachmentHost,
    caller: &Caller,
    paths: &[String],
) -> Result<Vec<AdmittedFile>, SurfaceResult> {
    admit_paths(host, caller, Some(paths), reply_reaches_home(host, caller)).await
}

async fn admit_paths(
    host: &impl AttachmentHost,
    caller: &Caller,
    paths: Option<&[String]>,
    home_documents: bool,
) -> Result<Vec<AdmittedFile>, SurfaceResult> {
    let Some(paths) = paths.filter(|p| !p.is_empty()) else {
        return Ok(Vec::new());
    };
    if crate::core::mcp_ops::outside_client_for_caller(caller).is_some() {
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
    let fenced = FencedCaller::of(caller.thread_id.as_str());
    let mut candidates = thread_root_candidates(host, &caller.thread_id).await;
    if home_documents && let Some(path) = home(host) {
        // Last: a narrower root that holds the file decides first.
        candidates.push(RootCandidate {
            path,
            kind: RootKind::Home,
        });
    }
    let owned = host.clone();
    let paths = paths.to_vec();
    tokio::task::spawn_blocking(move || {
        let roots = hold_roots_for(&owned, &candidates, fenced.as_ref());
        let roots = roots.map_err(|e| admit_refusal(&paths[0], e))?;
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
pub async fn admit_in_thread(
    host: &impl AttachmentHost,
    thread: &ThreadId,
    raw: &str,
    max_bytes: u64,
) -> Result<AdmittedFile, SurfaceResult> {
    let fenced = FencedCaller::of(thread.as_str());
    let candidates = thread_root_candidates(host, thread).await;
    let owned = host.clone();
    let raw = raw.to_owned();
    tokio::task::spawn_blocking(move || {
        hold_roots_for(&owned, &candidates, fenced.as_ref())
            .and_then(|roots| admit(&raw, &roots, Some(max_bytes)))
            .map_err(|e| admit_refusal(&raw, e))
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

/// Admits and reads one UTF-8 text file (at most `ARTIFACT_MAX_TEXT_BYTES`) from `thread`'s
/// workspace, thread folder or scratch folder. Shared by `artifact.create(path)`,
/// `artifact.update(path)`, and `artifact.promote` so all three enforce identical fail-closed
/// boundary, symlink, secret-path, size, digest and UTF-8 checks.
pub async fn read_admitted_artifact_file<H: AttachmentHost + 'static>(
    host: &H,
    thread: &ThreadId,
    raw: &str,
    enforce_fence: bool,
) -> Result<(String, String), SurfaceResult> {
    use std::io::Read as _;

    use goat2_contracts::ARTIFACT_MAX_TEXT_BYTES;
    use sha2::{Digest as _, Sha256};

    use crate::mcp::artifact_answers::{hex, invalid, unreadable};

    let fenced = enforce_fence
        .then(|| FencedCaller::of(thread.as_str()))
        .flatten();
    let candidates = thread_root_candidates(host, thread).await;
    let owned = host.clone();
    let raw = raw.to_owned();
    tokio::task::spawn_blocking(move || {
        let roots = hold_roots_for(&owned, &candidates, fenced.as_ref())
            .map_err(|e| admit_refusal(&raw, e))?;
        let mut admitted = admit(&raw, &roots, Some(ARTIFACT_MAX_TEXT_BYTES))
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
pub struct KeyGuard(String);

impl Drop for KeyGuard {
    fn drop(&mut self) {
        in_flight()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

/// Takes the in-flight guard for `key` (scoped to this host's data folder), or answers `busy`.
pub fn guard(host: &impl AttachmentHost, key: &str) -> Result<KeyGuard, SurfaceResult> {
    let full = format!("{}|{key}", host.attachment_data_dir().display());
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
        UploadError::TurnId => refusal(
            ErrorCode::PermissionDenied,
            "attachment_holds_goat_turn",
            error.to_string(),
            false,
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
pub async fn upload_into(
    host: &impl AttachmentHost,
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
    host: &impl AttachmentHost,
    target: Option<&ThreadId>,
    file: AdmittedFile,
    base: &str,
) -> Result<ChatAttachment, SurfaceResult> {
    let uploads = host.attachment_uploads().clone();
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
                    Some((Ok::<_, std::io::Error>(buf), reader))
                }
                Err(e) => Some((Err(e), reader)),
            }
        });
        let stored = uploads
            .clone()
            .put_stream(token.to_owned(), size, body)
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
