//! Atomic multi-repo nested-worktree preflight before deleting any companion repository.
//!
//! Before removing any repository belonging to a multi-repo workspace, every companion repository
//! is preflighted against all registered workspace roots using canonical `realpath` comparison.
//! Paths targeting unmounted external volumes or stopped WSL distributions are normalized
//! passively (without touching the mount or starting WSL) so deletion preflight never wakes
//! dormant volumes or distributions, and any nested active worktree in any companion repository
//! refuses the entire multi-repo removal atomically.

use std::path::{Component, Path, PathBuf};

use super::directory::normalize;

/// One companion repository blocked from deletion by a nested active registered workspace root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiRepoNestedWorktreeBlocker {
    pub companion_repo: PathBuf,
    pub active_worktree_root: PathBuf,
}

/// Atomic refusal returned when preflight detects nested active worktrees in a multi-repo delete.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MultiRepoDeleteRefusal {
    #[error("{reason}")]
    NestedActiveWorktree {
        blockers: Vec<MultiRepoNestedWorktreeBlocker>,
        reason: String,
    },
    #[error("repository deletion failed for {repo}: {detail}")]
    DeleteFailed { repo: PathBuf, detail: String },
}

impl MultiRepoDeleteRefusal {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NestedActiveWorktree { .. } => "nested_active_worktree",
            Self::DeleteFailed { .. } => "delete_failed",
        }
    }
}

/// Whether a path lies on a local disk, a mounted external volume, or an unmounted/blocked volume
/// that must never be touched by `canonicalize` or `stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalVolumeStatus {
    Local,
    MountedExternal,
    UnmountedOrBlockedExternal,
}

/// Passive lifecycle state of a WSL distribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WslDistroStatus {
    Running,
    StoppedOrUnknown,
}

/// Passive path-safety oracle deciding whether a path may be resolved via `std::fs::canonicalize`
/// without waking an unmounted external volume or a stopped WSL distribution.
pub trait PathSafetyOracle: Send + Sync {
    fn external_volume_status(&self, path: &Path) -> ExternalVolumeStatus;
    fn wsl_distro_status(&self, distro: &str) -> WslDistroStatus;
}

/// Production passive oracle: inspects OS mount tables, `external_volume` / `fs_gate` state, and
/// lexical WSL UNC syntax without ever touching an unmounted volume or spawning `wsl.exe`.
#[derive(Debug, Default, Clone, Copy)]
pub struct HostPathSafetyOracle;

/// Known mount container prefixes whose direct children are mount points.
const MOUNT_CONTAINERS: &[&str] = &["/Volumes", "/mnt", "/media", "/run/media"];

impl PathSafetyOracle for HostPathSafetyOracle {
    fn external_volume_status(&self, path: &Path) -> ExternalVolumeStatus {
        if let Some(_volume) = goat2_engine_api::external_volume::volume_of(path) {
            if !goat2_engine_api::external_volume::background_may_read(path)
                || super::fs_gate::is_not_responding(path)
            {
                return ExternalVolumeStatus::UnmountedOrBlockedExternal;
            }
            return ExternalVolumeStatus::MountedExternal;
        }
        if is_unmounted_container_path(path) {
            return ExternalVolumeStatus::UnmountedOrBlockedExternal;
        }
        ExternalVolumeStatus::Local
    }

    fn wsl_distro_status(&self, _distro: &str) -> WslDistroStatus {
        // Passive checks never invoke `wsl.exe` (which wakes the WSL service). Treat WSL UNC
        // paths as non-canonicalizable on disk and compare them via canonical lexical WSL form.
        WslDistroStatus::StoppedOrUnknown
    }
}

fn is_under_mount_container(path: &Path) -> Option<PathBuf> {
    for container in MOUNT_CONTAINERS {
        let base = Path::new(container);
        let Ok(rel) = path.strip_prefix(base) else {
            continue;
        };
        let mut comps = rel.components();
        let first = comps.next()?;
        let Component::Normal(first_name) = first else {
            continue;
        };
        if *container == "/run/media" {
            let Some(Component::Normal(second_name)) = comps.next() else {
                return Some(base.join(first_name));
            };
            return Some(base.join(first_name).join(second_name));
        }
        return Some(base.join(first_name));
    }
    None
}

fn is_unmounted_container_path(path: &Path) -> bool {
    let Some(mount_root) = is_under_mount_container(path) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        // On macOS, `external_volume::volume_of` already checked the mount table via getfsstat.
        // Reaching here under `/Volumes/<name>` means the volume is not currently mounted.
        let _ = mount_root;
        path.starts_with("/Volumes/")
    }
    #[cfg(target_os = "linux")]
    {
        // Read the kernel virtual mount table without touching the mount point itself.
        !linux_mount_is_active(&mount_root)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = mount_root;
        false
    }
}

