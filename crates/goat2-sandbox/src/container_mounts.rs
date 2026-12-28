//! Container bind-mount source path pinning and mandatory pre-start revalidation.
//!
//! Security invariants:
//! - Every bind-mount source path is validated at admission AND re-validated immediately before
//!   every container `start` (including restarts after `stop`).
//! - Rejects symlinks across ALL path components (except macOS OS root symlinks `/tmp`/`/var`)
//!   AND opens the target with `O_NOFOLLOW | O_CLOEXEC` on Unix so `fstat` (`dev`, `ino`, file
//!   type) is read directly from the opened descriptor with zero `lstat -> open` TOCTOU.
//! - Rejects critical Unix system roots AND all descendants (`/etc/**`, `/proc/**`, `/sys/**`,
//!   `/dev/**`, `/boot/**`, `/root/**`, `/run/**`, `/var/run/**`, `/sbin/**`, `/usr/sbin/**`).
//! - Rejects host credential directories/files AND any ancestor of a host credential path
//!   (`$HOME`, `~/.config`, `~/.goat2`, `~/.local`, `~/.cargo`, `~/Library`, etc.) while still
//!   allowing isolated worktrees (`~/.goat2/worktrees/<proj>/<branch>`).
//! - Rejects container runtime control sockets (`docker.sock`, `podman.sock`, `containerd.sock`)
//!   on both the requested source and canonicalized path.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::credential_scan::{is_named_home_credential, may_hold_credentials, unlisted_content};
use crate::credentials::unix_credential_targets_for_home;
use crate::unix_paths::{
    candidate_home_dirs_with_policy, is_static_forbidden_write_root, normalize_lexical_unix,
};

/// Container runtime control socket basenames that must never be bind-mounted into containers.
const FORBIDDEN_SOCKET_NAMES: &[&str] = &[
    "docker.sock",
    "podman.sock",
    "containerd.sock",
    "crio.sock",
    "cri-dockerd.sock",
];

/// Critical Unix system subtrees rejected both at the root AND for every descendant path.
const FORBIDDEN_SYSTEM_SUBTREES: &[&str] = &[
    "/etc",
    "/private/etc",
    "/proc",
    "/sys",
    "/dev",
    "/boot",
    "/root",
    "/sbin",
    "/usr/sbin",
    "/run",
    "/var/run",
    "/private/var/run",
];

/// Declarative bind-mount specification for a container execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerBindMountSpec {
    pub source: PathBuf,
    pub target: PathBuf,
    pub read_only: bool,
}

/// Verified bind-mount metadata returned after pre-start revalidation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedBindMount {
    pub source: PathBuf,
    pub canonical_source: PathBuf,
    pub target: PathBuf,
    pub read_only: bool,
    pub is_dir: bool,
    #[cfg(unix)]
    pub dev: u64,
    #[cfg(unix)]
    pub ino: u64,
}

/// Fail-closed error returned by container bind-mount admission or pre-start revalidation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ContainerMountError {
    #[error("container bind-mount path {path:?} is invalid: {reason}")]
    InvalidPath { path: PathBuf, reason: &'static str },
    #[error(
        "container bind-mount source {path:?} contains or is a symlink and is rejected fail-closed"
    )]
    SymlinkRejected { path: PathBuf },
    #[error("container bind-mount source {path:?} is forbidden: {reason}")]
    ForbiddenSource { path: PathBuf, reason: &'static str },
    #[error("container bind-mount source {path:?} is outside allowed roots")]
    OutsideAllowedRoots { path: PathBuf },
    #[error("container bind-mount source {path:?} changed identity before start (TOCTOU detected)")]
    IdentityChanged { path: PathBuf },
    #[error("container bind-mount source {path:?} is inaccessible: {detail}")]
    Inaccessible { path: PathBuf, detail: String },
    #[error(
        "container start refused: fresh bind-mount revalidation is required immediately before start"
    )]
    RevalidationRequired,
}

/// Snapshot of validated bind mounts pinned at container creation/admission.
#[derive(Debug, Clone)]
pub struct ContainerStartGuard {
    pinned: Vec<VerifiedBindMount>,
    allowed_roots: Vec<PathBuf>,
}

