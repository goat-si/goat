//! The hardened git runner of a pack handoff (profile lands in the next commit: the runners
//! below are the plain ones, so the security tests show what runs without it).

use std::path::Path;

use crate::worktree::git::{Git, GitCommandError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Source,
    Destination,
}

pub struct Hardened {
    pub run: Git,
    pub validate: Git,
}

pub async fn harden(git: &Git, _cwd: &Path, _side: Side) -> Result<Hardened, GitCommandError> {
    Ok(Hardened {
        run: git.plain(),
        validate: git.plain(),
    })
}
