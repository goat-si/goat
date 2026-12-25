//! The managed worktree folder.
//!
//! Ported from v1 `apps/server/src/worktreesDirectory.ts` (whole file). The default folder is
//! `<data dir>/worktrees`, as v1's `<GOAT home>/worktrees` (`config.ts:169`); the setting
//! `worktreesDirectory` (`settings.ts:1208`) moves it, and an unusable setting falls back to the
//! default with the reason, so callers can warn.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

/// v1 `WorktreesDirectoryUnavailableReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnavailableReason {
    Invalid,
    Missing,
    NotADirectory,
    NotWritable,
    Unmounted,
}

impl UnavailableReason {
    /// v1 `describeWorktreesDirectoryUnavailable` (`worktreesDirectoryStatus.ts:30-44`).
    pub fn describe(self) -> &'static str {
        match self {
            Self::Invalid => "is not an absolute folder on this machine",
            Self::Missing => "does not exist and its parent folder is missing",
            Self::NotADirectory => "is not a folder",
            Self::NotWritable => "is not writable",
            Self::Unmounted => "is on a drive that is not connected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Unavailable {
    pub reason: UnavailableReason,
    pub path: Option<PathBuf>,
}

/// v1 `WorktreesDirectoryStatus`: the setting as typed, the folder that will be used, and why
/// the setting was not used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesDirectoryStatus {
    pub configured: String,
    pub directory: PathBuf,
    pub unavailable: Option<Unavailable>,
}

/// v1 `expandHomePath`: `~` and `~/…` name the home folder.
fn expand_home(setting: &str, home: Option<&Path>) -> PathBuf {
    match (setting, home) {
        ("~", Some(h)) => h.to_path_buf(),
        (s, Some(h)) if s.starts_with("~/") => h.join(&s[2..]),
        (s, _) => PathBuf::from(s),
    }
}

/// Node's `path.resolve` for an absolute path: `.` and `..` applied lexically.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() {
                    out.push(c);
                }
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// `worktreesDirectory.ts:17-30`: the folder a setting names, or `None` for a filesystem root or a
/// setting that is not absolute on this host. An empty setting is the default.
pub fn resolve_worktrees_directory(
    setting: &str,
    default_dir: &Path,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if setting.is_empty() {
        return Some(default_dir.to_path_buf());
    }
    let expanded = expand_home(setting, home);
    if !expanded.is_absolute() {
        return None;
    }
    let resolved = normalize(&expanded);
    if is_filesystem_root(&resolved) {
        None
    } else {
        Some(resolved)
    }
}

/// `worktreesDirectory.ts:33-35`.
pub fn is_filesystem_root(directory: &Path) -> bool {
    directory.parent().is_none()
}

/// `worktreesDirectory.ts:38`: folders whose entries are mount points.
const MOUNT_CONTAINERS: [&str; 4] = ["/Volumes", "/mnt", "/media", "/run/media"];

fn is_under_mount_container(directory: &Path) -> bool {
    MOUNT_CONTAINERS
        .iter()
        .any(|c| directory.starts_with(c) && directory != Path::new(c))
}

fn writable(target: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(target.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: a valid NUL-terminated path.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(target).is_ok_and(|m| !m.permissions().readonly())
    }
}

/// `worktreesDirectory.ts:44-82`: whether `directory` can hold new worktrees, creating nothing.
/// A missing folder is fine when its parent is an existing writable folder (`git worktree add`
/// creates the leaf). Below a mount container such as `/Volumes` a missing entry means the drive
/// is not connected, and creating it would leave a folder that hides the drive when it returns.
pub fn check_worktrees_directory(directory: &Path) -> Option<UnavailableReason> {
    if let Ok(meta) = std::fs::metadata(directory) {
        if !meta.is_dir() {
            return Some(UnavailableReason::NotADirectory);
        }
        return (!writable(directory)).then_some(UnavailableReason::NotWritable);
    }
    let parent = directory.parent().unwrap_or(directory);
    if is_under_mount_container(directory) {
        // A drive's own root may be configured; it is never created here.
        if MOUNT_CONTAINERS.iter().any(|c| parent == Path::new(c))
            || parent.parent() == Some(Path::new("/run/media"))
        {
            return Some(UnavailableReason::Unmounted);
        }
        if !parent.exists() {
            return Some(UnavailableReason::Unmounted);
        }
    }
    match std::fs::metadata(parent) {
        Ok(meta) if meta.is_dir() => (!writable(parent)).then_some(UnavailableReason::NotWritable),
        _ => Some(UnavailableReason::Missing),
    }
}

fn real_or(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| normalize(path))
}

fn inside(root: &Path, target: &Path) -> bool {
    target.starts_with(root)
}