impl ContainerStartGuard {
    /// Validate and pin every bind mount in `specs` against optional `allowed_roots`.
    pub fn pin_mounts(
        specs: &[ContainerBindMountSpec],
        allowed_roots: &[PathBuf],
    ) -> Result<Self, ContainerMountError> {
        let mut canonical_roots = Vec::with_capacity(allowed_roots.len());
        for root in allowed_roots {
            validate_basic_path(root)?;
            let canon =
                std::fs::canonicalize(root).map_err(|err| ContainerMountError::Inaccessible {
                    path: root.clone(),
                    detail: err.to_string(),
                })?;
            canonical_roots.push(canon);
        }

        let mut pinned = Vec::with_capacity(specs.len());
        for spec in specs {
            pinned.push(validate_single_mount(spec, &canonical_roots)?);
        }

        Ok(Self {
            pinned,
            allowed_roots: canonical_roots,
        })
    }

    /// Re-validate every pinned bind-mount source path on disk immediately before container `start`.
    pub fn revalidate_before_start(&self) -> Result<Vec<VerifiedBindMount>, ContainerMountError> {
        let mut verified = Vec::with_capacity(self.pinned.len());
        for pin in &self.pinned {
            let spec = ContainerBindMountSpec {
                source: pin.source.clone(),
                target: pin.target.clone(),
                read_only: pin.read_only,
            };
            let current = validate_single_mount(&spec, &self.allowed_roots)?;
            if current.canonical_source != pin.canonical_source || current.is_dir != pin.is_dir {
                return Err(ContainerMountError::IdentityChanged {
                    path: pin.source.clone(),
                });
            }
            #[cfg(unix)]
            if current.dev != pin.dev || current.ino != pin.ino {
                return Err(ContainerMountError::IdentityChanged {
                    path: pin.source.clone(),
                });
            }
            verified.push(current);
        }
        Ok(verified)
    }

    pub fn pinned_mounts(&self) -> &[VerifiedBindMount] {
        &self.pinned
    }
}

/// Container start/restart lifecycle state machine that structurally prevents calling `start`
/// without an immediately preceding [`Self::revalidate_before_start`] pass.
#[derive(Debug, Clone)]
pub struct ContainerLifecycleGate {
    guard: ContainerStartGuard,
    revalidated_for_next_start: bool,
    running: bool,
    start_count: u64,
}

impl ContainerLifecycleGate {
    /// Admit a container's bind mounts at creation time.
    pub fn create(
        specs: Vec<ContainerBindMountSpec>,
        allowed_roots: Vec<PathBuf>,
    ) -> Result<Self, ContainerMountError> {
        let guard = ContainerStartGuard::pin_mounts(&specs, &allowed_roots)?;
        Ok(Self {
            guard,
            revalidated_for_next_start: false,
            running: false,
            start_count: 0,
        })
    }

    /// Perform fresh pre-start bind-mount revalidation immediately before `start`.
    pub fn revalidate_before_start(
        &mut self,
    ) -> Result<Vec<VerifiedBindMount>, ContainerMountError> {
        let result = self.guard.revalidate_before_start();
        self.revalidated_for_next_start = result.is_ok();
        result
    }

    /// Transition the container to `running`, consuming the pre-start revalidation token.
    pub fn mark_started(&mut self) -> Result<u64, ContainerMountError> {
        if !self.revalidated_for_next_start {
            return Err(ContainerMountError::RevalidationRequired);
        }
        self.revalidated_for_next_start = false;
        self.running = true;
        self.start_count = self.start_count.saturating_add(1);
        Ok(self.start_count)
    }

    /// Mark the container stopped; any subsequent restart requires fresh pre-start revalidation.
    pub fn mark_stopped(&mut self) {
        self.running = false;
        self.revalidated_for_next_start = false;
    }

    pub const fn is_running(&self) -> bool {
        self.running
    }

    pub const fn start_count(&self) -> u64 {
        self.start_count
    }
}

fn validate_basic_path(path: &Path) -> Result<(), ContainerMountError> {
    if let Some(reason) = (path.to_str()).and_then(crate::windows_paths::remote_or_drive_reason) {
        return Err(ContainerMountError::InvalidPath {
            path: path.to_path_buf(),
            reason,
        });
    }
    validate_path_text(path, path.is_absolute())
}

/// The target is a path in the container, which Windows hosts also write in the way of Unix.
fn validate_target(path: &Path) -> Result<(), ContainerMountError> {
    let unix = |raw: &str| raw.starts_with('/') && !raw.starts_with("//");
    let absolute = path.is_absolute() || (cfg!(windows) && path.to_str().is_some_and(unix));
    validate_path_text(path, absolute)
}

fn validate_path_text(path: &Path, absolute: bool) -> Result<(), ContainerMountError> {
    let Some(raw) = path.to_str() else {
        return Err(ContainerMountError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path must be valid UTF-8",
        });
    };
    if raw.is_empty() || raw.contains('\0') {
        return Err(ContainerMountError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path must be non-empty and free of NUL bytes",
        });
    }
    if !absolute {
        return Err(ContainerMountError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path must be absolute",
        });
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(ContainerMountError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path must not contain `..` traversal",
        });
    }
    Ok(())
}

