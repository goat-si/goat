//! Worktree snapshots: a removed worktree's saved state (HEAD, index and every uncommitted or
//! untracked non-ignored file) under `refs/goat/snapshots/<thread>/<time>-<id>`, and the ledger
//! of those refs.
//!
//! Lifted from v1 at `916b5ccc1b2`: `apps/server/src/worktreeSnapshots/captureSnapshot.ts`
//! (`program` :28-170, `verifySnapshot` :172-205), `hiddenTrackedChange.ts` (:17-92) and
//! `WorktreeSnapshotStoreLive.ts` (`capture` :67-126, `latestForThread` :127-141,
//! `markRestored`, `deleteForThread`, `expire` :149-157). v1 kept the ledger in SQLite
//! (migration 144); GOAT 2 keeps it in `<data dir>/worktree-snapshots.json`, written whole and
//! atomically (one row per removed worktree for 30 days, so it stays small).
//!
//! Ignored files (`.env`, build output) are never captured: `git add -A` honours `.gitignore`,
//! as in v1, so a snapshot ref cannot carry a credential file that git ignores.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde::{Deserialize, Serialize};

use super::git::{Git, GitOptions, complete};

/// v1 `maxOutputBytes: 16 * 1024 * 1024`.
const SNAPSHOT_STDOUT_CAP: usize = 16 << 20;
/// v1: one changed file over 100 MB, or 256 MB in total, is refused.
const MAX_FILE_BYTES: u64 = 100 << 20;
const MAX_TOTAL_BYTES: u64 = 256 << 20;
const DAY_MS: i64 = 86_400_000;
/// The ledger format this build writes and reads; a higher version is refused, never rewritten.
const LEDGER_VERSION: u32 = 1;

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "GOAT"),
    ("GIT_AUTHOR_EMAIL", "goat@localhost"),
    ("GIT_COMMITTER_NAME", "GOAT"),
    ("GIT_COMMITTER_EMAIL", "goat@localhost"),
];

/// v1 `WorktreeSnapshotError`: `detail` is shown as the reason cleanup kept the worktree.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct SnapshotError {
    pub worktree_path: PathBuf,
    pub detail: String,
}

/// v1 `CapturedWorktreeSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub head_sha: String,
    pub index_sha: String,
    pub snapshot_sha: String,
    pub tree_sha: String,
    pub index_tree_sha: String,
}

struct Run<'a> {
    git: &'a Git,
    cwd: &'a Path,
}

impl Run<'_> {
    fn fail(&self, detail: impl Into<String>) -> SnapshotError {
        SnapshotError {
            worktree_path: self.cwd.to_path_buf(),
            detail: detail.into(),
        }
    }

    async fn git(
        &self,
        args: &[&str],
        env: &[(String, String)],
        stdin: Option<String>,
    ) -> Result<String, SnapshotError> {
        let out = self
            .git
            .run(
                "worktree.snapshot",
                self.cwd,
                args,
                GitOptions {
                    env: env.to_vec(),
                    stdin,
                    max_stdout: Some(SNAPSHOT_STDOUT_CAP),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| self.capture_failed(&e.detail))?;
        if out.stdout_truncated {
            return Err(self.fail("Git output exceeded snapshot inspection limit"));
        }
        complete("worktree.snapshot", self.cwd, &out)
            .map_err(|e| self.capture_failed(&e.detail))?;
        Ok(out.stdout)
    }

    /// v1 maps every unexpected git failure to the fixed "snapshot capture failed" (it becomes
    /// the reason cleanup kept the worktree); the command and git's text go to the log only.
    fn capture_failed(&self, detail: &str) -> SnapshotError {
        tracing::warn!(worktree = %self.cwd.display(), detail, "worktree snapshot git call failed");
        self.fail("snapshot capture failed")
    }

    async fn plain(&self, args: &[&str]) -> Result<String, SnapshotError> {
        self.git(args, &[], None).await
    }
}

fn identity(extra: Option<(&str, &Path)>) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = IDENTITY
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    if let Some((k, v)) = extra {
        env.push((k.to_string(), v.to_string_lossy().into_owned()));
    }
    env
}

/// Copies the index keeping its modification time. Git re-reads a file whose mtime is not older
/// than the index's own (its racy-entry rule); a copy with a fresh mtime would make git trust the
/// stat of a same-size file edited in the same clock tick as its entry, and `git add -A` would
/// keep the old content while `git status` (on the real index) shows the edit. v1's
/// `fs.copyFile` has that gap (review on 686327b07bb).
fn copy_index(source: &Path, target: &Path) -> std::io::Result<()> {
    // Read first: an index rewritten meanwhile then only gets an older mtime, so git re-reads more.
    let modified = std::fs::metadata(source)?.modified()?;
    std::fs::copy(source, target)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(target)?
        .set_modified(modified)
}

