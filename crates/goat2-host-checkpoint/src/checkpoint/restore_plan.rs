//! The plan of a checkpoint file restore (part 2-02 §3.1), computed without writing a byte: not in
//! the working tree, its git dir (no index refresh, no objects, no refs) or the host's data dir.
//! Every git call sets `GIT_OPTIONAL_LOCKS=0`, and a folder whose files name a clean or smudge
//! filter driver is refused before anything is hashed (a driver is an outside program).
//!
//! The file set follows the existing restore (`restore.rs` `restore_worktree_to_commit`): every
//! tracked file, every untracked file, and every file of the checkpoint. Ignored files the
//! checkpoint does not name stay, and so does an untracked file the checkpoint's own `.gitignore`
//! files ignore (`git clean -fd` runs after `.gitignore` was restored). Gitlinks (submodules)
//! and embedded repositories are skipped. A link or a file on the way to a planned path, and a
//! folder where the checkpoint has a file, are refused unless they are themselves deleted.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use goat2_contracts::{
    CHECKPOINT_RESTORE_PLAN_MAX_FILES, CheckpointRestorePlan, CheckpointRestorePlanFile,
    CheckpointRestoreRefusal, CheckpointRestoreRefusalReason,
};
use sha2::{Digest, Sha256};

use super::git::{Git, GitError, Overflow};
use super::restore::RestoreCheckpointError;
use super::restore_diff;
use super::restore_isolation::refusal;

pub(crate) const MODE_FILE: u32 = 0o100_644;
pub(crate) const MODE_EXEC: u32 = 0o100_755;
pub(crate) const MODE_LINK: u32 = 0o120_000;
const MODE_GITLINK: u32 = 0o160_000;
/// Largest listing git may print for one scan.
pub(crate) const LIST_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Largest file side shown in the preview diff.
pub(crate) const DIFF_SIDE_MAX: usize = 256 * 1024;
/// Largest preview diff.
pub(crate) const DIFF_TOTAL_MAX: usize = 1024 * 1024;
/// File bytes read for the preview in all (past it, files are only checked for binary content).
const PREVIEW_READ_MAX: usize = 16 * 1024 * 1024;
/// Bytes git checks for a NUL to call a file binary.
const BINARY_PROBE: usize = 8000;
/// Entries walked inside a folder the checkpoint replaces with a file.
const FOLDER_WALK_MAX: usize = 10_000;

/// A restore or redo that did not run: refused (nothing changed) or failed.
#[derive(Debug, thiserror::Error)]
pub enum CheckpointPlanError {
    #[error("{}", .0.message)]
    Refused(Box<CheckpointRestoreRefusal>),
    #[error(transparent)]
    Failed(#[from] RestoreCheckpointError),
}

impl CheckpointPlanError {
    /// A refusal (nothing in the workspace changed).
    pub fn refused(refusal: CheckpointRestoreRefusal) -> Self {
        Self::Refused(Box::new(refusal))
    }
}

impl From<GitError> for CheckpointPlanError {
    fn from(err: GitError) -> Self {
        Self::Failed(RestoreCheckpointError::Git(err))
    }
}

impl From<std::io::Error> for CheckpointPlanError {
    fn from(err: std::io::Error) -> Self {
        Self::Failed(RestoreCheckpointError::Io(err))
    }
}

pub(crate) fn unsupported(message: &str) -> CheckpointPlanError {
    CheckpointPlanError::refused(refusal(
        CheckpointRestoreRefusalReason::Unsupported,
        message,
    ))
}

/// A file as git names it: its mode and blob id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Blob {
    pub mode: u32,
    pub oid: String,
}

/// One path the restore changes: what is there now and what the checkpoint has (`None`: absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub path: String,
    pub current: Option<Blob>,
    pub target: Option<Blob>,
}

/// The changed paths and how this checkout compares modes.
#[derive(Debug, Clone)]
pub(crate) struct Scan {
    pub entries: Vec<Entry>,
    pub file_mode: bool,
}

