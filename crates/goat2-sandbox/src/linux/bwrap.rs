//! Linux Bubblewrap (`bwrap`) mount-namespace credential masking and `/proc/self/fd` fd-passing.
//!
//! Landlock LSM is strictly additive (allow-only) and cannot carve out denied subpaths inside an
//! allowed read root. Bubblewrap complements Landlock+Seccomp by constructing a default-deny mount
//! namespace that:
//! - Binds only explicitly permitted `read_paths` (`--ro-bind`) and `write_paths` (`--bind`) —
//!   never mounting `--ro-bind / /`.
//! - Masks credential directories with empty `--tmpfs <dir>` mounts and masks individual
//!   credential files with `--ro-bind-data <empty_fd> <file>` (never `--tmpfs` on regular files,
//!   which fails with `ENOTDIR`), ordered after parent binds and before nested worktree binds.
//! - Isolates the network namespace with `--unshare-net` (for `Deny` and `ProxyOnly`), binding
//!   only the proxy Unix domain socket when `ProxyOnly { proxy_socket: Some(sock) }` is requested.
//! - Passes argument lists (`--args <fd>`), seccomp BPF programs (`--seccomp <fd>`), and masked
//!   empty file contents (`--ro-bind-data <fd> <dest>`) through unlinked inherited descriptors
//!   (`fd >= 3`, referenced via `/proc/self/fd/<fd>`) so no sensitive configuration or policy data
//!   touches `/proc/<pid>/cmdline` or world-readable temp files.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::credentials::{CredentialMaskKind, unix_credential_targets_for_home};
use crate::error::SandboxError;
use crate::linux::{SeccompArch, build_linux_plan_for_pid};
use crate::policy::{NetworkPolicy, SandboxPolicy, is_unix_absolute};
use crate::unix_paths::{canonicalize_unix_path, normalize_lexical_unix, validate_unix_write_path};

#[cfg(target_os = "linux")]
#[path = "bwrap_exec.rs"]
mod exec;
#[path = "bwrap_file_mask.rs"]
mod file_mask;

#[cfg(target_os = "linux")]
pub use exec::exec_bwrap_sandbox;
pub use file_mask::{
    BwrapFileMaskCache, FileMaskCacheEntry, ParentDirIdentity, encode_bwrap_args_fd,
    encode_seccomp_bpf_bytes, proc_self_fd_path, resolve_trusted_bwrap_binary,
    stat_parent_dir_identity, verify_file_mask_parent_identity,
};

/// Trusted absolute locations searched for the `bwrap` binary on Linux (never relative `PATH`).
pub const TRUSTED_BWRAP_PATHS: &[&str] = &["/usr/bin/bwrap", "/bin/bwrap", "/usr/local/bin/bwrap"];

/// Role of an inherited file descriptor passed into `bwrap`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BwrapFdKind {
    /// NUL-delimited `bwrap` argument list delivered via `--args <fd>`.
    Args,
    /// Raw classic BPF `struct sock_filter[]` program delivered via `--seccomp <fd>`.
    SeccompBpf,
    /// Empty read-only file overlay delivered via `--ro-bind-data <fd> <target>`.
    MaskedFileData { target: PathBuf },
}

/// One inherited file descriptor binding prepared for `bwrap`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BwrapFdBinding {
    /// Assigned descriptor number (`>= 3`).
    pub fd: i32,
    /// Canonical Linux procfs descriptor path (`/proc/self/fd/<fd>`).
    pub proc_fd_path: String,
    /// Purpose of this descriptor.
    pub kind: BwrapFdKind,
    /// Exact byte payload written to the sealed, rewound memfd.
    pub payload: Vec<u8>,
}

/// Compiled Bubblewrap execution plan (cross-platform inspectable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BubblewrapPlan {
    /// Ordered `bwrap` arguments (delivered via `--args <fd>`, never on argv).
    pub args: Vec<String>,
    /// Inherited descriptors (`fd >= 3`) to materialize as sealed rewound memfds.
    pub fd_bindings: Vec<BwrapFdBinding>,
    /// Credential directories masked via `--tmpfs`.
    pub masked_dirs: Vec<PathBuf>,
    /// Credential files masked via `--ro-bind-data <empty_fd> <dest>`.
    pub masked_files: Vec<PathBuf>,
    /// Verified parent `(dev, ino)` cache entries captured for `masked_files` when `existing_only` is true.
    pub file_mask_entries: Vec<FileMaskCacheEntry>,
    /// Whether `--unshare-net` is active.
    pub unshare_net: bool,
    /// Optional proxy Unix domain socket bind-mounted into the isolated netns.
    pub proxy_socket_bind: Option<PathBuf>,
}

