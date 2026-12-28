//! The folders above the session's whose `.claude/skills` Claude Code reads too.

use std::fs;
use std::path::{Path, PathBuf};

use super::{DiscoveryOptions, lexical, repo_root};

const MAX_LEVELS: usize = 8;

/// The parents of `cwd` up to its repository root, nearest first. None outside a repository, where a
/// parent can belong to somebody else, and none without the host's word that each one is trusted. The
/// home folder and everything above it are left out: its skills are the person's, not a project's.
pub(super) fn folders(o: &DiscoveryOptions, cwd: &Path) -> Vec<PathBuf> {
    let (Some(trust), Some(root)) = (&o.workspace_trust, repo_root(cwd)) else {
        return Vec::new();
    };
    let cwd = lexical(cwd);
    if cwd == root {
        return Vec::new();
    }
    let home = lexical(&o.home);
    let real_home = fs::canonicalize(&home).ok();
    let is_home = |folder: &Path| {
        folder == home || (real_home.is_some() && fs::canonicalize(folder).ok() == real_home)
    };
    // From the home folder itself, every parent is above it.
    if is_home(&cwd) {
        return Vec::new();
    }
    let mut folders = Vec::new();
    for folder in cwd.ancestors().skip(1).take(MAX_LEVELS) {
        if is_home(folder) || !trust.is_trusted(folder) {
            break;
        }
        folders.push(folder.to_path_buf());
        if folder == root {
            break;
        }
    }
    folders
}
