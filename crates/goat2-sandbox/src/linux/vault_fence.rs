//! `enter_vault_fence` must hide paths and sockets in private namespaces, isolate processes and the
//! host port with Landlock, and enforce both with seccomp. Exit on any refusal before exec
//! ([crate::vault_fence]).

use super::{
    BpfInstruction, SECCOMP_RET_ALLOW, SeccompArch, SeccompFilterPlan, compile_seccomp_bpf,
    syscalls,
};

const AF_INET: u32 = 2;
const AF_INET6: u32 = 10;
const AF_SMC: u32 = 43;
const IPPROTO_SMC: u32 = 256;
const IPPROTO_MPTCP: u32 = 262;
const MSG_FASTOPEN: u32 = 0x2000_0000;

const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const EPROTONOSUPPORT: u32 = 93;
const EOPNOTSUPP: u32 = 95;
const EAFNOSUPPORT: u32 = 97;

/// Offset of the low half of syscall argument `index` in `seccomp_data`.
const fn argument(index: u32) -> u32 {
    16 + 8 * index
}

/// Allow unlisted calls like `kill`, `clone` and `unshare`. Landlock port rules cover plain TCP
/// only. Return unsupported errors for Multipath TCP and SMC so callers use TCP. Also block
/// `MSG_FASTOPEN` connections that some kernels leave unchecked.
pub fn build_vault_fence_seccomp(arch: SeccompArch) -> SeccompFilterPlan {
    let mut denied_syscalls = syscalls::vault_fence_syscalls(arch).to_vec();
    denied_syscalls.sort_unstable();
    let mut program = compile_seccomp_bpf(
        arch,
        &denied_syscalls,
        false,
        None,
        super::SocketRule::Unrestricted,
    );
    // The final "allow" comes back at the end. Until then the accumulator holds the syscall number.
    program.pop();

    let ret = |action: u32| BpfInstruction::stmt(super::BPF_RET_K, action);
    let load = |offset: u32| BpfInstruction::stmt(super::BPF_LD_W_ABS, offset);
    program.extend([
        BpfInstruction::jump_eq(syscalls::socket_syscall(arch), 0, 10),
        load(argument(0)),
        BpfInstruction::jump_eq(AF_SMC, 0, 1),
        ret(SECCOMP_RET_ERRNO | EAFNOSUPPORT),
        BpfInstruction::jump_eq(AF_INET, 1, 0),
        BpfInstruction::jump_eq(AF_INET6, 0, 4),
        load(argument(2)),
        BpfInstruction::jump_eq(IPPROTO_MPTCP, 1, 0),
        BpfInstruction::jump_eq(IPPROTO_SMC, 0, 1),
        ret(SECCOMP_RET_ERRNO | EPROTONOSUPPORT),
        ret(SECCOMP_RET_ALLOW),
    ]);
    for (call, flags) in syscalls::fast_open_send_syscalls(arch) {
        program.extend([
            BpfInstruction::jump_eq(call, 0, 4),
            load(argument(flags)),
            BpfInstruction::jump_set(MSG_FASTOPEN, 0, 1),
            ret(SECCOMP_RET_ERRNO | EOPNOTSUPP),
            ret(SECCOMP_RET_ALLOW),
        ]);
    }
    program.push(ret(SECCOMP_RET_ALLOW));
    SeccompFilterPlan {
        arch,
        denied_syscalls,
        instructions: program,
    }
}

#[cfg(target_os = "linux")]
#[path = "vault_fence_enter.rs"]
mod enter;
// Only Linux has these mounts. The rest of the module is about bytes and paths, so every Unix builds and tests it.
#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[path = "vault_fence_mounts.rs"]
mod mounts;
#[cfg(target_os = "linux")]
pub(crate) use enter::scopes_abstract_sockets;
#[cfg(target_os = "linux")]
pub use enter::{enter_vault_fence, hide_launcher_from_other_processes};

#[cfg(test)]
#[path = "vault_fence_tests.rs"]
mod tests;
