//! Writing a checkpoint restore or a redo into the working tree (part 2-02 §3.1-3.2) and the redo
//! record that brings the files back.
//!
//! The record is one commit on the thread's redo ref (a single slot): its tree holds
//! `before/<path>` (the raw bytes and git mode of every touched path that existed, stored with
//! `hash-object -w --no-filters` so a redo writes back the exact bytes, line endings included) and
//! `after.json` (every touched path with the raw blob id and mode it has once the operation is
//! done, or absent); its parent is the thread's restored baseline before the operation. Every file
//! is re-checked right before it is replaced or removed, and written as a temp file in the same
//! folder, flushed, renamed over the path, and the folder flushed (Unix).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::CheckpointRedoPhase;
use serde::{Deserialize, Serialize};
use sha2::Digest;

use super::capture;
use super::git::{Git, Overflow};
use super::restore;
#[cfg(unix)]
use super::restore_plan::MODE_EXEC;
use super::restore_plan::{
    CheckpointPlanError, LIST_MAX_BYTES, MODE_LINK, exact_exists, hex, link_bytes, parse_batch,
    read_only, unsupported, working_mode,
};

/// Most file content one restore or redo writes.
pub(crate) const WRITE_MAX_BYTES: usize = 256 * 1024 * 1024;

/// The repository's object id hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObjectFormat {
    Sha1,
    Sha256,
}

pub(crate) async fn object_format(cwd: &Path) -> Result<ObjectFormat, CheckpointPlanError> {
    let out = read_only(cwd, ["rev-parse", "--show-object-format"])
        .allow_nonzero()
        .run()
        .await?;
    Ok(if out.line() == "sha256" {
        ObjectFormat::Sha256
    } else {
        ObjectFormat::Sha1
    })
}

enum Hasher {
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
}

impl Hasher {
    fn blob(format: ObjectFormat, len: u64) -> Self {
        let header = format!("blob {len}\0");
        match format {
            ObjectFormat::Sha1 => Self::Sha1(sha1::Sha1::new_with_prefix(header.as_bytes())),
            ObjectFormat::Sha256 => Self::Sha256(sha2::Sha256::new_with_prefix(header.as_bytes())),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(bytes),
            Self::Sha256(h) => h.update(bytes),
        }
    }

    fn finish(self) -> String {
        match self {
            Self::Sha1(h) => hex(&h.finalize()),
            Self::Sha256(h) => hex(&h.finalize()),
        }
    }
}

/// The git blob id of raw bytes (`hash-object --no-filters`).
pub(crate) fn raw_oid(format: ObjectFormat, bytes: &[u8]) -> String {
    let mut hasher = Hasher::blob(format, bytes.len() as u64);
    hasher.update(bytes);
    hasher.finish()
}

/// What a path holds: its git mode and raw blob id, or nothing.
pub(crate) type State = Option<(u32, String)>;

/// A working path's raw state (exact spelling, no link followed), and a symlink's target bytes.
pub(crate) fn read_state(
    root: &Path,
    path: &str,
    format: ObjectFormat,
) -> std::io::Result<(State, Option<Vec<u8>>)> {
    if !exact_exists(root, path) {
        return Ok((None, None));
    }
    let full = root.join(path);
    let meta = std::fs::symlink_metadata(&full)?;
    let Some(mode) = working_mode(&meta) else {
        return Err(std::io::Error::other(format!("{path} is not a file")));
    };
    if mode == MODE_LINK {
        let bytes = link_bytes(&full)?;
        return Ok((Some((mode, raw_oid(format, &bytes))), Some(bytes)));
    }
    let mut file = std::fs::File::open(&full)?;
    let mut hasher = Hasher::blob(format, meta.len());
    let mut buf = vec![0u8; 64 * 1024];
    let mut read = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        hasher.update(&buf[..n]);
    }
    if read != meta.len() {
        return Err(std::io::Error::other(format!(
            "{path} changed while it was read"
        )));
    }
    Ok((Some((mode, hasher.finish())), None))
}

