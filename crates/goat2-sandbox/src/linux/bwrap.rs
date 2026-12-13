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
use std::path::{Path, PathBuf};

use crate::credentials::{CredentialMaskKind, unix_credential_targets_for_home};
use crate::error::SandboxError;
use crate::linux::{SeccompArch, build_linux_plan_for_pid};
use crate::policy::{NetworkPolicy, SandboxPolicy, is_unix_absolute};
use crate::unix_paths::{canonicalize_unix_path, normalize_lexical_unix, validate_unix_write_path};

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
    /// Whether `--unshare-net` is active.
    pub unshare_net: bool,
    /// Optional proxy Unix domain socket bind-mounted into the isolated netns.
    pub proxy_socket_bind: Option<PathBuf>,
}

/// Format a validated `/proc/self/fd/<fd>` path for Linux fd-passing.
///
/// Fails closed if `fd < 3` (stdin/stdout/stderr must never be repurposed for fd-passing).
pub fn proc_self_fd_path(fd: i32) -> Result<String, SandboxError> {
    if fd < 3 {
        return Err(SandboxError::InvalidPolicyFd(fd));
    }
    Ok(format!("/proc/self/fd/{fd}"))
}

/// Encode `bwrap` CLI arguments into the NUL-delimited byte stream expected by `bwrap --args <fd>`.
///
/// Rejects empty argument lists and any argument containing an interior NUL byte (which would
/// inject unintended `bwrap` flags).
pub fn encode_bwrap_args_fd(args: &[String]) -> Result<Vec<u8>, SandboxError> {
    if args.is_empty() {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_args",
            detail: "bwrap argument list must not be empty".to_string(),
        });
    }
    let mut out = Vec::new();
    for arg in args {
        if arg.as_bytes().contains(&0) {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_args",
                detail: "bwrap argument contains forbidden interior NUL byte".to_string(),
            });
        }
        out.extend_from_slice(arg.as_bytes());
        out.push(0);
    }
    Ok(out)
}

/// Serialize compiled classic BPF instructions into little-endian `struct sock_filter[]` bytes
/// for `bwrap --seccomp <fd>`.
pub fn encode_seccomp_bpf_bytes(instructions: &[crate::linux::BpfInstruction]) -> Vec<u8> {
    let mut out = Vec::with_capacity(instructions.len() * 8);
    for ins in instructions {
        out.extend_from_slice(&ins.code.to_ne_bytes());
        out.push(ins.jt);
        out.push(ins.jf);
        out.extend_from_slice(&ins.k.to_ne_bytes());
    }
    out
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
            } else if seen_file_masks.insert(norm) {
                explicit_masked_files.push(p);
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

    Ok(BubblewrapPlan {
        args,
        fd_bindings: all_bindings,
        masked_dirs,
        masked_files,
        unshare_net,
        proxy_socket_bind,
    })
}

/// Resolve `bwrap` from trusted absolute system locations only (never relative `PATH`).
pub fn resolve_trusted_bwrap_binary(candidates: &[&str]) -> Result<PathBuf, SandboxError> {
    for raw in candidates {
        if !is_unix_absolute(raw) {
            continue;
        }
        let path = Path::new(raw);
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
    }
    Err(SandboxError::EnforcementFailed {
        stage: "linux_bwrap_binary",
        detail: "trusted bwrap binary not found in standard system locations; failing closed"
            .to_string(),
    })
}

