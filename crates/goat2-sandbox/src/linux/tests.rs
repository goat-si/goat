use super::*;

/// Minimal classic BPF evaluator for verifying seccomp filter jump offsets and decisions
/// against synthetic `seccomp_data` structs on all target platforms.
fn eval_seccomp_bpf_args(
    program: &[BpfInstruction],
    audit_arch: u32,
    nr: u32,
    arg0_low: u32,
    arg0_high: u32,
    arg1_low: u32,
    arg1_high: u32,
) -> u32 {
    let wide = |low: u32, high: u32| u64::from(high) << 32 | u64::from(low);
    eval_seccomp_data(
        program,
        audit_arch,
        nr,
        [wide(arg0_low, arg0_high), wide(arg1_low, arg1_high), 0, 0],
    )
}

/// The same with the first four syscall arguments.
pub(super) fn eval_seccomp_data(
    program: &[BpfInstruction],
    audit_arch: u32,
    nr: u32,
    args: [u64; 4],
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
                    offset @ 16..=44 if offset % 4 == 0 => {
                        let arg = args[(offset as usize - 16) / 8];
                        (if offset % 8 == 0 { arg } else { arg >> 32 }) as u32
                    }
                    other => panic!("unexpected seccomp_data offset {other}"),
                };
                pc += 1;
            }
            BPF_ALU_AND_K => {
                acc &= ins.k;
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

fn eval_seccomp_bpf_full(
    program: &[BpfInstruction],
    audit_arch: u32,
    nr: u32,
    arg0_low: u32,
    arg0_high: u32,
) -> u32 {
    eval_seccomp_bpf_args(program, audit_arch, nr, arg0_low, arg0_high, 0, 0)
}

#[test]
fn every_call_that_can_change_mounts_is_denied() {
    for (arch, own) in [
        (SeccompArch::X86_64, [165, 166, 155, 272, 308, 304]),
        (SeccompArch::Aarch64, [40, 39, 41, 97, 268, 265]),
    ] {
        let plan = build_linux_plan(&SandboxPolicy::default(), arch).unwrap();
        // open_tree, move_mount, fsopen, fsconfig, fsmount, fspick, mount_setattr, open_tree_attr.
        for nr in [428, 429, 430, 431, 432, 433, 442, 467]
            .into_iter()
            .chain(own)
        {
            assert!(plan.seccomp.denied_syscalls.contains(&nr), "{arch:?} {nr}");
        }
    }
}

#[test]
fn proxy_only_uds_seccomp_restricts_socket_to_af_unix_sock_stream_and_tcp_fails_closed() {
    let tcp_proxy = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: Some(8080),
            proxy_socket: None,
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    for arch in [SeccompArch::X86_64, SeccompArch::Aarch64] {
        assert!(matches!(
            build_linux_plan(&tcp_proxy, arch),
            Err(SandboxError::EnforcementFailed {
                stage: "linux_network",
                ..
            })
        ));
    }

    let uds_proxy = SandboxPolicy {
        network: NetworkPolicy::ProxyOnly {
            proxy_port: None,
            proxy_socket: Some(PathBuf::from("/run/goat2/proxy.sock")),
            allow_local_ports: Vec::new(),
        },
        ..Default::default()
    };
    for arch in [SeccompArch::X86_64, SeccompArch::Aarch64] {
        let plan = build_linux_plan_for_pid(&uds_proxy, arch, Some(4242)).unwrap();
        let ins = &plan.seccomp.instructions;
        let sock_nr = syscalls::socket_syscall(arch);

        // AF_UNIX (1) + SOCK_STREAM (1) allowed (including with SOCK_CLOEXEC | SOCK_NONBLOCK).
        assert_eq!(
            eval_seccomp_bpf_args(ins, arch.audit_arch(), sock_nr, 1, 0, 1, 0),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            eval_seccomp_bpf_args(
                ins,
                arch.audit_arch(),
                sock_nr,
                1,
                0,
                1 | 0o2000000 | 0o4000,
                0
            ),
            SECCOMP_RET_ALLOW
        );
        // AF_UNIX + SOCK_DGRAM (2) denied; AF_INET (2) / AF_INET6 (10) denied; spoofed high bits denied.
        assert_eq!(
            eval_seccomp_bpf_args(ins, arch.audit_arch(), sock_nr, 1, 0, 2, 0),
            SECCOMP_RET_ERRNO_EPERM
        );
        assert_eq!(
            eval_seccomp_bpf_args(ins, arch.audit_arch(), sock_nr, 2, 0, 1, 0),
            SECCOMP_RET_ERRNO_EPERM
        );
        assert_eq!(
            eval_seccomp_bpf_args(ins, arch.audit_arch(), sock_nr, 10, 0, 1, 0),
            SECCOMP_RET_ERRNO_EPERM
        );
        assert_eq!(
            eval_seccomp_bpf_args(ins, arch.audit_arch(), sock_nr, 1, 1, 1, 0),
            SECCOMP_RET_ERRNO_EPERM
        );
        assert_eq!(
            eval_seccomp_bpf_args(ins, arch.audit_arch(), sock_nr, 1, 0, 1, 1),
            SECCOMP_RET_ERRNO_EPERM
        );

        // bind/listen/accept/accept4/sendmsg/sendmmsg are all denied.
        for &nr in syscalls::proxy_uds_denied_network_syscalls(arch) {
            assert_eq!(
                eval_seccomp_bpf(ins, arch.audit_arch(), nr, 0),
                SECCOMP_RET_ERRNO_EPERM,
                "expected EPERM for UDS-denied network syscall {nr} on {arch:?}"
            );
        }
    }
}

fn eval_seccomp_bpf(program: &[BpfInstruction], audit_arch: u32, nr: u32, arg0_low: u32) -> u32 {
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
    {
        let policy = SandboxPolicy {
            network: NetworkPolicy::LoopbackOnly {
                allow_local_ports: Vec::new(),
            },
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

#[test]
fn a_private_network_allows_plain_tcp_clients_only() {
    const CLOEXEC: u64 = 0o2_000_000;
    let policy = SandboxPolicy {
        network: NetworkPolicy::LoopbackOnly {
            allow_local_ports: vec![3000],
        },
        ..Default::default()
    };
    for arch in [SeccompArch::X86_64, SeccompArch::Aarch64] {
        let plan = build_linux_plan(&policy, arch).unwrap();
        let socket = |family: u64, kind: u64, protocol: u64| {
            let nr = syscalls::socket_syscall(arch);
            let args = [family, kind, protocol, 0];
            eval_seccomp_data(&plan.seccomp.instructions, arch.audit_arch(), nr, args)
        };
        for (family, kind, protocol) in [(2, 1, 0), (2, 1 | CLOEXEC, 6), (10, 1 | 0o4000, 0)] {
            assert_eq!(socket(family, kind, protocol), SECCOMP_RET_ALLOW);
        }
        for (family, kind, protocol) in [
            (1, 1, 0),   // a Unix socket
            (2, 2, 0),   // UDP
            (2, 3, 0),   // raw
            (2, 1, 262), // Multipath TCP
            (2, 1, 132), // SCTP
            (16, 3, 0),  // netlink
            (17, 3, 0),  // packet
            (40, 1, 0),  // vsock, which leaves every network namespace
            (43, 1, 0),  // SMC
            (2 | 1 << 32, 1, 0),
            (2, 1 | 1 << 32, 0),
            (2, 1, 1 << 32),
        ] {
            let answer = socket(family, kind, protocol);
            assert_eq!(
                answer, SECCOMP_RET_ERRNO_EPERM,
                "{family} {kind} {protocol}"
            );
        }
        for denied in syscalls::inbound_syscalls(arch) {
            assert!(plan.seccomp.denied_syscalls.contains(denied));
        }
    }
}

#[test]
fn system_v_shared_memory_needs_a_namespace_of_its_own() {
    for arch in [SeccompArch::X86_64, SeccompArch::Aarch64] {
        let policy = SandboxPolicy::default();
        let native = build_linux_plan(&policy, arch).unwrap().seccomp;
        let container = compile_seccomp_plan(&policy, arch, None, SocketRule::Unrestricted, true);
        for nr in syscalls::system_v_memory_syscalls(arch) {
            assert!(native.denied_syscalls.contains(nr));
            assert!(!container.denied_syscalls.contains(nr));
        }
    }
}
