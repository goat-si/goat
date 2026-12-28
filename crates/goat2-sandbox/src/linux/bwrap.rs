//! Linux Bubblewrap (`bwrap`) mount-namespace credential masking, FD-pinned mounts
//! (`--bind-fd` / `--ro-bind-fd`), and `/proc/self/fd` fd-passing.
//!
//! Landlock LSM is strictly additive (allow-only) and cannot carve out denied subpaths inside an
//! allowed read root. Bubblewrap complements Landlock+Seccomp by constructing a default-deny mount
//! namespace that:
//! - Binds only explicitly permitted `read_paths` (`--ro-bind-fd` or `--ro-bind`) and
//!   `write_paths` (`--bind-fd` or `--bind`) — never mounting `--ro-bind / /`.
//! - Passes raw [`std::ffi::OsString`] mount paths (zero `to_string_lossy()`) through NUL-delimited
//!   `--args <fd>` memfds so non-UTF-8 Unix mount paths are preserved verbatim without mangling.
//! - Uses FD-pinned mounts (`--bind-fd` / `--ro-bind-fd`) with component-walked `O_NOFOLLOW`
//!   descriptors and pre/post ancestor `(dev, ino)` swap verification when `bwrap` supports them,
//!   falling back safely to `--bind` / `--ro-bind` when `bwrap` lacks `--bind-fd`.
//! - Masks credential directories with empty `--tmpfs <dir>` mounts and masks individual
//!   credential files with `--ro-bind-data <empty_fd> <file>` (never `--tmpfs` on regular files,
//!   which fails with `ENOTDIR`), ordered after parent binds and before nested worktree binds.
//! - Isolates the network namespace with `--unshare-net` (for `Deny` and `ProxyOnly`), binding
//!   only the proxy Unix domain socket when `ProxyOnly { proxy_socket: Some(sock) }` is requested.
//! - Named loopback ports and host lists keep `--unshare-net`: the launcher's network helper reads
//!   `--info-fd`, opens its listeners inside that namespace and only then lets the program start through
//!   `--block-fd` ([needs_gate]).

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::credentials::{CredentialMaskKind, unix_credential_targets_for_home_os};
use crate::error::SandboxError;
use crate::linux::{SeccompArch, SocketRule, compile_seccomp_plan, needs_private_network};
use crate::policy::{NetworkPolicy, SandboxPolicy, is_unix_absolute};
use crate::safety_gate::ImmutableSafetyGate;
use crate::unix_paths::{
    canonicalize_unix_os_path, is_same_or_ancestor_bytes, normalize_lexical_unix,
    normalize_lexical_unix_bytes, validate_unix_write_os_path,
};
use crate::workspace_protect::{
    Placeholder, ProtectedState, SELF_COMMON_DIR, resolve_workspace_protection,
};

#[cfg(target_os = "linux")]
#[path = "bwrap_exec.rs"]
mod exec;
#[path = "bwrap_fd_bind.rs"]
mod fd_bind;
#[path = "bwrap_file_mask.rs"]
mod file_mask;

#[cfg(target_os = "linux")]
pub use exec::exec_bwrap_sandbox;
#[cfg(unix)]
pub use fd_bind::open_pinned_mount_fd;
pub use fd_bind::{
    AncestorIdentity, BwrapBindMode, bwrap_binary_supports_bind_fd, bwrap_help_supports_bind_fd,
    capture_ancestor_chain, probe_bwrap_bind_fd_support, verify_ancestor_chain,
};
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
    /// FD-pinned bind mount (`--bind-fd <fd> <dest>` or `--ro-bind-fd <fd> <dest>`).
    BindMount {
        source: PathBuf,
        dest: PathBuf,
        read_only: bool,
    },
    /// Where `bwrap` describes the sandbox it made (`--info-fd <fd>`), for the network helper.
    ContainerInfo,
    /// Where `bwrap` waits for the network helper before it starts the program (`--block-fd <fd>`).
    ContainerGate,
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
    /// Exact byte payload written to the sealed, rewound memfd (empty for [`BwrapFdKind::BindMount`]).
    pub payload: Vec<u8>,
}

