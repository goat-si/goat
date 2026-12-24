//! Linux Landlock LSM + Seccomp-BPF policy planner and runtime enforcer.
//!
//! All plan structures and [`build_linux_plan`] compile on every OS so unit
//! tests and cross-platform audits can inspect Landlock rulesets and compiled
//! BPF programs on macOS, Linux, and Windows. Runtime enforcement via
//! [`apply_linux`] is compiled on Linux only.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy, is_unix_absolute};
use crate::safety_gate::ImmutableSafetyGate;
use crate::unix_paths::{canonicalize_unix_path, normalize_lexical_unix, validate_unix_write_path};

// Linux Landlock FS access rights (UAPI ABI v1-v3).
pub const LANDLOCK_ACCESS_FS_EXECUTE: u64 = 1 << 0;
pub const LANDLOCK_ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
pub const LANDLOCK_ACCESS_FS_READ_FILE: u64 = 1 << 2;
pub const LANDLOCK_ACCESS_FS_READ_DIR: u64 = 1 << 3;
pub const LANDLOCK_ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
pub const LANDLOCK_ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
pub const LANDLOCK_ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
pub const LANDLOCK_ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
pub const LANDLOCK_ACCESS_FS_MAKE_REG: u64 = 1 << 8;
pub const LANDLOCK_ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
pub const LANDLOCK_ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
pub const LANDLOCK_ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
pub const LANDLOCK_ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
pub const LANDLOCK_ACCESS_FS_REFER: u64 = 1 << 13;
pub const LANDLOCK_ACCESS_FS_TRUNCATE: u64 = 1 << 14;

// Linux Landlock network access rights (UAPI ABI v4).
pub const LANDLOCK_ACCESS_NET_BIND_TCP: u64 = 1 << 0;
pub const LANDLOCK_ACCESS_NET_CONNECT_TCP: u64 = 1 << 1;

// Linux Landlock IPC/signal scopes (UAPI ABI v6, Linux 6.12+).
pub const LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
pub const LANDLOCK_SCOPE_SIGNAL: u64 = 1 << 1;

/// Whether the launcher runs this mode in a network namespace of its own, where only the ports its network
/// helper listens on exist (crate::broker).
pub fn needs_private_network(network: &NetworkPolicy) -> bool {
    match network {
        NetworkPolicy::LoopbackOnly { allow_local_ports } => !allow_local_ports.is_empty(),
        NetworkPolicy::Allowlist { .. } => true,
        NetworkPolicy::Deny | NetworkPolicy::ProxyOnly { .. } => false,
    }
}

/// The ports [needs_private_network] modes may connect to.
fn private_ports(network: &NetworkPolicy) -> &[u16] {
    match network {
        NetworkPolicy::LoopbackOnly { allow_local_ports } => allow_local_ports,
        NetworkPolicy::Allowlist { .. } => &[EGRESS_PROXY_PORT],
        NetworkPolicy::Deny | NetworkPolicy::ProxyOnly { .. } => &[],
    }
}

/// Where a program with a host list finds the egress proxy. Only its own network namespace has this port.
pub const EGRESS_PROXY_PORT: u16 = 3128;

/// Which sockets a program may make when the network is not closed entirely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SocketRule {
    /// Nothing beyond the denied calls.
    Unrestricted,
    /// Unix streams, for a proxy socket.
    UnixStream,
    /// TCP, inside a private network namespace.
    Tcp,
    /// Both.
    UnixStreamOrTcp,
}

/// Minimum required Linux Landlock ABI version.
///
/// ABI v3 (Linux 6.2+) is required so `LANDLOCK_ACCESS_FS_TRUNCATE` is enforced;
/// earlier kernels silently allow `truncate()` outside `write_paths`.
pub const MIN_LANDLOCK_ABI: i64 = 3;

/// Validate that the host kernel's Landlock ABI meets [`MIN_LANDLOCK_ABI`].
pub fn validate_landlock_abi(abi: i64) -> Result<(), SandboxError> {
    if abi < 1 {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_landlock_abi",
            detail: "Landlock LSM is unavailable on this kernel".to_string(),
        });
    }
    if abi < MIN_LANDLOCK_ABI {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_landlock_abi",
            detail: format!(
                "Landlock ABI v{abi} is below minimum required v{MIN_LANDLOCK_ABI} \
                 (Linux 6.2+ required for truncate protection); failing closed"
            ),
        });
    }
    Ok(())
}