fn is_goat_worktree_path(path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    segments
        .windows(3)
        .any(|w| matches!(w[0], ".goat2" | ".goat2-dev" | ".goat2-release") && w[1] == "worktrees")
}

fn path_is_same_or_under(ancestor: &str, candidate: &str) -> bool {
    candidate == ancestor
        || ancestor == "/"
        || candidate
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Build a fail-closed [`BubblewrapPlan`] for `policy` using the current process's candidate homes.
pub fn build_bwrap_plan(
    policy: &SandboxPolicy,
    arch: SeccompArch,
) -> Result<BubblewrapPlan, SandboxError> {
    let homes = crate::unix_paths::candidate_home_dirs_with_policy(policy);
    build_bwrap_plan_for_homes(policy, arch, &homes, false)
}

/// Build a fail-closed [`BubblewrapPlan`] for explicit `homes` (cross-platform deterministic).
///
/// When `existing_only` is `true` (used at runtime on Linux), credential masks are emitted for
/// targets whose parent or target path exists on disk so `bwrap` mount operations do not fail on
/// missing home dotfiles; when `false` (planning/audit), all targets nested under a granted bind
/// root (or explicitly requested in `policy.masked_paths`) are included deterministically.
pub fn build_bwrap_plan_for_homes(
    policy: &SandboxPolicy,
    arch: SeccompArch,
    homes: &[String],
    existing_only: bool,
) -> Result<BubblewrapPlan, SandboxError> {
    build_bwrap_plan_for_homes_with_avoid(policy, arch, homes, existing_only, None)
}

fn alloc_bwrap_fd(next_fd: &mut i32, avoid_fd: Option<i32>) -> i32 {
    if Some(*next_fd) == avoid_fd {
        *next_fd += 1;
    }
    let fd = *next_fd;
    *next_fd += 1;
    fd
}

fn canonical_unix_or_lexical(norm: &str) -> String {
    match std::fs::canonicalize(norm) {
        Ok(canon) => {
            let s = canon.to_string_lossy();
            if is_unix_absolute(&s) {
                normalize_lexical_unix(&s)
            } else {
                norm.to_string()
            }
        }
        Err(_) => norm.to_string(),
    }
}

fn remap_under_bind(bind_lexical: &str, bind_canon: &str, target_canon: &str) -> Option<String> {
    if !path_is_same_or_under(bind_canon, target_canon) {
        return None;
    }
    let suffix = target_canon
        .strip_prefix(bind_canon)
        .unwrap_or("")
        .trim_start_matches('/');
    if suffix.is_empty() {
        Some(bind_lexical.to_string())
    } else if bind_lexical == "/" {
        Some(format!("/{suffix}"))
    } else {
        Some(format!("{}/{suffix}", bind_lexical.trim_end_matches('/')))
    }
}

/// Build a fail-closed [`BubblewrapPlan`] while skipping `avoid_fd` (e.g. launcher `--status-fd`).
pub fn build_bwrap_plan_for_homes_with_avoid(
    policy: &SandboxPolicy,
    arch: SeccompArch,
    homes: &[String],
    existing_only: bool,
    avoid_fd: Option<i32>,
) -> Result<BubblewrapPlan, SandboxError> {
    policy.validate()?;

    // Validate network policy fail-closed for Bubblewrap:
    // - Deny: `--unshare-net`
    // - ProxyOnly { proxy_port: None, proxy_socket: Some(sock) }: `--unshare-net` + bind ONLY sock
    // - ProxyOnly with proxy_port / LoopbackOnly / Allowlist: fail closed (no loopback/host-level
    //   enforcement inside unshared netns without a Unix proxy socket).
    let (unshare_net, proxy_socket_bind) = match &policy.network {
        NetworkPolicy::Deny => (true, None),
        NetworkPolicy::ProxyOnly {
            proxy_port: None,
            proxy_socket: Some(sock),
        } => {
            let raw = sock.to_str().ok_or_else(|| SandboxError::InvalidPath {
                field: "network.proxy_socket",
                path: sock.to_string_lossy().into_owned(),
                reason: "proxy_socket must be valid UTF-8",
            })?;
            if !is_unix_absolute(raw) {
                return Err(SandboxError::InvalidPath {
                    field: "network.proxy_socket",
                    path: raw.to_string(),
                    reason: "Linux proxy_socket must be a Unix absolute path starting with '/'",
                });
            }
            let norm = normalize_lexical_unix(raw);
            (true, Some(PathBuf::from(norm)))
        }
        NetworkPolicy::ProxyOnly {
            proxy_port: Some(_),
            ..
        } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_network",
                detail: "Linux Bubblewrap ProxyOnly requires a Unix domain `proxy_socket` \
                         inside `--unshare-net`; TCP `proxy_port` is refused fail-closed"
                    .to_string(),
            });
        }
        NetworkPolicy::ProxyOnly {
            proxy_port: None,
            proxy_socket: None,
        } => {
            return Err(SandboxError::InvalidNetworkPolicy(
                "proxy_only requires a proxy_socket on Linux".to_string(),
            ));
        }
        NetworkPolicy::LoopbackOnly => {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_network",
                detail: "Linux Bubblewrap refuses loopback_only; use `deny` or `proxy_only` with a proxy_socket"
                    .to_string(),
            });
        }
        NetworkPolicy::Allowlist { .. } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_network",
                detail: "Linux Bubblewrap refuses host allowlist; use `deny` or `proxy_only` with a proxy_socket"
                    .to_string(),
            });
        }
    };

    // Compile the seccomp-BPF program using the same hardened filter rules.
    let linux_plan = build_linux_plan_for_pid(policy, arch, None)?;

    // Normalize read/write paths; split nested GOAT worktree write binds so they are mounted
    // AFTER credential masks, preventing masks from shadowing an active worktree workspace.
    let mut write_set = BTreeSet::new();
    let mut regular_writes = Vec::new();
    let mut worktree_writes = Vec::new();
    for path in &policy.write_paths {
        let raw = path.to_str().ok_or_else(|| SandboxError::InvalidPath {
            field: "write_paths",
            path: path.to_string_lossy().into_owned(),
            reason: "path must be valid UTF-8",
        })?;
        if !is_unix_absolute(raw) {
            return Err(SandboxError::InvalidPath {
                field: "write_paths",
                path: raw.to_string(),
                reason: "Linux Bubblewrap paths must be Unix absolute paths starting with '/'",
            });
        }
        let norm = normalize_lexical_unix(raw);
        let canon = canonicalize_unix_path("write_paths", raw, &norm)?;
        validate_unix_write_path("write_paths", raw, &norm, &canon)?;
        if write_set.insert(norm.clone()) {
            if is_goat_worktree_path(&norm) {
                worktree_writes.push(norm);
            } else {
                regular_writes.push(norm);
            }
        }
    }

    let mut read_binds = Vec::new();
    let mut seen_reads = BTreeSet::new();
    for path in &policy.read_paths {
        let raw = path.to_str().ok_or_else(|| SandboxError::InvalidPath {
            field: "read_paths",
            path: path.to_string_lossy().into_owned(),
            reason: "path must be valid UTF-8",
        })?;
        if !is_unix_absolute(raw) {
            return Err(SandboxError::InvalidPath {
                field: "read_paths",
                path: raw.to_string(),
                reason: "Linux Bubblewrap paths must be Unix absolute paths starting with '/'",
            });
        }
        let norm = normalize_lexical_unix(raw);
        if !write_set.contains(&norm) && seen_reads.insert(norm.clone()) {
            read_binds.push(norm);
        }
    }

    // Collect credential masks (directories -> `--tmpfs`, files -> `--ro-bind-data <empty_fd>`).
    // Home credential masks run before nested worktree binds; explicit `policy.masked_paths` run
    // AFTER worktree binds so explicit masks inside `.goat2*/worktrees/**` are never unmasked.
    let mut masked_dirs = Vec::new();
    let mut masked_files = Vec::new();
    let mut explicit_masked_dirs = Vec::new();
    let mut explicit_masked_files = Vec::new();
    let mut seen_dir_masks = BTreeSet::new();
    let mut seen_file_masks = BTreeSet::new();
    let mut file_mask_cache = BwrapFileMaskCache::new();

    if policy.mask_credentials {
        let all_parent_binds: Vec<(String, String)> = read_binds
            .iter()
            .chain(regular_writes.iter())
            .chain(worktree_writes.iter())
            .map(|lex| (lex.clone(), canonical_unix_or_lexical(lex)))
            .collect();

        for home in homes {
            if !is_unix_absolute(home) {
                continue;
            }
            let norm_home = normalize_lexical_unix(home);
            let canon_home = canonical_unix_or_lexical(&norm_home);
            let home_variants: Vec<String> = if canon_home != norm_home {
                vec![norm_home.clone(), canon_home]
            } else {
                vec![norm_home.clone()]
            };

            for home_variant in &home_variants {
                for target in unix_credential_targets_for_home(home_variant, false) {
                    let target_str = target.path.to_string_lossy().into_owned();
                    let target_canon = canonical_unix_or_lexical(&target_str);
                    // Collect every bound mount destination covering this target (both lexical and
                    // canonicalized through symlinks like `/home -> /var/home`).
                    let mut bound_destinations = Vec::new();
                    for (bind_lex, bind_canon) in &all_parent_binds {
                        if path_is_same_or_under(bind_lex, &target_str) {
                            bound_destinations.push(target_str.clone());
                        } else if let Some(remapped) =
                            remap_under_bind(bind_lex, bind_canon, &target_canon)
                        {
                            bound_destinations.push(remapped);
                        }
                    }
                    if bound_destinations.is_empty() {
                        continue;
                    }
                    if existing_only && !target.path.exists() {
                        continue;
                    }
                    for dest in bound_destinations {
                        match target.kind {
                            CredentialMaskKind::Directory => {
                                if seen_dir_masks.insert(dest.clone()) {
                                    masked_dirs.push(PathBuf::from(dest));
                                }
                            }
                            CredentialMaskKind::File => {
                                if seen_file_masks.insert(dest.clone()) {
                                    masked_files.push(PathBuf::from(dest));
                                }
                            }
                        }
                    }
                }
            }
        }

        // Skip file masks strictly inside an already-`--tmpfs`'d directory so we do not materialize
        // empty placeholder files revealing host file existence inside an empty tmpfs.
        let dir_mask_strings: Vec<String> = masked_dirs
            .iter()
            .map(|d| d.to_string_lossy().into_owned())
            .collect();
        masked_files.retain(|f| {
            let fs = f.to_string_lossy();
            !dir_mask_strings
                .iter()
                .any(|d| path_is_same_or_under(d, &fs))
        });

        if existing_only {
            #[cfg(unix)]
            for file in &masked_files {
                let _ = file_mask_cache.insert_or_verify(file.clone())?;
            }
        }

        for extra in &policy.masked_paths {
            let Some(raw) = extra.to_str() else {
                continue;
            };
            if !is_unix_absolute(raw) {
                continue;
            }
            let norm = normalize_lexical_unix(raw);
            let p = PathBuf::from(&norm);
            if existing_only && !p.exists() {
                continue;
            }
            // Treat paths with trailing slash or existing directories as dirs; else files.
            let is_dir = raw.ends_with('/') || p.is_dir();
            if is_dir {
                if seen_dir_masks.insert(norm) {
                    explicit_masked_dirs.push(p);
                }
            } else {
                if existing_only {
                    #[cfg(unix)]
                    let _ = file_mask_cache.insert_or_verify(p.clone())?;
                }
                if seen_file_masks.insert(norm) {
                    explicit_masked_files.push(p);
                }
            }
        }
    }

    // Reserve descriptor numbers >= 3, skipping `avoid_fd` (e.g. launcher `--status-fd`).
    let mut next_fd: i32 = 3;
    let args_fd: i32 = alloc_bwrap_fd(&mut next_fd, avoid_fd);
    let seccomp_fd: i32 = alloc_bwrap_fd(&mut next_fd, avoid_fd);

    let mut args = vec![
        "--clearenv".to_string(),
        "--unshare-pid".to_string(),
        "--unshare-ipc".to_string(),
        "--unshare-uts".to_string(),
        "--new-session".to_string(),
        "--die-with-parent".to_string(),
        "--proc".to_string(),
        "/proc".to_string(),
        "--dev".to_string(),
        "/dev".to_string(),
    ];

    if unshare_net {
        args.push("--unshare-net".to_string());
    }

    // Read-only binds first (default-deny: never `--ro-bind / /`).
    for path in &read_binds {
        args.push("--ro-bind".to_string());
        args.push(path.clone());
        args.push(path.clone());
    }

    // Writable non-worktree binds.
    for path in &regular_writes {
        args.push("--bind".to_string());
        args.push(path.clone());
        args.push(path.clone());
    }

    // Home credential directory masks (`--tmpfs`) and file masks (`--ro-bind-data <fd> <dest>`).
    for dir in &masked_dirs {
        args.push("--tmpfs".to_string());
        args.push(dir.to_string_lossy().into_owned());
    }

    let mut fd_bindings = Vec::new();
    let seccomp_bytes = encode_seccomp_bpf_bytes(&linux_plan.seccomp.instructions);

    for file in &masked_files {
        let fd = alloc_bwrap_fd(&mut next_fd, avoid_fd);
        args.push("--ro-bind-data".to_string());
        args.push(fd.to_string());
        args.push(file.to_string_lossy().into_owned());
        fd_bindings.push(BwrapFdBinding {
            fd,
            proc_fd_path: proc_self_fd_path(fd)?,
            kind: BwrapFdKind::MaskedFileData {
                target: file.clone(),
            },
            payload: Vec::new(),
        });
    }

    // Nested GOAT worktree binds come AFTER home credential masks so worktrees remain writable.
    for path in &worktree_writes {
        args.push("--bind".to_string());
        args.push(path.clone());
        args.push(path.clone());
    }

    // Explicit `policy.masked_paths` come AFTER worktree binds so explicit masks inside a worktree
    // cannot be unmasked by the worktree `--bind`.
    for dir in &explicit_masked_dirs {
        args.push("--tmpfs".to_string());
        args.push(dir.to_string_lossy().into_owned());
    }
    for file in &explicit_masked_files {
        let fd = alloc_bwrap_fd(&mut next_fd, avoid_fd);
        args.push("--ro-bind-data".to_string());
        args.push(fd.to_string());
        args.push(file.to_string_lossy().into_owned());
        fd_bindings.push(BwrapFdBinding {
            fd,
            proc_fd_path: proc_self_fd_path(fd)?,
            kind: BwrapFdKind::MaskedFileData {
                target: file.clone(),
            },
            payload: Vec::new(),
        });
    }
    masked_dirs.extend(explicit_masked_dirs);
    masked_files.extend(explicit_masked_files);

    // Proxy Unix domain socket bind (when `ProxyOnly { proxy_socket: Some(sock) }`).
    if let Some(ref sock) = proxy_socket_bind {
        let s = sock.to_string_lossy().into_owned();
        args.push("--bind".to_string());
        args.push(s.clone());
        args.push(s);
    }

    if let Some(ref wd) = policy.working_dir {
        let raw = wd.to_str().ok_or_else(|| SandboxError::InvalidPath {
            field: "working_dir",
            path: wd.to_string_lossy().into_owned(),
            reason: "working_dir must be valid UTF-8",
        })?;
        args.push("--chdir".to_string());
        args.push(normalize_lexical_unix(raw));
    }

    // Attach seccomp BPF filter via inherited fd.
    args.push("--seccomp".to_string());
    args.push(seccomp_fd.to_string());

    let args_payload = encode_bwrap_args_fd(&args)?;

    let mut all_bindings = Vec::with_capacity(2 + fd_bindings.len());
    all_bindings.push(BwrapFdBinding {
        fd: args_fd,
        proc_fd_path: proc_self_fd_path(args_fd)?,
        kind: BwrapFdKind::Args,
        payload: args_payload,
    });
    all_bindings.push(BwrapFdBinding {
        fd: seccomp_fd,
        proc_fd_path: proc_self_fd_path(seccomp_fd)?,
        kind: BwrapFdKind::SeccompBpf,
        payload: seccomp_bytes,
    });
    all_bindings.extend(fd_bindings);

    let file_mask_entries: Vec<FileMaskCacheEntry> = file_mask_cache
        .entries()
        .into_iter()
        .filter(|entry| masked_files.contains(&entry.target))
        .collect();

    Ok(BubblewrapPlan {
        args,
        fd_bindings: all_bindings,
        masked_dirs,
        masked_files,
        file_mask_entries,
        unshare_net,
        proxy_socket_bind,
    })
}

#[cfg(test)]
#[path = "bwrap_tests.rs"]
mod tests;