/// A private folder for the temporary index, removed on drop (v1 `makeTempDirectoryScoped`).
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("goat-snapshot-{}", uuid::Uuid::new_v4().simple()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Flagged {
    mode: String,
    id: String,
    file: String,
}

async fn hash_paths(
    run: &Run<'_>,
    entries: &[&Flagged],
    no_filters: bool,
) -> Result<Vec<String>, SnapshotError> {
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["hash-object"];
    if no_filters {
        args.push("--no-filters");
    }
    args.push("--stdin-paths");
    let stdin: String = entries.iter().map(|e| format!("{}\n", e.file)).collect();
    Ok(run
        .git(&args, &[], Some(stdin))
        .await?
        .split('\n')
        .map(str::to_string)
        .collect())
}

/// v1 `hiddenTrackedChange`: the first assume-unchanged or skip-worktree file whose content on
/// disk differs from the index. Git status and the snapshot's own `git add` skip these, so such
/// an edit would be lost. A file missing on disk is no edit; a name git cannot round-trip counts.
async fn hidden_tracked_change(run: &Run<'_>) -> Result<Option<String>, SnapshotError> {
    let listing = run.plain(&["ls-files", "-s", "-v", "-z"]).await?;
    let mut flagged = Vec::new();
    for record in listing.split('\0').filter(|r| !r.is_empty()) {
        // "<tag> <mode> <id> <stage>\t<file>"
        let Some((head, file)) = record.split_once('\t') else {
            continue;
        };
        let parts: Vec<&str> = head.split(' ').collect();
        if parts.len() != 4 {
            continue;
        }
        let tag = parts[0];
        let hidden = tag == "S" || (tag.len() == 1 && tag.chars().all(|c| c.is_ascii_lowercase()));
        if hidden && parts[1] != "160000" {
            flagged.push(Flagged {
                mode: parts[1].to_string(),
                id: parts[2].to_string(),
                file: file.to_string(),
            });
        }
    }
    if let Some(bad) = flagged.iter().find(|f| f.file.contains('\u{FFFD}')) {
        return Ok(Some(bad.file.clone()));
    }
    let mut files = Vec::new();
    let mut link_files = Vec::new();
    for entry in &flagged {
        let target = run.cwd.join(&entry.file);
        let meta = match std::fs::symlink_metadata(&target) {
            Ok(m) => m,
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    || e.kind() == std::io::ErrorKind::NotADirectory =>
            {
                continue;
            }
            Err(_) => return Err(run.fail("cannot inspect a file hidden from git status")),
        };
        if entry.file.contains('\n') {
            return Ok(Some(entry.file.clone()));
        }
        if meta.is_file() {
            if entry.mode == "120000" {
                link_files.push(entry);
            } else {
                files.push(entry);
            }
        } else if !meta.file_type().is_symlink() || entry.mode != "120000" {
            return Ok(Some(entry.file.clone()));
        } else {
            let link = std::fs::read_link(&target)
                .map_err(|_| run.fail("cannot read a link hidden from git status"))?;
            // Hashing a link's path would hash the file it points to.
            let id = run
                .git(
                    &["hash-object", "--stdin"],
                    &[],
                    Some(link.to_string_lossy().into_owned()),
                )
                .await?;
            if id.trim() != entry.id {
                return Ok(Some(entry.file.clone()));
            }
        }
    }
    let file_ids = hash_paths(run, &files, false).await?;
    let link_ids = hash_paths(run, &link_files, true).await?;
    let differs = |entries: &[&Flagged], ids: &[String]| {
        entries
            .iter()
            .enumerate()
            .find(|(i, e)| ids.get(*i).map(String::as_str) != Some(e.id.as_str()))
            .map(|(_, e)| e.file.clone())
    };
    Ok(differs(&files, &file_ids).or_else(|| differs(&link_files, &link_ids)))
}

fn gitlinks(listing: &str) -> Vec<String> {
    listing
        .split('\0')
        .filter(|e| e.starts_with("160000 "))
        .filter_map(|e| e.split_once('\t').map(|(_, p)| p.to_string()))
        .collect()
}

/// v1 `program`: captures the worktree at `cwd` as two commits (index, then working tree) on
/// top of HEAD. Refuses (as v1) a git operation in progress, per-worktree refs, unmerged or
/// intent-to-add entries, hidden tracked edits, changed files over the size limits and nested
/// repositories that are not registered submodules.
pub async fn capture(git: &Git, cwd: &Path) -> Result<Captured, SnapshotError> {
    let run = Run { git, cwd };
    let git_dir = PathBuf::from(
        run.plain(&["rev-parse", "--absolute-git-dir"])
            .await?
            .trim(),
    );
    for name in [
        "MERGE_HEAD",
        "rebase-merge",
        "rebase-apply",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
    ] {
        if git_dir.join(name).exists() {
            return Err(run.fail(format!("Git operation in progress: {name}")));
        }
    }
    if !run
        .plain(&[
            "for-each-ref",
            "--format=%(refname)",
            "refs/worktree",
            "refs/bisect",
        ])
        .await?
        .trim()
        .is_empty()
    {
        return Err(run.fail("per-worktree refs exist"));
    }
    if !run.plain(&["ls-files", "-u", "-z"]).await?.is_empty() {
        return Err(run.fail("unmerged entries exist"));
    }
    if let Some(hidden) = hidden_tracked_change(&run).await? {
        return Err(run.fail(format!(
            "has uncommitted changes hidden from git status ({hidden})"
        )));
    }
    let debug = run.plain(&["ls-files", "--debug", "-z"]).await?;
    let intent_to_add = debug.split("flags: ").skip(1).any(|rest| {
        let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        u32::from_str_radix(&hex, 16).is_ok_and(|f| f & 0x2000_0000 != 0)
    });
    if intent_to_add {
        return Err(run.fail("intent-to-add entry exists"));
    }
    let mut names: Vec<String> = Vec::new();
    for listing in [
        run.plain(&["diff", "--name-only", "-z", "HEAD", "--"])
            .await?,
        run.plain(&["ls-files", "--others", "--exclude-standard", "-z"])
            .await?,
    ] {
        names.extend(
            listing
                .split('\0')
                .filter(|n| !n.is_empty())
                .map(str::to_string),
        );
    }
    names.sort();
    names.dedup();
    let mut total = 0u64;
    for name in &names {
        let size = match std::fs::symlink_metadata(cwd.join(name)) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(run.fail("cannot inspect changed file")),
        };
        total += size;
        if size > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
            return Err(run.fail("changed files exceed snapshot size limit"));
        }
    }
    let head_sha = run
        .plain(&["rev-parse", "--verify", "HEAD^{commit}"])
        .await?
        .trim()
        .to_string();
    let index_tree_sha = run.plain(&["write-tree"]).await?.trim().to_string();
    let index_sha = run
        .git(
            &[
                "commit-tree",
                &index_tree_sha,
                "-p",
                &head_sha,
                "-m",
                "goat index snapshot",
            ],
            &identity(None),
            None,
        )
        .await?
        .trim()
        .to_string();
    let index_path = run.plain(&["rev-parse", "--git-path", "index"]).await?;
    let index_path = cwd.join(index_path.trim());
    let tmp = TempDir::new().map_err(|_| run.fail("snapshot capture failed"))?;
    let temp_index = tmp.0.join("index");
    copy_index(&index_path, &temp_index).map_err(|_| run.fail("snapshot capture failed"))?;
    let env = identity(Some(("GIT_INDEX_FILE", &temp_index)));
    // A sparse checkout's tracked files outside its patterns are left out by a plain add.
    let sparse = run
        .plain(&[
            "config",
            "--type=bool",
            "--default=false",
            "core.sparseCheckout",
        ])
        .await?
        .trim()
        .starts_with("true");
    let mut add = vec!["add", "-A"];
    if sparse {
        add.push("--sparse");
    }
    add.push("--");
    run.git(&add, &env, None).await?;
    // A nested repository is only a gitlink here: its files and history would be lost.
    let links = gitlinks(&run.git(&["ls-files", "-s", "-z"], &env, None).await?);
    if !links.is_empty() {
        let indexed = gitlinks(&run.plain(&["ls-files", "-s", "-z"]).await?);
        let registered: Vec<String> = if cwd.join(".gitmodules").exists() {
            run.git(
                &[
                    "config",
                    "-z",
                    "-f",
                    ".gitmodules",
                    "--get-regexp",
                    "^submodule\\..*\\.path$",
                ],
                &[],
                None,
            )
            .await
            .unwrap_or_default()
            .split('\0')
            .filter(|e| !e.is_empty())
            .filter_map(|e| e.split_once('\n').map(|(_, p)| p.to_string()))
            .collect()
        } else {
            Vec::new()
        };
        for link in &links {
            if !(indexed.contains(link) && registered.contains(link))
                && cwd.join(link).join(".git").exists()
            {
                return Err(run.fail(format!("contains a nested Git repository ({link})")));
            }
        }
    }
    let tree_sha = run
        .git(&["write-tree"], &env, None)
        .await?
        .trim()
        .to_string();
    let snapshot_sha = run
        .git(
            &[
                "commit-tree",
                &tree_sha,
                "-p",
                &head_sha,
                "-p",
                &index_sha,
                "-m",
                "goat worktree snapshot",
            ],
            &identity(None),
            None,
        )
        .await?
        .trim()
        .to_string();
    Ok(Captured {
        head_sha,
        index_sha,
        snapshot_sha,
        tree_sha,
        index_tree_sha,
    })
}