/// All Landlock FS bits handled by the ruleset (ABI v1-v3).
pub const LANDLOCK_FS_HANDLED_ALL: u64 = LANDLOCK_ACCESS_FS_EXECUTE
    | LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_READ_FILE
    | LANDLOCK_ACCESS_FS_READ_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_FILE
    | LANDLOCK_ACCESS_FS_MAKE_CHAR
    | LANDLOCK_ACCESS_FS_MAKE_DIR
    | LANDLOCK_ACCESS_FS_MAKE_REG
    | LANDLOCK_ACCESS_FS_MAKE_SOCK
    | LANDLOCK_ACCESS_FS_MAKE_FIFO
    | LANDLOCK_ACCESS_FS_MAKE_BLOCK
    | LANDLOCK_ACCESS_FS_MAKE_SYM
    | LANDLOCK_ACCESS_FS_REFER
    | LANDLOCK_ACCESS_FS_TRUNCATE;

/// Read-only Landlock FS access mask (excluding execute).
pub const LANDLOCK_FS_READ_ONLY: u64 = LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR;

/// Safe writable Landlock FS access mask (deliberately excludes `MAKE_CHAR`,
/// `MAKE_BLOCK`, and `MAKE_SOCK`).
pub const LANDLOCK_FS_WRITE_SAFE: u64 = LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_REMOVE_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_FILE
    | LANDLOCK_ACCESS_FS_MAKE_DIR
    | LANDLOCK_ACCESS_FS_MAKE_REG
    | LANDLOCK_ACCESS_FS_MAKE_FIFO
    | LANDLOCK_ACCESS_FS_MAKE_SYM
    | LANDLOCK_ACCESS_FS_TRUNCATE;

/// Subset of Landlock FS rights valid on regular (non-directory) files.
///
/// Linux Landlock rejects (`EINVAL`) directory-only rights such as `READ_DIR`
/// or `MAKE_*` when attached to a non-directory file descriptor.
pub const LANDLOCK_FS_FILE_ONLY_MASK: u64 = LANDLOCK_ACCESS_FS_EXECUTE
    | LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_READ_FILE
    | LANDLOCK_ACCESS_FS_TRUNCATE;

/// Compute the kernel-safe Landlock `allowed_access` mask for a resolved path
/// given whether the opened inode is a directory.
pub const fn effective_landlock_access(requested: u64, handled_fs: u64, is_dir: bool) -> u64 {
    let masked = requested & handled_fs;
    if is_dir {
        masked
    } else {
        masked & LANDLOCK_FS_FILE_ONLY_MASK
    }
}

// Classic BPF opcodes & Seccomp return actions.
pub const BPF_LD_W_ABS: u16 = 0x20;
pub const BPF_ALU_AND_K: u16 = 0x54;
pub const BPF_JMP_JEQ_K: u16 = 0x15;
pub const BPF_JMP_JGE_K: u16 = 0x35;
pub const BPF_JMP_JSET_K: u16 = 0x45;
pub const BPF_RET_K: u16 = 0x06;
pub const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const SECCOMP_RET_ERRNO_EPERM: u32 = 0x0005_0000 | 1;
pub const SECCOMP_RET_ERRNO_ENOSYS: u32 = 0x0005_0000 | 38;
pub const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

/// Linux `AF_UNIX` socket domain and `SOCK_STREAM` type mask for UDS `ProxyOnly` seccomp checks.
pub const LINUX_AF_UNIX: u32 = 1;
const LINUX_AF_INET: u32 = 2;
const LINUX_AF_INET6: u32 = 10;
const LINUX_IPPROTO_TCP: u32 = 6;
pub const LINUX_SOCK_STREAM: u32 = 1;
pub const LINUX_SOCK_TYPE_MASK: u32 = 0x0000_000f;

/// Linux x32 ABI syscall number bit (`__X32_SYSCALL_BIT`).
pub const X32_SYSCALL_BIT: u32 = 0x4000_0000;

/// Namespace creation flags for `clone(flags, ...)` blocked even when `allow_fork` is true:
/// `CLONE_NEWNS | CLONE_NEWCGROUP | CLONE_NEWUTS | CLONE_NEWIPC | CLONE_NEWUSER | CLONE_NEWPID | CLONE_NEWNET`.
pub const CLONE_NAMESPACE_FLAGS_MASK: u32 = 0x7e02_0000;

