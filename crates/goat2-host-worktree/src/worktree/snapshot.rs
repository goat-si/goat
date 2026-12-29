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
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::blocking::{self, Stop};
use super::git::{Git, GitCommandError, GitOptions, complete};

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
            .map_err(|e| self.capture_failed_git(&e))?;
        if out.stdout_truncated {
            return Err(self.fail("Git output exceeded snapshot inspection limit"));
        }
        complete("worktree.snapshot", self.cwd, &out).map_err(|e| self.capture_failed_git(&e))?;
        Ok(out.stdout)
    }

    /// Maps an unexpected git failure to "snapshot capture failed (...)" carrying the exit status
    /// and already-redacted stderr summary so cleanup refusals remain diagnosable (#6726).
    fn capture_failed_git(&self, err: &GitCommandError) -> SnapshotError {
        tracing::warn!(
            worktree = %self.cwd.display(),
            exit_code = ?err.exit_code,
            detail = %err.detail,
            "worktree snapshot git call failed"
        );
        let detail = match err.exit_code {
            Some(code) => format!("snapshot capture failed (exit {code}: {})", err.detail),
            None => format!("snapshot capture failed ({})", err.detail),
        };
        self.fail(detail)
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
    let modified = goat2_host_kit::fenced_files::named_by_git::copy(source, target)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(target)?
        .set_modified(modified)
}

/// Refuses a snapshot whose changed files are too large (the text is the reason).
fn check_sizes(cwd: &Path, names: &[String], stop: &Stop) -> Result<(), String> {
    #[cfg(test)]
    blocking::step_probe::hit("sizes", cwd);
    let mut total = 0u64;
    for name in names {
        stop.check().map_err(|e| e.to_string())?;
        let size = match std::fs::symlink_metadata(cwd.join(name)) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err("cannot inspect changed file".into()),
        };
        total += size;
        if size > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
            return Err("changed files exceed snapshot size limit".into());
        }
    }
    Ok(())
}

/// A private folder for the temporary index, removed on drop (v1 `makeTempDirectoryScoped`).
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("goat-snapshot-{}", uuid::Uuid::new_v4().simple()));
        #[cfg_attr(not(unix), allow(unused_mut))]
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

/// What a file hidden from git status is on disk.
enum OnDisk {
    Missing,
    File,
    /// A link, with what it points to (None: it could not be read).
    Link(Option<String>),
    Other,
    Unreadable,
}

fn on_disk(target: &Path) -> OnDisk {
    match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.is_file() => OnDisk::File,
        Ok(meta) if meta.file_type().is_symlink() => OnDisk::Link(
            std::fs::read_link(target)
                .ok()
                .map(|link| link.to_string_lossy().into_owned()),
        ),
        Ok(_) => OnDisk::Other,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            OnDisk::Missing
        }
        Err(_) => OnDisk::Unreadable,
    }
}

