//! Crash-recoverable handoff receipts. The caller serializes operations for each target.
use goat2_contracts::{ThreadWorkspace, WorktreeMcpHandoffResult, WorktreeMcpSetupScriptStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Phase {
    Planned,
    Prepared {
        source_seq: u64,
        source_created_at: Option<goat2_contracts::IsoDateTime>,
        workspace: ThreadWorkspace,
        started_from_origin: bool,
        bind_marker: String,
        managed_record_digest: String,
    },
    Bound {
        workspace: ThreadWorkspace,
        started_from_origin: bool,
    },
    SetupRunning {
        workspace: ThreadWorkspace,
        started_from_origin: bool,
    },
    SetupFinished {
        workspace: ThreadWorkspace,
        started_from_origin: bool,
        setup: WorktreeMcpSetupScriptStatus,
    },
    Finished {
        result: WorktreeMcpHandoffResult,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u32,
    fingerprint: String,
    marker: Option<String>,
    managed_record_digest: Option<String>,
    phase: Phase,
}

pub(crate) struct Receipt {
    path: PathBuf,
    stored: Stored,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl Receipt {
    /// The request key and frame are hashed; only the top-level transport reqId is excluded.
    pub(crate) fn load_or_reserve(
        data: &Path,
        key: &str,
        frame: &serde_json::Value,
    ) -> io::Result<Self> {
        let mut frame = frame.clone();
        frame
            .as_object_mut()
            .ok_or_else(|| invalid("handoff frame must be an object"))?
            .remove("reqId");
        let fingerprint = digest(&serde_json::to_vec(&frame).map_err(io::Error::other)?);
        let dir = data.join("worktrees").join("handoff-receipts");
        let path = dir.join(format!("{}.json", digest(key.as_bytes())));
        match fs::read(&path) {
            Ok(bytes) => {
                let stored: Stored = serde_json::from_slice(&bytes)
                    .map_err(|_| invalid("malformed handoff receipt"))?;
                if stored.version != 1 || !valid_digest(&stored.fingerprint) || !stored.valid() {
                    return Err(invalid("invalid handoff receipt"));
                }
                if stored.fingerprint != fingerprint {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "handoff key reused with different arguments",
                    ));
                }
                Ok(Self { path, stored })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let stored = Stored {
                    version: 1,
                    fingerprint,
                    marker: None,
                    managed_record_digest: None,
                    phase: Phase::Planned,
                };
                let receipt = Self { path, stored };
                receipt.persist()?;
                Ok(receipt)
            }
            Err(error) => Err(error),
        }
    }
    pub(crate) fn phase(&self) -> &Phase {
        &self.stored.phase
    }
    pub(crate) fn marker(&self) -> Option<&str> {
        self.stored.marker.as_deref()
    }
    pub(crate) fn managed_record_digest(&self) -> Option<&str> {
        self.stored.managed_record_digest.as_deref()
    }

    /// Only prepare, setup and finish are accepted here. Binding requires `bind`.
    pub(crate) fn transition(&mut self, next: Phase) -> io::Result<()> {
        let mut stored = self.stored.clone();
        let allowed = match (&stored.phase, &next) {
            (
                Phase::Planned,
                Phase::Prepared {
                    workspace,
                    bind_marker,
                    managed_record_digest,
                    ..
                },
            ) => {
                if !valid_digest(bind_marker)
                    || !valid_digest(managed_record_digest)
                    || !workspace_valid(workspace)
                {
                    false
                } else {
                    stored.marker = Some(bind_marker.clone());
                    stored.managed_record_digest = Some(managed_record_digest.clone());
                    true
                }
            }
            (
                Phase::Bound {
                    workspace: a,
                    started_from_origin: x,
                },
                Phase::SetupRunning {
                    workspace: b,
                    started_from_origin: y,
                },
            ) => a == b && x == y,
            (
                Phase::Bound {
                    workspace: a,
                    started_from_origin: x,
                }
                | Phase::SetupRunning {
                    workspace: a,
                    started_from_origin: x,
                },
                Phase::SetupFinished {
                    workspace: b,
                    started_from_origin: y,
                    ..
                },
            ) => a == b && x == y,
            (
                Phase::SetupFinished {
                    workspace,
                    started_from_origin,
                    setup,
                },
                Phase::Finished { result },
            ) => {
                result.worktree_path.as_str() == workspace.worktree_path.as_deref().unwrap_or("")
                    && result.branch.as_str() == workspace.branch.as_deref().unwrap_or("")
                    && result.base_ref.as_str() == workspace.base_ref.as_deref().unwrap_or("")
                    && result.started_from_origin == *started_from_origin
                    && result.setup_script == *setup
                    && result.note == workspace.note
                    && result.repository == workspace.repository
                    && result.same_repository == workspace.same_repository
                    && result.outside_managed_root == Some(!workspace.managed)
            }
            _ => false,
        };
        if !allowed {
            return Err(invalid("invalid handoff receipt transition"));
        }
        stored.phase = next;
        self.save(stored)
    }
    /// Call only after observing this exact marker in the persisted binding event.
    pub(crate) fn bind(&mut self, marker: &str) -> io::Result<()> {
        let Phase::Prepared {
            workspace,
            started_from_origin,
            bind_marker,
            ..
        } = &self.stored.phase
        else {
            return Err(invalid("handoff is not prepared"));
        };
        if marker != bind_marker {
            return Err(invalid("handoff binding marker mismatch"));
        }
        let mut stored = self.stored.clone();
        stored.phase = Phase::Bound {
            workspace: workspace.clone(),
            started_from_origin: *started_from_origin,
        };
        self.save(stored)
    }
    fn save(&mut self, stored: Stored) -> io::Result<()> {
        let previous = std::mem::replace(&mut self.stored, stored);
        if let Err(error) = self.persist() {
            self.stored = previous;
            return Err(error);
        }
        Ok(())
    }
    fn persist(&self) -> io::Result<()> {
        let dir = self
            .path
            .parent()
            .ok_or_else(|| invalid("missing receipt directory"))?;
        fs::create_dir_all(dir)?;
        // Persist newly created directory entries before acknowledging a receipt.
        #[cfg(unix)]
        {
            let worktrees = dir
                .parent()
                .ok_or_else(|| invalid("missing worktrees directory"))?;
            fs::File::open(worktrees)?.sync_all()?;
            let data = worktrees
                .parent()
                .ok_or_else(|| invalid("missing data directory"))?;
            fs::File::open(data)?.sync_all()?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        let temp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp)?;
            file.write_all(&serde_json::to_vec(&self.stored).map_err(io::Error::other)?)?;
            file.sync_all()?;
            fs::rename(&temp, &self.path)?;
            // Windows cannot open a directory through File::open for fsync.
            #[cfg(unix)]
            fs::File::open(dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }
}
fn workspace_valid(w: &ThreadWorkspace) -> bool {
    !w.root.is_empty()
        && w.worktree_path.as_deref().is_some_and(|s| !s.is_empty())
        && w.branch.as_deref().is_some_and(|s| !s.is_empty())
        && w.base_ref.as_deref().is_some_and(|s| !s.is_empty())
}
impl Stored {
    fn valid(&self) -> bool {
        let evidence = self.marker.as_deref().is_some_and(valid_digest)
            && self
                .managed_record_digest
                .as_deref()
                .is_some_and(valid_digest);
        match &self.phase {
            Phase::Planned => self.marker.is_none() && self.managed_record_digest.is_none(),
            Phase::Prepared {
                workspace,
                bind_marker,
                managed_record_digest,
                ..
            } => {
                evidence
                    && workspace_valid(workspace)
                    && self.marker.as_ref() == Some(bind_marker)
                    && self.managed_record_digest.as_ref() == Some(managed_record_digest)
            }
            Phase::Bound { workspace, .. }
            | Phase::SetupRunning { workspace, .. }
            | Phase::SetupFinished { workspace, .. } => evidence && workspace_valid(workspace),
            Phase::Finished { .. } => evidence,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn reopen_and_conflicting_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let frame = json!({"reqId":"one", "prompt":"private"});
        let receipt = Receipt::load_or_reserve(dir.path(), "key", &frame).unwrap();
        assert!(matches!(receipt.phase(), Phase::Planned));
        let reopened = Receipt::load_or_reserve(
            dir.path(),
            "key",
            &json!({"reqId":"two", "prompt":"private"}),
        )
        .unwrap();
        assert!(matches!(reopened.phase(), Phase::Planned));
        assert_eq!(
            Receipt::load_or_reserve(dir.path(), "key", &json!({"prompt":"different"}))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(
            !fs::read_to_string(&receipt.path)
                .unwrap()
                .contains("private")
        );
        fs::write(&receipt.path, b"broken").unwrap();
        assert_eq!(
            Receipt::load_or_reserve(dir.path(), "key", &frame)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    #[test]
    fn binding_marker_and_state_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let frame = json!({"prompt":"secret"});
        let mut r = Receipt::load_or_reserve(dir.path(), "key", &frame).unwrap();
        let workspace: ThreadWorkspace = serde_json::from_value(json!({"mode":"worktree","root":"/repo","worktreePath":"/tree","branch":"feature","baseRef":"main","managed":true,"preparation":null})).unwrap();
        let marker = digest(b"marker");
        let evidence = digest(b"record");
        r.transition(Phase::Prepared {
            source_seq: 1,
            source_created_at: None,
            workspace: workspace.clone(),
            started_from_origin: true,
            bind_marker: marker.clone(),
            managed_record_digest: evidence.clone(),
        })
        .unwrap();
        let mut r = Receipt::load_or_reserve(dir.path(), "key", &frame).unwrap();
        assert!(r.bind(&digest(b"wrong")).is_err());
        r.bind(&marker).unwrap();
        assert_eq!(r.managed_record_digest(), Some(evidence.as_str()));
        assert!(
            r.transition(Phase::SetupRunning {
                workspace: {
                    let mut w = workspace.clone();
                    w.root = "/other".into();
                    w
                },
                started_from_origin: true
            })
            .is_err()
        );
        r.transition(Phase::SetupRunning {
            workspace,
            started_from_origin: true,
        })
        .unwrap();
        assert!(matches!(
            Receipt::load_or_reserve(dir.path(), "key", &frame)
                .unwrap()
                .phase(),
            Phase::SetupRunning { .. }
        ));
    }
}