/// v1 `verifySnapshot`: the ref still names the captured commit and tree, and a fresh capture
/// of the worktree gives the same HEAD, index tree and working tree. Anything else is "changed
/// while cleaning up".
pub async fn verify(
    git: &Git,
    cwd: &Path,
    snapshot_ref: &str,
    captured: &Captured,
) -> Result<(), SnapshotError> {
    let run = Run { git, cwd };
    let changed = || run.fail("changed while cleaning up");
    let commit = run
        .plain(&[
            "rev-parse",
            "--verify",
            &format!("{snapshot_ref}^{{commit}}"),
        ])
        .await
        .map_err(|_| changed())?;
    let tree = run
        .plain(&["rev-parse", "--verify", &format!("{snapshot_ref}^{{tree}}")])
        .await
        .map_err(|_| changed())?;
    let current = capture(git, cwd).await.map_err(|_| changed())?;
    if commit.trim() != captured.snapshot_sha
        || tree.trim() != captured.tree_sha
        || current.tree_sha != captured.tree_sha
        || current.index_tree_sha != captured.index_tree_sha
        || current.head_sha != captured.head_sha
    {
        return Err(changed());
    }
    Ok(())
}

/// A ledger row (v1 table `worktree_snapshots`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotRow {
    pub thread_id: String,
    pub project_id: Option<String>,
    pub workspace_root: PathBuf,
    pub worktree_path: PathBuf,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub head_sha: String,
    pub snapshot_ref: String,
    pub snapshot_sha: String,
    pub reason: String,
    /// Unix milliseconds.
    pub created_at: i64,
    #[serde(default)]
    pub restored_at: Option<i64>,
    /// Uncompressed Git object bytes reachable from the snapshot but not its original HEAD.
    /// These objects can be shared; this is not the space recoverable by deleting the ref.
    #[serde(default)]
    pub accounted_object_bytes: Option<u64>,
}