/// Linux audit architecture identifier for seccomp BPF validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeccompArch {
    X86_64,
    Aarch64,
}

impl SeccompArch {
    /// Kernel `AUDIT_ARCH_*` value stored in `seccomp_data.arch` (offset 4).
    pub const fn audit_arch(self) -> u32 {
        match self {
            Self::X86_64 => 0xc000_003e,
            Self::Aarch64 => 0xc000_00b7,
        }
    }
}

/// Binary-compatible `struct sock_filter` classic BPF instruction.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BpfInstruction {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

impl BpfInstruction {
    pub const fn stmt(code: u16, k: u32) -> Self {
        Self {
            code,
            jt: 0,
            jf: 0,
            k,
        }
    }

    pub const fn jump_eq(k: u32, jt: u8, jf: u8) -> Self {
        Self {
            code: BPF_JMP_JEQ_K,
            jt,
            jf,
            k,
        }
    }

    pub const fn jump_ge(k: u32, jt: u8, jf: u8) -> Self {
        Self {
            code: BPF_JMP_JGE_K,
            jt,
            jf,
            k,
        }
    }

    pub const fn jump_set(k: u32, jt: u8, jf: u8) -> Self {
        Self {
            code: BPF_JMP_JSET_K,
            jt,
            jf,
            k,
        }
    }
}

/// A single Landlock path rule granting read-only or read-write access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandlockPathRule {
    pub path: PathBuf,
    pub allowed_access: u64,
    pub writable: bool,
}

/// A Landlock TCP port rule (ABI v4) for outbound allowlists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandlockNetPortRule {
    pub port: u16,
    pub allowed_access: u64,
}

/// Compiled Landlock ruleset plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandlockRulesetPlan {
    pub handled_access_fs: u64,
    pub handled_access_net: u64,
    pub path_rules: Vec<LandlockPathRule>,
    pub net_port_rules: Vec<LandlockNetPortRule>,
}

/// Compiled Seccomp-BPF filter plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeccompFilterPlan {
    pub arch: SeccompArch,
    pub denied_syscalls: Vec<u32>,
    pub instructions: Vec<BpfInstruction>,
}

/// Full Linux sandbox plan combining `NO_NEW_PRIVS`, Landlock, and Seccomp-BPF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxSandboxPlan {
    pub no_new_privs: bool,
    /// The plan only holds inside a network namespace of its own ([needs_private_network]).
    pub private_network: bool,
    pub landlock: LandlockRulesetPlan,
    pub seccomp: SeccompFilterPlan,
}

/// Bubblewrap (`bwrap`) mount-namespace credential masking & `/proc/self/fd` fd-passing.
pub mod bwrap;
/// Read-only repository control files through a private mount namespace.
#[cfg(target_os = "linux")]
pub(crate) mod protect_ns;
/// Syscall numbers per supported Linux architecture.
pub mod syscalls;
/// The Vault fence for full-access agents.
pub mod vault_fence;

/// Compile a validated [`SandboxPolicy`] into a [`LinuxSandboxPlan`] for the
/// specified Linux architecture (denying `tgkill` unconditionally when no self PID
/// is bound).
pub fn build_linux_plan(
    policy: &SandboxPolicy,
    arch: SeccompArch,
) -> Result<LinuxSandboxPlan, SandboxError> {
    build_linux_plan_for_pid(policy, arch, None)
}