fn is_forbidden_socket_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|name| {
            FORBIDDEN_SOCKET_NAMES
                .iter()
                .any(|bad| bad.eq_ignore_ascii_case(name))
        })
}

/// Reject any symlink component anywhere along `source` (allowing only macOS's built-in root
/// `/tmp` and `/var` symlinks to `/private/...`).
fn reject_symlink_components(source: &Path) -> Result<(), ContainerMountError> {
    let mut prefix = PathBuf::new();
    for comp in source.components() {
        prefix.push(comp.as_os_str());
        if matches!(comp, Component::RootDir | Component::Prefix(_)) {
            continue;
        }
        #[cfg(target_os = "macos")]
        if prefix == Path::new("/tmp") || prefix == Path::new("/var") {
            continue;
        }
        let meta = std::fs::symlink_metadata(&prefix).map_err(|err| {
            ContainerMountError::Inaccessible {
                path: source.to_path_buf(),
                detail: err.to_string(),
            }
        })?;
        if meta.file_type().is_symlink() {
            return Err(ContainerMountError::SymlinkRejected {
                path: source.to_path_buf(),
            });
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_nofollow_identity(source: &Path) -> Result<(bool, u64, u64), ContainerMountError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(source.as_os_str().as_bytes()).map_err(|_| {
        ContainerMountError::InvalidPath {
            path: source.to_path_buf(),
            reason: "path contains interior NUL byte",
        }
    })?;
    // SAFETY: `open` with `O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK` and valid
    // NUL-terminated path. `O_NONBLOCK` prevents blocking indefinitely on named pipes (FIFOs)
    // before `fstat` rejects non-regular/non-directory entries.
    let raw_fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if raw_fd < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ELOOP) {
            return Err(ContainerMountError::SymlinkRejected {
                path: source.to_path_buf(),
            });
        }
        return Err(ContainerMountError::Inaccessible {
            path: source.to_path_buf(),
            detail: err.to_string(),
        });
    }
    // SAFETY: `raw_fd` is a newly opened descriptor owned exclusively by us.
    let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fstat` on a live owned descriptor with valid mutable stat buffer.
    if unsafe { libc::fstat(owned.as_raw_fd(), &mut stat) } != 0 {
        return Err(ContainerMountError::Inaccessible {
            path: source.to_path_buf(),
            detail: std::io::Error::last_os_error().to_string(),
        });
    }
    let file_type = stat.st_mode & libc::S_IFMT;
    let is_dir = file_type == libc::S_IFDIR;
    let is_file = file_type == libc::S_IFREG;
    if !is_dir && !is_file {
        return Err(ContainerMountError::ForbiddenSource {
            path: source.to_path_buf(),
            reason: "only regular files and directories may be bind-mounted (no sockets/devices/FIFOs)",
        });
    }
    Ok((is_dir, stat.st_dev as u64, stat.st_ino as u64))
}

/// What the checks for Unix paths below refuse, for this computer: the system, a home folder and credentials.
#[cfg(windows)]
fn forbidden_windows_source(source: &Path) -> Option<&'static str> {
    use crate::workspace_protect::contains;

    let folder = |key: &str| {
        let value = std::env::var_os(key).filter(|value| !value.is_empty())?;
        let value = PathBuf::from(value);
        let real = crate::windows_paths::stays_here(&value).then(|| std::fs::canonicalize(&value));
        Some(real.and_then(Result::ok).unwrap_or(value))
    };
    if folder("SystemRoot").is_some_and(|root| contains(&root, source) || contains(source, &root)) {
        return Some("the Windows folder or a drive that holds it cannot be bind-mounted");
    }
    let home = folder("USERPROFILE")?;
    if contains(source, &home) {
        return Some("user home directory root cannot be bind-mounted");
    }
    let credentials =
        crate::credentials::windows_credential_targets_for_profile(&home, &[source.to_path_buf()]);
    let holds = |target: &Path| contains(target, source) || contains(source, target);
    credentials.iter().any(|target| holds(&target.path)).then_some(
        "host credential path or ancestor containing credentials is forbidden as a container bind-mount source",
    )
}

fn validate_single_mount(
    spec: &ContainerBindMountSpec,
    canonical_allowed_roots: &[PathBuf],
) -> Result<VerifiedBindMount, ContainerMountError> {
    validate_basic_path(&spec.source)?;
    validate_target(&spec.target)?;

    if is_forbidden_socket_name(&spec.source) {
        return Err(ContainerMountError::ForbiddenSource {
            path: spec.source.clone(),
            reason: "container runtime control socket cannot be bind-mounted",
        });
    }

    // Walk every prefix component fail-closed to reject intermediate and final symlinks.
    reject_symlink_components(&spec.source)?;

    #[cfg(unix)]
    let (is_dir, dev, ino) = open_nofollow_identity(&spec.source)?;

    #[cfg(not(unix))]
    let is_dir = {
        let sym_meta = std::fs::symlink_metadata(&spec.source).map_err(|err| {
            ContainerMountError::Inaccessible {
                path: spec.source.clone(),
                detail: err.to_string(),
            }
        })?;
        if sym_meta.file_type().is_symlink() {
            return Err(ContainerMountError::SymlinkRejected {
                path: spec.source.clone(),
            });
        }
        let is_dir = sym_meta.is_dir();
        if !is_dir && !sym_meta.is_file() {
            return Err(ContainerMountError::ForbiddenSource {
                path: spec.source.clone(),
                reason: "only regular files and directories may be bind-mounted",
            });
        }
        is_dir
    };

    let canonical_source =
        std::fs::canonicalize(&spec.source).map_err(|err| ContainerMountError::Inaccessible {
            path: spec.source.clone(),
            detail: err.to_string(),
        })?;

    if is_forbidden_socket_name(&canonical_source) {
        return Err(ContainerMountError::ForbiddenSource {
            path: spec.source.clone(),
            reason: "canonical path resolves to a container runtime control socket",
        });
    }

    #[cfg(windows)]
    if let Some(reason) = forbidden_windows_source(&canonical_source) {
        return Err(ContainerMountError::ForbiddenSource {
            path: spec.source.clone(),
            reason,
        });
    }

    // Check forbidden Unix system roots, forbidden system subtrees, and credential ancestors/targets.
    if let Some(canon_str) = canonical_source.to_str()
        && canon_str.starts_with('/')
    {
        let normalized = normalize_lexical_unix(canon_str);
        if normalized == "/"
            || is_static_forbidden_write_root(&normalized)
            || FORBIDDEN_SYSTEM_SUBTREES
                .iter()
                .any(|root| normalized == *root || normalized.starts_with(&format!("{root}/")))
        {
            return Err(ContainerMountError::ForbiddenSource {
                path: spec.source.clone(),
                reason: "critical system root or protected OS subtree is forbidden as a container bind-mount source",
            });
        }
        let default_policy = crate::policy::SandboxPolicy::default();
        for home in candidate_home_dirs_with_policy(&default_policy) {
            let norm_home = normalize_lexical_unix(&home);
            if normalized == norm_home {
                return Err(ContainerMountError::ForbiddenSource {
                    path: spec.source.clone(),
                    reason: "user home directory root cannot be bind-mounted",
                });
            }
            let granted = std::slice::from_ref(&canonical_source);
            for target in
                unix_credential_targets_for_home(&home, cfg!(target_os = "macos"), granted)
            {
                if let Some(t_str) = target.path.to_str() {
                    let norm_t = normalize_lexical_unix(t_str);
                    if normalized == norm_t
                        || normalized.starts_with(&format!("{norm_t}/"))
                        || norm_t.starts_with(&format!("{normalized}/"))
                    {
                        return Err(ContainerMountError::ForbiddenSource {
                            path: spec.source.clone(),
                            reason: "host credential path or ancestor containing credentials is forbidden as a container bind-mount source",
                        });
                    }
                }
            }
            // A container has no rules for names, so what the list above leaves out is looked through here. The
            // source itself was opened above, and only what lies in it is read.
            let home = Path::new(&norm_home);
            let unlisted = unlisted_content(home, &canonical_source);
            if is_named_home_credential(home, &canonical_source)
                || (is_dir && !unlisted.is_empty() && may_hold_credentials(unlisted))
            {
                return Err(ContainerMountError::ForbiddenSource {
                    path: spec.source.clone(),
                    reason: "a credential file, or a folder that has one or could not be searched for one, is forbidden as a container bind-mount source",
                });
            }
        }
    }

    if !canonical_allowed_roots.is_empty()
        && !canonical_allowed_roots
            .iter()
            .any(|root| canonical_source.starts_with(root))
    {
        return Err(ContainerMountError::OutsideAllowedRoots {
            path: spec.source.clone(),
        });
    }

    Ok(VerifiedBindMount {
        source: spec.source.clone(),
        canonical_source,
        target: spec.target.clone(),
        read_only: spec.read_only,
        is_dir,
        #[cfg(unix)]
        dev,
        #[cfg(unix)]
        ino,
    })
}