/// Two states are the same (with `core.fileMode=false` the exec bit is not compared).
pub(crate) fn same_state(a: &State, b: &State, file_mode: bool) -> bool {
    match (a, b) {
        (Some((ma, oa)), Some((mb, ob))) if !file_mode && *ma != MODE_LINK && *mb != MODE_LINK => {
            oa == ob
        }
        _ => a == b,
    }
}

/// A redo record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Record {
    /// Touched paths that existed before: mode and raw blob id (stored).
    pub before: BTreeMap<String, (u32, String)>,
    /// Every touched path and what it holds once the operation is done.
    pub after: BTreeMap<String, State>,
    /// The thread's restored baseline before the operation.
    pub parent: Option<String>,
    /// Which direction the next `checkpoint_redo` moves (`Restored` -> Undo; `Undone` -> Redo).
    pub phase: CheckpointRedoPhase,
}

/// Validates a repository-relative path stored in a redo record (rejects empty, absolute, `.`,
/// `..`, backslashes, line breaks and NULs so `root.join` can never escape the worktree).
pub(crate) fn is_safe_rel_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\0')
        || path.contains('\n')
        || path.contains('\r')
        || path.contains('\\')
    {
        return false;
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git") {
            return false;
        }
    }
    let mut saw_normal = false;
    for comp in Path::new(path).components() {
        match comp {
            Component::Normal(_) => saw_normal = true,
            _ => return false,
        }
    }
    saw_normal
}

fn phase_trailer_value(phase: CheckpointRedoPhase) -> &'static str {
    match phase {
        CheckpointRedoPhase::Restored => "restored",
        CheckpointRedoPhase::Undone => "undone",
    }
}

fn parse_redo_phase(message: &str) -> CheckpointRedoPhase {
    for line in message.lines().rev() {
        if let Some(value) = line.trim().strip_prefix("Goat-Redo-Phase:") {
            return match value.trim() {
                "undone" => CheckpointRedoPhase::Undone,
                _ => CheckpointRedoPhase::Restored,
            };
        }
    }
    CheckpointRedoPhase::Restored
}

/// Reads the thread's redo slot commit id and its toggle phase, if any.
pub(crate) async fn read_redo_slot(
    cwd: &Path,
    slot: &str,
) -> Option<(String, CheckpointRedoPhase)> {
    let oid = read_only(cwd, ["rev-parse", "--verify", "-q", slot])
        .allow_nonzero()
        .run()
        .await
        .ok()
        .filter(|out| out.code == 0)
        .map(|out| out.line())
        .filter(|line| !line.is_empty())?;
    let phase = read_only(cwd, ["show", "-s", "--format=%B", &oid])
        .allow_nonzero()
        .run()
        .await
        .ok()
        .filter(|out| out.code == 0)
        .map(|out| parse_redo_phase(&out.text()))
        .unwrap_or(CheckpointRedoPhase::Restored);
    Some((oid, phase))
}

#[derive(Serialize, Deserialize)]
struct AfterFile {
    v: u32,
    after: Vec<(String, Option<String>)>,
}

fn encode_state(state: &State) -> Option<String> {
    state.as_ref().map(|(mode, oid)| format!("{mode:o}:{oid}"))
}

fn decode_state(text: Option<&str>) -> Option<State> {
    let Some(text) = text else { return Some(None) };
    let (mode, oid) = text.split_once(':')?;
    Some(Some((u32::from_str_radix(mode, 8).ok()?, oid.to_owned())))
}

const AUTHOR_ENV: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "GOAT"),
    ("GIT_AUTHOR_EMAIL", "checkpoint@goat.invalid"),
    ("GIT_COMMITTER_NAME", "GOAT"),
    ("GIT_COMMITTER_EMAIL", "checkpoint@goat.invalid"),
];