/// A read-only git call (`GIT_OPTIONAL_LOCKS=0`: no opportunistic index refresh).
pub(crate) fn read_only<I, S>(cwd: &Path, args: I) -> Git
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    Git::new(cwd, args).env("GIT_OPTIONAL_LOCKS", "0")
}

fn checked_path(raw: &[u8]) -> Result<String, CheckpointPlanError> {
    match std::str::from_utf8(raw) {
        Ok(path) if !path.is_empty() && !path.contains('\n') => Ok(path.to_owned()),
        _ => Err(unsupported(
            "A file name in this folder is not valid UTF-8 or holds a line break, so it cannot be restored this way.",
        )),
    }
}

fn parse_mode(text: &str) -> Option<u32> {
    u32::from_str_radix(text, 8).ok()
}

fn records(stdout: &[u8]) -> impl Iterator<Item = &[u8]> {
    stdout.split(|b| *b == 0).filter(|r| !r.is_empty())
}

/// `ls-tree -r -z --full-tree <rev>`: every file of a commit (gitlinks skipped).
pub(crate) async fn tree_entries(
    cwd: &Path,
    rev: &str,
) -> Result<BTreeMap<String, Blob>, CheckpointPlanError> {
    let out = read_only(cwd, ["ls-tree", "-r", "-z", "--full-tree", rev])
        .max_output(LIST_MAX_BYTES, Overflow::Error)
        .run()
        .await?;
    let mut entries = BTreeMap::new();
    for record in records(&out.stdout) {
        let Some(tab) = record.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let meta = String::from_utf8_lossy(&record[..tab]);
        let mut parts = meta.split(' ');
        let (Some(mode), Some(kind), Some(oid)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let Some(mode) = parse_mode(mode) else {
            continue;
        };
        if kind != "blob" || mode == MODE_GITLINK {
            continue;
        }
        entries.insert(
            checked_path(&record[tab + 1..])?,
            Blob {
                mode,
                oid: oid.to_owned(),
            },
        );
    }
    Ok(entries)
}

/// A working file's kind from `lstat`: `Some(mode)` for a regular file or a symlink.
pub(crate) fn working_mode(meta: &std::fs::Metadata) -> Option<u32> {
    if meta.file_type().is_symlink() {
        return Some(MODE_LINK);
    }
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o100 != 0 {
            return Some(MODE_EXEC);
        }
    }
    Some(MODE_FILE)
}

/// Whether `path` exists under `root` with exactly this spelling in every component, without
/// following a link on the way (a case-insensitive disk answers `lstat` for `README.md` when
/// asked for `Readme.md`).
pub(crate) fn exact_exists(root: &Path, path: &str) -> bool {
    let mut at = root.to_path_buf();
    let parts: Vec<&str> = path.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 && !std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(&at) else {
            return false;
        };
        if !entries
            .flatten()
            .any(|entry| entry.file_name() == std::ffi::OsStr::new(part))
        {
            return false;
        }
        at.push(part);
    }
    true
}

pub(crate) fn link_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let target = std::fs::read_link(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(target.as_os_str().as_bytes().to_vec())
    }
    #[cfg(not(unix))]
    {
        Ok(target.to_string_lossy().replace('\\', "/").into_bytes())
    }
}

/// Clean-filtered blob ids of working files (what `git add` would store; nothing is stored).
pub(crate) async fn hash_clean(
    cwd: &Path,
    paths: &[String],
) -> Result<Vec<String>, CheckpointPlanError> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let stdin: Vec<u8> = paths
        .iter()
        .flat_map(|p| format!("{p}\n").into_bytes())
        .collect();
    let out = read_only(cwd, ["hash-object", "--stdin-paths"])
        .stdin(stdin)
        .max_output(paths.len() * 72 + 1024, Overflow::Error)
        .run()
        .await?;
    let oids: Vec<String> = out.text().lines().map(str::to_owned).collect();
    if oids.len() != paths.len() {
        return Err(CheckpointPlanError::Failed(
            RestoreCheckpointError::Unsupported(
                "git hashed a different number of files than asked.".into(),
            ),
        ));
    }
    Ok(oids)
}