/// Compiled Bubblewrap execution plan (cross-platform inspectable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BubblewrapPlan {
    /// Ordered raw `OsString` `bwrap` arguments (delivered via `--args <fd>`, never on argv).
    pub args: Vec<OsString>,
    /// Inherited descriptors (`fd >= 3`) to materialize (sealed memfds and/or pinned mount fds).
    pub fd_bindings: Vec<BwrapFdBinding>,
    /// Whether mounts were compiled in FD-pinned (`--bind-fd`/`--ro-bind-fd`) or fallback mode.
    pub bind_mode: BwrapBindMode,
    /// Credential directories masked via `--tmpfs`.
    pub masked_dirs: Vec<PathBuf>,
    /// Credential files masked via `--ro-bind-data <empty_fd> <dest>`.
    pub masked_files: Vec<PathBuf>,
    /// Verified parent `(dev, ino)` cache entries captured for `masked_files` when `existing_only` is true.
    pub file_mask_entries: Vec<FileMaskCacheEntry>,
    /// Verified ancestor `(dev, ino)` chains captured for mount sources when `existing_only` is true.
    pub mount_ancestor_chains: Vec<Vec<AncestorIdentity>>,
    /// Whether `--unshare-net` is active.
    pub unshare_net: bool,
    /// Optional proxy Unix domain socket bind-mounted into the isolated netns.
    pub proxy_socket_bind: Option<PathBuf>,
}

/// Whether the network helper has to open listeners inside the container before the program starts.
pub fn needs_gate(network: &NetworkPolicy) -> bool {
    needs_private_network(network)
        || matches!(network, NetworkPolicy::ProxyOnly { allow_local_ports, .. } if !allow_local_ports.is_empty())
}

/// Whether a read path is one the container has a private version of (`--dev`, `--proc`). This machine's own must
/// not cover it: that would bring back its shared memory and its processes.
fn is_provided(path: &Path) -> bool {
    path == Path::new("/dev")
        || path.starts_with("/proc")
        || ["null", "zero", "full", "random", "urandom", "tty"]
            .iter()
            .any(|device| path == Path::new("/dev").join(device))
}

#[derive(Debug, Clone)]
struct MountSpec {
    lexical: PathBuf,
    canonical: PathBuf,
}

fn os_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

fn path_from_unix_bytes(bytes: Vec<u8>) -> Result<PathBuf, SandboxError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(PathBuf::from(OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes)
            .map(PathBuf::from)
            .map_err(|_| SandboxError::InvalidPath {
                field: "path",
                path: "<non-utf8-path>".to_string(),
                reason: "path must be valid UTF-8 on non-Unix platforms",
            })
    }
}

fn diag_path(path: &Path) -> String {
    let bytes = os_bytes(path);
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .unwrap_or_else(|_| format!("<non-utf8-unix-path len={}>", bytes.len()))
}

fn normalize_unix_path_os(field: &'static str, path: &Path) -> Result<PathBuf, SandboxError> {
    let bytes = os_bytes(path);
    if bytes.is_empty() || bytes[0] != b'/' {
        return Err(SandboxError::InvalidPath {
            field,
            path: diag_path(path),
            reason: "Linux Bubblewrap paths must be Unix absolute paths starting with '/'",
        });
    }
    if bytes.contains(&0) {
        return Err(SandboxError::InvalidPath {
            field,
            path: diag_path(path),
            reason: "path must not contain NUL bytes",
        });
    }
    path_from_unix_bytes(normalize_lexical_unix_bytes(bytes))
}

fn canonical_unix_or_lexical_os(norm: &Path) -> PathBuf {
    match std::fs::canonicalize(norm) {
        Ok(canon) => {
            let bytes = os_bytes(&canon);
            if bytes.first() == Some(&b'/')
                && let Ok(p) = path_from_unix_bytes(normalize_lexical_unix_bytes(bytes))
            {
                return p;
            }
            norm.to_path_buf()
        }
        Err(_) => norm.to_path_buf(),
    }
}

fn is_goat_worktree_path_os(path: &Path) -> bool {
    let segments: Vec<&[u8]> = os_bytes(path)
        .split(|&b| b == b'/')
        .filter(|s| !s.is_empty())
        .collect();
    segments.windows(3).any(|w| {
        matches!(w[0], b".goat2" | b".goat2-dev" | b".goat2-release") && w[1] == b"worktrees"
    })
}