fn durable<I: IntoIterator<Item = &'static str>>(cwd: &Path, args: I) -> Git {
    let mut all = capture::durable_write();
    all.extend(args.into_iter().map(str::to_owned));
    Git::new(cwd, all)
}

/// Removes the temporary index when dropped.
struct TempIndex(PathBuf);

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}

/// Stores `record` as a commit, points `slot` at it and keeps a 30-day rescue ref to it.
pub(crate) async fn write_record(
    cwd: &Path,
    slot: &str,
    record: &Record,
) -> Result<String, CheckpointPlanError> {
    let after = AfterFile {
        v: 1,
        after: record
            .after
            .iter()
            .map(|(p, s)| (p.clone(), encode_state(s)))
            .collect(),
    };
    let json = serde_json::to_vec(&after).map_err(std::io::Error::other)?;
    let after_oid = durable(cwd, ["hash-object", "-w", "--no-filters", "--stdin"])
        .stdin(json)
        .run()
        .await?
        .line();
    let index_path = read_only(
        cwd,
        [
            "rev-parse".to_owned(),
            "--path-format=absolute".to_owned(),
            "--git-path".to_owned(),
            format!("goat2-redo-index-{}", uuid::Uuid::new_v4().simple()),
        ],
    )
    .run()
    .await?
    .line();
    let temp = TempIndex(PathBuf::from(&index_path));
    let mut info: Vec<u8> = Vec::new();
    for (path, (mode, oid)) in &record.before {
        info.extend(format!("{mode:o} {oid}\tbefore/{path}\0").into_bytes());
    }
    info.extend(format!("100644 {after_oid}\tafter.json\0").into_bytes());
    Git::new(cwd, ["update-index", "-z", "--index-info"])
        .env("GIT_INDEX_FILE", &temp.0)
        .stdin(info)
        .run()
        .await?;
    let tree = durable(cwd, ["write-tree"])
        .env("GIT_INDEX_FILE", &temp.0)
        .run()
        .await?
        .line();
    drop(temp);
    let mut args = capture::durable_write();
    args.extend(["commit-tree".to_owned(), tree]);
    if let Some(parent) = &record.parent {
        args.extend(["-p".to_owned(), parent.clone()]);
    }
    // A nonce keeps each record (and so each redoId) unique: a redo of a redo can rebuild a
    // byte-identical tree. The phase trailer lets reloads keep Undo vs Redo straight.
    let message = format!(
        "GOAT checkpoint redo record\n\nGoat-Redo-Nonce: {}\nGoat-Redo-Phase: {}",
        uuid::Uuid::new_v4().simple(),
        phase_trailer_value(record.phase),
    );
    args.extend(["-m".to_owned(), message]);
    let mut commit_tree = Git::new(cwd, args);
    for (key, value) in AUTHOR_ENV {
        commit_tree = commit_tree.env(key, value);
    }
    let commit = commit_tree.run().await?.line();
    restore::update_undo_ref(cwd, slot, &commit).await?;
    let now = restore::now_unix_ms();
    if let Err(err) = restore::write_rescue_ref(cwd, &commit, now).await {
        tracing::warn!(target: "goat2_host_checkpoint::checkpoint", error = %err, "checkpoint redo rescue ref write failed");
    }
    restore::prune_expired_rescue_refs(cwd, now).await;
    Ok(commit)
}