/// Refuses when any of `paths` names a filter driver (an outside program git would run).
async fn refuse_filter_drivers(cwd: &Path, paths: &[String]) -> Result<(), CheckpointPlanError> {
    if paths.is_empty() {
        return Ok(());
    }
    let stdin: Vec<u8> = paths
        .iter()
        .flat_map(|p| [p.as_bytes(), b"\0"].concat())
        .collect();
    let out = read_only(cwd, ["check-attr", "-z", "--stdin", "filter"])
        .stdin(stdin)
        .max_output(LIST_MAX_BYTES, Overflow::Error)
        .run()
        .await?;
    let fields: Vec<&[u8]> = out.stdout.split(|b| *b == 0).collect();
    for triple in fields.chunks(3) {
        if let [_, _, value] = triple
            && !matches!(*value, b"unspecified" | b"unset" | b"")
        {
            return Err(unsupported(
                "Files in this folder use a git filter driver (for example large-file storage), so this restore cannot preview or apply them yet.",
            ));
        }
    }
    Ok(())
}

/// Matches the checkpoint's own `.gitignore` files, folder by folder (deepest first).
struct TargetIgnores {
    root: PathBuf,
    by_dir: Vec<(String, ignore::gitignore::Gitignore)>,
    /// A rule file did not parse: keep every untracked file (never delete on a guess).
    uncertain: bool,
}

impl TargetIgnores {
    async fn load(
        cwd: &Path,
        target: &BTreeMap<String, Blob>,
    ) -> Result<Self, CheckpointPlanError> {
        let files: Vec<(String, String)> = target
            .iter()
            .filter(|(p, b)| {
                (p.as_str() == ".gitignore" || p.ends_with("/.gitignore")) && b.mode != MODE_LINK
            })
            .map(|(p, b)| (p.clone(), b.oid.clone()))
            .collect();
        let oids: Vec<String> = files.iter().map(|(_, o)| o.clone()).collect();
        let contents: HashMap<String, Vec<u8>> = read_blobs(cwd, &oids, LIST_MAX_BYTES)
            .await?
            .into_iter()
            .collect();
        let mut by_dir = Vec::new();
        let mut uncertain = false;
        for (path, oid) in files {
            let dir = path
                .strip_suffix(".gitignore")
                .unwrap_or_default()
                .trim_end_matches('/')
                .to_owned();
            let mut builder = ignore::gitignore::GitignoreBuilder::new(cwd.join(&dir));
            let Some(text) = contents.get(&oid) else {
                uncertain = true;
                continue;
            };
            for line in String::from_utf8_lossy(text).lines() {
                uncertain |= builder.add_line(None, line).is_err();
            }
            match builder.build() {
                Ok(matcher) => by_dir.push((dir, matcher)),
                Err(_) => uncertain = true,
            }
        }
        by_dir.sort_by_key(|(dir, _)| {
            std::cmp::Reverse(dir.matches('/').count() + usize::from(!dir.is_empty()))
        });
        Ok(Self {
            root: cwd.to_path_buf(),
            by_dir,
            uncertain,
        })
    }

    fn decide(&self, path: &str, is_dir: bool) -> Option<bool> {
        for (dir, matcher) in &self.by_dir {
            let inside = dir.is_empty()
                || path
                    .strip_prefix(dir.as_str())
                    .is_some_and(|rest| rest.starts_with('/'));
            if !inside {
                continue;
            }
            let m = matcher.matched(self.root.join(path), is_dir);
            if m.is_ignore() {
                return Some(true);
            }
            if m.is_whitelist() {
                return Some(false);
            }
        }
        None
    }

    /// The checkpoint's rules ignore `path` or a folder holding it.
    fn ignores(&self, path: &str) -> bool {
        if self.uncertain {
            return true;
        }
        if self.by_dir.is_empty() {
            return false;
        }
        let parts: Vec<&str> = path.split('/').collect();
        for end in 1..parts.len() {
            if self.decide(&parts[..end].join("/"), true) == Some(true) {
                return true;
            }
        }
        self.decide(path, false) == Some(true)
    }
}

