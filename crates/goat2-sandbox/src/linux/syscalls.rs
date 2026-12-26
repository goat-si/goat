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
            304, // open_by_handle_at
            428, // open_tree
            429, // move_mount
            430, // fsopen
            431, // fsconfig
            432, // fsmount
            433, // fspick
            442, // mount_setattr
            467, // open_tree_attr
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
            265, // open_by_handle_at
            428, // open_tree
            429, // move_mount
            430, // fsopen
            431, // fsconfig
            432, // fsmount
            433, // fspick
            442, // mount_setattr
            467, // open_tree_attr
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
            307, // sendmmsg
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
            269, // sendmmsg
        ],
    }
}

pub const fn socket_syscall(arch: SeccompArch) -> u32 {
    match arch {
        SeccompArch::X86_64 => 41,
        SeccompArch::Aarch64 => 198,
    }
}

/// Network syscalls denied even in UDS `ProxyOnly` mode (only `socket(AF_UNIX, SOCK_STREAM)`,
/// `connect()`, and connected-stream `send`/`sendto` to the proxy socket are permitted;
/// `SOCK_DGRAM` is blocked in the `socket()` BPF filter).
pub fn proxy_uds_denied_network_syscalls(arch: SeccompArch) -> &'static [u32] {
    match arch {
        SeccompArch::X86_64 => &[
            49,  // bind
            50,  // listen
            43,  // accept
            288, // accept4
            46,  // sendmsg
            307, // sendmmsg
        ],
        SeccompArch::Aarch64 => &[
            200, // bind
            201, // listen
            202, // accept
            242, // accept4
            211, // sendmsg
            269, // sendmmsg
        ],
    }
}

/// Server calls, denied where a program may only connect. Its network namespace has no Unix socket to pass a
/// descriptor through, so the sendmsg calls stay.
pub fn inbound_syscalls(arch: SeccompArch) -> &'static [u32] {
    match arch {
        SeccompArch::X86_64 => &[
            49,  // bind
            50,  // listen
            43,  // accept
            288, // accept4
        ],
        SeccompArch::Aarch64 => &[
            200, // bind
            201, // listen
            202, // accept
            242, // accept4
        ],
    }
}

/// System V shared memory. Without an IPC namespace it reaches every process of the same user.
pub fn system_v_memory_syscalls(arch: SeccompArch) -> &'static [u32] {
    match arch {
        SeccompArch::X86_64 => &[
            29, // shmget
            30, // shmat
            31, // shmctl
        ],
        SeccompArch::Aarch64 => &[
            194, // shmget
            195, // shmctl
            196, // shmat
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

/// Calls the Vault fence denies: looking into other processes and taking their open files, kernel keyrings, everything that
/// could undo its mounts, and io_uring, which would make denied calls without passing the filter.
///
/// `pidfd_getfd` copies an open file or socket out of another process of the same user. `pidfd_open` gives the handle for it.
/// Programs that use such a handle to wait for a process have another way for kernels without it.
pub fn vault_fence_syscalls(arch: SeccompArch) -> &'static [u32] {
    match arch {
        SeccompArch::X86_64 => &[
            101, // ptrace
            310, // process_vm_readv
            311, // process_vm_writev
            250, // keyctl
            248, // add_key
            249, // request_key
            304, // open_by_handle_at
            308, // setns
            165, // mount
            166, // umount2
            155, // pivot_root
            425, // io_uring_setup
            426, // io_uring_enter
            427, // io_uring_register
            428, // open_tree
            429, // move_mount
            430, // fsopen
            431, // fsconfig
            432, // fsmount
            433, // fspick
            434, // pidfd_open
            438, // pidfd_getfd
            442, // mount_setattr
            467, // open_tree_attr
        ],
        SeccompArch::Aarch64 => &[
            117, // ptrace
            270, // process_vm_readv
            271, // process_vm_writev
            219, // keyctl
            217, // add_key
            218, // request_key
            265, // open_by_handle_at
            268, // setns
            40,  // mount
            39,  // umount2
            41,  // pivot_root
            425, // io_uring_setup
            426, // io_uring_enter
            427, // io_uring_register
            428, // open_tree
            429, // move_mount
            430, // fsopen
            431, // fsconfig
            432, // fsmount
            433, // fspick
            434, // pidfd_open
            438, // pidfd_getfd
            442, // mount_setattr
            467, // open_tree_attr
        ],
    }
}

/// Calls that can open a TCP connection with `MSG_FASTOPEN`, and which argument holds their flags.
pub const fn fast_open_send_syscalls(arch: SeccompArch) -> [(u32, u32); 3] {
    match arch {
        // sendto, sendmsg, sendmmsg
        SeccompArch::X86_64 => [(44, 3), (46, 2), (307, 3)],
        SeccompArch::Aarch64 => [(206, 3), (211, 2), (269, 3)],
    }
}