/// Reads a redo record back.
pub(crate) async fn read_record(cwd: &Path, commit: &str) -> Result<Record, CheckpointPlanError> {
    let tree = read_only(cwd, ["ls-tree", "-r", "-z", "--full-tree", commit])
        .max_output(LIST_MAX_BYTES, Overflow::Error)
        .run()
        .await?;
    let mut record = Record::default();
    let mut after_oid = None;
    let unreadable = || unsupported("The redo record is unreadable.");
    for raw in tree.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let Some(tab) = raw.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let meta = String::from_utf8_lossy(&raw[..tab]).into_owned();
        let path = String::from_utf8_lossy(&raw[tab + 1..]).into_owned();
        let mut parts = meta.split(' ');
        let (Some(mode), Some(_), Some(oid)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if path == "after.json" {
            after_oid = Some(oid.to_owned());
        } else if let (Some(rest), Ok(mode)) =
            (path.strip_prefix("before/"), u32::from_str_radix(mode, 8))
        {
            if !is_safe_rel_path(rest) {
                return Err(unreadable());
            }
            record
                .before
                .insert(rest.to_owned(), (mode, oid.to_owned()));
        }
    }
    let after_oid = after_oid.ok_or_else(unreadable)?;
    let text = read_only(cwd, ["cat-file", "blob", &after_oid])
        .run()
        .await?
        .stdout;
    let file: AfterFile = serde_json::from_slice(&text).map_err(|_| unreadable())?;
    if file.v != 1 {
        return Err(unreadable());
    }
    for (path, state) in file.after {
        if !is_safe_rel_path(&path) {
            return Err(unreadable());
        }
        record
            .after
            .insert(path, decode_state(state.as_deref()).ok_or_else(unreadable)?);
    }
    let parent = read_only(cwd, ["rev-parse", "--verify", "-q", &format!("{commit}^1")])
        .allow_nonzero()
        .run()
        .await?;
    record.parent = (parent.code == 0 && !parent.line().is_empty()).then(|| parent.line());
    let body = read_only(cwd, ["show", "-s", "--format=%B", commit])
        .allow_nonzero()
        .run()
        .await?;
    record.phase = if body.code == 0 {
        parse_redo_phase(&body.text())
    } else {
        CheckpointRedoPhase::Restored
    };
    Ok(record)
}

/// Blob contents for `items` in order: raw, or through the checkout filters of the given path
/// (`cat-file --batch --filters`, as `git restore` writes a file). More than [WRITE_MAX_BYTES]
/// refuses `planTooLarge`.
pub(crate) async fn blob_bytes(
    cwd: &Path,
    items: &[(String, Option<String>)],
) -> Result<Vec<Vec<u8>>, CheckpointPlanError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let check = read_only(cwd, ["cat-file", "--batch-check"])
        .stdin(
            items
                .iter()
                .flat_map(|(o, _)| format!("{o}\n").into_bytes())
                .collect::<Vec<u8>>(),
        )
        .max_output(items.len() * 96 + 1024, Overflow::Error)
        .run()
        .await?;
    let total: usize = check
        .text()
        .lines()
        .filter_map(|l| l.split(' ').nth(2)?.parse::<usize>().ok())
        .sum();
    if total > WRITE_MAX_BYTES {
        return Err(CheckpointPlanError::refused(
            super::restore_isolation::refusal(
                goat2_contracts::CheckpointRestoreRefusalReason::PlanTooLarge,
                "This restore would write more file content than one restore applies. Rewind the conversation without restoring files instead.",
            ),
        ));
    }
    let mut out: Vec<Option<Vec<u8>>> = vec![None; items.len()];
    for filtered in [false, true] {
        let group: Vec<usize> = (0..items.len())
            .filter(|i| items[*i].1.is_some() == filtered)
            .collect();
        if group.is_empty() {
            continue;
        }
        let mut args = vec!["cat-file", "--batch"];
        if filtered {
            args.push("--filters");
        }
        let stdin: Vec<u8> = group
            .iter()
            .flat_map(|i| match &items[*i] {
                (oid, Some(path)) => format!("{oid} {path}\n").into_bytes(),
                (oid, None) => format!("{oid}\n").into_bytes(),
            })
            .collect();
        let batch = Git::new(cwd, args)
            .stdin(stdin)
            .max_output(2 * total + items.len() * 128 + 4096, Overflow::Error)
            .run()
            .await?;
        let parsed = parse_batch(&batch.stdout);
        if parsed.len() != group.len() {
            return Err(unsupported("git did not return every file of the restore."));
        }
        for (i, (_, bytes)) in group.into_iter().zip(parsed) {
            out[i] = Some(bytes);
        }
    }
    out.into_iter()
        .map(|bytes| {
            bytes.ok_or_else(|| unsupported("git did not return every file of the restore."))
        })
        .collect()
}

