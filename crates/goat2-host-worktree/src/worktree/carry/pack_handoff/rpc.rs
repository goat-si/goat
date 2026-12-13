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

/// Executes one `PeerRpcBody::PackHandoff` action (`offer`, `stage_chunk`, or `restore`)
/// inside `data_dir`'s bounded staging root.
pub async fn handle_pack_handoff_rpc(
    data_dir: &Path,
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
            let offer = capture_pack(
                &git,
                CaptureRequest {
                    source: Path::new(&req.repo_root),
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
            let target = match req.worktree_dir {
                Some(wt) => RestoreTarget::FreshWorktree {
                    repository: PathBuf::from(req.destination_repo),
                    path: PathBuf::from(wt),
                    branch: req.branch,
                },
                None => RestoreTarget::InPlace {
                    worktree: PathBuf::from(req.destination_repo),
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
