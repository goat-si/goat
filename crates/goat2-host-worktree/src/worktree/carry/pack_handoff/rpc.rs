//! Pen 2 host RPC adapter for cross-machine worktree pack handoff (P15-PR6):
//! `PackOffer::chunk` -> `HandoffStaging` -> `restore_pack`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::staging::{HandoffChunk, HandoffStaging, staging_root};
use super::{
    CaptureRequest, HandoffManifest, RestoreTarget, SensitivePathPolicy, capture_pack, restore_pack,
};
use crate::worktree::git::Git;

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
    pub bytes_hex: String,
}

impl WireHandoffChunk {
    pub fn from_chunk(chunk: &HandoffChunk) -> Self {
        Self {
            handoff_id: chunk.handoff_id.clone(),
            index: chunk.index,
            sha256: chunk.sha256.clone(),
            bytes_hex: encode_hex(&chunk.bytes),
        }
    }

    pub fn into_chunk(self) -> Result<HandoffChunk, (String, String)> {
        let bytes = decode_hex(&self.bytes_hex)?;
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
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StageChunkPayload {
    manifest: HandoffManifest,
    chunk: WireHandoffChunk,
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

/// Executes one `PeerRpcBody::PackHandoff` action (`offer`, `stage_chunk`, or `restore`)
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
                .map(|c| WireHandoffChunk::from_chunk(&c));
            Ok(json!({
                "handoffId": trimmed_id,
                "manifest": offer.manifest(),
                "chunkCount": offer.manifest().chunk_count(),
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
            let mut staging = HandoffStaging::open(&root, req.manifest, now)
                .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
            let chunk = req.chunk.into_chunk()?;
            let idx = chunk.index;
            staging
                .accept(&chunk, now)
                .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
            let missing_chunks = staging.missing();
            let complete = missing_chunks.is_empty();
            serde_json::to_value(StageChunkReceipt {
                handoff_id: trimmed_id.to_owned(),
                chunk_index: idx,
                missing_chunks,
                complete,
            })
            .map_err(|e| ("failed".into(), e.to_string()))
        }
        "restore" => {
            let req: RestorePayload = serde_json::from_value(payload_val).map_err(|e| {
                (
                    "invalid_handoff".into(),
                    format!("bad restore payload: {e}"),
                )
            })?;
            let root = staging_root(data_dir);
            let staging = HandoffStaging::open(&root, req.manifest, now)
                .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
            let verified = staging
                .finish(now)
                .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
            let dest_repo =
                confine_path_to_roots(Path::new(&req.destination_repo), allowed_roots, true)?;
            let target = match req.worktree_dir {
                Some(wt) => {
                    let wt_path = confine_path_to_roots(Path::new(&wt), allowed_roots, false)?;
                    RestoreTarget::FreshWorktree {
                        repository: dest_repo,
                        path: wt_path,
                        branch: req.branch,
                    }
                }
                None => RestoreTarget::InPlace {
                    worktree: dest_repo,
                    branch: req.branch,
                },
            };
            let receipt = restore_pack(&git, &verified, target, &policy)
                .await
                .map_err(|e| (e.refusal.code().to_owned(), e.to_string()))?;
            Ok(json!({
                "worktree": receipt.worktree.display().to_string(),
                "branch": receipt.branch,
                "tip": receipt.tip,
                "snapshot": receipt.snapshot,
            }))
        }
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
