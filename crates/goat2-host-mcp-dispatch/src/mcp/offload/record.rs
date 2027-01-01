//! What a move keeps on disk and who may drive it: the record, its folder and the claim on a thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use goat2_contracts::{
    CommandValue, MachineRef, ThreadId, ThreadOffloadPhase, ThreadOffloadResult,
};
use goat2_host_worktree::carry::pack_handoff::HandoffManifest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::api::CommandReply;

/// One thread's move, as saved.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Move {
    /// Names the handoff on the target and keys its start, so a repeat is the same move there.
    pub(super) id: String,
    /// Every request that asked for this move or joined it: each may read how it ended.
    pub(super) requests: Vec<String>,
    pub(super) thread_id: ThreadId,
    pub(super) target: MachineRef,
    pub(super) phase: ThreadOffloadPhase,
    #[serde(default)]
    pub(super) message: Option<String>,
    #[serde(default)]
    pub(super) new_thread_id: Option<ThreadId>,
    /// The source's runs when it was captured: one more means it was used again.
    #[serde(default)]
    pub(super) captured_runs: usize,
    #[serde(default)]
    pub(super) work: Option<Work>,
}

/// What the target gets, fixed at the capture so that every repeat sends the same.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Work {
    pub(super) manifest: HandoffManifest,
    pub(super) destination_repo: String,
    pub(super) worktree_dir: String,
    #[serde(default)]
    pub(super) supports_base64: bool,
    pub(super) branch: String,
    pub(super) start: Value,
}

impl Move {
    pub(super) fn open(&self) -> bool {
        !matches!(
            self.phase,
            ThreadOffloadPhase::Moved | ThreadOffloadPhase::Failed | ThreadOffloadPhase::Abandoned
        )
    }

    #[allow(clippy::result_large_err)] // reason: CommandReply is the command handlers' answer type
    pub(super) fn answer(&self) -> CommandReply {
        Ok(CommandValue {
            thread_id: Some(self.thread_id.clone()),
            thread_offload: Some(Box::new(ThreadOffloadResult {
                thread_id: self.thread_id.clone(),
                target_node_id: self.target.node_id.clone(),
                phase: self.phase.clone(),
                new_thread_id: self.new_thread_id.clone(),
                message: self.message.clone(),
            })),
            ..CommandValue::default()
        })
    }
}

/// Where one thread's move is kept.
#[derive(Clone)]
pub(super) struct Saved {
    pub(super) dir: PathBuf,
}

impl Saved {
    pub(super) fn of(data_dir: &Path, thread: &ThreadId) -> Self {
        // Hashed: a thread id is not trusted as a file name.
        let name: String = Sha256::digest(thread.as_str().as_bytes())
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Self {
            dir: data_dir.join("offload").join(name),
        }
    }

    pub(super) fn load(&self) -> Result<Option<Move>, String> {
        match std::fs::read(self.dir.join("move.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| format!("the saved move is unreadable: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("the saved move cannot be read: {e}")),
        }
    }

    pub(super) fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir)
            .and_then(|()| {
                goat2_host_kit::durable_fs::write_file_atomic_with_mode(
                    &self.dir.join(name),
                    bytes,
                    0o600,
                )
            })
            .map_err(|e| format!("the move cannot be saved: {e}"))
    }

    pub(super) fn save(&self, record: &Move) -> Result<(), String> {
        let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
        self.write("move.json", &bytes)
    }

    pub(super) fn pack(&self) -> PathBuf {
        self.dir.join("pack")
    }
}

/// The threads this process is moving now, by data folder (tests run several hosts), each with the
/// requests that joined its move meanwhile.
static MOVING: LazyLock<Mutex<HashMap<PathBuf, Vec<String>>>> = LazyLock::new(Mutex::default);

/// Held by the one task that moves a thread.
pub(super) struct Driving(PathBuf);

impl Driving {
    pub(super) fn claim(saved: &Saved) -> Option<Self> {
        let mut moving = MOVING.lock().unwrap_or_else(PoisonError::into_inner);
        if moving.contains_key(&saved.dir) {
            return None;
        }
        moving.insert(saved.dir.clone(), Vec::new());
        Some(Self(saved.dir.clone()))
    }

    /// Claims the thread, or adds the request to the move that is running.
    pub(super) fn claim_or_join(saved: &Saved, request: &str) -> Option<Self> {
        let mut moving = MOVING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(joined) = moving.get_mut(&saved.dir) {
            if !joined.iter().any(|known| known == request) {
                joined.push(request.to_owned());
            }
            return None;
        }
        moving.insert(saved.dir.clone(), Vec::new());
        Some(Self(saved.dir.clone()))
    }

    /// Saves the record with the requests that joined. Under the lock, so a request either joins
    /// before this or reads what it saved.
    pub(super) fn save_ended(&self, saved: &Saved, record: &mut Move) -> Result<(), String> {
        let mut moving = MOVING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(joined) = moving.get_mut(&self.0) {
            record.requests.append(joined);
        }
        saved.save(record)
    }
}

impl Drop for Driving {
    fn drop(&mut self) {
        MOVING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}
