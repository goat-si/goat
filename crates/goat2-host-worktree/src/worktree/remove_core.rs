//! The host-free half of `remove_worktree` (C5-39): refusal reasons, the scratch folders of a
//! worktree, the branch checks (v1 `WorktreeInventoryService.ts` `remoteDefaultBranch`,
//! `branchBlocker` @ `916b5ccc1b2`) and the durable removal receipts. goat2-host-core's
//! `worktree/remove_host` runs the removal on a host and re-exports this module (PART_HOT_W4 Wave A).

use std::path::{Path, PathBuf};

use goat2_contracts::{InventoryNote, WorktreeRemoval};

use super::inventory_core::{WorktreeFacts, saved_by};
use crate::worktree::git::{Git, GitOptions};

/// Why a removal was refused (C5-39 reasons), or that its outcome is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveRefusal {
    RemoteBranchDeletionUnsupported,
    Busy(String),
    MainCheckout(String),
    ProjectFolder(String),
    UnsavedWork(String),
    InUse(String),
    NotAWorktree(String),
    Unavailable(String),
    /// The clientRequestId was used for another removal.
    Conflict(String),
    /// deleteBranch refused: it is (or may be) the repository's default branch, whatever the flags.
    DefaultBranch(String),
    /// A step after the folder was moved failed; never retried.
    Unknown(String),
    /// The Pool's main bot (GOAT2_POOL=1): the brain permit of the MCP call ran out before this
    /// step; nothing more was changed.
    BrainFenced(String),
    /// The live worktree checkout identity changed before or during removal (TOCTOU guard).
    WorktreeChanged(String),
}

impl RemoveRefusal {
    pub fn message(&self) -> &str {
        match self {
            Self::RemoteBranchDeletionUnsupported => {
                "remote worktree removal cannot delete branches"
            }
            Self::Busy(m)
            | Self::MainCheckout(m)
            | Self::ProjectFolder(m)
            | Self::UnsavedWork(m)
            | Self::InUse(m)
            | Self::NotAWorktree(m)
            | Self::Unavailable(m)
            | Self::Conflict(m)
            | Self::DefaultBranch(m)
            | Self::Unknown(m)
            | Self::BrainFenced(m)
            | Self::WorktreeChanged(m) => m,
        }
    }
}

/// Computes all scratch directory paths associated with `worktree_path`:
/// 1. The cache scratch directory (`~/.cache/goat2/scratch/<name>-<hash>`).
/// 2. The legacy `<data_dir>/scratch/<name>-<hash>` directory.
///
/// Deduplicates when both resolve to the same path.
pub fn worktree_scratch_dirs(
    home: Option<&Path>,
    data_dir: &Path,
    worktree_path: &Path,
) -> Vec<PathBuf> {
    let default_worktrees = data_dir.join("worktrees");
    let mut dirs = Vec::with_capacity(2);
    if let Ok(cache_scratch) = crate::worktree::directory::resolve_worktree_scratch_dir(
        home,
        &default_worktrees,
        worktree_path,
    ) {
        dirs.push(cache_scratch);
    }
    let legacy_scratch = crate::worktree::directory::scratch_dir(
        &crate::worktree::directory::scratch_root(&default_worktrees),
        worktree_path,
    );
    if !dirs.iter().any(|existing| existing == &legacy_scratch) {
        dirs.push(legacy_scratch);
    }
    dirs
}

pub fn note(text: String) -> InventoryNote {
    let mut t = text;
    while t.encode_utf16().count() > 1024 {
        t.pop();
    }
    InventoryNote(t)
}

/// One line of `git` output, or None.
pub async fn line(git: &Git, cwd: &Path, args: &[&str], secs: u64) -> Option<String> {
    line_with_env(git, cwd, args, Vec::new(), secs).await
}