/// `worktreesDirectory.ts:89-150`: where the next worktree goes — the configured folder when it
/// is usable, else `default_dir` with the reason. The default is not checked: it lives in the
/// GOAT data dir, which must be writable. System temp folders that cleaners empty are refused,
/// unless the data dir itself lives there (tests, sandboxes).
pub fn resolve_available_worktrees_directory(
    setting: &str,
    default_dir: &Path,
    home: Option<&Path>,
) -> WorktreesDirectoryStatus {
    let status = |directory: &Path, unavailable| WorktreesDirectoryStatus {
        configured: setting.to_string(),
        directory: directory.to_path_buf(),
        unavailable,
    };
    if setting.is_empty() {
        return status(default_dir, None);
    }
    let Some(configured) = resolve_worktrees_directory(setting, default_dir, home) else {
        return status(
            default_dir,
            Some(Unavailable {
                reason: UnavailableReason::Invalid,
                path: None,
            }),
        );
    };
    let location = real_or(&configured);
    let temp_roots = ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"];
    let mut roots: Vec<PathBuf> = temp_roots.iter().map(PathBuf::from).collect();
    roots.extend(temp_roots.iter().map(|r| real_or(Path::new(r))));
    let default_locations = [normalize(default_dir), real_or(default_dir)];
    let home_is_temporary = roots
        .iter()
        .any(|root| default_locations.iter().any(|d| inside(root, d)));
    if !home_is_temporary
        && roots
            .iter()
            .any(|root| inside(root, &location) || inside(root, &configured))
    {
        return status(
            default_dir,
            Some(Unavailable {
                reason: UnavailableReason::Invalid,
                path: Some(configured),
            }),
        );
    }
    match check_worktrees_directory(&configured) {
        None => status(&configured, None),
        Some(reason) => status(
            default_dir,
            Some(Unavailable {
                reason,
                path: Some(configured),
            }),
        ),
    }
}

/// `worktreesDirectory.ts:152-168`: every folder GOAT has created worktrees in — the default, the
/// current setting and earlier settings.
pub fn managed_worktrees_directories(
    current: &str,
    previous: &[String],
    default_dir: &Path,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = vec![default_dir.to_path_buf()];
    for setting in std::iter::once(current).chain(previous.iter().map(String::as_str)) {
        if let Some(d) = resolve_worktrees_directory(setting, default_dir, home)
            && !dirs.contains(&d)
        {
            dirs.push(d);
        }
    }
    dirs
}

/// Git's symlink-following location: the nearest real ancestor plus the missing components
/// (`worktreesDirectory.ts:178-187`).
fn real_location(target: &Path) -> PathBuf {
    match std::fs::canonicalize(target) {
        Ok(real) => real,
        Err(_) => match (target.parent(), target.file_name()) {
            (Some(parent), Some(name)) => real_location(parent).join(name),
            _ => target.to_path_buf(),
        },
    }
}

/// `worktreesDirectory.ts:170-216`: whether a client-given path is a GOAT-managed worktree. Only
/// absolute, already-normalized paths count (a `..` would be applied after git follows a
/// symlink but before canonicalize does, so the two would disagree).
pub fn is_managed_worktree_path(worktree_path: &Path, roots: &[PathBuf]) -> bool {
    if !worktree_path.is_absolute() || normalize(worktree_path) != worktree_path {
        return false;
    }
    let candidate = real_location(worktree_path);
    roots
        .iter()
        .any(|root| is_managed_worktree_location(&real_location(root), &candidate))
}

/// `worktreesDirectory.ts:218-228`: exactly `<root>/<repository>/<name>`.
pub fn is_managed_worktree_location(root: &Path, candidate: &Path) -> bool {
    if is_filesystem_root(root) {
        return false;
    }
    let Ok(relative) = candidate.strip_prefix(root) else {
        return false;
    };
    let parts: Vec<_> = relative.components().collect();
    parts.len() == 2 && parts.iter().all(|c| matches!(c, Component::Normal(_)))
}

/// Real paths compared the way APFS (and NTFS) does: after symlinks, without case
/// (owner 2026-11-29, PRD part5/mcp §6). Linux compares case-sensitively.
pub fn same_real_path(a: &Path, b: &Path) -> bool {
    let fold = |p: &Path| {
        let s = real_location(p).to_string_lossy().into_owned();
        if cfg!(target_os = "linux") {
            s
        } else {
            s.to_lowercase()
        }
    };
    fold(a) == fold(b)
}

/// The scratch folders' root, beside the managed worktrees: `<data dir>/scratch`.
pub fn scratch_root(default_dir: &Path) -> PathBuf {
    default_dir.parent().unwrap_or(default_dir).join("scratch")
}

/// Returns whether `path` contains the `.cache/goat2/scratch` cache hierarchy.
fn has_cache_scratch_hierarchy(path: &Path) -> bool {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    parts
        .windows(3)
        .any(|w| w[0] == ".cache" && w[1] == "goat2" && w[2] == "scratch")
}

