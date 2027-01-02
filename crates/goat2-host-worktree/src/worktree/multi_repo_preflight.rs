//! Atomic multi-repo nested-worktree preflight before deleting any companion repository.
//!
//! Before removing any repository belonging to a multi-repo workspace, every companion repository
//! is preflighted against all registered workspace roots using canonical `realpath` comparison.
//! Paths targeting unmounted external volumes or stopped WSL distributions are normalized
//! passively (without touching the mount or starting WSL) so deletion preflight never wakes
//! dormant volumes or distributions, and any nested active worktree in any companion repository
//! refuses the entire multi-repo removal atomically.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use super::directory::normalize;

/// Bounded wall-clock deadline for async multi-repo preflight filesystem resolution.
pub const PREFLIGHT_DEADLINE: Duration = Duration::from_secs(3);

/// Maximum symlink indirections followed during safe component-wise path resolution.
const MAX_SYMLINK_HOPS: usize = 32;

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
    #[error("multi-repo preflight timed out after {deadline_ms}ms")]
    PreflightTimedOut { deadline_ms: u64 },
}

impl MultiRepoDeleteRefusal {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NestedActiveWorktree { .. } => "nested_active_worktree",
            Self::PreflightTimedOut { .. } => "preflight_timed_out",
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

/// Production passive oracle: inspects OS mount tables (snapshotted once per preflight),
/// `external_volume` / `fs_gate` state, and lexical WSL UNC syntax without ever touching an
/// unmounted volume or spawning `wsl.exe`.
#[derive(Debug, Default, Clone)]
pub struct HostPathSafetyOracle {
    #[cfg(target_os = "linux")]
    linux_mounts: Option<Vec<(PathBuf, bool)>>,
}

impl HostPathSafetyOracle {
    /// Capture a single OS mount-table snapshot for one preflight pass so `/proc/mounts` is not
    /// re-read for every path component.
    pub fn snapshot() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            linux_mounts: read_linux_mounts(),
        }
    }
}

