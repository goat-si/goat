//! The `RestorePending` marker (v1 `restorePending.ts`).

use super::*;
use crate::worktree::git_link_file;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PendingRestoredFrom {
    Snapshot,
    Branch,
    RemoteBranch,
    Base,
}

impl From<PendingRestoredFrom> for WorkspaceRestoredFrom {
    fn from(value: PendingRestoredFrom) -> Self {
        match value {
            PendingRestoredFrom::Snapshot => Self::Snapshot,
            PendingRestoredFrom::Branch => Self::Branch,
            PendingRestoredFrom::RemoteBranch => Self::RemoteBranch,
            PendingRestoredFrom::Base => Self::Base,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePendingState {
    pub restored_from: PendingRestoredFrom,
    pub head_sha: String,
    pub snapshot_sha: Option<String>,
    pub snapshot_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<bool>,
}

pub fn marker_filename(worktree_path: &Path) -> String {
    let canonical = canonical_or_normalized(worktree_path);
    let mut key = canonical.to_string_lossy().into_owned();
    if !cfg!(target_os = "linux") {
        key = key.to_lowercase();
    }
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{hex}.json")
}

pub fn canonical_or_normalized(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(real) => real,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => canonical_or_normalized(parent).join(name),
            _ => normalize(path),
        },
    }
}

pub fn sidecar_marker(data_dir: &Path, worktree_path: &Path) -> PathBuf {
    data_dir
        .join("worktree-restore-pending")
        .join(marker_filename(worktree_path))
}

/// The folder a `.git` file names, as written there.
fn dotgit_target(worktree_path: &Path) -> Option<PathBuf> {
    let pointer = git_link_file::read(&worktree_path.join(".git")).ok()?;
    let rest = pointer.strip_prefix("gitdir:")?.trim();
    (!rest.is_empty()).then(|| worktree_path.join(rest))
}

pub fn worktree_admin_from_dotgit(worktree_path: &Path) -> Option<PathBuf> {
    dotgit_target(worktree_path).map(|target| normalize(&target))
}

pub fn legacy_marker(worktree_path: &Path) -> Option<PathBuf> {
    worktree_admin_from_dotgit(worktree_path).map(|admin| admin.join(MARKER_FILENAME))
}

/// The git folder a linked worktree, a submodule or a separate git dir shares, read from the files
/// that name it (`.git`, then `commondir` when there is one). `None` when they name no repository.
fn common_dir_from_files(root: &Path) -> Option<PathBuf> {
    let admin = dotgit_target(root)?;
    let common = match git_link_file::read(&admin.join("commondir")) {
        Ok(text) => admin.join(text.trim()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => admin,
        Err(_) => return None,
    };
    let common = std::fs::canonicalize(common).ok()?;
    (common.join("HEAD").is_file() && common.join("objects").is_dir())
        .then(|| crate::worktree::verbatim::plain_path(&common).into_owned())
}

pub async fn common_git_dir(
    git: &Git,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(root) = project_root {
        let standard = root.join(".git");
        if standard.is_dir() {
            return Some(standard);
        }
        // A thread's workspace status asks this on every change: no git for a folder the files name.
        if let Some(common) = common_dir_from_files(root) {
            return Some(common);
        }
        if let Ok(out) = git_text(
            git,
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            QUICK_TIMEOUT,
        )
        .await
            && !out.is_empty()
        {
            return Some(normalize(&root.join(out)));
        }
    }
    let admin = worktree_admin_from_dotgit(worktree_path)?;
    let commondir = git_link_file::read(&admin.join("commondir")).ok()?;
    let trimmed = commondir.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(normalize(&admin.join(trimmed)))
}

pub async fn shared_marker(
    git: &Git,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Option<PathBuf> {
    let common = common_git_dir(git, worktree_path, project_root).await?;
    Some(
        common
            .join(MARKER_FILENAME)
            .join(marker_filename(worktree_path)),
    )
}

pub async fn find_pending_marker(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Option<PathBuf> {
    let linked = worktree_path.join(".git").exists();
    if (linked || project_root.is_some())
        && let Some(shared) = shared_marker(git, worktree_path, project_root).await
        && shared.exists()
    {
        return Some(shared);
    }
    let sidecar = sidecar_marker(data_dir, worktree_path);
    if sidecar.exists() {
        return Some(sidecar);
    }
    if linked
        && let Some(legacy) = legacy_marker(worktree_path)
        && legacy.exists()
    {
        return Some(legacy);
    }
    None
}

pub async fn pending_marked(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> bool {
    find_pending_marker(git, data_dir, worktree_path, project_root)
        .await
        .is_some()
}

pub async fn read_pending_strict(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Result<Option<RestorePendingState>, String> {
    let Some(marker) = find_pending_marker(git, data_dir, worktree_path, project_root).await else {
        return Ok(None);
    };
    let bytes = match std::fs::read(&marker) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("could not read restore marker: {e}")),
    };
    let state = serde_json::from_slice::<RestorePendingState>(&bytes)
        .map_err(|e| format!("could not decode restore marker: {e}"))?;
    if !is_valid_oid(&state.head_sha)
        || state
            .snapshot_sha
            .as_deref()
            .is_some_and(|sha| !is_valid_oid(sha))
    {
        return Err("restore marker contains an invalid git object id".into());
    }
    Ok(Some(state))
}

pub async fn write_pending(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
    state: &RestorePendingState,
) -> Result<(), String> {
    let marker = match shared_marker(git, worktree_path, project_root).await {
        Some(p) => p,
        None => {
            legacy_marker(worktree_path).unwrap_or_else(|| sidecar_marker(data_dir, worktree_path))
        }
    };
    let dir = marker.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("could not create restore marker directory: {e}"))?;
    let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(
        ".goat-restore-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    if let Err(e) = std::fs::rename(&tmp, &marker) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    sync_dir_after_rename(dir);
    Ok(())
}

pub async fn clear_pending(
    git: &Git,
    data_dir: &Path,
    worktree_path: &Path,
    project_root: Option<&Path>,
) -> Result<(), String> {
    let mut targets = vec![sidecar_marker(data_dir, worktree_path)];
    if let Some(shared) = shared_marker(git, worktree_path, project_root).await {
        targets.push(shared);
    }
    if let Some(legacy) = legacy_marker(worktree_path) {
        targets.push(legacy);
    }
    for target in targets {
        match std::fs::remove_file(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("could not clear restore marker: {e}")),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "marker_tests.rs"]
mod tests;