#[cfg(target_os = "linux")]
fn linux_mount_is_active(mount_root: &Path) -> bool {
    let Ok(table) = std::fs::read_to_string("/proc/mounts") else {
        return false;
    };
    let target = mount_root.to_string_lossy();
    table.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let _source = fields.next();
        let Some(point) = fields.next() else {
            return false;
        };
        let Some(fstype) = fields.next() else {
            return false;
        };
        // Treat autofs stubs as unmounted so `canonicalize` never triggers an automount wake.
        fstype != "autofs" && unescape_proc_mount_path(point) == target
    })
}

#[cfg(target_os = "linux")]
fn unescape_proc_mount_path(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// Canonical representation for safe containment comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ComparablePath {
    /// Canonical lexical WSL path: distro lowercased, POSIX path segments normalized.
    Wsl {
        distro_lower: String,
        segments: Vec<String>,
    },
    /// Filesystem path: canonical `realpath` for safe local/mounted paths, or pure lexical
    /// normalized path for unmounted/blocked external volumes (zero disk I/O on the volume).
    Filesystem { segments: Vec<String> },
}

/// Parse a WSL UNC path (`\\wsl$\<distro>\...`, `\\wsl.localhost\<distro>\...`, or verbatim
/// `\\?\UNC\wsl...`) without touching the filesystem.
fn parse_wsl_unc_lexical(path: &Path) -> Option<(String, Vec<String>)> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    let normalized = if let Some(rest) = trimmed
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| trimmed.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{rest}")
    } else if let Some(rest) = trimmed
        .strip_prefix("//?/UNC/")
        .or_else(|| trimmed.strip_prefix("//?/unc/"))
    {
        format!(r"\\{}", rest.replace('/', r"\"))
    } else if trimmed.starts_with("//wsl$/")
        || trimmed.starts_with("//wsl.localhost/")
        || trimmed.starts_with("//WSL$/")
        || trimmed.starts_with("//WSL.LOCALHOST/")
    {
        trimmed.replace('/', r"\")
    } else {
        trimmed.to_owned()
    };

    let parsed = goat2_host_kit::wsl::windows_unc_to_wsl_path(&normalized).ok()?;
    let mut segments = Vec::new();
    for part in parsed.linux_path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            seg => segments.push(seg.to_owned()),
        }
    }
    Some((parsed.distro.to_ascii_lowercase(), segments))
}

/// Detect a local symlink whose target is a WSL UNC path before following it, so canonicalizing a
/// local alias never wakes a stopped WSL distribution.
fn linked_wsl_unc_lexical(path: &Path) -> Option<(String, Vec<String>)> {
    if !path.is_absolute() {
        return None;
    }
    let mut prefix = PathBuf::new();
    let components: Vec<Component<'_>> = path.components().collect();
    for (idx, comp) in components.iter().enumerate() {
        prefix.push(comp.as_os_str());
        if matches!(comp, Component::RootDir | Component::Prefix(_)) {
            continue;
        }
        let Ok(target) = std::fs::read_link(&prefix) else {
            continue;
        };
        if let Some((distro, mut segs)) = parse_wsl_unc_lexical(&target) {
            for tail in &components[idx + 1..] {
                match tail {
                    Component::Normal(s) => segs.push(s.to_string_lossy().into_owned()),
                    Component::ParentDir => {
                        segs.pop();
                    }
                    _ => {}
                }
            }
            return Some((distro, segs));
        }
    }
    None
}

fn canonical_local_realpath(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(real) => goat2_engine_api::verbatim::plain_path(&real).into_owned(),
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if parent != path => {
                canonical_local_realpath(parent).join(name)
            }
            _ => normalize(path),
        },
    }
}