/// Known mount container prefixes whose direct children are mount points.
#[cfg(any(target_os = "linux", target_os = "macos"))]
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
        #[cfg(target_os = "linux")]
        let unmounted = is_unmounted_container_path(path, self.linux_mounts.as_deref());
        #[cfg(not(target_os = "linux"))]
        let unmounted = is_unmounted_container_path(path);
        if unmounted {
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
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

#[cfg(target_os = "linux")]
fn is_unmounted_container_path(path: &Path, mounts: Option<&[(PathBuf, bool)]>) -> bool {
    // Only treat a path as an unmounted/autofs trigger when `/proc/mounts` lists an `autofs`
    // mount as the top-most mount at or above it, so plain local directories like `/mnt/work`
    // and mounted automounts (where a real filesystem is stacked above `autofs`) still resolve
    // symlinks safely.
    match mounts {
        Some(entries) => linux_path_hits_autofs_in(path, entries),
        None => match read_linux_mounts() {
            Some(entries) => linux_path_hits_autofs_in(path, &entries),
            None => is_under_mount_container(path).is_some(),
        },
    }
}

#[cfg(not(target_os = "linux"))]
fn is_unmounted_container_path(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        // On macOS, `external_volume::volume_of` already checked the mount table via getfsstat.
        // Reaching here under `/Volumes/<name>` means the volume is not currently mounted.
        is_under_mount_container(path).is_some() && path.starts_with("/Volumes/")
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

#[cfg(target_os = "linux")]
fn read_linux_mounts() -> Option<Vec<(PathBuf, bool)>> {
    let table = std::fs::read_to_string("/proc/mounts").ok()?;
    let mut entries = Vec::new();
    for line in table.lines() {
        let mut fields = line.split_whitespace();
        let _source = fields.next();
        let Some(point) = fields.next() else {
            continue;
        };
        let Some(fstype) = fields.next() else {
            continue;
        };
        entries.push((
            PathBuf::from(unescape_proc_mount_path(point)),
            fstype == "autofs",
        ));
    }
    Some(entries)
}

#[cfg(target_os = "linux")]
fn linux_path_hits_autofs_in(path: &Path, mounts: &[(PathBuf, bool)]) -> bool {
    let normalized = normalize(path);
    // Track the deepest matching mount entry; at equal depth, later `/proc/mounts` lines stack
    // on top of earlier ones (so a mounted real fs stacked over an `autofs` stub wins).
    let mut best: Option<(usize, usize, bool)> = None;
    for (idx, (mount_path, is_autofs)) in mounts.iter().enumerate() {
        if !normalized.starts_with(mount_path) {
            continue;
        }
        let depth = mount_path.components().count();
        let replaces = match best {
            None => true,
            Some((best_depth, best_idx, _)) => {
                depth > best_depth || (depth == best_depth && idx >= best_idx)
            }
        };
        if replaces {
            best = Some((depth, idx, *is_autofs));
        }
    }
    best.is_some_and(|(_, _, is_autofs)| is_autofs)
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

/// Resolve a path component-by-component without following any symlink into an unmounted external
/// volume, autofs stub, or WSL UNC path.
fn resolve_safe_comparable(path: &Path, oracle: &dyn PathSafetyOracle) -> ComparablePath {
    let mut current = path.to_path_buf();
    for _hop in 0..MAX_SYMLINK_HOPS {
        if let Some((distro, segments)) = parse_wsl_unc_lexical(&current) {
            #[cfg(windows)]
            if oracle.wsl_distro_status(&distro) == WslDistroStatus::Running {
                let real = canonical_local_realpath(&current);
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

        if oracle.external_volume_status(&current)
            == ExternalVolumeStatus::UnmountedOrBlockedExternal
        {
            return ComparablePath::Filesystem {
                segments: filesystem_segments(&current),
            };
        }

        let mut prefix = PathBuf::new();
        let components: Vec<Component<'_>> = current.components().collect();
        let mut redirected: Option<PathBuf> = None;

        for (idx, comp) in components.iter().enumerate() {
            match comp {
                Component::Prefix(p) => {
                    prefix.push(p.as_os_str());
                    continue;
                }
                Component::RootDir => {
                    prefix.push(comp.as_os_str());
                    continue;
                }
                Component::CurDir => continue,
                Component::ParentDir => {
                    prefix.pop();
                    continue;
                }
                Component::Normal(part) => prefix.push(part),
            }

            if oracle.external_volume_status(&prefix)
                == ExternalVolumeStatus::UnmountedOrBlockedExternal
            {
                let mut rest = prefix;
                for tail in &components[idx + 1..] {
                    rest.push(tail.as_os_str());
                }
                return ComparablePath::Filesystem {
                    segments: filesystem_segments(&rest),
                };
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
                let _ = oracle.wsl_distro_status(&distro);
                return ComparablePath::Wsl {
                    distro_lower: distro,
                    segments: segs,
                };
            }

            let mut next = if target.is_absolute() {
                target
            } else {
                prefix
                    .parent()
                    .map_or_else(|| target.clone(), |p| p.join(&target))
            };
            for tail in &components[idx + 1..] {
                next.push(tail.as_os_str());
            }
            redirected = Some(next);
            break;
        }

        match redirected {
            Some(next) => current = next,
            None => {
                let real = canonical_local_realpath(&prefix);
                return ComparablePath::Filesystem {
                    segments: filesystem_segments(&real),
                };
            }
        }
    }

    ComparablePath::Filesystem {
        segments: filesystem_segments(&current),
    }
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
    resolve_safe_comparable(path, oracle)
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
    let oracle = HostPathSafetyOracle::snapshot();
    preflight_multi_repo_deletion_with_oracle(companion_repos, registered_workspace_roots, &oracle)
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

/// True when any registered workspace root equals or sits inside `key`, without waking unmounted
/// external volumes or stopped WSL distributions.
pub fn contains_registered_root(registered_roots: &[PathBuf], key: &Path) -> bool {
    preflight_multi_repo_deletion(std::slice::from_ref(&key.to_path_buf()), registered_roots)
        .is_err()
}

/// Async wrapper running [`preflight_multi_repo_deletion`] off Tokio worker threads with a
/// strict [`PREFLIGHT_DEADLINE`] timeout.
pub async fn preflight_multi_repo_deletion_async(
    companion_repos: Vec<PathBuf>,
    registered_workspace_roots: Vec<PathBuf>,
) -> Result<(), MultiRepoDeleteRefusal> {
    if companion_repos.is_empty() || registered_workspace_roots.is_empty() {
        return Ok(());
    }
    let deadline_ms = u64::try_from(PREFLIGHT_DEADLINE.as_millis()).unwrap_or(u64::MAX);
    let task = tokio::task::spawn_blocking(move || {
        preflight_multi_repo_deletion(&companion_repos, &registered_workspace_roots)
    });
    match tokio::time::timeout(PREFLIGHT_DEADLINE, task).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) | Err(_) => Err(MultiRepoDeleteRefusal::PreflightTimedOut { deadline_ms }),
    }
}
