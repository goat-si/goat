use super::policy::{
    canonicalize_clean, has_valid_root_syntax, is_sensitive_upload_path, is_too_broad_root,
    path_eq_fs, path_inside_fs, verify_non_symlink_dir,
};
use std::fs;
use std::path::{Path, PathBuf};

/// Directory name directly under `<data_dir>` holding isolated per-thread agent browser downloads.
pub const AGENT_DOWNLOADS_DIR_NAME: &str = "agent-downloads";

/// Deterministic, traversal-safe directory name for a thread's isolated agent download folder.
///
/// Mirrors `agentDownloadsBucket` in `apps/desktop/src/preview/Downloads.ts` byte-for-byte.
pub fn agent_downloads_bucket(thread_id: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let raw_prefix: String = thread_id
        .chars()
        .take(16)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let prefix = raw_prefix.trim_matches(['_', '-']);
    let prefix = if prefix.is_empty() { "thread" } else { prefix };
    let digest = Sha256::digest(thread_id.as_bytes());
    let mut hex = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("t-{prefix}-{hex}")
}

/// Base directory under `<data_dir>` containing isolated per-thread agent download folders.
pub fn agent_downloads_root(data_dir: &Path) -> PathBuf {
    data_dir.join(AGENT_DOWNLOADS_DIR_NAME)
}

/// Host-provisioned isolated agent download directory for `thread_id` under `<data_dir>`.
pub fn agent_downloads_dir_for_thread(data_dir: &Path, thread_id: &str) -> PathBuf {
    agent_downloads_root(data_dir).join(agent_downloads_bucket(thread_id))
}

/// Classification of an upload root candidate.
#[derive(Debug, Clone)]
pub enum UploadRootKind {
    /// The thread's workspace or managed worktree directory.
    Workspace,
    /// A host-provisioned directory (thread scratch or agent download bucket) whose canonical path
    /// must remain strictly inside the canonical `parent` directory without traversing symlinks.
    Provisioned { parent: PathBuf },
}

/// A candidate root evaluated before admission to `upload_roots`.
#[derive(Debug, Clone)]
pub struct UploadRootCandidate {
    pub path: PathBuf,
    pub kind: UploadRootKind,
}

/// Host boundary policy applied when admitting candidate upload roots.
#[derive(Debug, Clone, Default)]
pub struct UploadRootPolicy {
    pub home: Option<PathBuf>,
    pub data_dirs: Vec<PathBuf>,
    pub managed_worktrees: Vec<PathBuf>,
}

/// Inputs for resolving the complete authorized `upload_roots` set for a thread or REPL session.
pub struct ThreadUploadRootInput<'a> {
    pub thread_id: &'a str,
    pub workspace_cwd: Option<&'a Path>,
    pub thread_scratch: Option<&'a Path>,
    pub scratch_parent: Option<&'a Path>,
    pub home: Option<&'a Path>,
    pub data_dir: &'a Path,
}

#[cfg(windows)]
fn legacy_home_env() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn create_private_dir_if_missing(dir: &Path) -> bool {
    if !has_valid_root_syntax(dir) {
        return false;
    }
    match fs::symlink_metadata(dir) {
        Ok(meta) => !meta.file_type().is_symlink() && meta.is_dir(),
        Err(_) => {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            match builder.create(dir) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    fs::symlink_metadata(dir)
                        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_dir())
                }
                Err(_) => false,
            }
        }
    }
}

/// Ensures `<data_dir>/agent-downloads/<bucket>` exists with private permissions (`0700` on Unix)
/// and without following symlinks, returning its canonical path when safe.
pub fn provision_thread_agent_downloads_dir(data_dir: &Path, thread_id: &str) -> Option<PathBuf> {
    if thread_id.trim().is_empty() {
        return None;
    }
    let canonical_data = verify_non_symlink_dir(data_dir)?;
    let parent = agent_downloads_root(&canonical_data);
    if !create_private_dir_if_missing(&parent) {
        return None;
    }
    let canonical_parent = verify_non_symlink_dir(&parent)?;
    if !path_inside_fs(&canonical_parent, &canonical_data)
        || path_eq_fs(&canonical_parent, &canonical_data)
    {
        return None;
    }
    let bucket = canonical_parent.join(agent_downloads_bucket(thread_id));
    if !create_private_dir_if_missing(&bucket) {
        return None;
    }
    let canonical_bucket = verify_non_symlink_dir(&bucket)?;
    if !path_inside_fs(&canonical_bucket, &canonical_parent)
        || path_eq_fs(&canonical_bucket, &canonical_parent)
    {
        return None;
    }
    Some(canonical_bucket)
}