/// Looks at every flagged file: a sparse checkout flags each file outside its patterns.
fn look_at(
    cwd: &Path,
    flagged: Vec<Flagged>,
    stop: &Stop,
) -> std::io::Result<Vec<(Flagged, OnDisk)>> {
    #[cfg(test)]
    blocking::step_probe::hit("hidden files", cwd);
    flagged
        .into_iter()
        .map(|entry| {
            stop.check()?;
            let found = on_disk(&cwd.join(&entry.file));
            Ok((entry, found))
        })
        .collect()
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
    if flagged.is_empty() {
        return Ok(None);
    }
    let cwd = run.cwd.to_path_buf();
    let seen = blocking::bulk(move |stop| look_at(&cwd, flagged, stop))
        .await
        .and_then(std::convert::identity)
        .map_err(|_| run.fail("cannot inspect a file hidden from git status"))?;
    let mut files = Vec::new();
    let mut link_files = Vec::new();
    for (entry, found) in &seen {
        if matches!(found, OnDisk::Missing) {
            continue;
        }
        if matches!(found, OnDisk::Unreadable) {
            return Err(run.fail("cannot inspect a file hidden from git status"));
        }
        if entry.file.contains('\n') {
            return Ok(Some(entry.file.clone()));
        }
        if matches!(found, OnDisk::File) {
            if entry.mode == "120000" {
                link_files.push(entry);
            } else {
                files.push(entry);
            }
        } else if let OnDisk::Link(link) = found
            && entry.mode == "120000"
        {
            let link = link
                .clone()
                .ok_or_else(|| run.fail("cannot read a link hidden from git status"))?;
            // Hashing a link's path would hash the file it points to.
            let id = run
                .git(&["hash-object", "--stdin"], &[], Some(link))
                .await?;
            if id.trim() != entry.id {
                return Ok(Some(entry.file.clone()));
            }
        } else {
            return Ok(Some(entry.file.clone()));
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
    let folder = cwd.to_path_buf();
    blocking::bulk(move |stop| check_sizes(&folder, &names, stop))
        .await
        .map_err(|e| run.fail(format!("snapshot capture failed ({e})")))?
        .map_err(|reason| run.fail(reason))?;
    let head_sha = run
        .plain(&["rev-parse", "--verify", "HEAD^{commit}"])
        .await?
        .trim()
        .to_string();
    let index_path = run.plain(&["rev-parse", "--git-path", "index"]).await?;
    let index_path = cwd.join(index_path.trim());
    let tmp = Arc::new(
        TempDir::new().map_err(|e| run.fail(format!("snapshot capture failed (temp dir: {e})")))?,
    );
    let temp_index = tmp.0.join("index");
    // Run `git write-tree` against a private copy rather than the live worktree index:
    // `git write-tree` takes `<index>.lock` even under GIT_OPTIONAL_LOCKS=0 and would race with
    // concurrent index refreshes (#6726). Copy from `temp_index` so both trees capture the same
    // index snapshot while `temp_index` keeps its original mtime for the racy-entry check below.
    let temp_index_ro = tmp.0.join("index-ro");
    // The index can be tens of MB. The step keeps the folder, so a late copy is removed with it.
    let (folder, index, index_ro) = (tmp.clone(), temp_index.clone(), temp_index_ro.clone());
    #[cfg(test)]
    let probed = cwd.to_path_buf();
    blocking::bulk(move |_| {
        let _folder = folder;
        #[cfg(test)]
        blocking::step_probe::hit("index copies", &probed);
        copy_index(&index_path, &index).map_err(|e| format!("copy index: {e}"))?;
        std::fs::copy(&index, &index_ro).map_err(|e| format!("copy index-ro: {e}"))
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(std::convert::identity)
    .map_err(|e| run.fail(format!("snapshot capture failed ({e})")))?;
    let env_ro = identity(Some(("GIT_INDEX_FILE", &temp_index_ro)));
    let index_tree_sha = run
        .git(&["write-tree"], &env_ro, None)
        .await?
        .trim()
        .to_string();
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
    lock: Mutex<()>,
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

impl SnapshotStore {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: data_dir.join("worktree-snapshots.json"),
            lock: Mutex::new(()),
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
        let _g = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rows = self.read()?;
        let out = f(&mut rows);
        self.write(rows)?;
        Ok(out)
    }

    pub fn rows(&self) -> Result<Vec<SnapshotRow>, String> {
        let _g = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.read()
    }

    fn git_for_root(&self, git: &Git, root: &Path) -> Git {
        match self.file.parent() {
            Some(data_dir) => super::managed_repo::git_for_verified_root(git, data_dir, root),
            None => git.clone(),
        }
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
        let root_git = self.git_for_root(git, &input.workspace_root);
        let fail = |detail: &str| SnapshotError {
            worktree_path: input.worktree_path.clone(),
            detail: detail.to_string(),
        };
        // The empty old value makes update-ref create only (v1 "").
        root_git
            .run(
                "worktree.snapshot",
                &input.workspace_root,
                &["update-ref", &snapshot_ref, &captured.snapshot_sha, ""],
                GitOptions::default(),
            )
            .await
            .map_err(|_| fail("snapshot ledger failed"))?;
        let recorded = async {
            verify(git, &input.worktree_path, &snapshot_ref, &captured).await?;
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
            };
            let stored = row.clone();
            self.update(move |rows| rows.push(stored))
                .map_err(|_| fail("snapshot ledger failed"))?;
            Ok::<_, SnapshotError>(row)
        }
        .await;
        if recorded.is_err() {
            let _ = root_git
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
            let root_git = self.git_for_root(git, &row.workspace_root);
            let resolved = root_git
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

    /// Deletes each picked row's ref (compare-and-swap on its commit), then the row; a ref git
    /// would not delete keeps its row, as v1 `remove`.
    async fn remove(&self, git: &Git, pick: impl Fn(&SnapshotRow) -> bool) -> usize {
        let Ok(rows) = self.rows() else {
            return 0;
        };
        let mut gone = Vec::new();
        for row in rows.iter().filter(|r| pick(r)) {
            let root_git = self.git_for_root(git, &row.workspace_root);
            let deleted = root_git
                .run(
                    "worktree.snapshot",
                    &row.workspace_root,
                    &["update-ref", "-d", &row.snapshot_ref, &row.snapshot_sha],
                    GitOptions::default(),
                )
                .await;
            if deleted.is_ok() || ref_is_gone(&root_git, row).await {
                gone.push((row.snapshot_ref.clone(), row.snapshot_sha.clone()));
            }
        }
        self.update(|rows| {
            let before = rows.len();
            rows.retain(|r| {
                !gone
                    .iter()
                    .any(|(rf, sha)| *rf == r.snapshot_ref && *sha == r.snapshot_sha)
            });
            before - rows.len()
        })
        .unwrap_or(0)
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
        // Nobody asked for this now, so a row on an external volume stays until macOS allows it.
        self.remove(git, |r| {
            r.created_at <= cutoff
                && goat2_engine_api::external_volume::background_may_read(&r.workspace_root)
        })
        .await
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
mod poison_recovery_test {
    use super::*;

    #[test]
    fn snapshot_store_reads_after_lock_poisoning() {
        let dir = tempfile::tempdir().unwrap();
        let store = SnapshotStore::new(dir.path());
        let _ = std::panic::catch_unwind(|| {
            let _guard = store.lock.lock().unwrap();
            panic!("poison the snapshot lock");
        });
        assert!(store.rows().unwrap().is_empty());
    }
}
