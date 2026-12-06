//! Linux Landlock LSM + Seccomp-BPF policy planner and runtime enforcer.
//!
//! All plan structures and [`build_linux_plan`] compile on every OS so unit
//! tests and cross-platform audits can inspect Landlock rulesets and compiled
//! BPF programs on macOS, Linux, and Windows. Runtime enforcement via
//! [`apply_linux`] is compiled on Linux only.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy, is_unix_absolute};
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
pub const BPF_JMP_JEQ_K: u16 = 0x15;
pub const BPF_JMP_JGE_K: u16 = 0x35;
pub const BPF_JMP_JSET_K: u16 = 0x45;
pub const BPF_RET_K: u16 = 0x06;
pub const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const SECCOMP_RET_ERRNO_EPERM: u32 = 0x0005_0000 | 1;
pub const SECCOMP_RET_ERRNO_ENOSYS: u32 = 0x0005_0000 | 38;
pub const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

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
    pub landlock: LandlockRulesetPlan,
    pub seccomp: SeccompFilterPlan,
}

/// Syscall numbers per supported Linux architecture.
pub mod syscalls {
    use super::SeccompArch;

    pub fn dangerous_syscalls(arch: SeccompArch) -> &'static [u32] {
        match arch {
            SeccompArch::X86_64 => &[
                101, // ptrace
                246, // kexec_load
                165, // mount
                166, // umount2
                169, // reboot
                321, // bpf
                175, // init_module
                313, // finit_module
                176, // delete_module
                161, // chroot
                155, // pivot_root
                272, // unshare
                308, // setns
                250, // keyctl
                248, // add_key
                249, // request_key
                310, // process_vm_readv
                311, // process_vm_writev
                62,  // kill
                200, // tkill
                129, // rt_sigqueueinfo
                297, // rt_tgsigqueueinfo
                424, // pidfd_send_signal
                425, // io_uring_setup
                426, // io_uring_enter
                427, // io_uring_register
            ],
            SeccompArch::Aarch64 => &[
                117, // ptrace
                104, // kexec_load
                40,  // mount
                39,  // umount2
                142, // reboot
                280, // bpf
                105, // init_module
                273, // finit_module
                106, // delete_module
                51,  // chroot
                41,  // pivot_root
                97,  // unshare
                268, // setns
                219, // keyctl
                217, // add_key
                218, // request_key
                270, // process_vm_readv
                271, // process_vm_writev
                129, // kill
                130, // tkill
                138, // rt_sigqueueinfo
                240, // rt_tgsigqueueinfo
                424, // pidfd_send_signal
                425, // io_uring_setup
                426, // io_uring_enter
                427, // io_uring_register
            ],
        }
    }

    pub fn network_syscalls(arch: SeccompArch) -> &'static [u32] {
        match arch {
            SeccompArch::X86_64 => &[
                41,  // socket
                42,  // connect
                49,  // bind
                50,  // listen
                43,  // accept
                288, // accept4
                44,  // sendto
                46,  // sendmsg
            ],
            SeccompArch::Aarch64 => &[
                198, // socket
                203, // connect
                200, // bind
                201, // listen
                202, // accept
                242, // accept4
                206, // sendto
                211, // sendmsg
            ],
        }
    }

    pub const fn clone_syscall(arch: SeccompArch) -> u32 {
        match arch {
            SeccompArch::X86_64 => 56,
            SeccompArch::Aarch64 => 220,
        }
    }

    pub const fn clone3_syscall() -> u32 {
        435
    }

    pub const fn tgkill_syscall(arch: SeccompArch) -> u32 {
        match arch {
            SeccompArch::X86_64 => 234,
            SeccompArch::Aarch64 => 131,
        }
    }

    pub fn fork_syscalls(arch: SeccompArch) -> &'static [u32] {
        match arch {
            SeccompArch::X86_64 => &[
                56,  // clone
                435, // clone3
                57,  // fork
                58,  // vfork
            ],
            SeccompArch::Aarch64 => &[
                220, // clone
                435, // clone3
            ],
        }
    }

    pub fn exec_syscalls(arch: SeccompArch) -> &'static [u32] {
        match arch {
            SeccompArch::X86_64 => &[
                59,  // execve
                322, // execveat
            ],
            SeccompArch::Aarch64 => &[
                221, // execve
                281, // execveat
            ],
        }
    }
}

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
            path_rules.push(LandlockPathRule {
                path: norm_path,
                allowed_access: if writable { write_access } else { read_access },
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

    // Fail closed on network modes that Linux Landlock/seccomp cannot enforce without
    // a dedicated network namespace or enforcing egress proxy.
    let (handled_access_net, net_port_rules) = match &policy.network {
        NetworkPolicy::Deny => (
            LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP,
            Vec::new(),
        ),
        NetworkPolicy::LoopbackOnly => {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_network",
                detail: "Linux Landlock/seccomp cannot enforce loopback-only egress without \
                         a dedicated loopback network namespace; use network mode `deny`"
                    .to_string(),
            });
        }
        NetworkPolicy::Allowlist { .. } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_network",
                detail: "Linux Landlock/seccomp cannot enforce host-level or UDP egress \
                         allowlists; use network mode `deny` or an enforcing egress proxy"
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
    let mut denied: BTreeSet<u32> = BTreeSet::new();
    denied.extend(syscalls::dangerous_syscalls(arch).iter().copied());
    if self_pid.is_none() {
        denied.insert(syscalls::tgkill_syscall(arch));
    }
    if matches!(policy.network, NetworkPolicy::Deny) {
        denied.extend(syscalls::network_syscalls(arch).iter().copied());
    }
    if !policy.allow_fork {
        denied.extend(syscalls::fork_syscalls(arch).iter().copied());
    }
    if !policy.allow_exec {
        denied.extend(syscalls::exec_syscalls(arch).iter().copied());
    }

    let denied_syscalls: Vec<u32> = denied.into_iter().collect();
    let instructions = compile_seccomp_bpf(arch, &denied_syscalls, policy.allow_fork, self_pid);

    let seccomp = SeccompFilterPlan {
        arch,
        denied_syscalls,
        instructions,
    };

    Ok(LinuxSandboxPlan {
        no_new_privs: true,
        landlock,
        seccomp,
    })
}