/// Compile a validated [`SandboxPolicy`] into a [`LinuxSandboxPlan`] bound to
/// `self_pid` (when provided, `tgkill` is permitted only when `tgid == self_pid`
/// so self-signals such as `abort()` work while signaling any other process is denied).
pub fn build_linux_plan_for_pid(
    policy: &SandboxPolicy,
    arch: SeccompArch,
    self_pid: Option<u32>,
) -> Result<LinuxSandboxPlan, SandboxError> {
    policy.validate()?;
    crate::policy::verify_approved_paths(policy)?;
    let _ = crate::workspace_protect::resolve_workspace_protection(policy)?;

    let read_access = if policy.allow_exec {
        LANDLOCK_FS_READ_ONLY | LANDLOCK_ACCESS_FS_EXECUTE
    } else {
        LANDLOCK_FS_READ_ONLY
    };
    let write_access = read_access | LANDLOCK_FS_WRITE_SAFE;

    // Collect write paths first so a path listed in both read_paths and
    // write_paths receives a single merged read-write rule. Validate both
    // lexical and canonicalized targets against forbidden Unix write roots
    // so symlinks to `/`, `/etc`, `$HOME`, etc. fail closed at plan time.
    let mut normalized_write_paths = Vec::with_capacity(policy.write_paths.len());
    let mut write_set = BTreeSet::new();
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
                reason: "Linux Landlock paths must be Unix absolute paths starting with '/'",
            });
        }
        let normalized = normalize_lexical_unix(raw);
        let canonical = canonicalize_unix_path("write_paths", raw, &normalized)?;
        validate_unix_write_path("write_paths", raw, &normalized, &canonical)?;
        let norm_path = PathBuf::from(&normalized);
        write_set.insert(norm_path.clone());
        normalized_write_paths.push(norm_path);
    }

    let mut path_rules = Vec::new();
    let mut seen = BTreeSet::new();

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
                reason: "Linux Landlock paths must be Unix absolute paths starting with '/'",
            });
        }
        let norm_path = PathBuf::from(normalize_lexical_unix(raw));
        if seen.insert(norm_path.clone()) {
            let writable = write_set.contains(&norm_path);
            // Git and shells open it for writing even to discard output; macOS allows that too.
            let discard = if norm_path == Path::new("/dev/null") {
                LANDLOCK_ACCESS_FS_WRITE_FILE | LANDLOCK_ACCESS_FS_TRUNCATE
            } else {
                0
            };
            path_rules.push(LandlockPathRule {
                path: norm_path,
                allowed_access: if writable { write_access } else { read_access } | discard,
                writable,
            });
        }
    }

    for norm_path in normalized_write_paths {
        if seen.insert(norm_path.clone()) {
            path_rules.push(LandlockPathRule {
                path: norm_path,
                allowed_access: write_access,
                writable: true,
            });
        }
    }

    // Enforce immutable safety gate AFTER path validation so invalid write_paths keep their
    // exact error variant.
    ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;

    // Fail closed on network modes that Linux Landlock/seccomp cannot enforce without
    // a dedicated network namespace or Unix domain socket proxy.
    let mut sockets = SocketRule::Unrestricted;
    let (handled_access_net, net_port_rules) = match &policy.network {
        NetworkPolicy::Deny => (
            LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP,
            Vec::new(),
        ),
        network if needs_private_network(network) => {
            sockets = SocketRule::Tcp;
            let rules = private_ports(network)
                .iter()
                .map(|port| LandlockNetPortRule {
                    port: *port,
                    allowed_access: LANDLOCK_ACCESS_NET_CONNECT_TCP,
                })
                .collect();
            (
                LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP,
                rules,
            )
        }
        // Landlock cannot keep this program from the user's other Unix sockets, so the combination stays with
        // Bubblewrap, where only the listed paths exist.
        NetworkPolicy::ProxyOnly {
            allow_local_ports, ..
        } if !allow_local_ports.is_empty() => {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_network",
                detail: "a proxy_socket together with allow_local_ports needs --use-bwrap on Linux"
                    .to_string(),
            });
        }
        NetworkPolicy::ProxyOnly {
            proxy_port: None,
            proxy_socket: Some(sock),
            ..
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
            let norm_sock = PathBuf::from(normalize_lexical_unix(raw));
            if seen.insert(norm_sock.clone()) {
                path_rules.push(LandlockPathRule {
                    path: norm_sock,
                    allowed_access: LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_WRITE_FILE,
                    writable: false,
                });
            }
            sockets = SocketRule::UnixStream;
            (
                LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP,
                Vec::new(),
            )
        }
        NetworkPolicy::ProxyOnly {
            proxy_port: Some(_),
            ..
        } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_network",
                detail: "Linux Landlock/seccomp cannot restrict TCP proxy_port destinations to \
                         loopback only; use `deny` or `proxy_only` with a Unix domain `proxy_socket`"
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
                stage: "linux_network",
                detail: "Linux cannot open every loopback port; name them in `allow_local_ports` or use \
                         network mode `deny`"
                    .to_string(),
            });
        }
    };

    let landlock = LandlockRulesetPlan {
        handled_access_fs: LANDLOCK_FS_HANDLED_ALL,
        handled_access_net,
        path_rules,
        net_port_rules,
    };

    // Assemble denied syscalls (sorted & deduplicated).
    let seccomp = compile_seccomp_plan(policy, arch, self_pid, sockets, false);

    Ok(LinuxSandboxPlan {
        no_new_privs: true,
        private_network: needs_private_network(&policy.network),
        landlock,
        seccomp,
    })
}