/// Materialize sealed, rewound, inheritable memfds for `plan` and `exec` `bwrap --args 3 -- <program> <args...>`.
///
/// Must be called on Linux AFTER `close_extra_fds` and WITHOUT calling `apply_linux` first
/// (since `apply_linux` blocks `unshare`/`mount` needed by `bwrap`).
#[cfg(target_os = "linux")]
pub fn exec_bwrap_sandbox(
    policy: &SandboxPolicy,
    homes: &[String],
    scrubbed_env: &std::collections::BTreeMap<String, String>,
    program: &std::ffi::OsStr,
    program_args: &[std::ffi::OsString],
    status_fd: Option<i32>,
) -> Result<std::convert::Infallible, SandboxError> {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    #[cfg(target_arch = "x86_64")]
    let arch = SeccompArch::X86_64;
    #[cfg(target_arch = "aarch64")]
    let arch = SeccompArch::Aarch64;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    return Err(SandboxError::PlatformUnsupported(
        "Bubblewrap seccomp filter is only supported on x86_64 and aarch64 Linux",
    ));

    let bwrap_bin = resolve_trusted_bwrap_binary(TRUSTED_BWRAP_PATHS)?;
    let mut plan = build_bwrap_plan_for_homes_with_avoid(policy, arch, homes, true, status_fd)?;

    // Append `--setenv` pairs for the scrubbed environment (because `--clearenv` wipes bwrap's env).
    let mut final_args = plan.args.clone();
    for (k, v) in scrubbed_env {
        final_args.push("--setenv".to_string());
        final_args.push(k.clone());
        final_args.push(v.clone());
    }
    let updated_args_payload = encode_bwrap_args_fd(&final_args)?;
    let args_fd = plan
        .fd_bindings
        .first()
        .map(|b| b.fd)
        .ok_or(SandboxError::InvalidPolicyFd(3))?;
    if let Some(first) = plan.fd_bindings.first_mut() {
        first.payload = updated_args_payload;
    }

    // First materialize every sealed, rewound memfd into a high staging fd above all target fds
    // (and above `status_fd`) so no `dup2` can clobber another pending staging descriptor.
    let max_reserved_fd = plan
        .fd_bindings
        .iter()
        .map(|b| b.fd)
        .chain(status_fd)
        .max()
        .unwrap_or(3);
    let min_staging_fd = max_reserved_fd.saturating_add(1);
    let mut staged: Vec<(i32, i32)> = Vec::with_capacity(plan.fd_bindings.len());

    let close_all = |fds: &[(i32, i32)]| {
        for &(src, _) in fds {
            unsafe { libc::close(src) };
        }
    };

    for binding in &plan.fd_bindings {
        if binding.fd < 3 || Some(binding.fd) == status_fd {
            close_all(&staged);
            return Err(SandboxError::InvalidPolicyFd(binding.fd));
        }
        let cname = CString::new("goat2-bwrap").map_err(|_| SandboxError::EnforcementFailed {
            stage: "linux_bwrap_memfd",
            detail: "invalid memfd name".to_string(),
        })?;
        // SAFETY: standard Linux memfd_create syscall with valid NUL-terminated name.
        let mut raw_fd = unsafe {
            libc::syscall(
                libc::SYS_memfd_create,
                cname.as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        } as i32;
        if raw_fd < 0 {
            let err = io::Error::last_os_error();
            close_all(&staged);
            return Err(SandboxError::Io {
                stage: "linux_bwrap_memfd",
                source: err,
            });
        }
        if raw_fd < min_staging_fd {
            let moved = unsafe { libc::fcntl(raw_fd, libc::F_DUPFD_CLOEXEC, min_staging_fd) };
            let dup_err = io::Error::last_os_error();
            unsafe { libc::close(raw_fd) };
            if moved < 0 {
                close_all(&staged);
                return Err(SandboxError::Io {
                    stage: "linux_bwrap_memfd_stage",
                    source: dup_err,
                });
            }
            raw_fd = moved;
        }
        // Write payload in full.
        let mut written = 0;
        while written < binding.payload.len() {
            let n = unsafe {
                libc::write(
                    raw_fd,
                    binding.payload[written..].as_ptr().cast(),
                    binding.payload.len() - written,
                )
            };
            if n < 0 {
                let err = io::Error::last_os_error();
                unsafe { libc::close(raw_fd) };
                close_all(&staged);
                return Err(SandboxError::Io {
                    stage: "linux_bwrap_memfd_write",
                    source: err,
                });
            }
            written += n as usize;
        }
        // Rewind to offset 0 and seal against further mutation.
        if unsafe { libc::lseek(raw_fd, 0, libc::SEEK_SET) } < 0 {
            let err = io::Error::last_os_error();
            unsafe { libc::close(raw_fd) };
            close_all(&staged);
            return Err(SandboxError::Io {
                stage: "linux_bwrap_memfd_seek",
                source: err,
            });
        }
        let seals =
            libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
        let _ = unsafe { libc::fcntl(raw_fd, libc::F_ADD_SEALS, seals) };
        staged.push((raw_fd, binding.fd));
    }

    // Move each staged memfd onto its exact target fd and clear FD_CLOEXEC so bwrap inherits it.
    for (idx, &(src_fd, target_fd)) in staged.iter().enumerate() {
        if unsafe { libc::dup2(src_fd, target_fd) } < 0 {
            let err = io::Error::last_os_error();
            close_all(&staged[idx..]);
            return Err(SandboxError::Io {
                stage: "linux_bwrap_dup2",
                source: err,
            });
        }
        unsafe { libc::close(src_fd) };
        if unsafe { libc::fcntl(target_fd, libc::F_SETFD, 0) } != 0 {
            let err = io::Error::last_os_error();
            close_all(&staged[idx + 1..]);
            return Err(SandboxError::Io {
                stage: "linux_bwrap_clear_cloexec",
                source: err,
            });
        }
    }

    if let Some(fd) = status_fd {
        let msg = b"exec\n";
        let _ = unsafe { libc::write(fd, msg.as_ptr().cast(), msg.len()) };
    }

    let args_fd_str = args_fd.to_string();
    let err = Command::new(&bwrap_bin)
        .args(["--args", &args_fd_str, "--"])
        .arg(program)
        .args(program_args)
        .env_clear()
        .exec();

    Err(SandboxError::Io {
        stage: "linux_bwrap_exec",
        source: err,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_self_fd_path_rejects_stdio_and_negative_fds() {
        for bad in [-1, 0, 1, 2] {
            assert!(matches!(
                proc_self_fd_path(bad),
                Err(SandboxError::InvalidPolicyFd(actual)) if actual == bad
            ));
        }
        assert_eq!(proc_self_fd_path(3).unwrap(), "/proc/self/fd/3");
        assert_eq!(proc_self_fd_path(17).unwrap(), "/proc/self/fd/17");
    }

    #[test]
    fn encode_bwrap_args_fd_uses_nul_delimiters_and_rejects_interior_nul() {
        let encoded =
            encode_bwrap_args_fd(&["--clearenv".to_string(), "--unshare-net".to_string()]).unwrap();
        assert_eq!(encoded, b"--clearenv\0--unshare-net\0");

        assert!(matches!(
            encode_bwrap_args_fd(&["--bind".to_string(), "/a\0--evil".to_string()]),
            Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_args",
                ..
            })
        ));
        assert!(matches!(
            encode_bwrap_args_fd(&[]),
            Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_args",
                ..
            })
        ));
    }

    #[test]
    fn bwrap_plan_masks_dirs_with_tmpfs_files_with_ro_bind_data_and_preserves_worktree() {
        let mut policy = SandboxPolicy::default();
        policy.read_paths.push(PathBuf::from("/usr/bin"));
        policy.read_paths.push(PathBuf::from("/home/alice"));
        policy
            .write_paths
            .push(PathBuf::from("/home/alice/.goat2/worktrees/proj/lane-1"));
        policy.working_dir = Some(PathBuf::from("/home/alice/.goat2/worktrees/proj/lane-1"));

        let homes = vec!["/home/alice".to_string()];
        let plan = build_bwrap_plan_for_homes(&policy, SeccompArch::X86_64, &homes, false).unwrap();

        assert!(plan.unshare_net);
        // Never mounts root read-only.
        assert!(!plan.args.windows(3).any(|w| w == ["--ro-bind", "/", "/"]));
        // Credential directory masked with `--tmpfs`.
        assert!(
            plan.masked_dirs
                .contains(&PathBuf::from("/home/alice/.ssh"))
        );
        assert!(
            plan.masked_dirs
                .contains(&PathBuf::from("/home/alice/.goat2/secrets"))
        );
        assert!(
            plan.args
                .windows(2)
                .any(|w| w == ["--tmpfs", "/home/alice/.ssh"])
        );
        // Credential file masked with `--ro-bind-data <fd> <dest>` (NEVER `--tmpfs` on a file).
        assert!(
            plan.masked_files
                .contains(&PathBuf::from("/home/alice/.netrc"))
        );
        assert!(
            !plan
                .args
                .windows(2)
                .any(|w| w == ["--tmpfs", "/home/alice/.netrc"])
        );
        assert!(plan.fd_bindings.iter().any(|b| {
            b.fd >= 5
                && b.proc_fd_path == format!("/proc/self/fd/{}", b.fd)
                && matches!(&b.kind, BwrapFdKind::MaskedFileData { target } if target == Path::new("/home/alice/.netrc"))
        }));
        // Args fd (3) and seccomp fd (4) are always bound with `/proc/self/fd/<fd>`.
        assert_eq!(plan.fd_bindings[0].fd, 3);
        assert_eq!(plan.fd_bindings[0].proc_fd_path, "/proc/self/fd/3");
        assert_eq!(plan.fd_bindings[1].fd, 4);
        assert_eq!(plan.fd_bindings[1].proc_fd_path, "/proc/self/fd/4");
        assert!(!plan.fd_bindings[1].payload.is_empty());

        // Worktree `--bind` appears AFTER credential masks so worktree stays writable.
        let mask_pos = plan
            .args
            .iter()
            .position(|a| a == "/home/alice/.goat2/secrets")
            .unwrap();
        let wt_pos = plan
            .args
            .iter()
            .position(|a| a == "/home/alice/.goat2/worktrees/proj/lane-1")
            .unwrap();
        assert!(
            wt_pos > mask_pos,
            "worktree bind must follow credential masks"
        );
        // Redundant file masks strictly inside an already-`--tmpfs`'d directory are omitted.
        assert!(!plan.masked_files.contains(&PathBuf::from(
            "/home/alice/.goat2/secrets/mcp-oauth.sealed"
        )));
    }

    #[test]
    fn bwrap_plan_skips_status_fd_and_emits_explicit_masked_paths_after_worktree_bind() {
        let policy = SandboxPolicy {
            read_paths: vec![PathBuf::from("/home/alice")],
            write_paths: vec![PathBuf::from("/home/alice/.goat2/worktrees/proj/lane-1")],
            masked_paths: vec![PathBuf::from(
                "/home/alice/.goat2/worktrees/proj/lane-1/.env",
            )],
            ..Default::default()
        };
        let plan = build_bwrap_plan_for_homes_with_avoid(
            &policy,
            SeccompArch::X86_64,
            &["/home/alice".to_string()],
            false,
            Some(4),
        )
        .unwrap();

        // None of the allocated bwrap fds may collide with `--status-fd 4`.
        assert!(plan.fd_bindings.iter().all(|b| b.fd != 4));
        assert_eq!(plan.fd_bindings[0].fd, 3);
        assert_eq!(plan.fd_bindings[1].fd, 5);
        assert!(plan.args.windows(2).any(|w| w == ["--seccomp", "5"]));

        // Explicit masked path inside the worktree must be emitted AFTER the worktree `--bind`.
        let wt_pos = plan
            .args
            .iter()
            .position(|a| a == "/home/alice/.goat2/worktrees/proj/lane-1")
            .unwrap();
        let explicit_pos = plan
            .args
            .iter()
            .position(|a| a == "/home/alice/.goat2/worktrees/proj/lane-1/.env")
            .unwrap();
        assert!(
            explicit_pos > wt_pos,
            "explicit masked_paths inside worktree must appear after worktree --bind"
        );
    }

    #[test]
    fn bwrap_plan_supports_proxy_only_uds_and_fails_closed_on_tcp_port() {
        let uds = SandboxPolicy {
            network: NetworkPolicy::ProxyOnly {
                proxy_port: None,
                proxy_socket: Some(PathBuf::from("/run/goat2/egress.sock")),
            },
            ..Default::default()
        };
        let plan = build_bwrap_plan_for_homes(&uds, SeccompArch::X86_64, &[], false).unwrap();
        assert!(plan.unshare_net);
        assert_eq!(
            plan.proxy_socket_bind,
            Some(PathBuf::from("/run/goat2/egress.sock"))
        );
        assert!(
            plan.args
                .windows(3)
                .any(|w| w == ["--bind", "/run/goat2/egress.sock", "/run/goat2/egress.sock"])
        );

        let tcp = SandboxPolicy {
            network: NetworkPolicy::ProxyOnly {
                proxy_port: Some(8080),
                proxy_socket: None,
            },
            ..Default::default()
        };
        assert!(matches!(
            build_bwrap_plan_for_homes(&tcp, SeccompArch::X86_64, &[], false),
            Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_network",
                ..
            })
        ));
    }
}