fn compile_seccomp_bpf(
    arch: SeccompArch,
    denied_syscalls: &[u32],
    block_clone_namespaces: bool,
    self_pid: Option<u32>,
) -> Vec<BpfInstruction> {
    // seccomp_data layout: nr at offset 0, arch at offset 4,
    // args[0] low u32 at offset 16, args[0] high u32 at offset 20.
    let mut program = Vec::with_capacity(24 + denied_syscalls.len() * 2);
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
    // 4. When allow_fork is enabled, prevent namespace creation via clone/clone3.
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
    // 5. Deny every blocked syscall with EPERM.
    for &nr in denied_syscalls {
        program.push(BpfInstruction::jump_eq(nr, 0, 1));
        program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
    }
    // 6. Permit remaining syscalls (filesystem & network further bounded by Landlock).
    program.push(BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    program
}

/// Apply Landlock, `PR_SET_NO_NEW_PRIVS`, and the Seccomp-BPF filter to the
/// current Linux process. Fails closed if Landlock or seccomp cannot be applied.
#[cfg(target_os = "linux")]
pub fn apply_linux(policy: &SandboxPolicy) -> Result<(), SandboxError> {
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

    for rule in &plan.landlock.path_rules {
        // Resolve symlinks (e.g. merged-/usr `/bin` -> `/usr/bin`) so Landlock attaches
        // the rule to the actual target inode rather than a symlink O_PATH descriptor.
        let resolved = std::fs::canonicalize(&rule.path).map_err(|source| SandboxError::Io {
            stage: "linux_landlock_canonicalize_path",
            source,
        })?;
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
        let open_flags = if rule.writable {
            libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW
        } else {
            libc::O_PATH | libc::O_CLOEXEC
        };
        let raw_fd = unsafe { libc::open(c_path.as_ptr(), open_flags) };
        if raw_fd < 0 {
            return Err(SandboxError::Io {
                stage: "linux_landlock_open_path",
                source: io::Error::last_os_error(),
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
mod tests {
    use super::*;

    /// Minimal classic BPF evaluator for verifying seccomp filter jump offsets and decisions
    /// against synthetic `seccomp_data` structs on all target platforms.
    fn eval_seccomp_bpf_full(
        program: &[BpfInstruction],
        audit_arch: u32,
        nr: u32,
        arg0_low: u32,
        arg0_high: u32,
    ) -> u32 {
        let mut acc: u32 = 0;
        let mut pc: usize = 0;
        let mut steps: usize = 0;
        while pc < program.len() {
            steps += 1;
            assert!(steps <= program.len() + 1, "BPF loop detected");
            let ins = program[pc];
            match ins.code {
                BPF_LD_W_ABS => {
                    acc = match ins.k {
                        0 => nr,
                        4 => audit_arch,
                        16 => arg0_low,
                        20 => arg0_high,
                        other => panic!("unexpected seccomp_data offset {other}"),
                    };
                    pc += 1;
                }
                BPF_JMP_JEQ_K => {
                    let delta = if acc == ins.k { ins.jt } else { ins.jf };
                    pc += 1 + usize::from(delta);
                }
                BPF_JMP_JGE_K => {
                    let delta = if acc >= ins.k { ins.jt } else { ins.jf };
                    pc += 1 + usize::from(delta);
                }
                BPF_JMP_JSET_K => {
                    let delta = if (acc & ins.k) != 0 { ins.jt } else { ins.jf };
                    pc += 1 + usize::from(delta);
                }
                BPF_RET_K => return ins.k,
                other => panic!("unexpected BPF opcode {other:#x}"),
            }
        }
        panic!("BPF program fell off the end without RET");
    }

    fn eval_seccomp_bpf(
        program: &[BpfInstruction],
        audit_arch: u32,
        nr: u32,
        arg0_low: u32,
    ) -> u32 {
        eval_seccomp_bpf_full(program, audit_arch, nr, arg0_low, 0)
    }

    #[test]
    fn landlock_abi_validation_and_signal_isolation() {
        // Landlock ABI < 3 (missing truncate protection) fails closed.
        for unsupported in [-1, 0, 1, 2] {
            assert!(matches!(
                validate_landlock_abi(unsupported),
                Err(SandboxError::EnforcementFailed {
                    stage: "linux_landlock_abi",
                    ..
                })
            ));
        }
        for supported in [3, 4, 5, 6] {
            assert!(validate_landlock_abi(supported).is_ok());
        }

        // Cross-process signals are blocked; self_pid allows tgkill ONLY to own PID.
        let policy = SandboxPolicy::default();
        for arch in [SeccompArch::X86_64, SeccompArch::Aarch64] {
            let plan = build_linux_plan_for_pid(&policy, arch, Some(4242)).unwrap();
            let ins = &plan.seccomp.instructions;
            let tgkill = syscalls::tgkill_syscall(arch);

            // tgkill(own_pid) allowed; tgkill(other_pid) and spoofed high-bits denied.
            assert_eq!(
                eval_seccomp_bpf_full(ins, arch.audit_arch(), tgkill, 4242, 0),
                SECCOMP_RET_ALLOW
            );
            assert_eq!(
                eval_seccomp_bpf_full(ins, arch.audit_arch(), tgkill, 1, 0),
                SECCOMP_RET_ERRNO_EPERM
            );
            assert_eq!(
                eval_seccomp_bpf_full(ins, arch.audit_arch(), tgkill, 4242, 1),
                SECCOMP_RET_ERRNO_EPERM
            );

            // kill, tkill, rt_sigqueueinfo, rt_tgsigqueueinfo, pidfd_send_signal are unconditionally denied.
            let kill_nr = match arch {
                SeccompArch::X86_64 => 62,
                SeccompArch::Aarch64 => 129,
            };
            let tkill_nr = match arch {
                SeccompArch::X86_64 => 200,
                SeccompArch::Aarch64 => 130,
            };
            let rt_sigqueueinfo_nr = match arch {
                SeccompArch::X86_64 => 129,
                SeccompArch::Aarch64 => 138,
            };
            let rt_tgsigqueueinfo_nr = match arch {
                SeccompArch::X86_64 => 297,
                SeccompArch::Aarch64 => 240,
            };
            for nr in [
                kill_nr,
                tkill_nr,
                rt_sigqueueinfo_nr,
                rt_tgsigqueueinfo_nr,
                424,
            ] {
                assert_eq!(
                    eval_seccomp_bpf(ins, arch.audit_arch(), nr, 4242),
                    SECCOMP_RET_ERRNO_EPERM,
                    "expected EPERM for signal syscall {nr} on {arch:?}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn landlock_write_paths_reject_forbidden_roots_and_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();

        // Direct lexical forbidden roots in write_paths must fail closed.
        for forbidden in ["/etc", "/usr", "/bin", "/sbin", "/home", "/root"] {
            let mut policy = SandboxPolicy::default();
            policy.write_paths.push(PathBuf::from(forbidden));
            assert!(
                matches!(
                    build_linux_plan_for_pid(&policy, SeccompArch::X86_64, Some(4242)),
                    Err(SandboxError::InvalidPath {
                        field: "write_paths",
                        ..
                    })
                ),
                "expected direct forbidden write_paths entry {forbidden:?} to fail closed"
            );
        }

        // Symlinks resolving to `/`, `/etc`, `/root` (even if dangling), and `$HOME`
        // in write_paths must fail closed.
        let mut symlink_targets = vec![
            ("link_root", PathBuf::from("/")),
            ("link_etc", PathBuf::from("/etc")),
            ("link_root_home", PathBuf::from("/root")),
        ];
        if let Some(home_os) = std::env::var_os("HOME")
            && !home_os.is_empty()
        {
            let home_path = PathBuf::from(home_os);
            if home_path.is_absolute() {
                symlink_targets.push(("link_home", home_path));
            }
        }

        for (name, target) in symlink_targets {
            let link = dir.path().join(name);
            symlink(&target, &link).unwrap();
            let mut policy = SandboxPolicy::default();
            policy.write_paths.push(link);
            assert!(
                matches!(
                    build_linux_plan_for_pid(&policy, SeccompArch::X86_64, Some(4242)),
                    Err(SandboxError::InvalidPath {
                        field: "write_paths",
                        ..
                    })
                ),
                "expected write_paths symlink to {target:?} to fail closed in build_linux_plan_for_pid"
            );
        }

        // Symlink loop in write_paths must also fail closed.
        let loop_a = dir.path().join("loop_a");
        let loop_b = dir.path().join("loop_b");
        symlink(&loop_b, &loop_a).unwrap();
        symlink(&loop_a, &loop_b).unwrap();
        let mut loop_policy = SandboxPolicy::default();
        loop_policy.write_paths.push(loop_a);
        assert!(matches!(
            build_linux_plan_for_pid(&loop_policy, SeccompArch::X86_64, Some(4242)),
            Err(SandboxError::InvalidPath {
                field: "write_paths",
                ..
            })
        ));
    }

    #[test]
    fn seccomp_verifies_arch_x32_io_uring_and_denied_syscalls_on_both_arches() {
        let policy = SandboxPolicy::default();
        for arch in [SeccompArch::X86_64, SeccompArch::Aarch64] {
            let plan = build_linux_plan(&policy, arch).unwrap();
            assert!(plan.no_new_privs);

            let ins = &plan.seccomp.instructions;
            assert_eq!(ins[0], BpfInstruction::stmt(BPF_LD_W_ABS, 4));
            assert_eq!(ins[1], BpfInstruction::jump_eq(arch.audit_arch(), 1, 0));
            assert_eq!(
                ins[2],
                BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS)
            );
            assert_eq!(ins[3], BpfInstruction::stmt(BPF_LD_W_ABS, 0));
            assert_eq!(ins[4], BpfInstruction::jump_ge(X32_SYSCALL_BIT, 0, 1));
            assert_eq!(
                ins[5],
                BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS)
            );
            assert_eq!(
                *ins.last().unwrap(),
                BpfInstruction::stmt(BPF_RET_K, SECCOMP_RET_ALLOW)
            );

            // Wrong architecture kills process immediately.
            let wrong_arch = match arch {
                SeccompArch::X86_64 => SeccompArch::Aarch64.audit_arch(),
                SeccompArch::Aarch64 => SeccompArch::X86_64.audit_arch(),
            };
            assert_eq!(
                eval_seccomp_bpf(ins, wrong_arch, 0, 0),
                SECCOMP_RET_KILL_PROCESS
            );

            // x32 ABI syscall (nr | 0x40000000) kills process immediately.
            assert_eq!(
                eval_seccomp_bpf(ins, arch.audit_arch(), X32_SYSCALL_BIT | 41, 0),
                SECCOMP_RET_KILL_PROCESS
            );

            // io_uring syscalls (425/426/427) are denied with EPERM.
            for nr in [425u32, 426, 427] {
                assert!(plan.seccomp.denied_syscalls.contains(&nr));
                assert_eq!(
                    eval_seccomp_bpf(ins, arch.audit_arch(), nr, 0),
                    SECCOMP_RET_ERRNO_EPERM
                );
            }

            // Every dangerous, network, and fork syscall returns EPERM.
            for &nr in syscalls::dangerous_syscalls(arch)
                .iter()
                .chain(syscalls::network_syscalls(arch))
                .chain(syscalls::fork_syscalls(arch))
            {
                assert!(plan.seccomp.denied_syscalls.contains(&nr));
                assert_eq!(
                    eval_seccomp_bpf(ins, arch.audit_arch(), nr, 0),
                    SECCOMP_RET_ERRNO_EPERM,
                    "expected EPERM for syscall {nr} on {arch:?}"
                );
            }

            // Exec syscalls permitted when allow_exec=true.
            for &nr in syscalls::exec_syscalls(arch) {
                assert!(!plan.seccomp.denied_syscalls.contains(&nr));
                assert_eq!(
                    eval_seccomp_bpf(ins, arch.audit_arch(), nr, 0),
                    SECCOMP_RET_ALLOW
                );
            }
        }
    }

    #[test]
    fn landlock_read_write_clone_namespaces_and_network_fail_closed() {
        // Non-deny network modes fail closed on Linux.
        for unsupported_net in [
            NetworkPolicy::LoopbackOnly,
            NetworkPolicy::Allowlist {
                hosts: vec!["api.example.com".to_string()],
                ports: vec![443],
            },
        ] {
            let policy = SandboxPolicy {
                network: unsupported_net,
                ..Default::default()
            };
            assert!(matches!(
                build_linux_plan(&policy, SeccompArch::X86_64),
                Err(SandboxError::EnforcementFailed {
                    stage: "linux_network",
                    ..
                })
            ));
        }

        // Plain file vs directory Landlock access masking avoids EINVAL on non-directories.
        let file_mask = effective_landlock_access(
            LANDLOCK_FS_READ_ONLY | LANDLOCK_FS_WRITE_SAFE | LANDLOCK_ACCESS_FS_EXECUTE,
            LANDLOCK_FS_HANDLED_ALL,
            false,
        );
        assert_ne!(file_mask & LANDLOCK_ACCESS_FS_READ_FILE, 0);
        assert_ne!(file_mask & LANDLOCK_ACCESS_FS_WRITE_FILE, 0);
        assert_eq!(file_mask & LANDLOCK_ACCESS_FS_READ_DIR, 0);
        assert_eq!(file_mask & LANDLOCK_ACCESS_FS_MAKE_REG, 0);

        let dir_mask = effective_landlock_access(
            LANDLOCK_FS_READ_ONLY | LANDLOCK_FS_WRITE_SAFE,
            LANDLOCK_FS_HANDLED_ALL,
            true,
        );
        assert_ne!(dir_mask & LANDLOCK_ACCESS_FS_READ_DIR, 0);
        assert_ne!(dir_mask & LANDLOCK_ACCESS_FS_MAKE_REG, 0);

        // allow_exec=false, allow_fork=true with network=Deny.
        let mut policy = SandboxPolicy::default();
        policy.read_paths.push(PathBuf::from("/usr/lib"));
        policy.read_paths.push(PathBuf::from("/tmp/shared"));
        policy.write_paths.push(PathBuf::from("/tmp/shared"));
        policy.write_paths.push(PathBuf::from("/tmp/out"));
        policy.allow_exec = false;
        policy.allow_fork = true;

        let plan = build_linux_plan(&policy, SeccompArch::X86_64).unwrap();
        assert_eq!(plan.landlock.handled_access_fs, LANDLOCK_FS_HANDLED_ALL);
        assert_eq!(
            plan.landlock.handled_access_net,
            LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP
        );
        assert!(plan.landlock.net_port_rules.is_empty());

        // /usr/lib is read-only without WRITE_FILE and without EXECUTE (allow_exec=false)
        let ro = plan
            .landlock
            .path_rules
            .iter()
            .find(|r| r.path == std::path::Path::new("/usr/lib"))
            .unwrap();
        assert!(!ro.writable);
        assert_eq!(ro.allowed_access & LANDLOCK_ACCESS_FS_WRITE_FILE, 0);
        assert_eq!(ro.allowed_access & LANDLOCK_ACCESS_FS_EXECUTE, 0);
        assert_ne!(ro.allowed_access & LANDLOCK_ACCESS_FS_READ_FILE, 0);

        // /tmp/shared was listed in both read and write -> deduplicated as writable
        let shared_rules: Vec<_> = plan
            .landlock
            .path_rules
            .iter()
            .filter(|r| r.path == std::path::Path::new("/tmp/shared"))
            .collect();
        assert_eq!(shared_rules.len(), 1);
        assert!(shared_rules[0].writable);
        assert_ne!(
            shared_rules[0].allowed_access & LANDLOCK_ACCESS_FS_WRITE_FILE,
            0
        );
        assert_eq!(
            shared_rules[0].allowed_access & LANDLOCK_ACCESS_FS_MAKE_CHAR,
            0
        );

        let ins = &plan.seccomp.instructions;
        let arch = SeccompArch::X86_64;
        // allow_exec=false denies execve/execveat.
        for &nr in syscalls::exec_syscalls(arch) {
            assert_eq!(
                eval_seccomp_bpf(ins, arch.audit_arch(), nr, 0),
                SECCOMP_RET_ERRNO_EPERM
            );
        }
        // allow_fork=true permits regular clone (e.g. SIGCHLD = 17), blocks CLONE_NEWUSER (0x10000000),
        // and returns ENOSYS for clone3 (435).
        assert_eq!(
            eval_seccomp_bpf(ins, arch.audit_arch(), syscalls::clone_syscall(arch), 17),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            eval_seccomp_bpf(
                ins,
                arch.audit_arch(),
                syscalls::clone_syscall(arch),
                0x1000_0000
            ),
            SECCOMP_RET_ERRNO_EPERM
        );
        assert_eq!(
            eval_seccomp_bpf(ins, arch.audit_arch(), syscalls::clone3_syscall(), 0),
            SECCOMP_RET_ERRNO_ENOSYS
        );
        // Network syscalls remain denied under NetworkPolicy::Deny.
        for &nr in syscalls::network_syscalls(arch) {
            assert_eq!(
                eval_seccomp_bpf(ins, arch.audit_arch(), nr, 0),
                SECCOMP_RET_ERRNO_EPERM
            );
        }
    }
}