fn path_is_same_or_under_os(ancestor: &Path, candidate: &Path) -> bool {
    is_same_or_ancestor_bytes(os_bytes(ancestor), os_bytes(candidate))
}

fn remap_under_bind_os(
    bind_lexical: &Path,
    bind_canon: &Path,
    target_canon: &Path,
) -> Option<PathBuf> {
    let bind_lex_b = os_bytes(bind_lexical);
    let bind_can_b = os_bytes(bind_canon);
    let target_can_b = os_bytes(target_canon);
    if !is_same_or_ancestor_bytes(bind_can_b, target_can_b) {
        return None;
    }
    let mut suffix = target_can_b.strip_prefix(bind_can_b).unwrap_or(b"");
    while let Some(rest) = suffix.strip_prefix(b"/") {
        suffix = rest;
    }
    if suffix.is_empty() {
        return Some(bind_lexical.to_path_buf());
    }
    let mut out = Vec::with_capacity(bind_lex_b.len() + 1 + suffix.len());
    if bind_lex_b == b"/" {
        out.push(b'/');
        out.extend_from_slice(suffix);
    } else {
        let mut trimmed = bind_lex_b;
        while let Some(rest) = trimmed.strip_suffix(b"/") {
            trimmed = rest;
        }
        out.extend_from_slice(trimmed);
        out.push(b'/');
        out.extend_from_slice(suffix);
    }
    path_from_unix_bytes(out).ok()
}

#[cfg(target_os = "linux")]
fn remap_mount_alias(lex: &Path, source: &Path, target: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    if target.starts_with(source) {
        return None;
    }
    let root = std::fs::metadata(source).ok()?;
    for parent in target.ancestors() {
        if let Ok(meta) = std::fs::metadata(parent)
            && (meta.dev(), meta.ino()) == (root.dev(), root.ino())
        {
            return remap_under_bind_os(lex, parent, target);
        }
    }
    None
}

fn push_os(args: &mut Vec<OsString>, val: impl AsRef<OsStr>) {
    args.push(val.as_ref().to_os_string());
}

fn alloc_bwrap_fd(next_fd: &mut i32, avoid_fd: Option<i32>) -> i32 {
    if Some(*next_fd) == avoid_fd {
        *next_fd += 1;
    }
    let fd = *next_fd;
    *next_fd += 1;
    fd
}