/// v1 `WorktreeSnapshotCaptureInput`.
#[derive(Debug, Clone)]
pub struct CaptureInput {
    pub thread_id: String,
    pub project_id: Option<String>,
    pub workspace_root: PathBuf,
    pub worktree_path: PathBuf,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub reason: String,
}

#[derive(Default, Serialize, Deserialize)]
struct LedgerFile {
    version: u32,
    snapshots: Vec<SnapshotRow>,
}

/// v1 `WorktreeSnapshotStore` over a JSON ledger.
pub struct SnapshotStore {
    file: PathBuf,
    lock: Arc<Mutex<Vec<SnapshotRow>>>,
}

/// Pins an exact row while its ref transaction is in progress. Dropping a cancelled removal
/// releases the pin; all ledger mutations in this store respect it.
struct RemovalReservation {
    lock: Arc<Mutex<Vec<SnapshotRow>>>,
    row: SnapshotRow,
}

// Host components may independently open the same data home. Share its ledger lock and pins
// across handles in this process, including before the last data-home directory exists.
fn ledger_lock(data_dir: &Path) -> Arc<Mutex<Vec<SnapshotRow>>> {
    static LOCKS: OnceLock<
        Mutex<std::collections::HashMap<PathBuf, Weak<Mutex<Vec<SnapshotRow>>>>>,
    > = OnceLock::new();
    let absolute = if data_dir.is_absolute() {
        data_dir.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(data_dir)
    };
    let mut ancestor = absolute.as_path();
    let mut missing = Vec::new();
    let key = loop {
        if let Ok(mut canonical) = ancestor.canonicalize() {
            for component in missing.iter().rev() {
                canonical.push(component);
            }
            break canonical;
        }
        let Some(name) = ancestor.file_name() else {
            break absolute.clone();
        };
        missing.push(name.to_os_string());
        let Some(parent) = ancestor.parent() else {
            break absolute.clone();
        };
        ancestor = parent;
    };
    let mut locks = LOCKS
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap();
    locks.retain(|_, lock| lock.strong_count() != 0);
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(Vec::new()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

fn valid_identity(snapshot_ref: &str, snapshot_sha: &str) -> bool {
    snapshot_ref.starts_with("refs/goat/snapshots/")
        && !snapshot_ref
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        && (snapshot_sha.len() == 40 || snapshot_sha.len() == 64)
        && snapshot_sha.bytes().all(|b| b.is_ascii_hexdigit())
        && !snapshot_sha.bytes().all(|b| b == b'0')
}

impl Drop for RemovalReservation {
    fn drop(&mut self) {
        let mut pins = self.lock.lock().unwrap();
        if let Some(index) = pins.iter().position(|r| r == &self.row) {
            pins.remove(index);
        }
    }
}

/// The row's ref no longer exists in its repository (deleted outside GOAT), so its
/// row can go too. Any other answer keeps the row.
async fn ref_is_gone(git: &Git, row: &SnapshotRow) -> bool {
    // A missing repository (an unmounted volume, say) keeps its row, as v1: the ref may come back.
    match git
        .run(
            "worktree.snapshot",
            &row.workspace_root,
            &["rev-parse", "--verify", "--quiet", &row.snapshot_ref],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        // --quiet: exit 1 and no output means no such ref.
        Ok(out) => out.exit_code == Some(1) && out.stdout.trim().is_empty(),
        Err(_) => false,
    }
}

/// v1 ref name: `refs/goat/snapshots/<thread segment>/<yyyymmddThhmmssZ>-<6 hex>`.
fn ref_name(thread_id: &str, now_ms: i64) -> String {
    let segment: String = thread_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let segment = if segment.is_empty() {
        "thread".to_string()
    } else {
        segment
    };
    let date = chrono::DateTime::from_timestamp_millis(now_ms)
        .unwrap_or_default()
        .format("%Y%m%dT%H%M%SZ");
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
    format!("refs/goat/snapshots/{segment}/{date}-{suffix}")
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

// This runs only at capture, never during a storage scan. Both output and runtime are bounded;
// an incomplete walk or object lookup is represented as unknown.
async fn accounted_bytes(git: &Git, cwd: &Path, captured: &Captured) -> Option<u64> {
    use std::time::Duration;
    const CAP: usize = 2 << 20;
    let exclude = format!("^{}", captured.head_sha);
    let out = git
        .run(
            "worktree.snapshot",
            cwd,
            &[
                "rev-list",
                "--objects",
                "--no-object-names",
                &captured.snapshot_sha,
                &exclude,
            ],
            GitOptions {
                timeout: Some(Duration::from_secs(5)),
                max_stdout: Some(CAP),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if out.stdout_truncated {
        return None;
    }
    let ids: Vec<&str> = out.stdout.lines().collect();
    if ids.is_empty()
        || ids.iter().any(|id| {
            !(id.len() == 40 || id.len() == 64) || !id.bytes().all(|b| b.is_ascii_hexdigit())
        })
    {
        return None;
    }
    let input = format!("{}\n", ids.join("\n"));
    let sizes = git
        .run(
            "worktree.snapshot",
            cwd,
            &["cat-file", "--batch-check=%(objectname) %(objectsize)"],
            GitOptions {
                timeout: Some(Duration::from_secs(5)),
                max_stdout: Some(CAP),
                stdin: Some(input),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if sizes.stdout_truncated {
        return None;
    }
    let lines: Vec<_> = sizes.stdout.lines().collect();
    if lines.len() != ids.len() {
        return None;
    }
    ids.iter().zip(lines).try_fold(0u64, |sum, (id, line)| {
        let (actual, size) = line.split_once(' ')?;
        if actual != *id {
            return None;
        }
        sum.checked_add(size.parse::<u64>().ok()?)
    })
}

impl SnapshotStore {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: data_dir.join("worktree-snapshots.json"),
            lock: ledger_lock(data_dir),
        }
    }

    fn read(&self) -> Result<Vec<SnapshotRow>, String> {
        match std::fs::read(&self.file) {
            Ok(bytes) => {
                let file = serde_json::from_slice::<LedgerFile>(&bytes)
                    .map_err(|e| format!("cannot read the worktree snapshot ledger: {e}"))?;
                // A newer build's ledger may carry fields this one would drop on rewrite.
                if file.version > LEDGER_VERSION {
                    return Err(format!(
                        "the worktree snapshot ledger is version {}, newer than this GOAT reads ({LEDGER_VERSION})",
                        file.version
                    ));
                }
                Ok(file.snapshots)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("cannot read the worktree snapshot ledger: {e}")),
        }
    }

    fn write(&self, snapshots: Vec<SnapshotRow>) -> Result<(), String> {
        let dir = self.file.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(&LedgerFile {
            version: LEDGER_VERSION,
            snapshots,
        })
        .map_err(|e| e.to_string())?;
        let tmp = self.file.with_extension("json.tmp");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
            f.write_all(&bytes).map_err(|e| e.to_string())?;
            f.sync_all().map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, &self.file).map_err(|e| e.to_string())?;
        sync_dir_after_rename(dir);
        Ok(())
    }

    /// Read, change and write the ledger under its lock; an unreadable ledger is never
    /// overwritten.
    fn update<R>(&self, f: impl FnOnce(&mut Vec<SnapshotRow>) -> R) -> Result<R, String> {
        let pins = self.lock.lock().unwrap();
        let mut rows = self.read()?;
        let out = f(&mut rows);
        for pinned in pins.iter() {
            let mut matching = rows.iter().filter(|r| {
                r.thread_id == pinned.thread_id
                    && r.snapshot_ref == pinned.snapshot_ref
                    && r.snapshot_sha == pinned.snapshot_sha
                    && r.workspace_root == pinned.workspace_root
            });
            if matching.next() != Some(pinned) || matching.next().is_some() {
                return Err("snapshot is being removed".into());
            }
        }
        self.write(rows)?;
        Ok(out)
    }

    pub fn rows(&self) -> Result<Vec<SnapshotRow>, String> {
        let _g = self.lock.lock().unwrap();
        self.read()
    }

    /// Ledger-only inventory for the last 30 days, bounded by `limit` (at most 1000).
    /// No repository is accessed and recoverable bytes cannot be inferred from object bytes.
    pub fn storage_rows(&self, now: i64, limit: usize) -> Result<Vec<SnapshotRow>, String> {
        let cutoff = now.saturating_sub(30 * DAY_MS);
        let mut rows = self.rows()?;
        rows.retain(|r| r.created_at >= cutoff && r.created_at <= now);
        rows.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        rows.truncate(limit.min(1000));
        Ok(rows)
    }

    /// v1 `capture`: captures, publishes the ref (create-only), verifies it against a fresh
    /// capture and records the row, returning only after all of that. A failure after the ref
    /// was published deletes it again (compare-and-swap on the captured commit).
    pub async fn capture(
        &self,
        git: &Git,
        input: &CaptureInput,
    ) -> Result<SnapshotRow, SnapshotError> {
        let now = now_ms();
        let captured = capture(git, &input.worktree_path).await?;
        let snapshot_ref = ref_name(&input.thread_id, now);
        let fail = |detail: &str| SnapshotError {
            worktree_path: input.worktree_path.clone(),
            detail: detail.to_string(),
        };
        // The empty old value makes update-ref create only (v1 "").
        git.run(
            "worktree.snapshot",
            &input.workspace_root,
            &["update-ref", &snapshot_ref, &captured.snapshot_sha, ""],
            GitOptions::default(),
        )
        .await
        .map_err(|_| fail("snapshot ledger failed"))?;
        let recorded = async {
            verify(git, &input.worktree_path, &snapshot_ref, &captured).await?;
            let accounted_object_bytes =
                accounted_bytes(git, &input.workspace_root, &captured).await;
            let row = SnapshotRow {
                thread_id: input.thread_id.clone(),
                project_id: input.project_id.clone(),
                workspace_root: input.workspace_root.clone(),
                worktree_path: input.worktree_path.clone(),
                branch: input.branch.clone(),
                base_ref: input.base_ref.clone(),
                head_sha: captured.head_sha.clone(),
                snapshot_ref: snapshot_ref.clone(),
                snapshot_sha: captured.snapshot_sha.clone(),
                reason: input.reason.clone(),
                created_at: now,
                restored_at: None,
                accounted_object_bytes,
            };
            let stored = row.clone();
            self.update(move |rows| rows.push(stored))
                .map_err(|_| fail("snapshot ledger failed"))?;
            Ok::<_, SnapshotError>(row)
        }
        .await;
        if recorded.is_err() {
            let _ = git
                .run(
                    "worktree.snapshot",
                    &input.workspace_root,
                    &["update-ref", "-d", &snapshot_ref, &captured.snapshot_sha],
                    GitOptions::default(),
                )
                .await;
        }
        recorded
    }

    /// v1 `latestForThread`: the newest row whose ref still resolves to its commit.
    pub async fn latest_for_thread(&self, git: &Git, thread_id: &str) -> Option<SnapshotRow> {
        let mut rows: Vec<SnapshotRow> = self
            .rows()
            .ok()?
            .into_iter()
            .filter(|r| r.thread_id == thread_id)
            .collect();
        // v1 ORDER BY created_at DESC, rowid DESC: rows are appended, so reverse then sort stably.
        rows.reverse();
        rows.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        for row in rows {
            let resolved = git
                .run(
                    "worktree.snapshot",
                    &row.workspace_root,
                    &[
                        "rev-parse",
                        "--verify",
                        &format!("{}^{{commit}}", row.snapshot_ref),
                    ],
                    GitOptions::default(),
                )
                .await;
            if resolved.is_ok_and(|o| o.stdout.trim() == row.snapshot_sha) {
                return Some(row);
            }
        }
        None
    }

    pub fn mark_restored(&self, snapshot_ref: &str) -> Result<(), String> {
        let now = now_ms();
        self.update(|rows| {
            for r in rows.iter_mut().filter(|r| r.snapshot_ref == snapshot_ref) {
                r.restored_at = Some(now);
            }
        })
    }

    /// Read-only preflight for an approved ledger row. The ref can change after this returns;
    /// removal must still reserve the row and validate the ref inside Git's transaction.
    pub async fn validate_exact(
        &self,
        git: &Git,
        expected_row: &SnapshotRow,
    ) -> Result<bool, String> {
        if !valid_identity(&expected_row.snapshot_ref, &expected_row.snapshot_sha) {
            return Ok(false);
        }
        let rows = self.rows()?;
        let matches: Vec<_> = rows
            .iter()
            .filter(|r| {
                r.workspace_root == expected_row.workspace_root
                    && r.thread_id == expected_row.thread_id
                    && r.snapshot_ref == expected_row.snapshot_ref
                    && r.snapshot_sha == expected_row.snapshot_sha
            })
            .collect();
        if matches.len() != 1 || matches[0] != expected_row {
            return Ok(false);
        }
        git.run(
            "worktree.snapshot",
            &expected_row.workspace_root,
            &["check-ref-format", &expected_row.snapshot_ref],
            GitOptions::default(),
        )
        .await
        .map_err(|_| "invalid snapshot ref")?;
        git.direct_ref_matches(
            &expected_row.workspace_root,
            &expected_row.snapshot_ref,
            &expected_row.snapshot_sha,
        )
        .await
    }

    /// Remove a single ledger-owned snapshot after the caller has authorized it. An error after
    /// Git commits can leave a stale ledger row; callers must report the failure and rescan. A
    /// retry is safe but refuses a missing ref and never silently clears its ledger row. The host
    /// must hold its data-home store lock; standalone callers must ensure equivalent exclusivity.
    pub async fn remove_exact(
        &self,
        git: &Git,
        repository_root: &Path,
        thread_id: &str,
        snapshot_ref: &str,
        snapshot_sha: &str,
        expected_row: &SnapshotRow,
    ) -> Result<bool, String> {
        if !valid_identity(snapshot_ref, snapshot_sha) {
            return Ok(false);
        }
        let reservation = {
            let mut pins = self.lock.lock().unwrap();
            let matches: Vec<_> = self
                .read()?
                .into_iter()
                .filter(|row| {
                    row.workspace_root == repository_root
                        && row.thread_id == thread_id
                        && row.snapshot_ref == snapshot_ref
                        && row.snapshot_sha == snapshot_sha
                })
                .collect();
            if matches.len() != 1
                || &matches[0] != expected_row
                || pins.iter().any(|r| {
                    r.workspace_root == repository_root
                        && r.thread_id == thread_id
                        && r.snapshot_ref == snapshot_ref
                        && r.snapshot_sha == snapshot_sha
                })
            {
                return Ok(false);
            }
            let row = matches.into_iter().next().unwrap();
            pins.push(row.clone());
            RemovalReservation {
                lock: Arc::clone(&self.lock),
                row,
            }
        };
        let row = &reservation.row;
        git.run(
            "worktree.snapshot",
            &row.workspace_root,
            &["check-ref-format", snapshot_ref],
            GitOptions::default(),
        )
        .await
        .map_err(|_| "invalid snapshot ref")?;
        git.delete_direct_ref(&row.workspace_root, snapshot_ref, snapshot_sha)
            .await
            .map_err(|e| format!("{e}; snapshot ref may have changed or deletion may have committed; keep the ledger row and rescan"))?;
        {
            let _pins = self.lock.lock().unwrap();
            let mut rows = self.read().map_err(|e| {
                format!("snapshot ref deleted but ledger could not be read; rescan: {e}")
            })?;
            let index = rows
                .iter()
                .position(|r| r == row)
                .ok_or("snapshot ref deleted but ledger changed; rescan")?;
            rows.remove(index);
            self.write(rows).map_err(|e| {
                format!("snapshot ref deleted but ledger update failed; rescan: {e}")
            })?;
        }
        Ok(true)
    }

    /// Deletes each picked row's ref (compare-and-swap on its commit), then the row; a ref git
    /// would not delete keeps its row, as v1 `remove`.
    async fn remove(&self, git: &Git, pick: impl Fn(&SnapshotRow) -> bool) -> usize {
        let reservations = {
            let mut pins = self.lock.lock().unwrap();
            let Ok(rows) = self.read() else {
                return 0;
            };
            let mut reservations = Vec::new();
            for row in rows.iter().filter(|r| pick(r)) {
                let same = |r: &&SnapshotRow| {
                    r.workspace_root == row.workspace_root
                        && r.thread_id == row.thread_id
                        && r.snapshot_ref == row.snapshot_ref
                        && r.snapshot_sha == row.snapshot_sha
                };
                if rows.iter().filter(same).count() != 1
                    || pins.iter().filter(same).next().is_some()
                {
                    continue;
                }
                pins.push(row.clone());
                reservations.push(RemovalReservation {
                    lock: Arc::clone(&self.lock),
                    row: row.clone(),
                });
            }
            reservations
        };
        let mut gone = Vec::new();
        for reservation in &reservations {
            let row = &reservation.row;
            let deleted = git
                .run(
                    "worktree.snapshot",
                    &row.workspace_root,
                    &["update-ref", "-d", &row.snapshot_ref, &row.snapshot_sha],
                    GitOptions::default(),
                )
                .await;
            if deleted.is_ok() || ref_is_gone(git, row).await {
                gone.push(row.clone());
            }
        }
        let _pins = self.lock.lock().unwrap();
        let Ok(mut rows) = self.read() else {
            return 0;
        };
        let before = rows.len();
        rows.retain(|r| !gone.contains(r));
        let removed = before - rows.len();
        if self.write(rows).is_err() {
            return 0;
        }
        removed
    }

    /// v1 purgeDeletedThreads: snapshots of deleted threads, once a day old.
    pub async fn purge_deleted_threads(
        &self,
        git: &Git,
        now_ms: i64,
        thread_ids: &[String],
    ) -> usize {
        if thread_ids.is_empty() {
            return 0;
        }
        let cutoff = now_ms - DAY_MS;
        self.remove(git, |r| {
            r.created_at <= cutoff && thread_ids.contains(&r.thread_id)
        })
        .await
    }

    pub async fn delete_for_thread(&self, git: &Git, thread_id: &str) -> usize {
        self.remove(git, |r| r.thread_id == thread_id).await
    }

    /// v1 `expire`: snapshots `days` old or older.
    pub async fn expire(&self, git: &Git, now_ms: i64, days: u32) -> usize {
        let cutoff = now_ms - i64::from(days) * DAY_MS;
        self.remove(git, |r| r.created_at <= cutoff).await
    }
}

/// After a successful rename: sync the folder so the new name survives a power loss (Unix only:
/// Windows cannot open a folder this way); a failure is only logged, the file is already written
/// (lane E P2, as settings.rs).
pub fn sync_dir_after_rename(dir: &std::path::Path) {
    #[cfg(unix)]
    if let Err(error) = std::fs::File::open(dir).and_then(|d| d.sync_all()) {
        tracing::warn!(%error, dir = %dir.display(), "saved, but the folder sync failed");
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) -> String {
        let output = goat2_host_testkit::git()
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    #[tokio::test]
    async fn inventory_preserves_snapshot_restore_identity() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.name", "Test"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(root.join("file"), "base").unwrap();
        git(&root, &["add", "file"]);
        git(&root, &["commit", "-qm", "base"]);
        std::fs::write(root.join("file"), "changed snapshot data").unwrap();
        let store = SnapshotStore::new(&dir.path().join("data"));
        let runner = Git::default();
        let input = CaptureInput {
            thread_id: "thread".into(),
            project_id: None,
            workspace_root: root.clone(),
            worktree_path: root.clone(),
            branch: None,
            base_ref: None,
            reason: "test".into(),
        };
        let row = store.capture(&runner, &input).await.unwrap();
        assert!(row.accounted_object_bytes.unwrap() >= 21);
        assert_eq!(
            store.latest_for_thread(&runner, "thread").await,
            Some(row.clone())
        );
        let mut historical = serde_json::to_value(&row).unwrap();
        historical
            .as_object_mut()
            .unwrap()
            .remove("accountedObjectBytes");
        assert_eq!(
            serde_json::from_value::<SnapshotRow>(historical)
                .unwrap()
                .accounted_object_bytes,
            None
        );
        assert_eq!(
            store.storage_rows(row.created_at, 1).unwrap(),
            vec![row.clone()]
        );
        assert!(
            store
                .storage_rows(row.created_at + 31 * DAY_MS, 10)
                .unwrap()
                .is_empty()
        );
        store.mark_restored(&row.snapshot_ref).unwrap();
        assert!(
            store
                .latest_for_thread(&runner, "thread")
                .await
                .unwrap()
                .restored_at
                .is_some()
        );
    }

    #[tokio::test]
    async fn exact_removal_rejects_replaced_refs_and_preserves_others() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.name", "Test"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(root.join("file"), "base").unwrap();
        git(&root, &["add", "file"]);
        git(&root, &["commit", "-qm", "base"]);
        std::fs::write(root.join("file"), "change").unwrap();
        let store = SnapshotStore::new(&dir.path().join("data"));
        let runner = Git::default();
        let input = CaptureInput {
            thread_id: "thread".into(),
            project_id: None,
            workspace_root: root.clone(),
            worktree_path: root.clone(),
            branch: None,
            base_ref: None,
            reason: "test".into(),
        };
        let row = store.capture(&runner, &input).await.unwrap();
        let other = store.capture(&runner, &input).await.unwrap();
        let mut stale_row = row.clone();
        stale_row.reason = "changed approved metadata".into();
        assert!(store.validate_exact(&runner, &row).await.unwrap());
        assert!(!store.validate_exact(&runner, &stale_row).await.unwrap());
        assert!(
            !store
                .remove_exact(
                    &runner,
                    &root,
                    "thread",
                    &row.snapshot_ref,
                    &row.snapshot_sha,
                    &stale_row
                )
                .await
                .unwrap()
        );
        assert!(
            !store
                .remove_exact(
                    &runner,
                    dir.path(),
                    "thread",
                    &row.snapshot_ref,
                    &row.snapshot_sha,
                    &row
                )
                .await
                .unwrap()
        );
        let second = SnapshotStore::new(&dir.path().join("data"));
        {
            store.lock.lock().unwrap().push(row.clone());
            let reservation = RemovalReservation {
                lock: Arc::clone(&store.lock),
                row: row.clone(),
            };
            assert!(second.mark_restored(&row.snapshot_ref).is_err());
            second.mark_restored(&other.snapshot_ref).unwrap();
            assert_eq!(second.rows().unwrap().len(), 2);
            assert_eq!(second.delete_for_thread(&runner, "thread").await, 1);
            assert_eq!(
                git(&root, &["rev-parse", &row.snapshot_ref]),
                row.snapshot_sha
            );
            assert_eq!(second.rows().unwrap(), vec![row.clone()]);
            drop(reservation);
        }
        let other = store.capture(&runner, &input).await.unwrap();
        assert!(
            !store
                .remove_exact(
                    &runner,
                    &root,
                    "wrong",
                    &row.snapshot_ref,
                    &row.snapshot_sha,
                    &row
                )
                .await
                .unwrap()
        );
        assert!(
            !store
                .remove_exact(
                    &runner,
                    &root,
                    "thread",
                    &row.snapshot_ref,
                    &other.head_sha,
                    &row
                )
                .await
                .unwrap()
        );
        let symbolic_target = "refs/goat/snapshots/keep/ref";
        git(&root, &["update-ref", symbolic_target, &row.snapshot_sha]);
        git(&root, &["symbolic-ref", &row.snapshot_ref, symbolic_target]);
        assert!(!store.validate_exact(&runner, &row).await.unwrap());
        assert!(
            store
                .remove_exact(
                    &runner,
                    &root,
                    "thread",
                    &row.snapshot_ref,
                    &row.snapshot_sha,
                    &row
                )
                .await
                .is_err()
        );
        assert_eq!(
            git(&root, &["symbolic-ref", &row.snapshot_ref]),
            symbolic_target
        );
        git(&root, &["symbolic-ref", "--delete", &row.snapshot_ref]);
        git(&root, &["update-ref", &row.snapshot_ref, &row.head_sha]);
        assert!(!store.validate_exact(&runner, &row).await.unwrap());
        assert!(
            store
                .remove_exact(
                    &runner,
                    &root,
                    "thread",
                    &row.snapshot_ref,
                    &row.snapshot_sha,
                    &row
                )
                .await
                .is_err()
        );
        assert_eq!(store.rows().unwrap().len(), 2);
        git(&root, &["update-ref", &row.snapshot_ref, &row.snapshot_sha]);
        assert!(
            store
                .remove_exact(
                    &runner,
                    &root,
                    "thread",
                    &row.snapshot_ref,
                    &row.snapshot_sha,
                    &row
                )
                .await
                .unwrap()
        );
        assert_eq!(
            git(&root, &["rev-parse", &other.snapshot_ref]),
            other.snapshot_sha
        );
        git(&root, &["pack-refs", "--all"]);
        assert!(
            store
                .remove_exact(
                    &runner,
                    &root,
                    "thread",
                    &other.snapshot_ref,
                    &other.snapshot_sha,
                    &other
                )
                .await
                .unwrap()
        );
        assert!(store.rows().unwrap().is_empty());
        let stale = store.capture(&runner, &input).await.unwrap();
        git(
            &root,
            &["update-ref", "-d", &stale.snapshot_ref, &stale.snapshot_sha],
        );
        assert!(!store.validate_exact(&runner, &stale).await.unwrap());
        for _ in 0..2 {
            let error = store
                .remove_exact(
                    &runner,
                    &root,
                    "thread",
                    &stale.snapshot_ref,
                    &stale.snapshot_sha,
                    &stale,
                )
                .await
                .unwrap_err();
            assert!(error.contains("rescan"));
            assert_eq!(store.rows().unwrap(), vec![stale.clone()]);
        }
    }
}
