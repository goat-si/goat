//! Paths for a board anchored to an owner thread.

use std::path::{Component, Path, PathBuf};

use goat2_contracts::{BoardId, ThreadId};

use crate::error::{BoardError, BoardResult};

/// Locations of the files belonging to one board.
#[derive(Debug, Clone)]
pub struct BoardLayout {
    pub dir: PathBuf,
    pub journal: PathBuf,
    pub snapshot: PathBuf,
    pub plan: PathBuf,
    pub lock: PathBuf,
    pub stall_monitor: PathBuf,
}

impl BoardLayout {
    /// Form paths without touching the filesystem.
    pub fn for_owner(root: &Path, owner: &ThreadId) -> BoardResult<Self> {
        let id = owner.as_str();
        let mut components = Path::new(id).components();
        if id.is_empty()
            || id.contains('/')
            || id.contains('\\')
            || id.contains("..")
            || !matches!(components.next(), Some(Component::Normal(_)))
            || components.next().is_some()
        {
            return Err(BoardError::InvalidInput("invalid owner thread id".into()));
        }
        let dir = root.join(id).join("board");
        Ok(Self {
            journal: dir.join("board.jsonl"),
            snapshot: dir.join("state.json"),
            plan: dir.join("plan.json"),
            lock: dir.join(".lock"),
            stall_monitor: dir.join("stall-monitor.json"),
            dir,
        })
    }

    pub fn for_board(root: &Path, board: &BoardId) -> BoardResult<Self> {
        let owner = board
            .owner_thread_id()
            .ok_or_else(|| BoardError::InvalidInput("invalid board id".into()))?;
        Self::for_owner(root, &owner)
    }
}