/// The working tree's files the restore manages, each with its mode and clean-filtered blob id.
async fn current_files(
    cwd: &Path,
    target: &BTreeMap<String, Blob>,
) -> Result<(BTreeMap<String, Blob>, BTreeSet<String>, bool), CheckpointPlanError> {
    let sparse = read_only(cwd, ["config", "--bool", "core.sparseCheckout"])
        .allow_nonzero()
        .run()
        .await?;
    if sparse.line() == "true" {
        return Err(unsupported(
            "Checkpoint file restore does not work in sparse checkouts yet.",
        ));
    }
    let file_mode = read_only(cwd, ["config", "--bool", "core.fileMode"])
        .allow_nonzero()
        .run()
        .await?
        .line()
        != "false";
    let index = read_only(cwd, ["ls-files", "-s", "-z"])
        .max_output(LIST_MAX_BYTES, Overflow::Error)
        .run()
        .await?;
    let mut tracked: BTreeMap<String, (Blob, bool)> = BTreeMap::new();
    for record in records(&index.stdout) {
        let Some(tab) = record.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let meta = String::from_utf8_lossy(&record[..tab]);
        let mut parts = meta.split(' ');
        let (Some(mode), Some(oid), Some(stage)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(mode) = parse_mode(mode) else {
            continue;
        };
        if mode == MODE_GITLINK {
            continue;
        }
        let conflicted = stage != "0";
        tracked
            .entry(checked_path(&record[tab + 1..])?)
            .and_modify(|(_, c)| *c = true)
            .or_insert((
                Blob {
                    mode,
                    oid: oid.to_owned(),
                },
                conflicted,
            ));
    }
    // Skip-worktree (S/s) and assume-unchanged (lower case) entries: diff-files does not look at
    // them, so they are read from disk like changed ones.
    let tags = read_only(cwd, ["ls-files", "-v", "-z"])
        .max_output(LIST_MAX_BYTES, Overflow::Error)
        .run()
        .await?;
    let mut from_disk: HashSet<String> = HashSet::new();
    for record in records(&tags.stdout) {
        if record.len() > 2 && (record[0] == b'S' || record[0].is_ascii_lowercase()) {
            from_disk.insert(checked_path(&record[2..])?);
        }
    }
    let others = read_only(cwd, ["ls-files", "-z", "--others", "--exclude-standard"])
        .max_output(LIST_MAX_BYTES, Overflow::Error)
        .run()
        .await?;
    let mut untracked: BTreeSet<String> = BTreeSet::new();
    for raw in records(&others.stdout) {
        if raw.ends_with(b"/") {
            continue; // an embedded repository
        }
        untracked.insert(checked_path(raw)?);
    }
    // Files the checkpoint names that no listing has: ignored ones (looked up by exact name).
    let listed = |p: &String| tracked.contains_key(p) || untracked.contains(p);
    let unlisted: Vec<String> = target.keys().filter(|p| !listed(p)).cloned().collect();
    let root = cwd.to_path_buf();
    let found = tokio::task::spawn_blocking(move || {
        unlisted
            .into_iter()
            .filter(|p| exact_exists(&root, p))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(std::io::Error::other)?;

    let candidates: Vec<String> = tracked
        .keys()
        .chain(untracked.iter())
        .chain(found.iter())
        .cloned()
        .collect();
    refuse_filter_drivers(cwd, &candidates).await?;

    let diff = read_only(
        cwd,
        [
            "diff-files",
            "-z",
            "--raw",
            "--no-renames",
            "--ignore-submodules=all",
        ],
    )
    .max_output(LIST_MAX_BYTES, Overflow::Error)
    .run()
    .await?;
    let mut changed: HashMap<String, bool> = HashMap::new();
    let mut parts = records(&diff.stdout);
    while let (Some(meta), Some(path)) = (parts.next(), parts.next()) {
        changed.insert(checked_path(path)?, meta.last() == Some(&b'D'));
    }

    let mut current: BTreeMap<String, Blob> = BTreeMap::new();
    let mut probe: Vec<String> = Vec::new();
    for (path, (blob, conflicted)) in &tracked {
        match changed.get(path) {
            None if !conflicted && !from_disk.contains(path) => {
                current.insert(path.clone(), blob.clone());
            }
            Some(true) if !from_disk.contains(path) => {}
            _ => probe.push(path.clone()),
        }
    }
    probe.extend(untracked.iter().cloned());
    probe.extend(found);
    let root = cwd.to_path_buf();
    let kinds = tokio::task::spawn_blocking(move || {
        probe
            .into_iter()
            .map(|p| {
                let full = root.join(&p);
                let mode = std::fs::symlink_metadata(&full)
                    .ok()
                    .as_ref()
                    .and_then(working_mode);
                let link = (mode == Some(MODE_LINK))
                    .then(|| link_bytes(&full).ok())
                    .flatten();
                (p, mode, link)
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(std::io::Error::other)?;
    let files: Vec<(String, u32)> = kinds
        .iter()
        .filter_map(|(p, mode, _)| match mode {
            Some(m @ (MODE_FILE | MODE_EXEC)) => Some((p.clone(), *m)),
            _ => None,
        })
        .collect();
    let paths: Vec<String> = files.iter().map(|(p, _)| p.clone()).collect();
    for ((path, mode), oid) in files.into_iter().zip(hash_clean(cwd, &paths).await?) {
        current.insert(path, Blob { mode, oid });
    }
    for (path, mode, link) in kinds {
        if let (Some(MODE_LINK), Some(bytes)) = (mode, link) {
            let oid = read_only(cwd, ["hash-object", "--no-filters", "--stdin"])
                .stdin(bytes)
                .run()
                .await?
                .line();
            current.insert(
                path,
                Blob {
                    mode: MODE_LINK,
                    oid,
                },
            );
        }
    }
    Ok((current, untracked, file_mode))
}

fn same(current: Option<&Blob>, target: Option<&Blob>, file_mode: bool) -> bool {
    match (current, target) {
        (None, None) => true,
        (Some(c), Some(t)) if !file_mode && c.mode != MODE_LINK && t.mode != MODE_LINK => {
            c.oid == t.oid
        }
        (Some(c), Some(t)) => c == t,
        _ => false,
    }
}

/// Refuses a link or a file on the way to a planned path (unless it is deleted first) and a
/// folder where the checkpoint has a file (unless everything inside it is deleted).
fn check_parents(root: &Path, entries: &[Entry]) -> Result<(), CheckpointPlanError> {
    let deleted: HashSet<&str> = entries
        .iter()
        .filter(|e| e.target.is_none())
        .map(|e| e.path.as_str())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let refuse = |path: &str| {
        unsupported(&format!(
            "The path to {path} goes through a link, a file or a folder that a restore would have to replace, so this restore cannot apply it."
        ))
    };
    for entry in entries {
        let parts: Vec<&str> = entry.path.split('/').collect();
        for end in 1..parts.len() {
            let prefix = parts[..end].join("/");
            if !seen.insert(prefix.clone()) {
                continue;
            }
            match std::fs::symlink_metadata(root.join(&prefix)) {
                Err(_) => break,
                Ok(meta) if meta.is_dir() => {}
                Ok(_) if deleted.contains(prefix.as_str()) => break,
                Ok(_) => return Err(refuse(&entry.path)),
            }
        }
        if entry.target.is_some()
            && let Ok(meta) = std::fs::symlink_metadata(root.join(&entry.path))
            && meta.is_dir()
        {
            let mut stack = vec![entry.path.clone()];
            let mut walked = 0usize;
            while let Some(dir) = stack.pop() {
                let Ok(children) = std::fs::read_dir(root.join(&dir)) else {
                    return Err(refuse(&entry.path));
                };
                for child in children.flatten() {
                    walked += 1;
                    let name = child.file_name();
                    let Some(name) = name.to_str() else {
                        return Err(refuse(&entry.path));
                    };
                    let rel = format!("{dir}/{name}");
                    let is_dir = child.file_type().is_ok_and(|t| t.is_dir());
                    if walked > FOLDER_WALK_MAX || (!is_dir && !deleted.contains(rel.as_str())) {
                        return Err(refuse(&entry.path));
                    }
                    if is_dir {
                        stack.push(rel);
                    }
                }
            }
        }
    }
    Ok(())
}

/// The paths a restore to `target_commit` changes, sorted by path.
pub(crate) async fn scan(cwd: &Path, target_commit: &str) -> Result<Scan, CheckpointPlanError> {
    let target = tree_entries(cwd, target_commit).await?;
    let (current, untracked, file_mode) = current_files(cwd, &target).await?;
    let ignores = TargetIgnores::load(cwd, &target).await?;
    let paths: BTreeSet<&String> = current.keys().chain(target.keys()).collect();
    let mut entries = Vec::new();
    for path in paths {
        let (c, t) = (current.get(path), target.get(path));
        if same(c, t, file_mode) {
            continue;
        }
        // An untracked file the checkpoint's own rules ignore stays (as `git clean` keeps it).
        if t.is_none() && untracked.contains(path) && ignores.ignores(path) {
            continue;
        }
        entries.push(Entry {
            path: path.clone(),
            current: c.cloned(),
            target: t.cloned(),
        });
    }
    if entries.len() > CHECKPOINT_RESTORE_PLAN_MAX_FILES {
        return Err(CheckpointPlanError::refused(refusal(
            CheckpointRestoreRefusalReason::PlanTooLarge,
            "This restore would change more files than one restore applies. Rewind the conversation without restoring files instead.",
        )));
    }
    let root = cwd.to_path_buf();
    let checked = entries.clone();
    tokio::task::spawn_blocking(move || check_parents(&root, &checked))
        .await
        .map_err(std::io::Error::other)??;
    Ok(Scan { entries, file_mode })
}

/// SHA-256 over the plan and the working-tree state it came from (lower hex).
pub(crate) fn plan_hash(checkpoint_id: &str, target_commit: &str, entries: &[Entry]) -> String {
    let side = |blob: &Option<Blob>| match blob {
        Some(b) => format!("{:o}:{}", b.mode, b.oid),
        None => "-".to_owned(),
    };
    let mut hasher = Sha256::new();
    hasher.update(b"goat2-checkpoint-restore-plan/v1\0");
    for part in [checkpoint_id, target_commit] {
        hasher.update(part.as_bytes());
        hasher.update(b"\0");
    }
    for entry in entries {
        for part in [
            entry.path.clone(),
            side(&entry.current),
            side(&entry.target),
        ] {
            hasher.update(part.as_bytes());
            hasher.update(b"\0");
        }
    }
    hex(&hasher.finalize())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The thread's baseline for "edited outside GOAT": the commit last restored, else its latest turn
/// checkpoint, else HEAD (as `restore_safety`, read from refs only).
async fn baseline_commit(
    cwd: &Path,
    refs_prefix: &str,
    restored: &str,
) -> Result<Option<String>, CheckpointPlanError> {
    if let Some(commit) = super::capture::resolve_commit(cwd, restored).await? {
        return Ok(Some(commit));
    }
    let turns = read_only(
        cwd,
        [
            "for-each-ref",
            "--format=%(refname)",
            &format!("{refs_prefix}/turn/"),
        ],
    )
    .run()
    .await?;
    let latest = turns
        .text()
        .lines()
        .filter_map(|r| {
            r.rsplit('/')
                .next()?
                .parse::<u32>()
                .ok()
                .map(|n| (n, r.to_owned()))
        })
        .max_by_key(|(n, _)| *n);
    if let Some((_, name)) = latest
        && let Some(commit) = super::capture::resolve_commit(cwd, &name).await?
    {
        return Ok(Some(commit));
    }
    Ok(super::capture::resolve_head(cwd).await?)
}

/// Raw blob bytes (`cat-file --batch`, no filters) for `oids`, at most `max` bytes in all.
pub(crate) async fn read_blobs(
    cwd: &Path,
    oids: &[String],
    max: usize,
) -> Result<Vec<(String, Vec<u8>)>, CheckpointPlanError> {
    let mut out = Vec::new();
    for chunk in oids.chunks(512) {
        let stdin: Vec<u8> = chunk
            .iter()
            .flat_map(|o| format!("{o}\n").into_bytes())
            .collect();
        let batch = read_only(cwd, ["cat-file", "--batch"])
            .stdin(stdin)
            .max_output(max + chunk.len() * 128, Overflow::Error)
            .run()
            .await?;
        out.extend(parse_batch(&batch.stdout));
    }
    Ok(out)
}

/// Raw blob bytes for the preview: whole blobs up to [DIFF_SIDE_MAX] within the read budget, else
/// only the first [BINARY_PROBE] bytes (flag false).
async fn blob_previews(
    cwd: &Path,
    oids: &[String],
) -> Result<HashMap<String, (Vec<u8>, bool)>, CheckpointPlanError> {
    let mut out: HashMap<String, (Vec<u8>, bool)> = HashMap::new();
    if oids.is_empty() {
        return Ok(out);
    }
    let check = read_only(cwd, ["cat-file", "--batch-check"])
        .stdin(
            oids.iter()
                .flat_map(|o| format!("{o}\n").into_bytes())
                .collect::<Vec<u8>>(),
        )
        .max_output(oids.len() * 96 + 1024, Overflow::Error)
        .run()
        .await?;
    let mut whole: Vec<String> = Vec::new();
    let mut budget = PREVIEW_READ_MAX;
    for line in check.text().lines() {
        let mut parts = line.split(' ');
        let (Some(oid), Some("blob"), Some(size)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let size: usize = size.parse().unwrap_or(usize::MAX);
        if size <= DIFF_SIDE_MAX && size <= budget {
            budget -= size;
            whole.push(oid.to_owned());
        } else {
            let head = read_only(cwd, ["cat-file", "blob", oid])
                .max_output(BINARY_PROBE, Overflow::Truncate)
                .run()
                .await?;
            out.insert(oid.to_owned(), (head.stdout, false));
        }
    }
    for (oid, bytes) in read_blobs(cwd, &whole, PREVIEW_READ_MAX).await? {
        out.insert(oid, (bytes, true));
    }
    Ok(out)
}

/// `cat-file --batch` output as (id, bytes) pairs.
pub(crate) fn parse_batch(mut out: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut objects = Vec::new();
    while let Some(nl) = out.iter().position(|b| *b == b'\n') {
        let header = String::from_utf8_lossy(&out[..nl]).into_owned();
        out = &out[nl + 1..];
        let mut parts = header.split(' ');
        let (Some(oid), Some(_kind), Some(size)) = (parts.next(), parts.next(), parts.next())
        else {
            continue; // "<oid> missing"
        };
        let Ok(size) = size.parse::<usize>() else {
            break;
        };
        if out.len() < size {
            break;
        }
        objects.push((oid.to_owned(), out[..size].to_vec()));
        out = out.get(size + 1..).unwrap_or_default();
    }
    objects
}

/// Working file bytes for the preview: whole up to [DIFF_SIDE_MAX] within the read budget, else
/// the first [BINARY_PROBE] bytes; a symlink's target text.
fn working_previews(root: &Path, entries: &[(String, u32)]) -> HashMap<String, (Vec<u8>, bool)> {
    use std::io::Read;
    let mut budget = PREVIEW_READ_MAX;
    let mut out = HashMap::new();
    for (path, mode) in entries {
        let full = root.join(path);
        if *mode == MODE_LINK {
            if let Ok(bytes) = link_bytes(&full) {
                out.insert(path.clone(), (bytes, true));
            }
            continue;
        }
        let Ok(file) = std::fs::File::open(&full) else {
            continue;
        };
        let limit = if budget >= DIFF_SIDE_MAX {
            DIFF_SIDE_MAX + 1
        } else {
            BINARY_PROBE
        };
        let mut bytes = Vec::new();
        if file.take(limit as u64).read_to_end(&mut bytes).is_err() {
            continue;
        }
        let whole = bytes.len() <= DIFF_SIDE_MAX && limit > BINARY_PROBE;
        budget = budget.saturating_sub(bytes.len());
        if !whole {
            bytes.truncate(BINARY_PROBE);
        }
        out.insert(path.clone(), (bytes, whole));
    }
    out
}

/// The dry-run answer for `scan` (without the gate's verdict).
pub(crate) async fn build_plan(
    cwd: &Path,
    checkpoint_id: &str,
    target_commit: &str,
    scan: &Scan,
    (refs_prefix, restored): (&str, &str),
) -> Result<CheckpointRestorePlan, CheckpointPlanError> {
    let entries = &scan.entries;
    let oids: Vec<String> = entries
        .iter()
        .filter_map(|e| e.target.as_ref().map(|b| b.oid.clone()))
        .collect();
    let targets = blob_previews(cwd, &oids).await?;
    let root: PathBuf = cwd.to_path_buf();
    let working: Vec<(String, u32)> = entries
        .iter()
        .filter_map(|e| e.current.as_ref().map(|b| (e.path.clone(), b.mode)))
        .collect();
    let currents = tokio::task::spawn_blocking(move || working_previews(&root, &working))
        .await
        .map_err(std::io::Error::other)?;
    let dirty_conflicts = match baseline_commit(cwd, refs_prefix, restored).await? {
        Some(baseline) => {
            let base = tree_entries(cwd, &baseline).await?;
            entries
                .iter()
                .filter(|e| !same(e.current.as_ref(), base.get(&e.path), scan.file_mode))
                .map(|e| e.path.clone())
                .collect()
        }
        None => Vec::new(),
    };
    let mut plan = CheckpointRestorePlan {
        checkpoint_id: checkpoint_id.to_owned(),
        target_commit: target_commit.to_owned(),
        created: Vec::new(),
        modified: Vec::new(),
        deleted: Vec::new(),
        unified_diff: String::new(),
        unified_diff_truncated: false,
        dirty_conflicts,
        plan_hash: plan_hash(checkpoint_id, target_commit, entries),
        restore_blocked: None,
    };
    for entry in entries {
        let old = entry
            .current
            .as_ref()
            .and_then(|_| currents.get(&entry.path));
        let new = entry.target.as_ref().and_then(|b| targets.get(&b.oid));
        let is_binary = old.is_some_and(|(b, _)| restore_diff::is_binary(b))
            || new.is_some_and(|(b, _)| restore_diff::is_binary(b));
        let file = CheckpointRestorePlanFile {
            path: entry.path.clone(),
            is_binary,
        };
        match (&entry.current, &entry.target) {
            (None, _) => plan.created.push(file),
            (_, None) => plan.deleted.push(file),
            _ => plan.modified.push(file),
        }
        if is_binary {
            continue;
        }
        let (Some(a), Some(b)) = (
            whole_side(old, entry.current.is_some()),
            whole_side(new, entry.target.is_some()),
        ) else {
            plan.unified_diff_truncated = true;
            continue;
        };
        let text = restore_diff::unified(&entry.path, a, b);
        if plan.unified_diff.len() + text.len() > DIFF_TOTAL_MAX {
            plan.unified_diff_truncated = true;
            continue;
        }
        plan.unified_diff.push_str(&text);
    }
    Ok(plan)
}

/// One side of a preview diff: `Some(None)` when the file is absent on that side, `None` when
/// only part of it was read.
fn whole_side(side: Option<&(Vec<u8>, bool)>, present: bool) -> Option<Option<&[u8]>> {
    match (side, present) {
        (_, false) => Some(None),
        (Some((bytes, true)), true) => Some(Some(bytes.as_slice())),
        _ => None,
    }
}