/// One line of `git` output with extra environment variables (e.g. `GIT_INDEX_FILE`), or None.
pub async fn line_with_env(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    env: Vec<(String, String)>,
    secs: u64,
) -> Option<String> {
    let out = git
        .run(
            "worktree.remove",
            cwd,
            args,
            GitOptions {
                env,
                allow_non_zero_exit: true,
                timeout: Some(std::time::Duration::from_secs(secs)),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if !out.success() {
        return None;
    }
    crate::worktree::git::complete("worktree.remove", cwd, &out).ok()?;
    Some(out.stdout)
}

/// v1 `remoteDefaultBranch` (WorktreeInventoryService.ts:544-562): the recorded remote HEAD, or
/// the remote's own answer when none is recorded.
pub async fn remote_default_branch(git: &Git, repo: &Path, remote: &str) -> Option<String> {
    if let Some(recorded) = line(
        git,
        repo,
        &[
            "symbolic-ref",
            "--quiet",
            &format!("refs/remotes/{remote}/HEAD"),
        ],
        10,
    )
    .await
        && let Some(b) = recorded
            .trim()
            .strip_prefix(&format!("refs/remotes/{remote}/"))
        && !b.is_empty()
    {
        return Some(b.to_string());
    }
    // R4 P1-2: never run unguarded network `git ls-remote` on managed bare repositories; fail
    // closed when local `refs/remotes/<remote>/HEAD` is unavailable.
    if git.allows_explicit_bare_root(repo) {
        return None;
    }
    let listed = line(git, repo, &["ls-remote", "--symref", remote, "HEAD"], 15).await?;
    listed.lines().find_map(|l| {
        let rest = l.strip_prefix("ref: refs/heads/")?;
        let (name, tail) = rest.split_once('\t')?;
        (tail == "HEAD" && !name.is_empty()).then(|| name.to_string())
    })
}

/// v1 `branchBlocker` (WorktreeInventoryService.ts:565-605): why the branch must outlive its
/// worktree, or None when deleting it loses nothing. The default branch is refused whatever the
/// flags; when the remote cannot name its default, main/master and any branch the remote also has
/// are treated as possibly the default. Commits nothing else holds need deleteUnsavedBranch.
pub enum BranchRefusal {
    Default(String),
    Unsaved(String),
}

pub async fn branch_blocker(
    git: &Git,
    facts: &WorktreeFacts,
    delete_unsaved: bool,
) -> Option<BranchRefusal> {
    let branch = facts.entry.branch.as_deref()?;
    let repo = &facts.entry.repository;
    let remotes: Vec<String> = line(git, repo, &["remote"], 10)
        .await
        .map(|s| {
            s.lines()
                .map(str::to_string)
                .filter(|r| !r.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let remote = crate::worktree::create::primary_remote(&remotes);
    let default = match &remote {
        Some(r) => remote_default_branch(git, repo, r).await,
        None => None,
    };
    match default {
        Some(d) if d == branch => {
            return Some(BranchRefusal::Default(format!(
                "branch {branch} is the repository's default branch"
            )));
        }
        Some(_) => {}
        None => {
            if branch == "main" || branch == "master" {
                return Some(BranchRefusal::Default(format!(
                    "branch {branch} is the repository's default branch"
                )));
            }
            if let Some(r) = &remote {
                // R4 P1-2: never run unguarded network `git ls-remote` on managed bare repositories;
                // treat the branch as possibly default (fail closed).
                let on_remote = if git.allows_explicit_bare_root(repo) {
                    true
                } else {
                    // A remote that cannot be asked counts as having the branch (fail closed, v1).
                    match line(
                        git,
                        repo,
                        &["ls-remote", "--heads", r, &format!("refs/heads/{branch}")],
                        15,
                    )
                    .await
                    {
                        Some(out) => !out.trim().is_empty(),
                        None => true,
                    }
                };
                if on_remote {
                    return Some(BranchRefusal::Default(format!(
                        "branch {branch} may be the repository's default branch: {r} could not be asked for its default and has a branch of this name"
                    )));
                }
            }
        }
    }
    if saved_by(git, facts).await.is_none() && !delete_unsaved {
        return Some(BranchRefusal::Unsaved(format!(
            "branch {branch} holds commits on no remote or other branch. Pass deleteUnsavedBranch to delete it anyway"
        )));
    }
    None
}

/// One removal's durable answer by its clientRequestId (lane E P2 on 251d33ddf0d): a same-key retry
/// after a restart, or after the in-memory command cache let the key go, gets the original answer
/// (the folder is gone by then, so running again would say not_a_worktree). Kept in
/// `<data dir>/worktree-removals.json`, the newest 500 for 30 days, written whole and atomically;
/// like the C5-36 upload record. Only outcomes are kept: a refusal before the move passes and reruns.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub key: String,
    pub args: String,
    pub at_ms: i64,
    /// The answer, or the unknown outcome's text.
    pub removal: Option<WorktreeRemoval>,
    pub unknown: Option<String>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct ReceiptsFile {
    pub version: u32,
    pub receipts: Vec<Receipt>,
}

pub static RECEIPTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

// Bound memory independently of the number of request keys. Collisions only serialize unrelated
// removals; both local and peer callers take the same stripe before reading or writing receipts.
pub static REMOVAL_KEYS: std::sync::LazyLock<Vec<std::sync::Arc<tokio::sync::Mutex<()>>>> =
    std::sync::LazyLock::new(|| {
        (0..64)
            .map(|_| std::sync::Arc::new(tokio::sync::Mutex::new(())))
            .collect()
    });

pub fn removal_key_stripe(data_dir: &Path, key: &str) -> usize {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    data_dir.hash(&mut hash);
    key.hash(&mut hash);
    (hash.finish() % REMOVAL_KEYS.len() as u64) as usize
}
pub const RECEIPT_KEEP: usize = 500;
pub const RECEIPT_DAYS_MS: i64 = 30 * 86_400_000;

pub fn receipts_file(data_dir: &Path) -> PathBuf {
    data_dir.join("worktree-removals.json")
}

pub fn read_receipts(file: &Path) -> Result<Vec<Receipt>, String> {
    match std::fs::read(file) {
        Ok(bytes) => {
            let parsed: ReceiptsFile = serde_json::from_slice(&bytes)
                .map_err(|e| format!("cannot read the worktree removal receipts: {e}"))?;
            if parsed.version > 1 {
                return Err("the worktree removal receipts are from a newer GOAT".into());
            }
            Ok(parsed.receipts)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("cannot read the worktree removal receipts: {e}")),
    }
}

/// The receipt for `key`, if any. An unreadable file is an error, never "no receipt" (that would
/// run a removal again).
pub fn find_receipt(data_dir: &Path, key: &str) -> Result<Option<Receipt>, String> {
    let _g = RECEIPTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(read_receipts(&receipts_file(data_dir))?
        .into_iter()
        .find(|r| r.key == key))
}

pub fn record_receipt(data_dir: &Path, receipt: Receipt) -> Result<(), String> {
    let _g = RECEIPTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let file = receipts_file(data_dir);
    let mut receipts = read_receipts(&file)?;
    let cutoff = receipt.at_ms - RECEIPT_DAYS_MS;
    receipts.retain(|r| r.key != receipt.key && r.at_ms > cutoff);
    receipts.push(receipt);
    if receipts.len() > RECEIPT_KEEP {
        let extra = receipts.len() - RECEIPT_KEEP;
        receipts.drain(..extra);
    }
    write_receipts(data_dir, &file, receipts)
}

pub fn write_receipts(data_dir: &Path, file: &Path, receipts: Vec<Receipt>) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(&ReceiptsFile {
        version: 1,
        receipts,
    })
    .map_err(|e| e.to_string())?;
    let tmp = file.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())?;
    crate::worktree::snapshot::sync_dir_after_rename(data_dir);
    Ok(())
}

/// Drops `key`'s receipt (a refusal before the move: nothing happened). If this fails (only
/// logged), the pending receipt stays and a same-key retry answers unknown_outcome although nothing
/// moved: the safe side; the person retries with a new key (cc-03 P3).
pub fn forget_receipt(data_dir: &Path, key: &str) -> Result<(), String> {
    let _g = RECEIPTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let file = receipts_file(data_dir);
    let mut receipts = read_receipts(&file)?;
    let before = receipts.len();
    receipts.retain(|r| r.key != key);
    if receipts.len() == before {
        return Ok(());
    }
    write_receipts(data_dir, &file, receipts)
}