/// Compile the hardened seccomp-BPF filter plan for a validated policy without invoking Landlock's
/// UTF-8 path loop. Callers (such as Bubblewrap) must enforce [`ImmutableSafetyGate`] and their own
/// path/network validations before consuming this plan.
///
/// own_ipc: the program gets an IPC namespace, so System V shared memory reaches nobody else.
pub(crate) fn compile_seccomp_plan(
    policy: &SandboxPolicy,
    arch: SeccompArch,
    self_pid: Option<u32>,
    sockets: SocketRule,
    own_ipc: bool,
) -> SeccompFilterPlan {
    let mut denied: BTreeSet<u32> = BTreeSet::new();
    denied.extend(syscalls::dangerous_syscalls(arch).iter().copied());
    if !own_ipc {
        denied.extend(syscalls::system_v_memory_syscalls(arch));
    }
    if self_pid.is_none() {
        denied.insert(syscalls::tgkill_syscall(arch));
    }
    if matches!(policy.network, NetworkPolicy::Deny) {
        denied.extend(syscalls::network_syscalls(arch).iter().copied());
    } else {
        match sockets {
            SocketRule::Unrestricted => {}
            SocketRule::Tcp => denied.extend(syscalls::inbound_syscalls(arch)),
            SocketRule::UnixStream | SocketRule::UnixStreamOrTcp => {
                denied.extend(syscalls::proxy_uds_denied_network_syscalls(arch));
            }
        }
    }
    if !policy.allow_fork {
        denied.extend(syscalls::fork_syscalls(arch).iter().copied());
    }
    if !policy.allow_exec {
        denied.extend(syscalls::exec_syscalls(arch).iter().copied());
    }

    let denied_syscalls: Vec<u32> = denied.into_iter().collect();
    let instructions =
        compile_seccomp_bpf(arch, &denied_syscalls, policy.allow_fork, self_pid, sockets);

    SeccompFilterPlan {
        arch,
        denied_syscalls,
        instructions,
    }
}

fn compile_seccomp_bpf(
    arch: SeccompArch,
    denied_syscalls: &[u32],
    block_clone_namespaces: bool,
    self_pid: Option<u32>,
    sockets: SocketRule,
) -> Vec<BpfInstruction> {
    // seccomp_data layout: nr at offset 0, arch at offset 4,
    // args[0] low u32 at offset 16, args[0] high u32 at offset 20,
    // args[1] low u32 at offset 24, args[1] high u32 at offset 28.
    let mut program = Vec::with_capacity(40 + denied_syscalls.len() * 2);
    // 1. Validate architecture first; kill process immediately on mismatch.
    program.push(BpfInstruction::stmt(BPF_LD_W_ABS, 4));
    program.push(BpfInstruction::jump_eq(arch.audit_arch(), 1, 0));
    program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS));
    // 2. Load syscall number and kill x32 ABI syscalls (nr >= 0x40000000).
    program.push(BpfInstruction::stmt(BPF_LD_W_ABS, 0));
    program.push(BpfInstruction::jump_ge(X32_SYSCALL_BIT, 0, 1));
    program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS));
    // 3. When self_pid is known, allow tgkill ONLY for own PID (so abort/raise works on self)
    //    while denying tgkill to any other PID (or upper-32-bit spoofed tgid).
    if let Some(pid) = self_pid {
        program.push(BpfInstruction::jump_eq(
            syscalls::tgkill_syscall(arch),
            0,
            6,
        ));
        program.push(BpfInstruction::stmt(BPF_LD_W_ABS, 20));
        program.push(BpfInstruction::jump_eq(0, 0, 3));
        program.push(BpfInstruction::stmt(BPF_LD_W_ABS, 16));
        program.push(BpfInstruction::jump_eq(pid, 0, 1));
        program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
        program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
    }
    // 4. Restrict `socket()` to stream sockets of the families the mode needs.
    program.extend(socket_filter(arch, sockets));
    // 5. When allow_fork is enabled, prevent namespace creation via clone/clone3.
    if block_clone_namespaces {
        // Return ENOSYS for clone3 so libc falls back cleanly to clone(flags, ...).
        program.push(BpfInstruction::jump_eq(syscalls::clone3_syscall(), 0, 1));
        program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ERRNO_ENOSYS));
        // Inspect args[0] (flags) on clone and reject any CLONE_NEW* bit with EPERM.
        program.push(BpfInstruction::jump_eq(syscalls::clone_syscall(arch), 0, 4));
        program.push(BpfInstruction::stmt(BPF_LD_W_ABS, 16));
        program.push(BpfInstruction::jump_set(CLONE_NAMESPACE_FLAGS_MASK, 0, 1));
        program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
        program.push(BpfInstruction::stmt(BPF_LD_W_ABS, 0));
    }
    // 6. Deny every blocked syscall with EPERM.
    for &nr in denied_syscalls {
        program.push(BpfInstruction::jump_eq(nr, 0, 1));
        program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
    }
    // 7. Permit remaining syscalls (filesystem & network further bounded by Landlock).
    program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    program
}

