//! Pen 2 host RPC adapter for cross-machine worktree pack handoff (P15-PR6):
//! `PackOffer::chunk` -> `HandoffStaging` -> `restore_pack`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::staging::{HandoffChunk, HandoffStaging, staging_root};
use super::{
    CaptureRequest, HandoffManifest, HandoffRefusal, MAX_DESTINATION_HAVES, RestoreTarget,
    SensitivePathPolicy, capture_pack, restore_pack,
};
use crate::worktree::git::{Git, GitOptions};

/// Restore answers kept beside the staging folders, so a repeated restore answers what the first did.
const RECEIPTS: &str = "receipts";
/// How long a restore answer is kept.
const RECEIPT_TTL: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut chunks = bytes.chunks_exact(3);
    for triple in &mut chunks {
        let n = (u32::from(triple[0]) << 16) | (u32::from(triple[1]) << 8) | u32::from(triple[2]);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match chunks.remainder() {
        [] => {}
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => unreachable!(),
    }
    out
}

fn decode_base64(s: &str) -> Result<Vec<u8>, (String, String)> {
    let bytes = s.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err((
            "invalid_handoff".into(),
            "invalid base64 length in chunk".into(),
        ));
    }
    let val = |c: u8| match c {
        b'A'..=b'Z' => Ok(c - b'A'),
        b'a'..=b'z' => Ok(c - b'a' + 26),
        b'0'..=b'9' => Ok(c - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err((
            "invalid_handoff".into(),
            "invalid base64 char in chunk".into(),
        )),
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let total_groups = bytes.len() / 4;
    for (idx, quad) in bytes.chunks_exact(4).enumerate() {
        let is_last = idx + 1 == total_groups;
        let a = val(quad[0])?;
        let b = val(quad[1])?;
        if quad[2] == b'=' {
            if !is_last || quad[3] != b'=' || (b & 0x0f) != 0 {
                return Err((
                    "invalid_handoff".into(),
                    "invalid base64 padding in chunk".into(),
                ));
            }
            out.push((a << 2) | (b >> 4));
        } else if quad[3] == b'=' {
            if !is_last {
                return Err((
                    "invalid_handoff".into(),
                    "invalid base64 padding in chunk".into(),
                ));
            }
            let c = val(quad[2])?;
            if (c & 0x03) != 0 {
                return Err((
                    "invalid_handoff".into(),
                    "invalid base64 padding in chunk".into(),
                ));
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = val(quad[2])?;
            let d = val(quad[3])?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Ok(out)
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex(s: &str) -> Result<Vec<u8>, (String, String)> {
    if !s.len().is_multiple_of(2) {
        return Err(("invalid_handoff".into(), "odd hex length in chunk".into()));
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err(("invalid_handoff".into(), "invalid hex char in chunk".into())),
    };
    for pair in bytes.chunks_exact(2) {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireHandoffChunk {
    pub handoff_id: String,
    pub index: u32,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_hex: Option<String>,
}

impl WireHandoffChunk {
    pub fn from_chunk(chunk: &HandoffChunk, supports_base64: bool) -> Self {
        Self {
            handoff_id: chunk.handoff_id.clone(),
            index: chunk.index,
            sha256: chunk.sha256.clone(),
            bytes_base64: supports_base64.then(|| encode_base64(&chunk.bytes)),
            bytes_hex: (!supports_base64).then(|| encode_hex(&chunk.bytes)),
        }
    }

    pub fn into_chunk(self) -> Result<HandoffChunk, (String, String)> {
        let bytes = match (self.bytes_base64, self.bytes_hex) {
            (Some(b64), None) => decode_base64(&b64)?,
            (None, Some(hex)) => decode_hex(&hex)?,
            (Some(_), Some(_)) => {
                return Err((
                    "invalid_handoff".into(),
                    "chunk must specify only one of bytesBase64 or bytesHex".into(),
                ));
            }
            (None, None) => {
                return Err((
                    "invalid_handoff".into(),
                    "chunk missing bytesBase64 or bytesHex payload".into(),
                ));
            }
        };
        Ok(HandoffChunk {
            handoff_id: self.handoff_id,
            index: self.index,
            sha256: self.sha256,
            bytes,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfferPayload {
    repo_root: String,
    destination_haves: Vec<String>,
    #[serde(default)]
    transcript: Vec<String>,
    #[serde(default)]
    chunk_index: Option<u32>,
    #[serde(default)]
    supports_base64: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StageChunkPayload {
    manifest: HandoffManifest,
    chunk: WireHandoffChunk,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbePayload {
    repo_root: String,
}

/// `probe`'s answer: what a source needs before it packs anything for this repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeAnswer {
    /// Commits this repository has: its HEAD, then its newest remote branches.
    pub haves: Vec<String>,
    /// A free folder for the restored worktree, under this host's own worktrees.
    pub worktree_dir: String,
    /// Older destinations only accept bytesHex in stage_chunk.
    #[serde(default)]
    pub supports_base64: bool,
}

/// A restore that finished, as answered.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedReceipt {
    manifest: HandoffManifest,
    destination_repo: String,
    branch: String,
    worktree_dir: Option<String>,
    answer: Value,
}

fn receipt_path(data_dir: &Path, handoff_id: &str) -> PathBuf {
    staging_root(data_dir)
        .join(RECEIPTS)
        .join(format!("{handoff_id}.json"))
}

fn staged_receipt_path(data_dir: &Path, handoff_id: &str) -> PathBuf {
    staging_root(data_dir).join(handoff_id).join("receipt.json")
}

/// The first answer to this very restore, or None when there was none. The same handoff id with
/// other arguments is refused: it would name work this host already placed somewhere else.
fn saved_receipt(data_dir: &Path, req: &RestorePayload) -> Result<Option<Value>, (String, String)> {
    let path = receipt_path(data_dir, &req.manifest.handoff_id);
    let bytes = match std::fs::read(&path).or_else(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            std::fs::read(staged_receipt_path(data_dir, &req.manifest.handoff_id))
        } else {
            Err(error)
        }
    }) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err((
                "failed".into(),
                format!("cannot read the restore receipt: {e}"),
            ));
        }
    };
    let saved: SavedReceipt = serde_json::from_slice(&bytes).map_err(|e| {
        (
            "failed".into(),
            format!("the restore receipt is unreadable: {e}"),
        )
    })?;
    if saved.manifest != req.manifest
        || saved.destination_repo != req.destination_repo
        || saved.branch != req.branch
        || saved.worktree_dir != req.worktree_dir
    {
        return Err((
            "invalid_handoff".into(),
            "this handoff was already restored with different arguments".into(),
        ));
    }
    Ok(Some(saved.answer))
}

fn save_receipt(data_dir: &Path, handoff_id: &str, bytes: &[u8]) -> std::io::Result<()> {
    let path = receipt_path(data_dir, handoff_id);
    let dir = staging_root(data_dir).join(RECEIPTS);
    std::fs::create_dir_all(&dir)?;
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > RECEIPT_TTL));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    goat2_host_kit::durable_fs::write_file_atomic_private(&path, bytes)
}

/// The commits of `repo` a pack may build on, newest branches first after HEAD.
async fn haves(git: &Git, repo: &Path) -> Result<Vec<String>, (String, String)> {
    let failed = |e: String| ("failed".to_owned(), e);
    let mut found = Vec::new();
    let count = format!("--count={}", MAX_DESTINATION_HAVES - 1);
    let head: &[&str] = &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
    let remotes: &[&str] = &[
        "for-each-ref",
        &count,
        "--sort=-committerdate",
        "--format=%(objectname)",
        "refs/remotes",
    ];
    for args in [head, remotes] {
        let out = git
            .run(
                "pack handoff probe",
                repo,
                args,
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| failed(e.to_string()))?;
        if out.success() {
            for line in out.stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
                if !found.iter().any(|have| have == line) {
                    found.push(line.to_owned());
                }
            }
        }
    }
    if found.is_empty() {
        return Err((
            "no_common_ancestor".into(),
            "the project there has no commits yet".into(),
        ));
    }
    Ok(found)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestorePayload {
    manifest: HandoffManifest,
    destination_repo: String,
    branch: String,
    #[serde(default)]
    worktree_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageChunkReceipt {
    pub handoff_id: String,
    pub chunk_index: u32,
    pub missing_chunks: Vec<u32>,
    pub complete: bool,
}

/// Confines a caller-supplied path to one of `allowed_roots` (registered projects, member roots,
/// or the host's managed worktrees directory), refusing arbitrary filesystem reads/writes.
fn confine_path_to_roots(
    candidate: &Path,
    allowed_roots: &[PathBuf],
    must_exist: bool,
) -> Result<PathBuf, (String, String)> {
    let canonical_roots: Vec<PathBuf> = allowed_roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect();
    if canonical_roots.is_empty() {
        return Err((
            "path_not_allowed".into(),
            "no registered project or worktree roots are available for pack handoff".into(),
        ));
    }
    let resolved = if must_exist {
        std::fs::canonicalize(candidate).map_err(|e| {
            (
                "path_not_allowed".into(),
                format!("pack handoff path is not accessible: {e}"),
            )
        })?
    } else {
        // For a fresh worktree target that does not yet exist, canonicalize its nearest existing
        // ancestor and reject any `..` traversal components in the tail.
        let mut tail = Vec::new();
        let mut cursor = candidate;
        while !cursor.exists() {
            let Some(name) = cursor.file_name() else {
                return Err((
                    "path_not_allowed".into(),
                    "pack handoff target has no existing ancestor directory".into(),
                ));
            };
            if name == ".." {
                return Err((
                    "path_not_allowed".into(),
                    "pack handoff target may not contain '..' components".into(),
                ));
            }
            tail.push(name.to_os_string());
            let Some(parent) = cursor.parent() else {
                return Err((
                    "path_not_allowed".into(),
                    "pack handoff target has no parent directory".into(),
                ));
            };
            cursor = parent;
        }
        let mut base = std::fs::canonicalize(cursor).map_err(|e| {
            (
                "path_not_allowed".into(),
                format!("pack handoff ancestor is not accessible: {e}"),
            )
        })?;
        for seg in tail.into_iter().rev() {
            base.push(seg);
        }
        base
    };
    if canonical_roots
        .iter()
        .any(|root| resolved.starts_with(root))
    {
        Ok(resolved)
    } else {
        Err((
            "path_not_allowed".into(),
            "pack handoff path must lie within a registered project or managed worktree root"
                .into(),
        ))
    }
}

/// Places the staged work, and answers a repeat of the same restore with its first receipt.
async fn restore(
    data_dir: PathBuf,
    allowed_roots: Vec<PathBuf>,
    payload: Value,
) -> Result<Value, (String, String)> {
    // The sender asks again when a restore outlasts its message: that one waits here for the first.
    static RESTORING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one_at_a_time = RESTORING.lock().await;
    let (data_dir, allowed_roots) = (data_dir.as_path(), allowed_roots.as_slice());
    let (git, policy, now) = (
        Git::default(),
        SensitivePathPolicy::default(),
        SystemTime::now(),
    );
    let req: RestorePayload = serde_json::from_value(payload).map_err(|e| {
        (
            "invalid_handoff".into(),
            format!("bad restore payload: {e}"),
        )
    })?;
    // First of all: its id names the receipt's file.
    req.manifest
        .validate()
        .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
    // Before the staging: a finished restore removed its chunks.
    if let Some(answer) = saved_receipt(data_dir, &req)? {
        return Ok(answer);
    }
    // Validate destination roots BEFORE touching staging.
    let dest_repo = confine_path_to_roots(Path::new(&req.destination_repo), allowed_roots, true)?;
    let target = match &req.worktree_dir {
        Some(wt) => {
            let wt_path = confine_path_to_roots(Path::new(wt), allowed_roots, false)?;
            RestoreTarget::FreshWorktree {
                repository: dest_repo,
                path: wt_path,
                branch: req.branch.clone(),
            }
        }
        None => RestoreTarget::InPlace {
            worktree: dest_repo,
            branch: req.branch.clone(),
        },
    };
    let root = staging_root(data_dir);
    let manifest = req.manifest.clone();
    // Assemble & verify while KEEPING staging on disk so any transient `restore_pack` failure or
    // crash remains retryable without re-uploading chunks.
    let (staging, verified) = crate::worktree::blocking::off_worker(move || {
        let staging = HandoffStaging::open(&root, manifest, now)?;
        let verified = staging.assemble(now)?;
        Ok::<_, super::HandoffError>((staging, verified))
    })
    .await
    .map_err(|e| (HandoffRefusal::Failed.code().to_owned(), e.to_string()))?
    .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
    let receipt = restore_pack(&git, &verified, target, &policy)
        .await
        .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
    let answer = json!({
        "worktree": receipt.worktree.display().to_string(),
        "branch": receipt.branch,
        "tip": receipt.tip,
        "snapshot": receipt.snapshot,
    });
    let id = &staging.manifest().handoff_id;
    let bytes = serde_json::to_vec(&SavedReceipt {
        manifest: req.manifest,
        destination_repo: req.destination_repo,
        branch: req.branch,
        worktree_dir: req.worktree_dir,
        answer: answer.clone(),
    })
    .map_err(|e| ("failed".to_owned(), e.to_string()))?;
    if let Err(error) = save_receipt(data_dir, id, &bytes) {
        // Git has already created the branch. A retry must replay the answer, not place it again.
        tracing::warn!(%error, "pack handoff: keeping receipt with staged chunks");
        goat2_host_kit::durable_fs::write_file_atomic_private(
            &staged_receipt_path(data_dir, id),
            &bytes,
        )
        .map_err(|e| {
            (
                "failed".to_owned(),
                format!("worktree placed but could not record the restore receipt: {e}"),
            )
        })?;
        return Ok(answer);
    }
    match crate::worktree::blocking::off_worker(move || staging.complete()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "pack handoff: staging cleanup failed"),
        Err(error) => tracing::warn!(%error, "pack handoff: staging cleanup task failed"),
    }
    Ok(answer)
}

/// Executes one `PeerRpcBody::PackHandoff` action (`probe`, `offer`, `stage_chunk`, or `restore`)
/// inside `data_dir`'s bounded staging root, confining all repo/worktree paths to `allowed_roots`.
pub async fn handle_pack_handoff_rpc(
    data_dir: &Path,
    allowed_roots: &[PathBuf],
    action: &str,
    handoff_id: &str,
    payload: Option<Value>,
) -> Result<Value, (String, String)> {
    let trimmed_id = handoff_id.trim();
    if trimmed_id.is_empty()
        || !trimmed_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err((
            "invalid_handoff".into(),
            "handoffId must be non-empty ASCII alphanumeric, '-' or '_'".into(),
        ));
    }
    let payload_val = payload.unwrap_or(Value::Null);
    let git = Git::default();
    let policy = SensitivePathPolicy::default();
    let now = SystemTime::now();

    match action {
        "probe" => {
            let req: ProbePayload = serde_json::from_value(payload_val)
                .map_err(|e| ("invalid_handoff".into(), format!("bad probe payload: {e}")))?;
            let repo = confine_path_to_roots(Path::new(&req.repo_root), allowed_roots, true)?;
            let haves = haves(&git, &repo).await?;
            let name = repo.file_name().and_then(|name| name.to_str());
            let parent = data_dir.join("worktrees").join(name.unwrap_or("moved"));
            std::fs::create_dir_all(&parent).map_err(|e| {
                (
                    "failed".into(),
                    format!("cannot create {}: {e}", parent.display()),
                )
            })?;
            let dir = parent.join(format!("moved-{trimmed_id}"));
            serde_json::to_value(ProbeAnswer {
                haves,
                worktree_dir: dir.display().to_string(),
                supports_base64: true,
            })
            .map_err(|e| ("failed".into(), e.to_string()))
        }
        "offer" => {
            let req: OfferPayload = serde_json::from_value(payload_val)
                .map_err(|e| ("invalid_handoff".into(), format!("bad offer payload: {e}")))?;
            let repo_root = confine_path_to_roots(Path::new(&req.repo_root), allowed_roots, true)?;
            let offer = capture_pack(
                &git,
                CaptureRequest {
                    source: &repo_root,
                    destination_haves: &req.destination_haves,
                    transcript: &req.transcript,
                    policy: &policy,
                },
            )
            .await
            .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
            let chunk = req
                .chunk_index
                .and_then(|idx| offer.chunk(idx))
                .map(|c| WireHandoffChunk::from_chunk(&c, req.supports_base64));
            Ok(json!({
                "handoffId": trimmed_id,
                "manifest": offer.manifest(),
                "chunkCount": offer.manifest().chunk_count(),
                "supportsBase64": true,
                "chunk": chunk,
            }))
        }
        "stage_chunk" => {
            let req: StageChunkPayload = serde_json::from_value(payload_val).map_err(|e| {
                (
                    "invalid_handoff".into(),
                    format!("bad stage_chunk payload: {e}"),
                )
            })?;
            let root = staging_root(data_dir);
            // Also removes the folders of transfers that were given up.
            let (idx, missing_chunks) = crate::worktree::blocking::off_worker(move || {
                let mut staging = HandoffStaging::open(&root, req.manifest, now)
                    .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
                let chunk = req.chunk.into_chunk()?;
                staging
                    .accept(&chunk, now)
                    .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
                Ok::<_, (String, String)>((chunk.index, staging.missing()))
            })
            .await
            .map_err(|e| (HandoffRefusal::Failed.code().to_owned(), e.to_string()))??;
            let complete = missing_chunks.is_empty();
            serde_json::to_value(StageChunkReceipt {
                handoff_id: trimmed_id.to_owned(),
                chunk_index: idx,
                missing_chunks,
                complete,
            })
            .map_err(|e| ("failed".into(), e.to_string()))
        }
        // In a task of its own: a connection that closes drops this call, never a half placed worktree.
        "restore" => tokio::spawn(restore(
            data_dir.to_path_buf(),
            allowed_roots.to_vec(),
            payload_val,
        ))
        .await
        .map_err(|e| ("failed".to_owned(), format!("the restore stopped: {e}")))?,
        other => Err((
            "invalid_handoff".into(),
            format!("unsupported pack handoff action '{other}'"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_offer_outside_allowed_roots() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let allowed = tmp.path().join("registered");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&allowed).expect("mkdir allowed");
        std::fs::create_dir_all(&outside).expect("mkdir outside");

        let err = handle_pack_handoff_rpc(
            tmp.path(),
            &[allowed],
            "offer",
            "handoff-1",
            Some(json!({
                "repoRoot": outside.display().to_string(),
                "destinationHaves": [],
            })),
        )
        .await
        .expect_err("outside repo must be refused");
        assert_eq!(err.0, "path_not_allowed");
    }

    #[test]
    fn confines_existing_and_fresh_worktree_targets() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let allowed = tmp.path().join("worktrees");
        let outside = tmp.path().join("escape");
        std::fs::create_dir_all(&allowed).expect("mkdir allowed");
        std::fs::create_dir_all(&outside).expect("mkdir outside");

        let ok_fresh =
            confine_path_to_roots(&allowed.join("wt-1"), std::slice::from_ref(&allowed), false);
        assert!(ok_fresh.is_ok());

        let err_traversal = confine_path_to_roots(
            &allowed.join("../escape/wt-2"),
            std::slice::from_ref(&allowed),
            false,
        );
        assert_eq!(err_traversal.expect_err("traversal").0, "path_not_allowed");

        let err_outside = confine_path_to_roots(&outside, &[allowed], true);
        assert_eq!(err_outside.expect_err("outside").0, "path_not_allowed");
    }
}
