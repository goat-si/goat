//! The seccomp rules for socket(): which kinds of sockets a sandboxed program may make.

use super::*;

const LINUX_AF_INET: u32 = 2;
const LINUX_AF_INET6: u32 = 10;
const LINUX_IPPROTO_TCP: u32 = 6;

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

/// `socket()` with one of the families of `sockets` and SOCK_STREAM is allowed, any other is refused. Other
/// calls fall through with their number still loaded. Where TCP is possible the protocol has to be the default
/// or TCP itself: Landlock's port rules do not see MPTCP.
pub(super) fn socket_filter(arch: SeccompArch, sockets: SocketRule) -> Vec<BpfInstruction> {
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