/// `socket()` with one of the families of `sockets` and SOCK_STREAM is allowed, any other is refused. Other
/// calls fall through with their number still loaded. Where TCP is possible the protocol has to be the default
/// or TCP itself: Landlock's port rules do not see MPTCP.
fn socket_filter(arch: SeccompArch, sockets: SocketRule) -> Vec<BpfInstruction> {
    let families: &[u32] = match sockets {
        SocketRule::Unrestricted => return Vec::new(),
        SocketRule::UnixStream => &[LINUX_AF_UNIX],
        SocketRule::Tcp => &[LINUX_AF_INET, LINUX_AF_INET6],
        SocketRule::UnixStreamOrTcp => &[LINUX_AF_UNIX, LINUX_AF_INET, LINUX_AF_INET6],
    };
    // One argument word (its offset in seccomp_data and a mask) and the values it may have.
    let mut checks: Vec<(u32, Option<u32>, &[u32])> = vec![
        (20, None, &[0]),
        (16, None, families),
        (28, None, &[0]),
        (24, Some(LINUX_SOCK_TYPE_MASK), &[LINUX_SOCK_STREAM]),
    ];
    if sockets != SocketRule::UnixStream {
        checks.push((36, None, &[0]));
        checks.push((32, None, &[0, LINUX_IPPROTO_TCP]));
    }
    let length = |(_, mask, values): &(u32, Option<u32>, &[u32])| {
        1 + usize::from(mask.is_some()) + values.len()
    };
    // After the checks: allow, then refuse.
    let mut left: usize = checks.iter().map(length).sum();
    let mut filter = vec![BpfInstruction::jump_eq(
        syscalls::socket_syscall(arch),
        0,
        left as u8 + 2,
    )];
    for check in &checks {
        let (offset, mask, values) = check;
        left -= length(check);
        filter.push(BpfInstruction::stmt(BPF_LD_W_ABS, *offset));
        if let Some(mask) = mask {
            filter.push(BpfInstruction::stmt(BPF_ALU_AND_K, *mask));
        }
        for (at, value) in values.iter().enumerate() {
            let others = (values.len() - 1 - at) as u8;
            // A match skips the other values. The last mismatch skips the later checks and the allow.
            let miss = if others == 0 { left as u8 + 1 } else { 0 };
            filter.push(BpfInstruction::jump_eq(*value, others, miss));
        }
    }
    filter.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    filter.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
    filter
}

/// Apply Landlock, `PR_SET_NO_NEW_PRIVS`, and the Seccomp-BPF filter to the
/// current Linux process. Fails closed if Landlock or seccomp cannot be applied.
/// Refuses modes that need a network namespace this process may not have.
#[cfg(target_os = "linux")]
pub fn apply_linux(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    if needs_private_network(&policy.network) {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_network",
            detail: "this network mode needs the launcher's network helper".to_owned(),
        });
    }
    enforce(policy)
}

/// [apply_linux] for a process that crate::broker::start already moved into its own network namespace. Gives up
/// every capability it has there.
#[cfg(target_os = "linux")]
pub fn apply_linux_in_private_network(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    enforce(policy)
}