fn filesystem_segments(path: &Path) -> Vec<String> {
    let plain = goat2_engine_api::verbatim::plain_path(path);
    let normalized = normalize(&plain);
    let mut segments = Vec::new();
    for comp in normalized.components() {
        match comp {
            Component::Prefix(prefix) => {
                let s = prefix.as_os_str().to_string_lossy().into_owned();
                segments.push(if cfg!(target_os = "linux") {
                    s
                } else {
                    s.to_lowercase()
                });
            }
            Component::RootDir => {
                segments.push("/".to_owned());
            }
            Component::Normal(part) => {
                let s = part.to_string_lossy().into_owned();
                segments.push(if cfg!(target_os = "linux") {
                    s
                } else {
                    s.to_lowercase()
                });
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    segments
}

fn resolve_comparable(path: &Path, oracle: &dyn PathSafetyOracle) -> ComparablePath {
    if let Some((distro, segments)) = parse_wsl_unc_lexical(path) {
        // Even if an oracle marks a distro Running on Linux/cross-platform tests, UNC paths do
        // not exist on non-Windows filesystems; only canonicalize when running on Windows and the
        // oracle explicitly confirms the distro is already running.
        #[cfg(windows)]
        if oracle.wsl_distro_status(&distro) == WslDistroStatus::Running {
            let real = canonical_local_realpath(path);
            if let Some((real_distro, real_segments)) = parse_wsl_unc_lexical(&real) {
                return ComparablePath::Wsl {
                    distro_lower: real_distro,
                    segments: real_segments,
                };
            }
        }
        #[cfg(not(windows))]
        let _ = oracle.wsl_distro_status(&distro);
        return ComparablePath::Wsl {
            distro_lower: distro,
            segments,
        };
    }

    match oracle.external_volume_status(path) {
        ExternalVolumeStatus::UnmountedOrBlockedExternal => {
            // Never touch the unmounted/blocked external volume with `canonicalize` or `read_link`.
            return ComparablePath::Filesystem {
                segments: filesystem_segments(path),
            };
        }
        ExternalVolumeStatus::Local | ExternalVolumeStatus::MountedExternal => {}
    }

    // Check local symlink aliases pointing at WSL UNC paths before following them.
    if let Some((distro, segments)) = linked_wsl_unc_lexical(path) {
        let _ = oracle.wsl_distro_status(&distro);
        return ComparablePath::Wsl {
            distro_lower: distro,
            segments,
        };
    }

    let real = canonical_local_realpath(path);
    ComparablePath::Filesystem {
        segments: filesystem_segments(&real),
    }
}

/// True when `active_root` equals `companion_repo` or is strictly nested inside `companion_repo`.
fn hosts_nested_or_equal(companion_repo: &ComparablePath, active_root: &ComparablePath) -> bool {
    match (companion_repo, active_root) {
        (
            ComparablePath::Wsl {
                distro_lower: repo_distro,
                segments: repo_segs,
            },
            ComparablePath::Wsl {
                distro_lower: root_distro,
                segments: root_segs,
            },
        ) => {
            repo_distro == root_distro
                && !repo_segs.is_empty()
                && root_segs.len() >= repo_segs.len()
                && root_segs[..repo_segs.len()] == repo_segs[..]
        }
        (
            ComparablePath::Filesystem {
                segments: repo_segs,
            },
            ComparablePath::Filesystem {
                segments: root_segs,
            },
        ) => {
            !repo_segs.is_empty()
                && root_segs.len() >= repo_segs.len()
                && root_segs[..repo_segs.len()] == repo_segs[..]
        }
        _ => false,
    }
}

/// Preflight ALL companion repositories in a multi-repo workspace against all
/// `registered_workspace_roots` using canonical `realpath` comparison without waking unmounted
/// external volumes or stopped WSL distributions.
///
/// Refuses atomically if ANY companion repository equals or contains a registered workspace root.
pub fn preflight_multi_repo_deletion(
    companion_repos: &[PathBuf],
    registered_workspace_roots: &[PathBuf],
) -> Result<(), MultiRepoDeleteRefusal> {
    preflight_multi_repo_deletion_with_oracle(
        companion_repos,
        registered_workspace_roots,
        &HostPathSafetyOracle,
    )
}

/// [`preflight_multi_repo_deletion`] with an injectable [`PathSafetyOracle`] for deterministic
/// cross-platform testing.
pub fn preflight_multi_repo_deletion_with_oracle(
    companion_repos: &[PathBuf],
    registered_workspace_roots: &[PathBuf],
    oracle: &dyn PathSafetyOracle,
) -> Result<(), MultiRepoDeleteRefusal> {
    if companion_repos.is_empty() || registered_workspace_roots.is_empty() {
        return Ok(());
    }

    let resolved_roots: Vec<(&PathBuf, ComparablePath)> = registered_workspace_roots
        .iter()
        .map(|root| (root, resolve_comparable(root, oracle)))
        .collect();

    let mut blockers = Vec::new();
    for repo in companion_repos {
        let resolved_repo = resolve_comparable(repo, oracle);
        for (root_path, resolved_root) in &resolved_roots {
            if hosts_nested_or_equal(&resolved_repo, resolved_root) {
                blockers.push(MultiRepoNestedWorktreeBlocker {
                    companion_repo: repo.clone(),
                    active_worktree_root: (*root_path).clone(),
                });
            }
        }
    }

    if blockers.is_empty() {
        return Ok(());
    }

    let details: Vec<String> = blockers
        .iter()
        .map(|b| {
            format!(
                "{} contains active workspace root {}",
                b.companion_repo.display(),
                b.active_worktree_root.display()
            )
        })
        .collect();
    Err(MultiRepoDeleteRefusal::NestedActiveWorktree {
        blockers,
        reason: format!(
            "Refused to remove multi-repo workspace: {}.",
            details.join("; ")
        ),
    })
}

/// Atomically preflight ALL `companion_repos` before deleting ANY of them via `delete_one`.
/// If any companion repository hosts a nested active worktree, `delete_one` is never invoked.
pub async fn delete_multi_repo_checked<F, Fut>(
    companion_repos: &[PathBuf],
    registered_workspace_roots: &[PathBuf],
    oracle: &dyn PathSafetyOracle,
    mut delete_one: F,
) -> Result<(), MultiRepoDeleteRefusal>
where
    F: FnMut(&Path) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    preflight_multi_repo_deletion_with_oracle(
        companion_repos,
        registered_workspace_roots,
        oracle,
    )?;
    for repo in companion_repos {
        delete_one(repo)
            .await
            .map_err(|detail| MultiRepoDeleteRefusal::DeleteFailed {
                repo: repo.clone(),
                detail,
            })?;
    }
    Ok(())
}