/// One path to change: what it must hold right before the change (else the apply stops), and
/// what to write (`None`: remove it).
#[derive(Debug, Clone)]
pub(crate) struct Change {
    pub path: String,
    pub expect: State,
    pub write: Option<(u32, Vec<u8>)>,
}

/// Applies `changes` (removals first). On an error, answers how many leading changes of the
/// removal-first order were applied, for the caller's recovery.
pub(crate) fn apply_changes(
    root: &Path,
    changes: &mut [Change],
    format: ObjectFormat,
    file_mode: bool,
    check: bool,
) -> Result<(), (usize, std::io::Error)> {
    changes.sort_by_key(|c| (c.write.is_some(), c.path.clone()));
    for (done, change) in changes.iter().enumerate() {
        let step = || -> std::io::Result<()> {
            if check {
                let (now, _) = read_state(root, &change.path, format)?;
                if !same_state(&now, &change.expect, file_mode) {
                    return Err(std::io::Error::other(format!(
                        "{} changed during the restore",
                        change.path
                    )));
                }
                // After all removals have run, a create must not collide with any on-disk entry
                // (including a differently cased file on a case-insensitive disk).
                if change.expect.is_none()
                    && change.write.is_some()
                    && std::fs::symlink_metadata(root.join(&change.path)).is_ok()
                {
                    return Err(std::io::Error::other(format!(
                        "{} already exists on disk (possible case variant)",
                        change.path
                    )));
                }
            }
            match &change.write {
                None => remove_path(root, &change.path),
                Some((mode, bytes)) => write_atomic(root, &change.path, *mode, bytes),
            }
        };
        step().map_err(|err| (done, err))?;
    }
    Ok(())
}