fn emit_bwrap_mount(
    args: &mut Vec<OsString>,
    fd_bindings: &mut Vec<BwrapFdBinding>,
    next_fd: &mut i32,
    avoid_fd: Option<i32>,
    bind_mode: BwrapBindMode,
    spec: &MountSpec,
    read_only: bool,
) -> Result<(), SandboxError> {
    match bind_mode {
        BwrapBindMode::FdPinned => {
            let fd = alloc_bwrap_fd(next_fd, avoid_fd);
            push_os(
                args,
                if read_only {
                    "--ro-bind-fd"
                } else {
                    "--bind-fd"
                },
            );
            push_os(args, fd.to_string());
            push_os(args, &spec.lexical);
            fd_bindings.push(BwrapFdBinding {
                fd,
                proc_fd_path: proc_self_fd_path(fd)?,
                kind: BwrapFdKind::BindMount {
                    source: spec.canonical.clone(),
                    dest: spec.lexical.clone(),
                    read_only,
                },
                payload: Vec::new(),
            });
        }
        BwrapBindMode::PathFallback => {
            push_os(args, if read_only { "--ro-bind" } else { "--bind" });
            push_os(args, &spec.lexical);
            push_os(args, &spec.lexical);
        }
    }
    Ok(())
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
pub fn build_bwrap_plan_for_homes(
    policy: &SandboxPolicy,
    arch: SeccompArch,
    homes: &[String],
    existing_only: bool,
) -> Result<BubblewrapPlan, SandboxError> {
    build_bwrap_plan_for_homes_with_avoid(policy, arch, homes, existing_only, None)
}

/// Build a fail-closed [`BubblewrapPlan`] while skipping `avoid_fd` (e.g. launcher `--status-fd`).
pub fn build_bwrap_plan_for_homes_with_avoid(
    policy: &SandboxPolicy,
    arch: SeccompArch,
    homes: &[String],
    existing_only: bool,
    avoid_fd: Option<i32>,
) -> Result<BubblewrapPlan, SandboxError> {
    build_bwrap_plan_for_homes_with_options(
        policy,
        arch,
        homes,
        existing_only,
        avoid_fd,
        BwrapBindMode::PathFallback,
    )
}

/// Build a fail-closed [`BubblewrapPlan`] with explicit `avoid_fd` and [`BwrapBindMode`].
///
/// When `bind_mode` is [`BwrapBindMode::FdPinned`], mount entries emit `--ro-bind-fd <fd> <dest>`
/// and `--bind-fd <fd> <dest>` backed by [`BwrapFdKind::BindMount`] entries targeting the
/// canonicalized source paths; when [`BwrapBindMode::PathFallback`], mounts emit raw `OsString`
/// `--ro-bind` / `--bind` pairs.
pub fn build_bwrap_plan_for_homes_with_options(
    policy: &SandboxPolicy,
    arch: SeccompArch,
    homes: &[String],
    existing_only: bool,
    avoid_fd: Option<i32>,
    bind_mode: BwrapBindMode,
) -> Result<BubblewrapPlan, SandboxError> {
    policy.validate()?;
    crate::policy::verify_approved_paths(policy)?;
    // Enforce the immutable safety gate directly on Bubblewrap plans (never rely on Landlock).
    ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;

    // Validate network policy fail-closed for Bubblewrap:
    let (unshare_net, proxy_socket_bind) = match &policy.network {
        NetworkPolicy::Deny => (true, None),
        network if needs_private_network(network) => (true, None),
        NetworkPolicy::ProxyOnly {
            proxy_port: None,
            proxy_socket: Some(sock),
            ..
        } => {
            let norm = normalize_unix_path_os("network.proxy_socket", sock)?;
            let canon = canonicalize_unix_os_path("network.proxy_socket", &norm)?;
            (
                true,
                Some(MountSpec {
                    lexical: norm,
                    canonical: canon,
                }),
            )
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
            ..
        } => {
            return Err(SandboxError::InvalidNetworkPolicy(
                "proxy_only requires a proxy_socket on Linux".to_string(),
            ));
        }
        NetworkPolicy::LoopbackOnly { .. } | NetworkPolicy::Allowlist { .. } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_network",
                detail: "Linux cannot open every loopback port; name them in `allow_local_ports` or use \
                         network mode `deny`"
                    .to_string(),
            });
        }
    };

    let gated = needs_gate(&policy.network);
    let sockets = match (proxy_socket_bind.is_some(), gated) {
        (false, false) => SocketRule::Unrestricted,
        (true, false) => SocketRule::UnixStream,
        (false, true) => SocketRule::Tcp,
        (true, true) => SocketRule::UnixStreamOrTcp,
    };
    let seccomp_plan = compile_seccomp_plan(policy, arch, None, sockets, true);

    // Normalize read/write paths using raw OS bytes (zero `to_string_lossy`); split nested GOAT
    // worktree write binds so they are mounted AFTER credential masks.
    let mut write_set: BTreeSet<PathBuf> = BTreeSet::new();
    let mut regular_writes: Vec<MountSpec> = Vec::new();
    let mut worktree_writes: Vec<MountSpec> = Vec::new();
    for path in &policy.write_paths {
        let norm = normalize_unix_path_os("write_paths", path)?;
        let canon = canonicalize_unix_os_path("write_paths", &norm)?;
        validate_unix_write_os_path("write_paths", &norm, &canon, homes)?;
        if write_set.insert(norm.clone()) {
            let spec = MountSpec {
                lexical: norm,
                canonical: canon,
            };
            if is_goat_worktree_path_os(&spec.lexical) {
                worktree_writes.push(spec);
            } else {
                regular_writes.push(spec);
            }
        }
    }

    let mut read_binds: Vec<MountSpec> = Vec::new();
    let mut seen_reads: BTreeSet<PathBuf> = BTreeSet::new();
    for path in &policy.read_paths {
        let norm = normalize_unix_path_os("read_paths", path)?;
        if !is_provided(&norm) && !write_set.contains(&norm) && seen_reads.insert(norm.clone()) {
            let canon = canonicalize_unix_os_path("read_paths", &norm)?;
            read_binds.push(MountSpec {
                lexical: norm,
                canonical: canon,
            });
        }
    }

    // Collect credential masks (directories -> `--tmpfs`, files -> `--ro-bind-data <empty_fd>`).
    let mut masked_dirs: Vec<PathBuf> = Vec::new();
    let mut masked_files: Vec<PathBuf> = Vec::new();
    let mut explicit_masked_dirs: Vec<PathBuf> = Vec::new();
    let mut explicit_masked_files: Vec<PathBuf> = Vec::new();
    let mut seen_dir_masks: BTreeSet<PathBuf> = BTreeSet::new();
    let mut seen_file_masks: BTreeSet<PathBuf> = BTreeSet::new();
    let mut file_mask_cache = BwrapFileMaskCache::new();

    if policy.mask_credentials {
        let all_parent_binds: Vec<(PathBuf, PathBuf)> = read_binds
            .iter()
            .chain(regular_writes.iter())
            .chain(worktree_writes.iter())
            .map(|m| (m.lexical.clone(), m.canonical.clone()))
            .collect();

        // A bind destination may itself be a symlink on the host. Verify
        // the parent actually serving that mount rather than walking the link.
        let backing = |dest: &Path| {
            all_parent_binds
                .iter()
                .rev()
                .find_map(|(lex, source)| remap_under_bind_os(source, lex, dest))
                .unwrap_or_else(|| dest.to_owned())
        };

        // A single object can be visible at several mount destinations, even
        // when its lexical path already matches a different bind.
        let destinations = |path: &Path, canonical: &Path| {
            let mut found = BTreeSet::new();
            for (lex, source) in &all_parent_binds {
                if path.starts_with(lex) {
                    found.insert(path.to_owned());
                }
                if let Some(mapped) = remap_under_bind_os(lex, source, canonical) {
                    found.insert(mapped);
                }
                // A host bind mount has its own canonical path but shares
                // device and inode with the original directory.
                #[cfg(target_os = "linux")]
                if let Some(mapped) = remap_mount_alias(lex, source, canonical) {
                    found.insert(mapped);
                }
                if source.starts_with(canonical) {
                    found.insert(lex.clone());
                }
            }
            found
        };

        for home in homes {
            if !is_unix_absolute(home) {
                continue;
            }
            let norm_home = PathBuf::from(normalize_lexical_unix(home));
            let canon_home = canonical_unix_or_lexical_os(&norm_home);
            let mut home_variants: Vec<PathBuf> = vec![norm_home];
            if !home_variants.contains(&canon_home) {
                home_variants.push(canon_home);
            }

            for home_variant in &home_variants {
                for target in unix_credential_targets_for_home_os(home_variant, false) {
                    let target_path = target.path;
                    let target_canon = canonical_unix_or_lexical_os(&target_path);
                    let bound_destinations = destinations(&target_path, &target_canon);
                    if bound_destinations.is_empty() {
                        continue;
                    }
                    if existing_only && !target_path.exists() {
                        continue;
                    }
                    for dest in bound_destinations {
                        match target.kind {
                            CredentialMaskKind::Directory => {
                                if seen_dir_masks.insert(dest.clone()) {
                                    masked_dirs.push(dest);
                                }
                            }
                            CredentialMaskKind::File => {
                                if seen_file_masks.insert(dest.clone()) {
                                    masked_files.push(dest);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Skip file masks strictly inside an already-`--tmpfs`'d directory.
        masked_files.retain(|f| !masked_dirs.iter().any(|d| path_is_same_or_under_os(d, f)));

        if existing_only {
            for file in &masked_files {
                let _ = file_mask_cache.insert_or_verify(backing(file))?;
            }
        }

        // Explicit `policy.masked_paths` (never silently skip non-UTF-8 Unix paths!).
        for extra in &policy.masked_paths {
            let bytes = os_bytes(extra);
            if bytes.first() != Some(&b'/') {
                continue;
            }
            let norm = normalize_unix_path_os("masked_paths", extra)?;
            let canonical = canonicalize_unix_os_path("masked_paths", &norm)?;
            let missing = match norm.try_exists() {
                Ok(found) => !found,
                Err(source) => {
                    return Err(SandboxError::Io {
                        stage: "linux_bwrap_mask_stat",
                        source,
                    });
                }
            };
            let mut targets = destinations(&norm, &canonical);
            targets.insert(norm.clone());
            for dest in targets {
                // A missing child of a read-only mount cannot be created by
                // the child. Never ask bwrap to create it on that mount.
                if missing
                    && read_binds.iter().any(|b| dest.starts_with(&b.lexical))
                    && !regular_writes
                        .iter()
                        .chain(&worktree_writes)
                        .any(|b| dest.starts_with(&b.lexical))
                {
                    continue;
                }
                if missing
                    && existing_only
                    && !regular_writes
                        .iter()
                        .chain(&worktree_writes)
                        .any(|b| dest.starts_with(&b.lexical))
                {
                    continue;
                }
                if bytes.ends_with(b"/") || dest.is_dir() {
                    if seen_dir_masks.insert(dest.clone()) {
                        explicit_masked_dirs.push(dest);
                    }
                } else if seen_file_masks.insert(dest.clone()) {
                    if existing_only {
                        file_mask_cache.insert_or_verify(backing(&dest))?;
                    }
                    explicit_masked_files.push(dest);
                }
            }
        }
    }

    // Repository control files and the folders above them, at every place a write bind shows them.
    let protection = resolve_workspace_protection(policy)?;
    let write_binds: Vec<&MountSpec> = regular_writes.iter().chain(&worktree_writes).collect();
    let shown_at = |path: &Path| -> BTreeSet<PathBuf> {
        write_binds
            .iter()
            .filter_map(|bind| remap_under_bind_os(&bind.lexical, &bind.canonical, path))
            .collect()
    };
    let mut protected_mounts: Vec<(MountSpec, bool)> = Vec::new();
    let mut protected_placeholders: Vec<(PathBuf, Placeholder)> = Vec::new();
    for dir in &protection.pinned_dirs {
        for lexical in shown_at(dir) {
            let canonical = dir.clone();
            protected_mounts.push((MountSpec { lexical, canonical }, false));
        }
    }
    for entry in &protection.read_only {
        match entry.state {
            ProtectedState::Present => {
                for lexical in shown_at(&entry.path) {
                    let canonical = entry.path.clone();
                    protected_mounts.push((MountSpec { lexical, canonical }, true));
                }
            }
            ProtectedState::Missing(Some(placeholder)) => protected_placeholders.extend(
                shown_at(&entry.path)
                    .into_iter()
                    .map(|at| (at, placeholder)),
            ),
            ProtectedState::Missing(None) => {}
            ProtectedState::Link | ProtectedState::DanglingTarget => {
                return Err(SandboxError::EnforcementFailed {
                    stage: "linux_bwrap_workspace_protect",
                    detail: format!(
                        "Bubblewrap cannot protect the linked path {}",
                        diag_path(&entry.path)
                    ),
                });
            }
        }
    }
    // A folder mounted again would show a credential below it again.
    if let Some(masked) = masked_dirs.iter().chain(&masked_files).find(|masked| {
        protected_mounts
            .iter()
            .any(|(spec, _)| path_is_same_or_under_os(&spec.lexical, masked))
    }) {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_workspace_protect",
            detail: format!(
                "credential mask {} lies in a protected folder",
                diag_path(masked)
            ),
        });
    }

    // Capture ancestor `(dev, ino)` chains for every existing mount source when `existing_only` is true.
    let mut mount_ancestor_chains: Vec<Vec<AncestorIdentity>> = Vec::new();
    if existing_only {
        for spec in read_binds
            .iter()
            .chain(regular_writes.iter())
            .chain(worktree_writes.iter())
            .chain(protected_mounts.iter().map(|(spec, _)| spec))
            .chain(proxy_socket_bind.iter())
        {
            mount_ancestor_chains.push(capture_ancestor_chain(&spec.canonical)?);
        }
    }

    // Reserve descriptor numbers >= 3, skipping `avoid_fd` (e.g. launcher `--status-fd`).
    let mut next_fd: i32 = 3;
    let args_fd: i32 = alloc_bwrap_fd(&mut next_fd, avoid_fd);
    let seccomp_fd: i32 = alloc_bwrap_fd(&mut next_fd, avoid_fd);

    let mut args: Vec<OsString> = Vec::new();
    for flag in [
        "--clearenv",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--new-session",
        "--die-with-parent",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
    ] {
        push_os(&mut args, flag);
    }

    if unshare_net {
        push_os(&mut args, "--unshare-net");
    }

    let mut fd_bindings: Vec<BwrapFdBinding> = Vec::new();

    if gated {
        for (flag, kind) in [
            ("--info-fd", BwrapFdKind::ContainerInfo),
            ("--block-fd", BwrapFdKind::ContainerGate),
        ] {
            let fd = alloc_bwrap_fd(&mut next_fd, avoid_fd);
            push_os(&mut args, flag);
            push_os(&mut args, fd.to_string());
            fd_bindings.push(BwrapFdBinding {
                fd,
                proc_fd_path: proc_self_fd_path(fd)?,
                kind,
                payload: Vec::new(),
            });
        }
    }

    // Read-only binds first (default-deny: never `--ro-bind / /`).
    for spec in &read_binds {
        emit_bwrap_mount(
            &mut args,
            &mut fd_bindings,
            &mut next_fd,
            avoid_fd,
            bind_mode,
            spec,
            true,
        )?;
    }

    // Writable non-worktree binds.
    for spec in &regular_writes {
        emit_bwrap_mount(
            &mut args,
            &mut fd_bindings,
            &mut next_fd,
            avoid_fd,
            bind_mode,
            spec,
            false,
        )?;
    }

    // Home credential directory masks (`--tmpfs`) and file masks (`--ro-bind-data <fd> <dest>`).
    for dir in &masked_dirs {
        push_os(&mut args, "--tmpfs");
        push_os(&mut args, dir);
    }

    let seccomp_bytes = encode_seccomp_bpf_bytes(&seccomp_plan.instructions);

    for file in &masked_files {
        let fd = alloc_bwrap_fd(&mut next_fd, avoid_fd);
        push_os(&mut args, "--ro-bind-data");
        push_os(&mut args, fd.to_string());
        push_os(&mut args, file);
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
    for spec in &worktree_writes {
        emit_bwrap_mount(
            &mut args,
            &mut fd_bindings,
            &mut next_fd,
            avoid_fd,
            bind_mode,
            spec,
            false,
        )?;
    }

    // Repository control files come AFTER every write bind they lie in, folders first.
    for (spec, read_only) in &protected_mounts {
        emit_bwrap_mount(
            &mut args,
            &mut fd_bindings,
            &mut next_fd,
            avoid_fd,
            bind_mode,
            spec,
            *read_only,
        )?;
    }
    // Only in plans: the launcher creates placeholders on disk before it plans.
    for (at, placeholder) in &protected_placeholders {
        let payload = match placeholder {
            Placeholder::EmptyDir => {
                push_os(&mut args, "--tmpfs");
                push_os(&mut args, at);
                push_os(&mut args, "--remount-ro");
                push_os(&mut args, at);
                continue;
            }
            Placeholder::EmptyFile => Vec::new(),
            Placeholder::SelfCommonDir => SELF_COMMON_DIR.to_vec(),
        };
        let fd = alloc_bwrap_fd(&mut next_fd, avoid_fd);
        push_os(&mut args, "--ro-bind-data");
        push_os(&mut args, fd.to_string());
        push_os(&mut args, at);
        fd_bindings.push(BwrapFdBinding {
            fd,
            proc_fd_path: proc_self_fd_path(fd)?,
            kind: BwrapFdKind::MaskedFileData { target: at.clone() },
            payload,
        });
    }

    // Explicit `policy.masked_paths` come AFTER worktree binds so explicit masks inside a worktree
    // cannot be unmasked by the worktree bind.
    for dir in &explicit_masked_dirs {
        push_os(&mut args, "--tmpfs");
        push_os(&mut args, dir);
    }
    for file in &explicit_masked_files {
        let fd = alloc_bwrap_fd(&mut next_fd, avoid_fd);
        push_os(&mut args, "--ro-bind-data");
        push_os(&mut args, fd.to_string());
        push_os(&mut args, file);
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
    let proxy_socket_path = proxy_socket_bind.as_ref().map(|s| s.lexical.clone());
    if let Some(ref sock_spec) = proxy_socket_bind {
        emit_bwrap_mount(
            &mut args,
            &mut fd_bindings,
            &mut next_fd,
            avoid_fd,
            bind_mode,
            sock_spec,
            false,
        )?;
    }

    if let Some(ref wd) = policy.working_dir {
        let norm_wd = normalize_unix_path_os("working_dir", wd)?;
        push_os(&mut args, "--chdir");
        push_os(&mut args, &norm_wd);
    }

    // Attach seccomp BPF filter via inherited fd.
    push_os(&mut args, "--seccomp");
    push_os(&mut args, seccomp_fd.to_string());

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

    let file_mask_entries: Vec<FileMaskCacheEntry> =
        file_mask_cache.entries().into_iter().collect();

    Ok(BubblewrapPlan {
        args,
        fd_bindings: all_bindings,
        bind_mode,
        masked_dirs,
        masked_files,
        file_mask_entries,
        mount_ancestor_chains,
        unshare_net,
        proxy_socket_bind: proxy_socket_path,
    })
}

#[cfg(test)]
#[path = "bwrap_tests.rs"]
mod tests;

/// The Bubblewrap arguments that hide and show the same paths as the launcher does for a Vault fence plan.
/// Everything else stays as it is outside.
///
/// Bubblewrap has no Landlock, so on its own this neither blocks the host's port nor keeps the program from
/// looking into other processes. It is not a replacement for the launcher.
///
/// Bubblewrap follows links, so it cannot mount over one. A plan that needs that is refused.
pub fn build_vault_fence_bwrap_args(
    plan: &crate::vault_fence::FencePlan,
    seccomp_fd: i32,
    working_dir: &Path,
) -> Result<Vec<OsString>, SandboxError> {
    use crate::vault_fence::{FenceMount, HiddenKind};

    let mut args: Vec<OsString> = Vec::new();
    let mut push = |parts: &[&OsStr]| args.extend(parts.iter().map(|part| part.to_os_string()));
    let root = OsStr::new("/");
    push(&[OsStr::new("--dev-bind"), root, root]);
    let mut covers: Vec<&Path> = Vec::new();
    for step in &plan.mounts {
        match step {
            FenceMount::Cover { path }
            | FenceMount::Hide {
                path,
                kind: HiddenKind::Folder,
            } => {
                push(&[OsStr::new("--tmpfs"), path.as_os_str()]);
                covers.push(path);
            }
            FenceMount::Show {
                path, read_only, ..
            } => {
                let bind = if *read_only { "--ro-bind" } else { "--bind" };
                push(&[OsStr::new(bind), path.as_os_str(), path.as_os_str()]);
            }
            FenceMount::Link { path, target } => {
                push(&[
                    OsStr::new("--symlink"),
                    target.as_os_str(),
                    path.as_os_str(),
                ]);
            }
            FenceMount::Pin { path, link: false } => {
                push(&[OsStr::new("--bind"), path.as_os_str(), path.as_os_str()]);
            }
            FenceMount::Protect { path } => {
                push(&[OsStr::new("--ro-bind"), path.as_os_str(), path.as_os_str()]);
            }
            FenceMount::Pin { path, link: true }
            | FenceMount::Hide {
                path,
                kind: HiddenKind::Link,
            } => {
                return Err(SandboxError::EnforcementFailed {
                    stage: "linux_vault_fence",
                    detail: format!("Bubblewrap cannot mount over the link {}", diag_path(path)),
                });
            }
            FenceMount::Hide {
                path,
                kind: HiddenKind::File,
            } => {
                push(&[
                    OsStr::new("--ro-bind"),
                    OsStr::new("/dev/null"),
                    path.as_os_str(),
                ]);
            }
        }
    }
    for path in covers {
        push(&[OsStr::new("--remount-ro"), path.as_os_str()]);
    }
    push(&[OsStr::new("--chdir"), working_dir.as_os_str()]);
    let seccomp_fd = seccomp_fd.to_string();
    push(&[OsStr::new("--seccomp"), OsStr::new(&seccomp_fd)]);
    Ok(args)
}