/// What a read rule for a folder really covers. Landlock cannot leave a folder out below one it allows, so a rule
/// for all of /dev becomes one for each entry but the memory shared with other processes.
#[cfg(target_os = "linux")]
fn expand_devices(rules: &[LandlockPathRule]) -> Vec<(LandlockPathRule, bool)> {
    let mut expanded = Vec::with_capacity(rules.len());
    for rule in rules {
        if rule.writable || rule.path != Path::new("/dev") {
            expanded.push((rule.clone(), false));
            continue;
        }
        for entry in std::fs::read_dir(&rule.path)
            .into_iter()
            .flatten()
            .flatten()
        {
            let shared = matches!(entry.file_name().to_str(), Some("shm" | "mqueue"));
            if !shared && entry.file_type().is_ok_and(|kind| !kind.is_symlink()) {
                let path = entry.path();
                expanded.push((
                    LandlockPathRule {
                        path,
                        ..rule.clone()
                    },
                    true,
                ));
            }
        }
    }
    expanded
}

#[cfg(target_os = "linux")]
fn enforce(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    use std::ffi::CString;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;
    const LANDLOCK_RULE_NET_PORT: u32 = 2;

    #[repr(C)]
    struct LandlockRulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct LandlockPathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    #[repr(C)]
    struct LandlockNetPortAttr {
        allowed_access: u64,
        port: u64,
    }

    #[cfg(target_arch = "x86_64")]
    let arch = SeccompArch::X86_64;
    #[cfg(target_arch = "aarch64")]
    let arch = SeccompArch::Aarch64;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    return Err(SandboxError::PlatformUnsupported(
        "seccomp filter is only supported on x86_64 and aarch64 Linux",
    ));

    let plan = build_linux_plan_for_pid(policy, arch, Some(std::process::id()))?;

    // 0. Protect repository control files while this process may still mount.
    protect_ns::protect_workspaces(policy)?;
    if plan.private_network {
        protect_ns::drop_all_privileges()?;
    }

    // 1. Set NO_NEW_PRIVS (required by both Landlock and unprivileged seccomp).
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(SandboxError::Io {
            stage: "linux_no_new_privs",
            source: io::Error::last_os_error(),
        });
    }

    // 2. Query Landlock ABI version; fail closed below ABI v3 (truncate protection).
    let abi = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            std::ptr::null::<LandlockRulesetAttr>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    validate_landlock_abi(abi)?;
    if matches!(policy.network, NetworkPolicy::ProxyOnly { .. }) && abi < 6 {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_landlock_abi",
            detail: format!(
                "Landlock ABI v{abi} lacks abstract Unix socket scoping (ABI v6 required for \
                 bare ProxyOnly UDS without Bubblewrap --unshare-net); failing closed"
            ),
        });
    }

    let abi_fs_mask: u64 = LANDLOCK_FS_HANDLED_ALL;
    let abi_net_mask: u64 = if abi >= 4 {
        LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP
    } else {
        0
    };
    let scoped: u64 = if abi >= 6 {
        LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET | LANDLOCK_SCOPE_SIGNAL
    } else {
        0
    };

    let attr = LandlockRulesetAttr {
        handled_access_fs: plan.landlock.handled_access_fs & abi_fs_mask,
        handled_access_net: plan.landlock.handled_access_net & abi_net_mask,
        scoped,
    };
    let attr_size = if abi >= 6 {
        std::mem::size_of::<LandlockRulesetAttr>()
    } else if abi >= 4 {
        std::mem::size_of::<u64>() * 2
    } else {
        std::mem::size_of::<u64>()
    };

    let ruleset_raw = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            &attr as *const LandlockRulesetAttr,
            attr_size,
            0u32,
        )
    };
    if ruleset_raw < 0 {
        return Err(SandboxError::Io {
            stage: "linux_landlock_create_ruleset",
            source: io::Error::last_os_error(),
        });
    }
    let ruleset_fd = unsafe { OwnedFd::from_raw_fd(ruleset_raw as i32) };

    for (rule, optional) in &expand_devices(&plan.landlock.path_rules) {
        // Resolve symlinks (e.g. merged-/usr `/bin` -> `/usr/bin`) so Landlock attaches
        // the rule to the actual target inode rather than a symlink O_PATH descriptor.
        let resolved = match std::fs::canonicalize(&rule.path) {
            Ok(resolved) => resolved,
            // A device that went away since the folder was listed.
            Err(error) if *optional && error.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(SandboxError::Io {
                    stage: "linux_landlock_canonicalize_path",
                    source,
                });
            }
        };
        if rule.writable {
            crate::unix_paths::validate_resolved_write_path(&resolved)?;
        }
        let c_path = CString::new(resolved.as_os_str().as_bytes()).map_err(|_| {
            SandboxError::InvalidPath {
                field: "path_rules",
                path: resolved.to_string_lossy().into_owned(),
                reason: "path contains NUL byte",
            }
        })?;
        let approved = crate::policy::is_approved_path(policy, &rule.path);
        if approved && resolved != rule.path {
            return Err(SandboxError::InvalidPath {
                field: "filesystem_ask",
                path: rule.path.to_string_lossy().into_owned(),
                reason: "the approved path now resolves somewhere else",
            });
        }
        let open_flags = if rule.writable {
            libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW
        } else {
            libc::O_PATH | libc::O_CLOEXEC
        };
        // The rule holds the very descriptor the checks looked at.
        let raw_fd = if approved {
            bwrap::open_pinned_mount_fd(&resolved)?.0
        } else {
            unsafe { libc::open(c_path.as_ptr(), open_flags) }
        };
        if raw_fd < 0 {
            let source = io::Error::last_os_error();
            if *optional && source.kind() == io::ErrorKind::NotFound {
                continue;
            }
            return Err(SandboxError::Io {
                stage: "linux_landlock_open_path",
                source,
            });
        }
        let parent = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(parent.as_raw_fd(), &mut st) } != 0 {
            return Err(SandboxError::Io {
                stage: "linux_landlock_fstat_path",
                source: io::Error::last_os_error(),
            });
        }
        if rule.writable {
            if (st.st_mode & libc::S_IFMT) == libc::S_IFLNK {
                return Err(SandboxError::InvalidPath {
                    field: "write_paths",
                    path: resolved.to_string_lossy().into_owned(),
                    reason: "writable path was swapped to a symlink before open",
                });
            }
            if let Ok(fd_path) = std::fs::read_link(format!("/proc/self/fd/{}", parent.as_raw_fd()))
            {
                crate::unix_paths::validate_resolved_write_path(&fd_path)?;
            }
        }
        let is_dir = (st.st_mode & libc::S_IFMT) == libc::S_IFDIR;
        let allowed_access =
            effective_landlock_access(rule.allowed_access, attr.handled_access_fs, is_dir);
        let path_attr = LandlockPathBeneathAttr {
            allowed_access,
            parent_fd: parent.as_raw_fd(),
        };
        let rc = unsafe {
            libc::syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset_fd.as_raw_fd(),
                LANDLOCK_RULE_PATH_BENEATH,
                &path_attr as *const LandlockPathBeneathAttr,
                0u32,
            )
        };
        if rc != 0 {
            return Err(SandboxError::Io {
                stage: "linux_landlock_add_path_rule",
                source: io::Error::last_os_error(),
            });
        }
    }

    if abi >= 4 && attr.handled_access_net != 0 {
        for net_rule in &plan.landlock.net_port_rules {
            let net_attr = LandlockNetPortAttr {
                allowed_access: net_rule.allowed_access & attr.handled_access_net,
                port: u64::from(net_rule.port),
            };
            let rc = unsafe {
                libc::syscall(
                    SYS_LANDLOCK_ADD_RULE,
                    ruleset_fd.as_raw_fd(),
                    LANDLOCK_RULE_NET_PORT,
                    &net_attr as *const LandlockNetPortAttr,
                    0u32,
                )
            };
            if rc != 0 {
                return Err(SandboxError::Io {
                    stage: "linux_landlock_add_net_rule",
                    source: io::Error::last_os_error(),
                });
            }
        }
    }

    if unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset_fd.as_raw_fd(), 0u32) } != 0 {
        return Err(SandboxError::Io {
            stage: "linux_landlock_restrict_self",
            source: io::Error::last_os_error(),
        });
    }
    drop(ruleset_fd);

    // 3. Install Seccomp-BPF filter.
    let mut sock_filters: Vec<libc::sock_filter> = plan
        .seccomp
        .instructions
        .iter()
        .map(|ins| libc::sock_filter {
            code: ins.code,
            jt: ins.jt,
            jf: ins.jf,
            k: ins.k,
        })
        .collect();
    let len = u16::try_from(sock_filters.len()).map_err(|_| SandboxError::EnforcementFailed {
        stage: "linux_seccomp",
        detail: "BPF filter exceeds u16 instruction limit".to_string(),
    })?;
    let program = libc::sock_fprog {
        len,
        filter: sock_filters.as_mut_ptr(),
    };
    if unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) } != 0 {
        return Err(SandboxError::Io {
            stage: "linux_seccomp",
            source: io::Error::last_os_error(),
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests;