/// Creates the folders above `path`; a link, a file, or a differently cased folder in the way is
/// an error (never followed, never written into under another spelling).
fn ensure_parents(root: &Path, path: &str) -> std::io::Result<()> {
    let parts: Vec<&str> = path.split('/').collect();
    let mut at = root.to_path_buf();
    for part in &parts[..parts.len().saturating_sub(1)] {
        let parent = at.clone();
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_dir() => {
                let exact = std::fs::read_dir(&parent)?
                    .flatten()
                    .any(|entry| entry.file_name() == std::ffi::OsStr::new(part));
                if !exact {
                    return Err(std::io::Error::other(format!(
                        "{} exists with a different spelling on disk",
                        at.display()
                    )));
                }
            }
            Ok(_) => {
                return Err(std::io::Error::other(format!(
                    "{} is in the way of {path}",
                    at.display()
                )));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&at)?,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn write_atomic(root: &Path, path: &str, mode: u32, bytes: &[u8]) -> std::io::Result<()> {
    if !is_safe_rel_path(path) {
        return Err(std::io::Error::other(format!(
            "unsafe restore path: {path}"
        )));
    }
    ensure_parents(root, path)?;
    let full = root.join(path);
    let parent = full.parent().unwrap_or(root).to_path_buf();
    let name = full
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = parent.join(format!(
        ".{name}.goat2-restore-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ));
    let written = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        if mode == MODE_LINK {
            use std::os::unix::ffi::OsStrExt;
            std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(bytes), &temp)?;
            return Ok(());
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(if mode == MODE_EXEC { 0o777 } else { 0o666 });
        }
        #[cfg(not(unix))]
        let _ = mode;
        let mut file = options.open(&temp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()
    })();
    if let Err(err) = written.and_then(|()| std::fs::rename(&temp, &full)) {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    sync_dir(&parent);
    Ok(())
}

#[cfg(unix)]
fn remove_path(root: &Path, path: &str) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    if !is_safe_rel_path(path) {
        return Err(std::io::Error::other(format!(
            "unsafe restore path: {path}"
        )));
    }
    let root_c = CString::new(root.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::other("root path contains NUL"))?;
    // SAFETY: `root_c` is a valid NUL-terminated path; the returned fd is immediately owned.
    let root_fd = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `root_fd >= 0` is a freshly opened file descriptor owned exclusively here.
    let root_fd = unsafe { OwnedFd::from_raw_fd(root_fd) };

    let parts: Vec<&str> = path.split('/').collect();
    let Some((leaf, parents)) = parts.split_last() else {
        return Ok(());
    };
    // Walk parent directories component-by-component with O_NOFOLLOW so a concurrent symlink swap
    // on any parent component cannot redirect unlinkat outside the worktree.
    let mut chain: Vec<(OwnedFd, CString)> = Vec::with_capacity(parents.len());
    for part in parents {
        let name_c = CString::new(*part)
            .map_err(|_| std::io::Error::other("path component contains NUL"))?;
        let dir_fd = chain
            .last()
            .map_or(root_fd.as_raw_fd(), |(fd, _)| fd.as_raw_fd());
        // SAFETY: `dir_fd` is a valid open directory fd and `name_c` is NUL-terminated.
        let next = unsafe {
            libc::openat(
                dir_fd,
                name_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::NotFound {
                return Ok(());
            }
            return Err(err);
        }
        // SAFETY: `next >= 0` is a freshly opened directory fd owned exclusively here.
        chain.push((unsafe { OwnedFd::from_raw_fd(next) }, name_c));
    }

    let leaf_c =
        CString::new(*leaf).map_err(|_| std::io::Error::other("leaf component contains NUL"))?;
    let parent_fd = chain
        .last()
        .map_or(root_fd.as_raw_fd(), |(fd, _)| fd.as_raw_fd());
    // SAFETY: `parent_fd` is a pinned directory fd and `leaf_c` is a single component name.
    // `unlinkat(..., 0)` refuses to unlink a directory and never follows a leaf symlink.
    let rc = unsafe { libc::unlinkat(parent_fd, leaf_c.as_ptr(), 0) };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::NotFound {
            return Ok(());
        }
        return Err(err);
    }
    // SAFETY: `parent_fd` is a valid open directory fd.
    let _ = unsafe { libc::fsync(parent_fd) };

    while let Some((dir_fd, name_c)) = chain.pop() {
        drop(dir_fd);
        let upper_fd = chain
            .last()
            .map_or(root_fd.as_raw_fd(), |(fd, _)| fd.as_raw_fd());
        // SAFETY: `upper_fd` is a pinned parent directory fd and `name_c` is a single component.
        let rc = unsafe { libc::unlinkat(upper_fd, name_c.as_ptr(), libc::AT_REMOVEDIR) };
        if rc != 0 {
            break;
        }
        // SAFETY: `upper_fd` is a valid open directory fd.
        let _ = unsafe { libc::fsync(upper_fd) };
    }
    Ok(())
}

#[cfg(not(unix))]
fn remove_path(root: &Path, path: &str) -> std::io::Result<()> {
    if !is_safe_rel_path(path) {
        return Err(std::io::Error::other(format!(
            "unsafe restore path: {path}"
        )));
    }
    let full = root.join(path);
    match std::fs::symlink_metadata(&full) {
        Ok(meta) if meta.is_dir() => {
            return Err(std::io::Error::other(format!("{path} is a folder")));
        }
        Ok(_) => std::fs::remove_file(&full)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    }
    let mut at = full.parent().map(Path::to_path_buf);
    while let Some(dir) = at {
        if dir == root || !dir.starts_with(root) || std::fs::remove_dir(&dir).is_err() {
            break;
        }
        at = dir.parent().map(Path::to_path_buf);
    }
    sync_dir(full.parent().unwrap_or(root));
    Ok(())
}
