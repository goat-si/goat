//! Container bind-mount source path pinning and mandatory pre-start revalidation.
//!
//! Security invariants:
//! - Every bind-mount source path is validated at admission AND re-validated immediately before
//!   every container `start` (including restarts after `stop`).
//! - Rejects symlinks (via `symlink_metadata` / `O_NOFOLLOW`), relative paths, `..` traversal,
//!   NUL bytes, forbidden system roots, host credential directories/files, and container runtime
//!   control sockets (`docker.sock`, `podman.sock`, `containerd.sock`).
//! - On Unix, pins `(dev, ino)` identity across admission and pre-start revalidation so an
//!   in-place directory replacement (`rename` / `RENAME_EXCHANGE`) between create and start fails
//!   closed.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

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
    #[error("container bind-mount source {path:?} is a symlink and is rejected fail-closed")]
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
    ///
    /// When `allowed_roots` is non-empty, every canonical source path must reside under at least
    /// one canonicalized allowed root.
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
    ///
    /// Fails closed if any source path disappeared, became a symlink, moved outside allowed roots,
    /// points into forbidden system/credential/socket locations, or changed `(dev, ino)` identity.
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
    /// Admit a container's bind mounts at creation time. The container starts in a non-revalidated
    /// state so callers MUST invoke [`Self::revalidate_before_start`] immediately before `start`.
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
    ///
    /// Fails closed with [`ContainerMountError::RevalidationRequired`] if
    /// [`Self::revalidate_before_start`] was not freshly executed before this start/restart.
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
    if !path.is_absolute() {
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

fn validate_single_mount(
    spec: &ContainerBindMountSpec,
    canonical_allowed_roots: &[PathBuf],
) -> Result<VerifiedBindMount, ContainerMountError> {
    validate_basic_path(&spec.source)?;
    validate_basic_path(&spec.target)?;

    if let Some(name) = spec.source.file_name().and_then(|s| s.to_str())
        && FORBIDDEN_SOCKET_NAMES
            .iter()
            .any(|bad| bad.eq_ignore_ascii_case(name))
    {
        return Err(ContainerMountError::ForbiddenSource {
            path: spec.source.clone(),
            reason: "container runtime control socket cannot be bind-mounted",
        });
    }

    // Refuse symlinks at the final component fail-closed before following anything.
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
    let is_file = sym_meta.is_file();
    if !is_dir && !is_file {
        return Err(ContainerMountError::ForbiddenSource {
            path: spec.source.clone(),
            reason: "only regular files and directories may be bind-mounted (no sockets/devices/FIFOs)",
        });
    }

    let canonical_source =
        std::fs::canonicalize(&spec.source).map_err(|err| ContainerMountError::Inaccessible {
            path: spec.source.clone(),
            detail: err.to_string(),
        })?;

    // Check forbidden Unix system roots and credential targets.
    if let Some(canon_str) = canonical_source.to_str()
        && canon_str.starts_with('/')
    {
        let normalized = normalize_lexical_unix(canon_str);
        if normalized == "/" || is_static_forbidden_write_root(&normalized) {
            return Err(ContainerMountError::ForbiddenSource {
                path: spec.source.clone(),
                reason: "critical system root is forbidden as a container bind-mount source",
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
            for target in unix_credential_targets_for_home(&home, cfg!(target_os = "macos")) {
                if let Some(t_str) = target.path.to_str() {
                    let norm_t = normalize_lexical_unix(t_str);
                    if normalized == norm_t || normalized.starts_with(&format!("{norm_t}/")) {
                        return Err(ContainerMountError::ForbiddenSource {
                            path: spec.source.clone(),
                            reason: "host credential path is forbidden as a container bind-mount source",
                        });
                    }
                }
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

    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (sym_meta.dev(), sym_meta.ino())
    };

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