/// Evaluates `candidates` against `policy` and returns deduplicated canonical directories that are
/// safe to pass as `upload_roots` (fail-closed on any symlinked, broad, sensitive, or escaped root).
pub fn resolve_safe_upload_roots(
    candidates: &[UploadRootCandidate],
    policy: &UploadRootPolicy,
) -> Vec<PathBuf> {
    let canonical_data_dirs: Vec<PathBuf> = policy
        .data_dirs
        .iter()
        .filter_map(|d| canonicalize_clean(d).ok())
        .collect();
    let canonical_worktrees: Vec<PathBuf> = policy
        .managed_worktrees
        .iter()
        .filter_map(|d| canonicalize_clean(d).ok())
        .collect();

    let mut out: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    let legacy = legacy_home_env();
    for candidate in candidates {
        let Some(canonical) = verify_non_symlink_dir(&candidate.path) else {
            continue;
        };
        let check_personal = matches!(candidate.kind, UploadRootKind::Workspace);
        #[cfg(windows)]
        if is_too_broad_root(&canonical, legacy.as_deref(), check_personal) {
            continue;
        }
        if is_too_broad_root(&canonical, policy.home.as_deref(), check_personal)
            || is_sensitive_upload_path(&canonical)
        {
            continue;
        }
        let admitted = match &candidate.kind {
            UploadRootKind::Workspace => {
                let in_data = canonical_data_dirs
                    .iter()
                    .any(|d| path_inside_fs(&canonical, d));
                let in_managed_worktree = canonical_worktrees
                    .iter()
                    .any(|w| path_inside_fs(&canonical, w) && !path_eq_fs(&canonical, w));
                !in_data || in_managed_worktree
            }
            UploadRootKind::Provisioned { parent } => {
                let Some(canonical_parent) = verify_non_symlink_dir(parent) else {
                    continue;
                };
                path_inside_fs(&canonical, &canonical_parent)
                    && !path_eq_fs(&canonical, &canonical_parent)
            }
        };
        if admitted && !out.iter().any(|existing| path_eq_fs(existing, &canonical)) {
            out.push(canonical);
        }
    }
    out
}

/// Resolves the host home directory from an explicit override or `HOME` / `USERPROFILE`.
pub fn resolve_host_home(explicit: Option<&Path>) -> Option<PathBuf> {
    explicit
        .map(Path::to_path_buf)
        .or_else(goat2_engine_api::home::host_home)
}

/// Convenience wrapper for host entrypoints (`screen.run`, REPL) that resolves workspace,
/// host-provisioned worktree scratch, and per-thread agent downloads directories in one call.
pub fn resolve_for_thread(
    thread_id: &str,
    workspace_cwd: Option<&str>,
    thread_scratch: Option<&Path>,
    home: Option<&Path>,
    data_dir: &Path,
) -> Vec<PathBuf> {
    let cwd = workspace_cwd
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(Path::new);
    let scratch_parent = thread_scratch.map(|_| match home {
        Some(h) if !h.as_os_str().is_empty() => h.join(".cache").join("goat2").join("scratch"),
        _ => data_dir.join("scratch"),
    });
    resolve_thread_upload_roots(ThreadUploadRootInput {
        thread_id,
        workspace_cwd: cwd,
        thread_scratch,
        scratch_parent: scratch_parent.as_deref(),
        home,
        data_dir,
    })
}

/// Resolves the authorized `upload_roots` for a thread or REPL session: its validated workspace
/// root (if any), its host-provisioned worktree scratch directory (if present), and its
/// host-provisioned isolated agent download directory (`<data_dir>/agent-downloads/<bucket>`).
pub fn resolve_thread_upload_roots(input: ThreadUploadRootInput<'_>) -> Vec<PathBuf> {
    let mut data_dirs = vec![input.data_dir.to_path_buf()];
    let mut managed_worktrees = vec![input.data_dir.join("worktrees")];
    let homes = input.home.into_iter();
    #[cfg(windows)]
    let legacy = legacy_home_env();
    #[cfg(windows)]
    let homes = homes.chain(legacy.as_deref());
    for home in homes {
        for name in [".goat", ".goat2", ".goat2-dev", ".goat2-release"] {
            let dir = home.join(name);
            managed_worktrees.push(dir.join("worktrees"));
            data_dirs.push(dir);
        }
    }
    let policy = UploadRootPolicy {
        home: input.home.map(Path::to_path_buf),
        data_dirs,
        managed_worktrees,
    };

    let mut candidates = Vec::new();
    if let Some(cwd) = input.workspace_cwd {
        candidates.push(UploadRootCandidate {
            path: cwd.to_path_buf(),
            kind: UploadRootKind::Workspace,
        });
    }
    if let (Some(scratch), Some(parent)) = (input.thread_scratch, input.scratch_parent) {
        candidates.push(UploadRootCandidate {
            path: scratch.to_path_buf(),
            kind: UploadRootKind::Provisioned {
                parent: parent.to_path_buf(),
            },
        });
    }
    if let Some(dl_dir) = provision_thread_agent_downloads_dir(input.data_dir, input.thread_id) {
        candidates.push(UploadRootCandidate {
            path: dl_dir,
            kind: UploadRootKind::Provisioned {
                parent: agent_downloads_root(input.data_dir),
            },
        });
    }
    resolve_safe_upload_roots(&candidates, &policy)
}