/// Returns `true` when `path` points to a raw system temp directory (such as `/tmp` or
/// `/private/tmp`) rather than a dedicated `.cache/goat2/scratch` cache subtree.
pub fn is_raw_tmp_path(path: &Path) -> bool {
    let normalized = normalize(path);
    let real = real_or(&normalized);
    let temp_dir = std::env::temp_dir();
    let mut temp_roots: Vec<PathBuf> = ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    temp_roots.push(normalize(&temp_dir));
    let mut expanded = temp_roots.clone();
    for root in &temp_roots {
        expanded.push(real_or(root));
    }

    let check_candidate = |candidate: &Path| {
        if expanded.iter().any(|root| candidate == root.as_path()) {
            return true;
        }
        if expanded.iter().any(|root| inside(root, candidate)) {
            return !has_cache_scratch_hierarchy(candidate);
        }
        false
    };

    check_candidate(&normalized) || check_candidate(&real)
}

/// Validates that a scratch directory path is absolute and never targets a raw `/tmp` path.
pub fn validate_scratch_path(path: &Path) -> std::io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("scratch path must be absolute: {}", path.display()),
        ));
    }
    let normalized = normalize(path);
    if is_raw_tmp_path(&normalized) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "scratch path must live under ~/.cache/goat2/scratch, never directly in a temp directory: {}",
                normalized.display()
            ),
        ));
    }
    Ok(normalized)
}

/// Resolves the scratch root: `<home>/.cache/goat2/scratch` when `home` is available,
/// falling back to `<data dir>/scratch` otherwise.
pub fn cache_scratch_root(home: Option<&Path>, default_dir: &Path) -> PathBuf {
    if let Some(home) = home.filter(|h| !h.as_os_str().is_empty()) {
        normalize(&home.join(".cache").join("goat2").join("scratch"))
    } else {
        scratch_root(default_dir)
    }
}

/// A worktree's own scratch folder (`GOAT_SCRATCH`): named by the worktree folder and a
/// deterministic SHA-256 prefix of its real path, so two worktrees never share one.
pub fn scratch_dir(scratch_root: &Path, worktree: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let real = real_location(worktree);
    let digest = Sha256::digest(real.to_string_lossy().as_bytes());
    let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    let name = worktree
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "worktree".into());
    scratch_root.join(format!("{name}-{hex}"))
}

/// Resolves and validates the per-worktree scratch directory under `~/.cache/goat2/scratch/`.
pub fn resolve_worktree_scratch_dir(
    home: Option<&Path>,
    default_dir: &Path,
    worktree: &Path,
) -> std::io::Result<PathBuf> {
    let root = cache_scratch_root(home, default_dir);
    let dir = scratch_dir(&root, worktree);
    if home.is_some() {
        validate_scratch_path(&dir)
    } else {
        if !dir.is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("scratch path must be absolute: {}", dir.display()),
            ));
        }
        let normalized_root = normalize(&root);
        let temp_dir = normalize(&std::env::temp_dir());
        let raw_roots = [
            PathBuf::from("/tmp"),
            PathBuf::from("/private/tmp"),
            PathBuf::from("/var/tmp"),
            PathBuf::from("/private/var/tmp"),
            temp_dir,
        ];
        if raw_roots
            .iter()
            .any(|r| normalized_root == *r || real_or(&normalized_root) == real_or(r))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "scratch root cannot be a raw system temp directory: {}",
                    normalized_root.display()
                ),
            ));
        }
        Ok(normalize(&dir))
    }
}

/// Marks a folder GOAT fills with build output so Spotlight does not index it and Time Machine
/// does not back it up (PRD part5/parallel-worktrees §2, as Codex CLI `paths.rs:17-23`). Creates
/// the folder and the `.metadata_never_index` marker; the Time Machine exclusion is set once, when
/// the marker is new. Nothing is ever deleted. Best effort: a failure is logged.
pub async fn ensure_unindexed(dir: &Path) {
    let marker = dir.join(".metadata_never_index");
    if marker.exists() {
        return;
    }
    match std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&marker, b"")) {
        Err(e) => {
            tracing::warn!(dir = %dir.display(), error = %e, "could not mark folder for Spotlight")
        }
        Ok(()) => exclude_from_time_machine(dir),
    }
}

/// `tmutil addexclusion`, in the background: tmutil can take seconds and a worktree never waits
/// for it.
#[cfg(all(target_os = "macos", not(test)))]
fn exclude_from_time_machine(dir: &Path) {
    let dir = dir.to_path_buf();
    tokio::spawn(async move {
        let tmutil = goat2_host_kit::fenced_start::system_command_off_runtime("tmutil").await;
        let mut tmutil = match tmutil {
            Ok(tmutil) => tmutil,
            Err(error) => {
                goat2_host_kit::fenced_start::log_refusal("tmutil", &error);
                tracing::warn!(dir = %dir.display(), %error, "tmutil addexclusion failed");
                return;
            }
        };
        tmutil
            .arg("addexclusion")
            .arg(&dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let run = goat2_engine_api::spawn_guard::tokio_status(&mut tmutil);
        if !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(30), run).await,
            Ok(Ok(s)) if s.success()
        ) {
            tracing::warn!(dir = %dir.display(), "tmutil addexclusion failed");
        }
    });
}

/// Unit tests and other systems leave Time Machine alone.
#[cfg(not(all(target_os = "macos", not(test))))]
fn exclude_from_time_machine(_dir: &Path) {}
